//! The `/mcp` endpoint, the pipeline and the outbox, driven over HTTP
//! against a test database with the in-memory notes service.

use axum::{Router, http::Method};
use serde_json::{Value, json};
use sqlx::PgPool;
use uuid::Uuid;

use super::{log, outbox};
use crate::{
    App,
    links::{LinkState, LinkStore, token_hash},
    state::AppState,
    testing::{self, PUBLIC_URL, Response, TestService, dashboard_request, mcp_request, send},
};

struct Harness {
    state: AppState<TestService>,
    app: Router,
    user_id: Uuid,
    cookie: String,
    session_id: Uuid,
    token: String,
}

impl Harness {
    async fn new(db: PgPool) -> Self {
        let (state, app) = testing::test_app(db).await;
        Self::on(state, app).await
    }

    async fn on(state: AppState<TestService>, app: Router) -> Self {
        let (user_id, cookie) = testing::sign_in(&state, 7).await;
        let session_id = testing::agent_session(&state, user_id).await;
        let token = testing::access_token(&state, session_id).await;
        Self {
            state,
            app,
            user_id,
            cookie,
            session_id,
            token,
        }
    }

    fn service(&self) -> &TestService {
        &self.state.service
    }

    async fn link(&self, token: &str, refreshable: bool) {
        self.service()
            .link(&self.state, self.user_id, token, refreshable)
            .await;
    }

    async fn rpc(&self, method: &str, params: Value) -> Value {
        let response = send(&self.app, mcp_request(&self.token, method, params)).await;
        assert_eq!(response.status.as_u16(), 200, "{method}");
        response.json()
    }

    /// Calls a tool; returns its `CallToolResult`.
    async fn call(&self, tool: &str, arguments: Value) -> Value {
        let response = self
            .rpc(
                "tools/call",
                json!({ "name": tool, "arguments": arguments }),
            )
            .await;
        assert!(response.get("error").is_none(), "{response}");
        response["result"].clone()
    }

    async fn tool_names(&self) -> Vec<String> {
        let response = self.rpc("tools/list", json!({})).await;
        response["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .map(|tool| tool["name"].as_str().unwrap().to_owned())
            .collect()
    }

    async fn dashboard(&self, method: Method, uri: &str, body: Option<Value>) -> Response {
        let request = dashboard_request(method, uri, &self.cookie, body.as_ref());
        send(&self.app, request).await
    }

    async fn patch_session(&self, patch: Value) -> Response {
        let uri = format!("/api/sessions/{}", self.session_id);
        self.dashboard(Method::PATCH, &uri, Some(patch)).await
    }

    /// Queues a `create_note` in the outbox; returns its call ID.
    async fn queue(&self, text: &str) -> Uuid {
        let result = self
            .call("create_note", json!({ "folder": "work", "text": text }))
            .await;
        result["structuredContent"]["tool_call_id"]
            .as_str()
            .unwrap()
            .parse()
            .unwrap()
    }

    async fn last_call(&self) -> Value {
        let page = self
            .dashboard(Method::GET, "/api/tool-calls?limit=1", None)
            .await
            .json();
        page["items"][0].clone()
    }
}

fn text(result: &Value) -> &str {
    result["content"][0]["text"].as_str().unwrap()
}

#[sqlx::test(migrations = false)]
async fn tools_list_follows_the_session(db: PgPool) {
    let h = Harness::new(db).await;
    let all = [
        "list_notes",
        "get_note",
        "create_note",
        "delete_note",
        "whoami",
        "check_outbox",
        "discard_outbox",
    ];
    assert_eq!(h.tool_names().await, all);

    h.patch_session(json!({ "read_only": true })).await;
    assert_eq!(
        h.tool_names().await,
        [
            "list_notes",
            "get_note",
            "whoami",
            "check_outbox",
            "discard_outbox"
        ]
    );

    h.patch_session(json!({ "read_only": false, "allowed_tools": ["get_note"] }))
        .await;
    assert_eq!(
        h.tool_names().await,
        ["get_note", "check_outbox", "discard_outbox"]
    );

    h.patch_session(json!({ "enabled": false })).await;
    assert!(h.tool_names().await.is_empty());

    let response = h
        .rpc(
            "initialize",
            json!({
                "protocolVersion": "2025-06-18", "capabilities": {},
                "clientInfo": { "name": "test", "version": "1" }
            }),
        )
        .await;
    let instructions = response["result"]["instructions"].as_str().unwrap();
    assert!(instructions.starts_with("These tools act as the user's notes account."));
    assert!(instructions.contains("check_outbox"));
    assert_eq!(response["result"]["serverInfo"]["name"], "notes");
}

#[sqlx::test(migrations = false)]
async fn calls_need_a_linked_account(db: PgPool) {
    let h = Harness::new(db).await;
    let result = h.call("whoami", json!({})).await;
    assert_eq!(result["isError"], true);
    assert!(text(&result).contains("No Notes account is linked"));
    let logged = h.last_call().await;
    assert_eq!(logged["status"], "error");
    assert_eq!(logged["tool"], "whoami");

    let result = h.call("get_note", json!({ "id": "nope" })).await;
    assert!(text(&result).starts_with("Invalid arguments"));

    let response = h
        .rpc("tools/call", json!({ "name": "bogus", "arguments": {} }))
        .await;
    assert!(
        response["error"]["message"]
            .as_str()
            .unwrap()
            .contains("unknown tool")
    );
}

#[sqlx::test(migrations = false)]
async fn calls_run_and_are_logged(db: PgPool) {
    let h = Harness::new(db).await;
    h.link("good", false).await;

    let result = h
        .call("create_note", json!({ "folder": "work", "text": "hello" }))
        .await;
    assert_eq!(result["isError"], false);
    assert_eq!(result["structuredContent"]["text"], "hello");
    let logged = h.last_call().await;
    assert_eq!(logged["status"], "ok");
    assert_eq!(
        logged["arguments"],
        json!({ "folder": "work", "text": "hello" })
    );
    assert_eq!(logged["result"]["id"], 1);
    assert_eq!(logged["session_id"], json!(h.session_id));

    let result = h.call("delete_note", json!({ "id": 1 })).await;
    assert_eq!(text(&result), "Done.");
    let result = h.call("delete_note", json!({ "id": 1 })).await;
    assert_eq!(result["isError"], true);
    assert_eq!(text(&result), "no note 1");

    // A denial by the upstream service is logged as such.
    let result = h
        .call("create_note", json!({ "folder": "locked", "text": "x" }))
        .await;
    assert_eq!(text(&result), "The folder is locked upstream.");
    assert_eq!(h.last_call().await["status"], "denied");

    // The tool filter of the log.
    let page = h
        .dashboard(Method::GET, "/api/tool-calls?tool=delete_note", None)
        .await
        .json();
    assert_eq!(page["items"].as_array().unwrap().len(), 2);
}

#[sqlx::test(migrations = false)]
async fn rejected_credentials_are_refreshed_once(db: PgPool) {
    let h = Harness::new(db).await;
    h.link("old", true).await;
    h.service().revoke_token();

    let result = h.call("list_notes", json!({})).await;
    assert_eq!(result["isError"], false, "{result}");
    assert_eq!(h.service().upstream.lock().unwrap().refreshes, 1);
    let link = LinkStore::new(&h.state)
        .load(h.user_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(link.token_hash, token_hash("fresh-1"));
    assert_eq!(link.secret(&h.state, "access_token").unwrap(), "fresh-1");
    assert_eq!(link.secret(&h.state, "refresh_token").unwrap(), "refresh");
    assert_eq!(link.status, LinkState::Ok);
}

#[sqlx::test(migrations = false)]
async fn rejected_credentials_need_a_relink(db: PgPool) {
    let h = Harness::new(db).await;
    h.link("old", false).await;
    h.service().revoke_token();

    let result = h.call("list_notes", json!({})).await;
    assert!(text(&result).contains("no longer accepts the user's sign-in"));
    let link = LinkStore::new(&h.state)
        .load(h.user_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(link.status, LinkState::NeedsRelink);
    assert_eq!(
        link.last_error.as_deref(),
        Some("Notes rejected the credential.")
    );

    // From now on calls stop before reaching the upstream service.
    let result = h.call("list_notes", json!({})).await;
    assert!(text(&result).contains("no longer accepts the user's sign-in"));

    let me = h.dashboard(Method::GET, "/api/me", None).await.json();
    assert_eq!(me["link"]["status"], "needs_relink");
    assert_eq!(me["user"]["login"], "user7");
}

#[sqlx::test(migrations = false)]
async fn scopes_limit_what_calls_touch(db: PgPool) {
    let h = Harness::new(db).await;
    h.link("good", false).await;
    let home = h.service().add_note("home", "private");
    let work = h.service().add_note("work", "shared");

    let response = h.patch_session(json!({ "scope": { "only": [""] } })).await;
    assert_eq!(response.status.as_u16(), 400);
    let response = h
        .patch_session(json!({ "scope": { "only": ["work"] } }))
        .await;
    assert_eq!(response.json()["scope"], json!({ "only": ["work"] }));

    let result = h.call("get_note", json!({ "id": work })).await;
    assert_eq!(result["isError"], false);
    let result = h.call("get_note", json!({ "id": home })).await;
    assert_eq!(
        text(&result),
        "This connection may not access the folder home."
    );
    assert_eq!(h.last_call().await["status"], "denied");
    let result = h
        .call("create_note", json!({ "folder": "home", "text": "x" }))
        .await;
    assert_eq!(result["isError"], true);

    // Listings are filtered with the scope instead.
    let result = h.call("list_notes", json!({})).await;
    let listed: Value = serde_json::from_str(text(&result)).unwrap();
    assert_eq!(listed.as_array().unwrap().len(), 1);
    assert_eq!(listed[0]["folder"], "work");
}

#[sqlx::test(migrations = false)]
async fn the_outbox_queues_writes_until_approved(db: PgPool) {
    let h = Harness::new(db).await;
    h.link("good", false).await;
    h.patch_session(json!({ "use_outbox": true, "outbox_ttl_minutes": 5 }))
        .await;

    // Reads still run.
    assert_eq!(h.call("whoami", json!({})).await["isError"], false);

    let result = h
        .call("create_note", json!({ "folder": "work", "text": "draft" }))
        .await;
    assert_eq!(result["isError"], false);
    let queued = &result["structuredContent"];
    assert_eq!(queued["status"], "queued");
    let id = queued["tool_call_id"].as_str().unwrap().to_owned();
    assert_eq!(queued["outbox_url"], format!("{PUBLIC_URL}/outbox/{id}"));
    assert!(h.service().upstream.lock().unwrap().notes.is_empty());

    let sessions = h.dashboard(Method::GET, "/api/sessions", None).await.json();
    assert_eq!(sessions[0]["outbox_count"], 1);

    let check = h.call("check_outbox", json!({ "tool_call_id": id })).await;
    assert_eq!(check["structuredContent"]["status"], "queued");

    let detail = h
        .dashboard(Method::GET, &format!("/api/tool-calls/{id}"), None)
        .await
        .json();
    assert_eq!(detail["status"], "queued");
    assert_eq!(
        detail["editable_arguments"],
        json!({ "folder": "work", "text": "draft" })
    );

    // An edit that does not parse is refused and changes nothing.
    let approve = format!("/api/tool-calls/{id}/approve");
    let bad = h
        .dashboard(
            Method::POST,
            &approve,
            Some(json!({ "arguments": { "text": 7 } })),
        )
        .await;
    assert_eq!(bad.status.as_u16(), 400);

    let approved = h
        .dashboard(
            Method::POST,
            &approve,
            Some(json!({ "arguments": { "text": "final" } })),
        )
        .await;
    assert_eq!(approved.status.as_u16(), 200, "{}", approved.json());
    let approved = approved.json();
    assert_eq!(approved["status"], "ok");
    assert_eq!(approved["arguments"]["text"], "final");
    assert_eq!(approved["original_arguments"]["text"], "draft");
    assert_eq!(h.service().upstream.lock().unwrap().notes[&1].text, "final");

    let check = h.call("check_outbox", json!({ "tool_call_id": id })).await;
    assert!(text(&check).contains("The user edited this request"));
    assert_eq!(check["structuredContent"]["text"], "final");

    // Decided calls cannot be decided again.
    let again = h.dashboard(Method::POST, &approve, None).await;
    assert_eq!(again.status.as_u16(), 409);
}

#[sqlx::test(migrations = false)]
async fn outbox_calls_can_be_discarded_or_expire(db: PgPool) {
    let h = Harness::new(db).await;
    h.link("good", false).await;
    h.patch_session(json!({ "use_outbox": true })).await;

    let by_user = h.queue("a").await;
    let discarded = h
        .dashboard(
            Method::POST,
            &format!("/api/tool-calls/{by_user}/discard"),
            None,
        )
        .await
        .json();
    assert_eq!(discarded["status"], "discarded");
    assert!(!outbox::holds(&h.state, by_user).await);
    let check = h
        .call("check_outbox", json!({ "tool_call_id": by_user }))
        .await;
    assert!(text(&check).contains("discarded"));

    let by_agent = h.queue("b").await;
    let unknown = Uuid::new_v4();
    let result = h
        .call(
            "discard_outbox",
            json!({ "tool_call_ids": [by_agent, by_user, unknown] }),
        )
        .await;
    let statuses: Vec<_> = result["structuredContent"]["results"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| item["status"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(statuses, ["discarded", "discarded", "not_found"]);

    let lapsing = h.queue("c").await;
    sqlx::query(
        "UPDATE tool_calls SET outbox_expires_at = now() - interval '1 second' WHERE id = $1",
    )
    .bind(lapsing)
    .execute(&h.state.db)
    .await
    .unwrap();
    // Too late to approve even before the sweep runs.
    let late = h
        .dashboard(
            Method::POST,
            &format!("/api/tool-calls/{lapsing}/approve"),
            None,
        )
        .await;
    assert_eq!(late.status.as_u16(), 409);
    outbox::sweep(&h.state.db).await.unwrap();
    let call = log::find(&h.state.db, h.user_id, lapsing)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(call.status, log::Status::Expired);
    assert!(!outbox::holds(&h.state, lapsing).await);

    // Revoking the session expires what it left queued.
    let pending = h.queue("d").await;
    let revoked = h
        .dashboard(
            Method::DELETE,
            &format!("/api/sessions/{}", h.session_id),
            None,
        )
        .await;
    assert_eq!(revoked.status.as_u16(), 204);
    let call = log::find(&h.state.db, h.user_id, pending)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(call.status, log::Status::Expired);
    assert!(h.service().upstream.lock().unwrap().notes.is_empty());
}

#[sqlx::test(migrations = false)]
async fn approval_rechecks_the_current_permissions(db: PgPool) {
    let h = Harness::new(db).await;
    h.link("good", false).await;
    h.patch_session(json!({ "use_outbox": true })).await;
    let result = h
        .call("create_note", json!({ "folder": "work", "text": "x" }))
        .await;
    let id = result["structuredContent"]["tool_call_id"]
        .as_str()
        .unwrap()
        .to_owned();

    h.patch_session(json!({ "read_only": true })).await;
    let refused = h
        .dashboard(Method::POST, &format!("/api/tool-calls/{id}/approve"), None)
        .await;
    assert_eq!(refused.status.as_u16(), 409);
    assert!(
        refused.json()["message"]
            .as_str()
            .unwrap()
            .contains("read-only")
    );
    let call = log::find(&h.state.db, h.user_id, id.parse().unwrap())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(call.status, log::Status::Denied);
}

#[sqlx::test(migrations = false)]
async fn without_the_outbox_there_is_none(db: PgPool) {
    testing::migrate(&db, None).await;
    let state = testing::app_state(App::new(TestService::default()), db).await;
    let app = crate::router(state.clone());
    let h = Harness::on(state, app).await;
    assert!(
        !h.tool_names()
            .await
            .iter()
            .any(|name| name.contains("outbox"))
    );
    let response = h.patch_session(json!({ "use_outbox": true })).await;
    assert_eq!(response.status.as_u16(), 400);
    let meta = h.dashboard(Method::GET, "/api/meta", None).await.json();
    assert_eq!(meta["features"]["outbox"], false);
}

#[sqlx::test(migrations = false)]
async fn the_dashboard_describes_tools_and_the_server(db: PgPool) {
    let h = Harness::new(db).await;
    let tools = h.dashboard(Method::GET, "/api/tools", None).await.json();
    let tools = tools.as_array().unwrap();
    assert_eq!(tools.len(), 5, "built-in tools are not configurable");
    let create = tools
        .iter()
        .find(|tool| tool["name"] == "create_note")
        .unwrap();
    assert_eq!(create["kind"], "write");
    assert_eq!(create["destructive"], false);
    assert_eq!(create["group"], "notes");
    assert_eq!(
        create["input_schema"]["required"],
        json!(["folder", "text"])
    );
    let delete = tools
        .iter()
        .find(|tool| tool["name"] == "delete_note")
        .unwrap();
    assert_eq!(delete["destructive"], true);
    assert!(delete.get("group").is_none());

    let response = h
        .patch_session(json!({ "allowed_tools": ["check_outbox"] }))
        .await;
    assert_eq!(response.status.as_u16(), 400);

    let meta = send(
        &h.app,
        axum::http::Request::get("/api/meta")
            .body(axum::body::Body::empty())
            .unwrap(),
    )
    .await
    .json();
    assert_eq!(meta["service"]["slug"], "notes");
    assert_eq!(meta["features"]["outbox"], true);
    assert_eq!(meta["mcp_url"], format!("{PUBLIC_URL}/mcp"));
    assert_eq!(meta["backbone_version"], env!("CARGO_PKG_VERSION"));

    let unknown = h.dashboard(Method::GET, "/api/nope", None).await;
    assert_eq!(unknown.status.as_u16(), 404);
    assert_eq!(unknown.json()["error"], "not_found");
}

#[sqlx::test(migrations = false)]
async fn csrf_guard_rejects_cross_origin_and_non_json(db: PgPool) {
    let h = Harness::new(db).await;
    let uri = format!("/api/sessions/{}", h.session_id);
    let body = json!({ "read_only": false });

    let mut cross_origin = dashboard_request(Method::PATCH, &uri, &h.cookie, Some(&body));
    cross_origin
        .headers_mut()
        .insert("origin", "https://evil.example".parse().unwrap());
    assert_eq!(send(&h.app, cross_origin).await.status.as_u16(), 403);

    let form = axum::http::Request::patch(&uri)
        .header("cookie", &h.cookie)
        .header("content-type", "application/x-www-form-urlencoded")
        .body(axum::body::Body::from("read_only=false"))
        .unwrap();
    assert_eq!(send(&h.app, form).await.status.as_u16(), 400);

    // Logout is guarded too.
    let mut logout = dashboard_request(Method::POST, "/auth/logout", &h.cookie, None);
    logout
        .headers_mut()
        .insert("origin", "https://evil.example".parse().unwrap());
    assert_eq!(send(&h.app, logout).await.status.as_u16(), 403);
    let logout = dashboard_request(Method::POST, "/auth/logout", &h.cookie, None);
    assert_eq!(send(&h.app, logout).await.status.as_u16(), 204);
    let me = h.dashboard(Method::GET, "/api/me", None).await;
    assert_eq!(me.status.as_u16(), 401);
}

#[sqlx::test(migrations = false)]
async fn dashboard_endpoints_can_call_upstream_too(db: PgPool) {
    use crate::upstream::CallError;

    let h = Harness::new(db).await;
    let list = |account: crate::testing::notes::Account| async move { account.count().await };
    assert!(matches!(
        h.state.call(h.user_id, list).await,
        Err(CallError::NotLinked)
    ));
    h.link("old", true).await;
    h.service().add_note("work", "x");
    h.service().revoke_token();
    // Renewed once, like a tool call.
    assert_eq!(h.state.call(h.user_id, list).await.unwrap(), 1);
    assert_eq!(h.service().upstream.lock().unwrap().refreshes, 1);
}

#[sqlx::test(migrations = false)]
async fn transient_refresh_failures_leave_the_link_alone(db: PgPool) {
    use crate::{error::AppError, upstream::CallError};

    let h = Harness::new(db).await;
    h.link("old", true).await;
    h.service().revoke_token();
    h.service().fail_refreshes(true);

    let result = h.call("list_notes", json!({})).await;
    assert_eq!(result["isError"], true);
    assert_eq!(
        text(&result),
        "Couldn't renew the user's sign-in with Notes just now; try again shortly."
    );
    let logged = h.last_call().await;
    assert_eq!(logged["status"], "error");
    let link = LinkStore::new(&h.state)
        .load(h.user_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(link.status, LinkState::Ok);
    assert_eq!(link.last_error, None);

    // Dashboard calls end the same way, as a 503.
    let count = |account: crate::testing::notes::Account| async move { account.count().await };
    let err = h.state.call(h.user_id, count).await.unwrap_err();
    assert!(matches!(&err, CallError::Unavailable(message) if message.contains("try again")));
    let response = axum::response::IntoResponse::into_response(AppError::from(err));
    assert_eq!(response.status().as_u16(), 503);
    let link = LinkStore::new(&h.state).status(h.user_id).await.unwrap();
    assert_eq!(link.unwrap().status, LinkState::Ok);

    // Once renewing works again, so do calls.
    h.service().fail_refreshes(false);
    let result = h.call("list_notes", json!({})).await;
    assert_eq!(result["isError"], false, "{result}");
}

#[sqlx::test(migrations = false)]
async fn a_rejection_after_a_refresh_needs_a_relink(db: PgPool) {
    let h = Harness::new(db).await;
    h.link("old", true).await;
    h.service().upstream.lock().unwrap().rejects_everything = true;

    let result = h.call("list_notes", json!({})).await;
    assert!(text(&result).contains("no longer accepts the user's sign-in"));
    assert_eq!(h.service().upstream.lock().unwrap().refreshes, 1);
    let link = LinkStore::new(&h.state)
        .load(h.user_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(link.token_hash, token_hash("fresh-1"));
    assert_eq!(link.status, LinkState::NeedsRelink);
}

#[sqlx::test(migrations = false)]
async fn additive_tools_are_not_repeated_after_a_refresh(db: PgPool) {
    let h = Harness::new(db).await;
    h.link("old", true).await;
    h.service().revoke_token();

    let result = h
        .call("create_note", json!({ "folder": "work", "text": "once" }))
        .await;
    assert_eq!(result["isError"], true);
    assert!(text(&result).contains("was not repeated"), "{result}");
    {
        let upstream = h.service().upstream.lock().unwrap();
        assert_eq!(upstream.requests, 1, "ran only once");
        assert_eq!(upstream.refreshes, 1);
        assert!(upstream.notes.is_empty());
    }
    // The renewed credential is kept, so the next call works.
    let link = LinkStore::new(&h.state)
        .load(h.user_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(link.token_hash, token_hash("fresh-1"));
    assert_eq!(link.status, LinkState::Ok);
    let result = h
        .call("create_note", json!({ "folder": "work", "text": "once" }))
        .await;
    assert_eq!(result["isError"], false, "{result}");
    assert_eq!(h.service().upstream.lock().unwrap().notes.len(), 1);
}

#[sqlx::test(migrations = false)]
async fn scope_checks_are_retried_after_a_refresh(db: PgPool) {
    let h = Harness::new(db).await;
    h.link("old", true).await;
    let work = h.service().add_note("work", "shared");
    h.patch_session(json!({ "scope": { "only": ["work"] } }))
        .await;
    h.service().revoke_token();

    // Checking the note's folder is rejected, renewed and checked again.
    let result = h.call("get_note", json!({ "id": work })).await;
    assert_eq!(result["isError"], false, "{result}");
    assert_eq!(result["structuredContent"]["text"], "shared");
    assert_eq!(h.service().upstream.lock().unwrap().refreshes, 1);
    let link = LinkStore::new(&h.state)
        .load(h.user_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(link.status, LinkState::Ok);

    // A transient failure to renew leaves the link alone.
    h.service().revoke_token();
    h.service().fail_refreshes(true);
    let result = h.call("get_note", json!({ "id": work })).await;
    assert!(text(&result).starts_with("Couldn't renew the user's sign-in"));
    let link = LinkStore::new(&h.state).status(h.user_id).await.unwrap();
    assert_eq!(link.unwrap().status, LinkState::Ok);

    // A credential that is gone is flagged.
    h.service().fail_refreshes(false);
    LinkStore::new(&h.state)
        .put(
            h.user_id,
            &crate::links::NewLink {
                secrets: &[("access_token", "unrefreshable")],
                token_hash: token_hash("unrefreshable"),
                expires_at: None,
                metadata: json!({}),
            },
        )
        .await
        .unwrap();
    let result = h.call("get_note", json!({ "id": work })).await;
    assert!(text(&result).contains("no longer accepts the user's sign-in"));
    let link = LinkStore::new(&h.state).status(h.user_id).await.unwrap();
    assert_eq!(link.unwrap().status, LinkState::NeedsRelink);
}

#[sqlx::test(migrations = false)]
async fn services_can_say_why_the_account_is_unavailable(db: PgPool) {
    let h = Harness::new(db).await;
    h.link("good", false).await;
    h.service().upstream.lock().unwrap().unavailable =
        Some("Notes is down for maintenance.".into());

    let result = h.call("whoami", json!({})).await;
    assert_eq!(result["isError"], true);
    assert_eq!(text(&result), "Notes is down for maintenance.");
    assert_eq!(h.last_call().await["status"], "error");

    let count = |account: crate::testing::notes::Account| async move { account.count().await };
    assert!(matches!(
        h.state.call(h.user_id, count).await,
        Err(crate::upstream::CallError::Unavailable(message)) if message == "Notes is down for maintenance."
    ));
}

#[sqlx::test(migrations = false)]
async fn services_start_on_the_database(db: PgPool) {
    let h = Harness::new(db).await;
    assert!(h.service().upstream.lock().unwrap().started);
}

#[sqlx::test(migrations = false)]
async fn public_routes_skip_the_csrf_guard(db: PgPool) {
    let h = Harness::new(db).await;
    let cross_origin_form = |uri: &str| {
        axum::http::Request::post(uri)
            .header("origin", "https://upstream.example")
            .header("content-type", "application/x-www-form-urlencoded")
            .body(axum::body::Body::from("event=ping"))
            .unwrap()
    };
    // The service's own routes are guarded.
    let guarded = send(&h.app, cross_origin_form("/api/notes/ping")).await;
    assert_eq!(guarded.status.as_u16(), 403);
    let same_origin = dashboard_request(Method::POST, "/api/notes/ping", &h.cookie, None);
    assert_eq!(send(&h.app, same_origin).await.body, b"guarded");
    // Its public routes are not.
    let public = send(&h.app, cross_origin_form("/hooks/notes")).await;
    assert_eq!(public.status.as_u16(), 200);
    assert_eq!(public.body, b"got event=ping");
}

/// The test service's tools plus raw ones, as a bridge would register them.
fn with_raw(
    raw: impl IntoIterator<Item = crate::Tool<TestService>>,
) -> Vec<crate::Tool<TestService>> {
    let mut tools = testing::test_tools();
    tools.extend(raw);
    tools
}

fn read_only() -> Option<rmcp::model::ToolAnnotations> {
    Some(rmcp::model::ToolAnnotations::new().read_only(true))
}

#[sqlx::test(migrations = false)]
async fn tools_defined_by_data_are_served_and_replaced_at_run_time(db: PgPool) {
    let h = Harness::new(db).await;
    h.link("good", false).await;
    let diff = h
        .state
        .replace_tools(with_raw([
            testing::raw_tool("upstream_search", read_only()),
            testing::raw_tool("upstream_purge", None),
        ]))
        .unwrap();
    assert_eq!(diff.added, ["upstream_search", "upstream_purge"]);
    assert!(diff.changed.is_empty() && diff.removed.is_empty());

    // Served with their definitions as they are, before the built-in tools.
    let listed = h.rpc("tools/list", json!({})).await;
    let tools = listed["result"]["tools"].as_array().unwrap();
    let names: Vec<_> = tools
        .iter()
        .map(|tool| tool["name"].as_str().unwrap())
        .collect();
    assert_eq!(
        names[5..],
        [
            "upstream_search",
            "upstream_purge",
            "check_outbox",
            "discard_outbox"
        ]
    );
    let search = &tools[5];
    assert_eq!(search["description"], "Upstream upstream_search.");
    assert_eq!(search["inputSchema"]["additionalProperties"], json!({}));
    assert_eq!(search["annotations"]["readOnlyHint"], true);

    // The dashboard tells their classes apart: no annotations is destructive.
    let infos = h.dashboard(Method::GET, "/api/tools", None).await.json();
    let purge = infos
        .as_array()
        .unwrap()
        .iter()
        .find(|tool| tool["name"] == "upstream_purge")
        .unwrap();
    assert_eq!(purge["kind"], "write");
    assert_eq!(purge["destructive"], true);
    assert_eq!(purge["retry_safe"], true);
    assert_eq!(purge["hash"].as_str().unwrap().len(), 64);

    // Results pass through; an error result is logged as an error.
    let found = h.call("upstream_search", json!({ "folder": "work" })).await;
    assert_eq!(found["isError"], false);
    assert!(
        text(&found).starts_with("upstream_search called with"),
        "{found}"
    );
    assert_eq!(h.last_call().await["status"], "ok");
    let refused = h.call("upstream_search", json!({ "fail": true })).await;
    assert_eq!(refused["isError"], true);
    let logged = h.last_call().await;
    assert_eq!(logged["status"], "error");
    assert!(
        logged["error"]
            .as_str()
            .unwrap()
            .starts_with("upstream refused")
    );
    assert_eq!(logged["tool_hash"], search_hash(&h, "upstream_search"));

    // Arguments must be an object; the rest is the tool's to check.
    let response = send(
        &h.app,
        testing::mcp_request(
            &h.token,
            "tools/call",
            json!({ "name": "upstream_search", "arguments": { "fail": "yes" } }),
        ),
    )
    .await;
    assert_eq!(response.json()["result"]["isError"], false);

    // A set of tools that cannot be served leaves the current one.
    let duplicate = with_raw([
        testing::raw_tool("upstream_search", None),
        testing::raw_tool("upstream_search", None),
    ]);
    assert!(h.state.replace_tools(duplicate).is_err());
    let reserved = with_raw([testing::raw_tool("check_outbox", None)]);
    assert!(h.state.replace_tools(reserved).is_err());
    assert!(h.tool_names().await.contains(&"upstream_purge".to_owned()));

    // Replaced: a changed tool, a removed one, and calls of it are unknown.
    let diff = h
        .state
        .replace_tools(with_raw([testing::raw_tool("upstream_search", None)]))
        .unwrap();
    assert_eq!(diff.changed, ["upstream_search"]);
    assert_eq!(diff.removed, ["upstream_purge"]);
    assert!(!h.tool_names().await.contains(&"upstream_purge".to_owned()));
    let gone = h
        .rpc(
            "tools/call",
            json!({ "name": "upstream_purge", "arguments": {} }),
        )
        .await;
    assert!(
        gone["error"]["message"]
            .as_str()
            .unwrap()
            .contains("unknown tool")
    );
}

async fn queue_purge(h: &Harness, folder: &str) -> String {
    let result = h.call("upstream_purge", json!({ "folder": folder })).await;
    assert_eq!(result["structuredContent"]["status"], "queued", "{result}");
    result["structuredContent"]["tool_call_id"]
        .as_str()
        .unwrap()
        .to_owned()
}

fn search_hash(h: &Harness, name: &str) -> String {
    h.state.tools().find(name).unwrap().hash.clone()
}

#[sqlx::test(migrations = false)]
async fn outbox_calls_whose_tool_changed_need_review(db: PgPool) {
    let h = Harness::new(db).await;
    h.link("good", false).await;
    h.state
        .replace_tools(with_raw([testing::raw_tool("upstream_purge", None)]))
        .unwrap();
    let policy = json!({ "defaults": { "destructive": "outbox" } });
    let patched = h.patch_session(json!({ "tool_policy": policy })).await;
    assert_eq!(patched.status.as_u16(), 200, "{}", patched.json());

    let id = queue_purge(&h, "work").await;
    let detail_uri = format!("/api/tool-calls/{id}");
    let detail = h.dashboard(Method::GET, &detail_uri, None).await.json();
    assert_eq!(detail["tool_info"]["name"], "upstream_purge");
    assert_eq!(detail["tool_changed"], false);
    assert_eq!(detail["tool_removed"], false);
    let queued_hash = detail["tool_info"]["hash"].clone();

    // The tool changes upstream: approving needs the user to say they
    // reviewed it against the tool as it is now.
    let changed = rmcp::model::ToolAnnotations::new().destructive(true);
    h.state
        .replace_tools(with_raw([testing::raw_tool(
            "upstream_purge",
            Some(changed),
        )]))
        .unwrap();
    let detail = h.dashboard(Method::GET, &detail_uri, None).await.json();
    assert_eq!(detail["tool_changed"], true);
    // The outbox still shows the tool as it was queued.
    assert_eq!(detail["tool_info"]["hash"], queued_hash);
    let approve = format!("/api/tool-calls/{id}/approve");
    let refused = h.dashboard(Method::POST, &approve, None).await;
    assert_eq!(refused.status.as_u16(), 409);
    assert_eq!(refused.json()["error"], "tool_changed");
    let approved = h
        .dashboard(
            Method::POST,
            &approve,
            Some(json!({ "acknowledge_changes": true })),
        )
        .await;
    assert_eq!(approved.status.as_u16(), 200, "{}", approved.json());
    let approved = approved.json();
    assert_eq!(approved["status"], "ok");
    // Logged with the definition it ran as.
    assert_eq!(approved["tool_hash"], search_hash(&h, "upstream_purge"));

    // A removed tool can only be discarded.
    let id = queue_purge(&h, "home").await;
    h.state.replace_tools(testing::test_tools()).unwrap();
    let detail = h
        .dashboard(Method::GET, &format!("/api/tool-calls/{id}"), None)
        .await
        .json();
    assert_eq!(detail["tool_removed"], true);
    assert_eq!(detail["tool_info"]["name"], "upstream_purge");
    let approve = format!("/api/tool-calls/{id}/approve");
    let refused = h
        .dashboard(
            Method::POST,
            &approve,
            Some(json!({ "acknowledge_changes": true })),
        )
        .await;
    assert_eq!(refused.status.as_u16(), 409);
    assert_eq!(refused.json()["error"], "tool_removed");
    let discarded = h
        .dashboard(Method::POST, &format!("/api/tool-calls/{id}/discard"), None)
        .await;
    assert_eq!(discarded.json()["status"], "discarded");
}

#[sqlx::test(migrations = false)]
async fn tool_policies_set_actions_per_class_and_per_tool(db: PgPool) {
    let h = Harness::new(db).await;
    h.link("good", false).await;
    let policy = json!({
        "defaults": { "read": "allow", "write": "outbox", "destructive": "deny" },
        "tools": { "create_note": "allow" },
    });
    let patched = h.patch_session(json!({ "tool_policy": policy })).await;
    assert_eq!(patched.status.as_u16(), 200, "{}", patched.json());
    assert_eq!(patched.json()["tool_policy"], policy);

    let names = h.tool_names().await;
    assert!(!names.contains(&"delete_note".to_owned()), "{names:?}");
    let created = h
        .call("create_note", json!({ "folder": "work", "text": "now" }))
        .await;
    assert_eq!(created["isError"], false);
    assert_eq!(h.service().upstream.lock().unwrap().notes.len(), 1);
    let deleted = h.call("delete_note", json!({ "id": 1 })).await;
    assert_eq!(deleted["isError"], true);
    assert_eq!(h.last_call().await["status"], "denied");

    let uri = format!("/api/sessions/{}/tools", h.session_id);
    let tools = h.dashboard(Method::GET, &uri, None).await.json();
    let action = |name: &str| {
        let tool = tools
            .as_array()
            .unwrap()
            .iter()
            .find(|tool| tool["name"] == name)
            .unwrap()
            .clone();
        (tool["action"].clone(), tool["source"].clone())
    };
    assert_eq!(action("create_note"), (json!("allow"), json!("tool")));
    assert_eq!(action("delete_note"), (json!("deny"), json!("class")));
    assert_eq!(action("get_note"), (json!("allow"), json!("class")));

    // Tools the service adds later get their class's action.
    h.state
        .replace_tools(with_raw([testing::raw_tool("upstream_purge", None)]))
        .unwrap();
    assert!(!h.tool_names().await.contains(&"upstream_purge".to_owned()));

    // The service has the last word: here, calls on one folder wait.
    h.service().upstream.lock().unwrap().decide_for_folder =
        Some(("inbox".into(), super::Decision::Outbox));
    let waiting = h
        .call("create_note", json!({ "folder": "inbox", "text": "later" }))
        .await;
    assert_eq!(waiting["structuredContent"]["status"], "queued");

    // Read-only caps every policy, and the service cannot lift it.
    h.patch_session(json!({ "read_only": true })).await;
    h.service().upstream.lock().unwrap().decide_for_folder =
        Some(("work".into(), super::Decision::Run));
    let refused = h
        .call("create_note", json!({ "folder": "work", "text": "no" }))
        .await;
    assert!(text(&refused).contains("read-only"), "{refused}");

    // Built-in tools are not the user's to configure; null returns the
    // session to allowed_tools and use_outbox.
    let bad = h
        .patch_session(json!({ "tool_policy": { "tools": { "check_outbox": "deny" } } }))
        .await;
    assert_eq!(bad.status.as_u16(), 400);
    h.patch_session(json!({ "tool_policy": null, "read_only": false }))
        .await;
    assert!(h.tool_names().await.contains(&"delete_note".to_owned()));
}
