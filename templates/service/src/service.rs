//! {{service_name}} as an mcp-backbone service. Start here: replace
//! `Account` with the {{service_name}} API client, the sign-in with how users
//! prove who they are, and the tools with what agents may do.

use axum::{Json, Router, extract::State, routing::post};
use axum_extra::extract::CookieJar;
use mcp_backbone::{
    Access, AppError, AppResult, AppState, Core, Effect, Failure, Info, Linked, NoArgs, NoScope,
    Service, Tool,
    auth::{self, Profile},
    links::{LinkStore, NewLink, token_hash},
};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use uuid::Uuid;

pub static INFO: Info = Info {
    slug: "{{service_slug}}",
    name: "{{service_name}}",
    version: env!("CARGO_PKG_VERSION"),
    icon: None,
    cookie_prefix: None,
    instructions: "These tools act as the user's own {{service_name}} account. Use them only as \
                   the user asks.",
    allowlist_env: &[],
    max_request_bytes: Info::DEFAULT_MAX_REQUEST_BYTES,
};

pub struct {{service_name | pascal_case}}Service {}

impl {{service_name | pascal_case}}Service {
    pub fn from_env() -> anyhow::Result<Self> {
        // Read the service's settings with mcp_backbone::config::{required, optional}.
        Ok(Self {})
    }
}

/// The user's {{service_name}} account, for one tool call. Replace with the
/// API client.
pub struct Account {
    token: String,
}

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("{{service_name}} rejected the token")]
    Unauthorized,
}

impl Account {
    async fn whoami(&self) -> Result<Value, Error> {
        if self.token.is_empty() {
            return Err(Error::Unauthorized);
        }
        Ok(json!({ "token_length": self.token.len() }))
    }
}

/// Doc comments on request types become the tools' input schemas.
#[derive(Serialize, Deserialize, JsonSchema)]
struct Echo {
    /// What to say back.
    text: String,
}

impl Service for {{service_name | pascal_case}}Service {
    type Account = Account;
    type Error = Error;
    type Scope = NoScope;
    type Target = ();

    fn info(&self) -> &'static Info {
        &INFO
    }

    fn tools(&self) -> Vec<Tool<Self>> {
        vec![
            Tool::new("whoami", Effect::Read, "Who am I", "Says which account these tools use.")
                .run(|account: Account, _: NoArgs| async move { account.whoami().await }),
            Tool::new("echo", Effect::Additive, "Echo", "Says the text back, as a write.")
                .summary(&[], &["text"])
                .run(|_: Account, request: Echo| async move { Ok(json!({ "said": request.text })) }),
        ]
    }

    async fn account(&self, core: &Core, user_id: Uuid) -> anyhow::Result<Access<Account>> {
        let Some(link) = LinkStore::new(core).load(user_id).await? else {
            return Ok(Access::NotLinked);
        };
        if !link.is_usable() {
            return Ok(Access::NeedsRelink);
        }
        let token = link.secret(core, "token")?;
        Ok(Access::Ready(Linked::new(Account { token }, link.token_hash.clone())))
    }

    fn classify(&self, error: &Error) -> Failure {
        match error {
            Error::Unauthorized => Failure::Unauthorized,
        }
    }

    fn routes(&self) -> Router<AppState<Self>> {
        Router::new().route("/auth/{{service_slug}}", post(sign_in))
    }
}

#[derive(Deserialize)]
struct SignIn {
    token: String,
    next: Option<String>,
}

/// `POST /auth/{{service_slug}}`: signs in with a pasted token. Check it with
/// {{service_name}} here, and use the account's real ID as the subject.
async fn sign_in(
    State(state): State<AppState<{{service_name | pascal_case}}Service>>,
    jar: CookieJar,
    Json(body): Json<SignIn>,
) -> AppResult<(CookieJar, Json<Value>)> {
    let token = body.token.trim();
    if token.is_empty() {
        return Err(AppError::BadRequest("Paste a token.".into()));
    }
    let mut profile = Profile::new(format!("{{service_slug}}:{}", token_hash(token)));
    profile.name = Some("{{service_name}} user".into());
    let (user_id, jar) = auth::sign_in(&state, jar, &profile).await?;
    LinkStore::new(&state)
        .put(
            user_id,
            &NewLink {
                secrets: &[("token", token)],
                token_hash: token_hash(token),
                expires_at: None,
                metadata: json!({}),
            },
        )
        .await?;
    let next = auth::local_path_or_root(body.next.as_deref());
    Ok((jar, Json(json!({ "redirect_to": next }))))
}

#[cfg(test)]
mod tests {
    use mcp_backbone::mcp::Registry;

    use super::*;

    #[test]
    fn echo_takes_text() {
        let registry = Registry::new({{service_name | pascal_case}}Service::from_env().unwrap().tools(), true);
        let echo = registry.find("echo").unwrap();
        assert!(registry.parse(echo, &json!({ "text": "hi" })).unwrap().is_ok());
        assert!(registry.parse(echo, &json!({})).unwrap().is_err());
    }
}
