//! Dashboard sign-in: users, cookie sessions, the allowlist and CSRF defence.
//!
//! The framework does not know how users prove who they are; a service's
//! sign-in route checks that with the upstream service (or another provider)
//! and then calls [`sign_in`] with the resulting [`Profile`].

pub mod attempts;
#[cfg(feature = "github-login")]
pub mod github;
mod session;

use axum::{
    Router,
    body::HttpBody,
    extract::{Request, State},
    http::{HeaderMap, header},
    middleware::{self, Next},
    response::Response,
    routing::post,
};
use axum_extra::extract::{
    CookieJar,
    cookie::{Cookie, SameSite},
};
use serde::Serialize;
use serde_json::Value;
use sqlx::PgExecutor;
use uuid::Uuid;

pub use session::{CurrentUser, start as start_session};

use crate::{
    config::Config,
    error::{AppError, AppResult},
    state::Core,
};

/// Longest `next` path a sign-in keeps.
pub const MAX_NEXT_CHARS: usize = 2048;

/// `POST /auth/logout`, behind the CSRF guard.
pub(crate) fn router(core: Core) -> Router<Core> {
    Router::new()
        .route("/auth/logout", post(session::logout))
        .layer(middleware::from_fn_with_state(core, csrf_guard))
}

/// Who signed in, as the identity provider describes them.
#[derive(Debug, Clone, Default, Serialize)]
pub struct Profile {
    /// The stable ID at the provider; users are keyed by it. Prefix it when a
    /// service could ever have two providers.
    pub subject: String,
    /// The handle the allowlist matches, e.g. a username.
    pub login: Option<String>,
    pub name: Option<String>,
    pub email: Option<String>,
    pub avatar_url: Option<String>,
    /// Anything else the dashboard shows, as a JSON object.
    pub profile: Value,
}

impl Profile {
    pub fn new(subject: impl Into<String>) -> Self {
        Self {
            subject: subject.into(),
            profile: Value::Object(Default::default()),
            ..Default::default()
        }
    }
}

/// Whether the allowlist lets this profile sign in.
pub fn is_allowed(config: &Config, profile: &Profile) -> bool {
    config.is_user_allowed(profile.login.as_deref(), profile.email.as_deref())
}

/// Creates or updates the user `profile.subject` names, recording the
/// sign-in. Fields that are `None` keep what was stored.
pub async fn upsert_user(db: impl PgExecutor<'_>, profile: &Profile) -> sqlx::Result<Uuid> {
    sqlx::query_scalar(
        "INSERT INTO users (subject, login, name, email, avatar_url, profile)
         VALUES ($1, $2, $3, $4, $5, $6)
         ON CONFLICT (subject) DO UPDATE SET
             login = COALESCE(EXCLUDED.login, users.login),
             name = COALESCE(EXCLUDED.name, users.name),
             email = COALESCE(EXCLUDED.email, users.email),
             avatar_url = COALESCE(EXCLUDED.avatar_url, users.avatar_url),
             profile = users.profile || EXCLUDED.profile,
             last_login_at = now()
         RETURNING id",
    )
    .bind(&profile.subject)
    .bind(&profile.login)
    .bind(&profile.name)
    .bind(&profile.email)
    .bind(&profile.avatar_url)
    .bind(sqlx::types::Json(&profile.profile))
    .fetch_one(db)
    .await
}

/// Signs `profile` in: checks the allowlist, creates or updates the user and
/// starts a dashboard session. Returns the user's ID and the jar with the
/// session cookie. Rejects with `403 not_allowed` when the allowlist does
/// not name them.
pub async fn sign_in(
    core: &Core,
    jar: CookieJar,
    profile: &Profile,
) -> AppResult<(Uuid, CookieJar)> {
    if !is_allowed(&core.config, profile) {
        return Err(not_allowed());
    }
    let user_id = upsert_user(&core.db, profile).await?;
    let cookie = start_session(core, user_id).await?;
    Ok((user_id, jar.add(cookie)))
}

/// `403 not_allowed`: the allowlist does not name this account.
pub fn not_allowed() -> AppError {
    AppError::coded(
        axum::http::StatusCode::FORBIDDEN,
        "not_allowed",
        "This account is not allowed to use this server.",
    )
}

/// An HttpOnly, `SameSite=Lax` cookie, `Secure` when served over https.
pub fn cookie(
    config: &Config,
    name: String,
    value: String,
    path: &'static str,
    max_age: time::Duration,
) -> Cookie<'static> {
    Cookie::build((name, value))
        .path(path)
        .max_age(max_age)
        .http_only(true)
        .same_site(SameSite::Lax)
        .secure(config.secure_cookies())
        .build()
}

/// Whether `next` is a path on this origin, so redirecting to it after sign-in
/// cannot send the browser elsewhere. Browsers treat `\` like `/` and drop
/// tabs and newlines, so `/\host` and `/\t/host` would leave the site.
pub fn is_local_path(next: &str) -> bool {
    next.starts_with('/')
        && !next.starts_with("//")
        && !next.contains('\\')
        && !next.chars().any(char::is_control)
        && next.len() <= MAX_NEXT_CHARS
}

/// `next` if it is a local path, otherwise `/`.
pub fn local_path_or_root(next: Option<&str>) -> String {
    next.filter(|next| is_local_path(next))
        .unwrap_or("/")
        .to_owned()
}

/// CSRF defence alongside `SameSite=Lax` cookies, for every mutating
/// dashboard route: mutating requests must come from our own origin (when the
/// browser says) and carry JSON, which a cross-site form cannot send.
pub async fn csrf_guard(
    State(core): State<Core>,
    request: Request,
    next: Next,
) -> AppResult<Response> {
    if !request.method().is_safe() {
        let has_body = !request.body().is_end_stream();
        let headers = request.headers();
        if headers
            .get(header::ORIGIN)
            .is_some_and(|origin| !origin.to_str().is_ok_and(|o| core.config.is_own_origin(o)))
        {
            return Err(AppError::Forbidden("cross-origin request rejected".into()));
        }
        if has_body && !is_json(headers) {
            return Err(AppError::BadRequest(
                "request body must be application/json".into(),
            ));
        }
    }
    Ok(next.run(request).await)
}

fn is_json(headers: &HeaderMap) -> bool {
    headers
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.split(';').next())
        .is_some_and(|mime| mime.trim().eq_ignore_ascii_case("application/json"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_local_paths_are_followed() {
        for ok in ["/", "/sessions", "/oauth/authorize?client_id=x&next=%2F"] {
            assert!(is_local_path(ok), "{ok}");
        }
        for bad in [
            "",
            "https://evil.example",
            "//evil.example",
            "/\\evil.example",
            "/\t/evil.example",
            "/a\\b",
        ] {
            assert!(!is_local_path(bad), "{bad:?}");
        }
        assert!(!is_local_path(&format!("/{}", "a".repeat(MAX_NEXT_CHARS))));
        assert_eq!(local_path_or_root(Some("//x")), "/");
        assert_eq!(local_path_or_root(Some("/a")), "/a");
        assert_eq!(local_path_or_root(None), "/");
    }
}
