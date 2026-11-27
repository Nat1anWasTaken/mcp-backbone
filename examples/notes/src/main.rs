//! A complete mcp-backbone service in one file: notes kept in memory, a
//! sign-in that takes any name, and three tools. Run it with
//! `cargo run -p notes-mcp` next to a Postgres (see the README).

use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
};

use axum::{Json, Router, extract::State, routing::post};
use axum_extra::extract::CookieJar;
use mcp_backbone::{
    Access, AppResult, AppState, Core, Effect, Info, Linked, NoArgs, NoScope, Service, Tool,
    auth::{self, Profile},
    links::{LinkStore, NewLink, token_hash},
    sqlx::migrate::Migrator,
};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use uuid::Uuid;

static INFO: Info = Info {
    slug: "notes",
    name: "Notes",
    version: env!("CARGO_PKG_VERSION"),
    icon: None,
    cookie_prefix: None,
    instructions: "These tools act as the user's notes. Use them only as the user asks.",
    allowlist_env: &[],
    max_request_bytes: Info::DEFAULT_MAX_REQUEST_BYTES,
};

static MIGRATOR: Migrator = mcp_backbone::service_migrator!("./migrations");

/// The "upstream service": every user's notes, by user.
#[derive(Clone, Default)]
struct Notes {
    store: Arc<Mutex<BTreeMap<Uuid, Vec<Note>>>>,
}

#[derive(Clone, Serialize, Deserialize, JsonSchema)]
struct Note {
    title: String,
    text: String,
}

/// One user's notes, for one tool call.
struct Account {
    user_id: Uuid,
    notes: Notes,
}

#[derive(Debug, thiserror::Error)]
enum Error {
    #[error("there is no note titled {0:?}")]
    NotFound(String),
}

impl Account {
    fn with<T>(&self, f: impl FnOnce(&mut Vec<Note>) -> T) -> T {
        let mut store = self.notes.store.lock().unwrap();
        f(store.entry(self.user_id).or_default())
    }
}

#[derive(Serialize, Deserialize, JsonSchema)]
struct WriteNote {
    /// The note's title; a note with this title is replaced.
    title: String,
    /// The note's text.
    text: String,
}

#[derive(Serialize, Deserialize, JsonSchema)]
struct DeleteNote {
    /// The title of the note to delete.
    title: String,
}

impl Service for Notes {
    type Account = Account;
    type Error = Error;
    type Scope = NoScope;
    type Target = ();

    fn info(&self) -> &'static Info {
        &INFO
    }

    fn tools(&self) -> Vec<Tool<Self>> {
        vec![
            Tool::new(
                "list_notes",
                Effect::Read,
                "List notes",
                "Lists the user's notes.",
            )
            .run(|account: Account, _: NoArgs| async move {
                Ok(account.with(|notes| notes.clone()))
            }),
            Tool::new(
                "write_note",
                Effect::Idempotent,
                "Write a note",
                "Creates a note, or replaces the one with the same title.",
            )
            .summary(&["title"], &["text"])
            .ui(json!({ "multiline": ["text"] }))
            .run(|account: Account, request: WriteNote| async move {
                account.with(|notes| {
                    notes.retain(|note| note.title != request.title);
                    notes.push(Note {
                        title: request.title,
                        text: request.text,
                    });
                });
                Ok(())
            }),
            Tool::new(
                "delete_note",
                Effect::Destructive,
                "Delete a note",
                "Deletes a note.",
            )
            .summary(&["title"], &[])
            .run(|account: Account, request: DeleteNote| async move {
                account.with(|notes| {
                    let before = notes.len();
                    notes.retain(|note| note.title != request.title);
                    match notes.len() < before {
                        true => Ok(()),
                        false => Err(Error::NotFound(request.title)),
                    }
                })
            }),
        ]
    }

    async fn account(&self, core: &Core, user_id: Uuid) -> anyhow::Result<Access<Account>> {
        Ok(match LinkStore::new(core).load(user_id).await? {
            Some(link) => Access::Ready(Linked::new(
                Account {
                    user_id,
                    notes: self.clone(),
                },
                link.token_hash,
            )),
            None => Access::NotLinked,
        })
    }

    fn routes(&self) -> Router<AppState<Self>> {
        Router::new().route("/auth/notes", post(sign_in))
    }
}

#[derive(Deserialize)]
struct SignIn {
    name: String,
    next: Option<String>,
}

/// Signs in as `name`. A real service checks a credential with its upstream
/// service here, and stores it as the link.
async fn sign_in(
    State(state): State<AppState<Notes>>,
    jar: CookieJar,
    Json(body): Json<SignIn>,
) -> AppResult<(CookieJar, Json<Value>)> {
    let name = body.name.trim();
    if name.is_empty() {
        return Err(mcp_backbone::AppError::BadRequest("enter a name".into()));
    }
    let mut profile = Profile::new(format!("notes:{}", name.to_lowercase()));
    profile.login = Some(name.to_lowercase());
    profile.name = Some(name.to_owned());
    let (user_id, jar) = auth::sign_in(&state, jar, &profile).await?;
    let token = format!("token-for-{user_id}");
    LinkStore::new(&state)
        .put(
            user_id,
            &NewLink {
                secrets: &[("token", &token)],
                token_hash: token_hash(&token),
                expires_at: None,
                metadata: json!({}),
            },
        )
        .await?;
    let next = auth::local_path_or_root(body.next.as_deref());
    Ok((jar, Json(json!({ "redirect_to": next }))))
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    mcp_backbone::App::new(Notes::default())
        .outbox(true)
        .push(true)
        .migrations(&MIGRATOR)
        .serve()
        .await
}
