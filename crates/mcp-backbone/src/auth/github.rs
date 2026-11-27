//! "Sign in with GitHub", for services whose dashboard identity is not the
//! upstream account (the upstream account is then linked separately).
//!
//! Mount [`GitHubLogin::routes`] in [`Service::routes`](crate::Service::routes):
//! `GET /auth/github/start?next=` sends the browser to GitHub and
//! `GET /auth/github/callback` signs the GitHub account in, with the
//! allowlist matched on its login. Failures land on `/login?error=` with
//! `login_failed` or `not_allowed`.

use std::sync::Arc;

use anyhow::{Context, anyhow};
use axum::{
    Extension, Router,
    extract::{FromRef, Query, State},
    response::Redirect,
    routing::get,
};
use axum_extra::extract::{CookieJar, cookie::Cookie};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use serde::Deserialize;
use url::Url;

use super::{Profile, is_allowed, is_local_path, local_path_or_root, start_session, upsert_user};
use crate::{config, crypto::random_token, error::AppError, state::Core};

const COOKIE_PATH: &str = "/auth/github";
const COOKIE_MINUTES: i64 = 10;

/// A GitHub OAuth app.
#[derive(Debug, Clone)]
pub struct GitHubLogin {
    pub client_id: String,
    pub client_secret: String,
    /// `https://github.com`, overridable for tests.
    pub web_url: String,
    /// `https://api.github.com`, overridable for tests.
    pub api_url: String,
}

impl GitHubLogin {
    pub fn new(client_id: impl Into<String>, client_secret: impl Into<String>) -> Self {
        Self {
            client_id: client_id.into(),
            client_secret: client_secret.into(),
            web_url: "https://github.com".into(),
            api_url: "https://api.github.com".into(),
        }
    }

    /// From `GITHUB_CLIENT_ID` and `GITHUB_CLIENT_SECRET`.
    pub fn from_env() -> anyhow::Result<Self> {
        Ok(Self::new(
            config::required("GITHUB_CLIENT_ID")?,
            config::required("GITHUB_CLIENT_SECRET")?,
        ))
    }

    /// `/auth/github/start` and `/auth/github/callback`.
    pub fn routes<S>(self) -> Router<S>
    where
        Core: FromRef<S>,
        S: Clone + Send + Sync + 'static,
    {
        Router::new()
            .route("/auth/github/start", get(start))
            .route("/auth/github/callback", get(callback))
            .layer(Extension(Arc::new(self)))
    }
}

fn cookie_name(core: &Core) -> String {
    core.info.cookie_name("login")
}

fn callback_url(core: &Core) -> String {
    format!("{}/auth/github/callback", core.config.public_url)
}

#[derive(Deserialize)]
struct StartParams {
    next: Option<String>,
}

async fn start(
    State(core): State<Core>,
    Extension(github): Extension<Arc<GitHubLogin>>,
    jar: CookieJar,
    Query(params): Query<StartParams>,
) -> Result<(CookieJar, Redirect), AppError> {
    let csrf = random_token();
    let next = local_path_or_root(params.next.as_deref());
    let authorize = Url::parse_with_params(
        &format!("{}/login/oauth/authorize", github.web_url),
        [
            ("client_id", github.client_id.as_str()),
            ("redirect_uri", &callback_url(&core)),
            ("scope", "read:user"),
            ("state", &csrf),
        ],
    )
    .context("building the GitHub authorize URL")?;
    // Holds the CSRF `state` and where to go afterwards, for the round trip.
    let cookie = super::cookie(
        &core.config,
        cookie_name(&core),
        format!("{csrf}.{}", URL_SAFE_NO_PAD.encode(&next)),
        COOKIE_PATH,
        time::Duration::minutes(COOKIE_MINUTES),
    );
    Ok((jar.add(cookie), Redirect::to(authorize.as_str())))
}

#[derive(Deserialize)]
struct CallbackParams {
    code: Option<String>,
    state: Option<String>,
}

async fn callback(
    State(core): State<Core>,
    Extension(github): Extension<Arc<GitHubLogin>>,
    jar: CookieJar,
    Query(params): Query<CallbackParams>,
) -> (CookieJar, Redirect) {
    let name = cookie_name(&core);
    let pending = jar.get(&name).and_then(|c| parse_cookie(c.value()));
    let jar = jar.remove(Cookie::build(name).path(COOKIE_PATH));
    let failed = |jar| (jar, Redirect::to("/login?error=login_failed"));
    let (Some((csrf, next)), Some(code)) = (pending, params.code) else {
        return failed(jar);
    };
    if params.state.as_deref() != Some(csrf.as_str()) {
        return failed(jar);
    }
    let profile = match profile(&core, &github, &code).await {
        Ok(profile) => profile,
        Err(err) => {
            tracing::warn!(error = ?err, "GitHub sign-in failed");
            return failed(jar);
        }
    };
    if !is_allowed(&core.config, &profile) {
        tracing::info!(login = ?profile.login, "GitHub login not on the allowlist");
        return (jar, Redirect::to("/login?error=not_allowed"));
    }
    let signed_in = async {
        let user_id = upsert_user(&core.db, &profile).await?;
        start_session(&core, user_id).await
    };
    match signed_in.await {
        Ok(cookie) => (jar.add(cookie), Redirect::to(&next)),
        Err(err) => {
            tracing::error!(error = ?err, "signing a GitHub user in");
            failed(jar)
        }
    }
}

/// Exchanges the code and fetches the GitHub profile. The user is keyed by
/// their numeric GitHub ID; `login` is what the allowlist matches.
async fn profile(core: &Core, github: &GitHubLogin, code: &str) -> anyhow::Result<Profile> {
    #[derive(Deserialize)]
    struct TokenResponse {
        access_token: Option<String>,
        error_description: Option<String>,
    }
    #[derive(Deserialize)]
    struct GithubUser {
        id: i64,
        login: String,
        name: Option<String>,
        avatar_url: Option<String>,
    }
    let token: TokenResponse = core
        .http
        .post(format!("{}/login/oauth/access_token", github.web_url))
        .header(reqwest::header::ACCEPT, "application/json")
        .form(&[
            ("client_id", github.client_id.as_str()),
            ("client_secret", &github.client_secret),
            ("code", code),
            ("redirect_uri", &callback_url(core)),
        ])
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    // GitHub reports exchange errors with a 200 and an `error` field.
    let access_token = token.access_token.ok_or_else(|| {
        anyhow!(
            "code exchange failed: {}",
            token.error_description.unwrap_or_default()
        )
    })?;
    let user: GithubUser = core
        .http
        .get(format!("{}/user", github.api_url))
        .bearer_auth(access_token)
        .header(reqwest::header::ACCEPT, "application/vnd.github+json")
        .header(reqwest::header::USER_AGENT, "mcp-backbone")
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    let mut profile = Profile::new(user.id.to_string());
    profile.login = Some(user.login);
    profile.name = user.name;
    profile.avatar_url = user.avatar_url;
    Ok(profile)
}

/// Splits the cookie into the CSRF state and a (re-validated) `next` path.
fn parse_cookie(value: &str) -> Option<(String, String)> {
    let (csrf, next) = value.split_once('.')?;
    let next = String::from_utf8(URL_SAFE_NO_PAD.decode(next).ok()?).ok()?;
    is_local_path(&next).then(|| (csrf.to_owned(), next))
}

#[cfg(test)]
mod tests {
    use axum::{
        Form, Json,
        body::Body,
        http::{Request, header},
        routing::post,
    };
    use serde_json::json;
    use sqlx::PgPool;

    use super::*;
    use crate::testing::{self, send};

    /// GitHub's token endpoint and `/user`, for the code `good`.
    async fn fake_github() -> String {
        let app = Router::new()
            .route(
                "/login/oauth/access_token",
                post(|Form(form): Form<std::collections::HashMap<String, String>>| async move {
                    Json(match form.get("code").map(String::as_str) {
                        Some("good") => json!({ "access_token": "gh-token" }),
                        _ => json!({ "error": "bad_verification_code", "error_description": "bad" }),
                    })
                }),
            )
            .route(
                "/user",
                axum::routing::get(|| async {
                    Json(json!({ "id": 42, "login": "Octo", "name": "Octo Cat", "avatar_url": null }))
                }),
            );
        testing::serve(app).await
    }

    fn get(uri: &str, cookie: Option<&str>) -> Request<Body> {
        let mut request = Request::get(uri);
        if let Some(cookie) = cookie {
            request = request.header(header::COOKIE, cookie);
        }
        request.body(Body::empty()).unwrap()
    }

    #[sqlx::test(migrator = "crate::migrate::CORE")]
    async fn signs_in_with_github(db: PgPool) {
        let state = testing::state(db.clone());
        let url = fake_github().await;
        let github = GitHubLogin {
            web_url: url.clone(),
            api_url: url,
            ..GitHubLogin::new("id", "secret")
        };
        let app = github.routes().with_state(state.core.clone());

        let started = send(&app, get("/auth/github/start?next=/sessions", None)).await;
        let location = started.location().to_owned();
        let csrf = Url::parse(&location)
            .unwrap()
            .query_pairs()
            .find(|(k, _)| k == "state")
            .unwrap()
            .1
            .into_owned();
        let cookie = started.headers[header::SET_COOKIE]
            .to_str()
            .unwrap()
            .split(';')
            .next()
            .unwrap()
            .to_owned();
        assert!(cookie.starts_with("notesmcp_login="), "{cookie}");

        let wrong = send(
            &app,
            get("/auth/github/callback?code=good&state=x", Some(&cookie)),
        )
        .await;
        assert_eq!(wrong.location(), "/login?error=login_failed");
        let bad = send(
            &app,
            get(
                &format!("/auth/github/callback?code=bad&state={csrf}"),
                Some(&cookie),
            ),
        )
        .await;
        assert_eq!(bad.location(), "/login?error=login_failed");

        let ok = send(
            &app,
            get(
                &format!("/auth/github/callback?code=good&state={csrf}"),
                Some(&cookie),
            ),
        )
        .await;
        assert_eq!(ok.location(), "/sessions");
        let (subject, login): (String, String) = sqlx::query_as("SELECT subject, login FROM users")
            .fetch_one(&db)
            .await
            .unwrap();
        assert_eq!((subject.as_str(), login.as_str()), ("42", "Octo"));

        // The allowlist matches the login.
        let mut state = state;
        let mut config = (*state.config).clone();
        config.allowed_users = vec!["someone".into()];
        state.core.config = config.into();
        let url = fake_github().await;
        let github = GitHubLogin {
            web_url: url.clone(),
            api_url: url,
            ..GitHubLogin::new("id", "s")
        };
        let app = github.routes().with_state(state.core.clone());
        let started = send(&app, get("/auth/github/start", None)).await;
        let csrf = Url::parse(started.location())
            .unwrap()
            .query_pairs()
            .find(|(k, _)| k == "state")
            .unwrap()
            .1
            .into_owned();
        let cookie = started.headers[header::SET_COOKIE]
            .to_str()
            .unwrap()
            .split(';')
            .next()
            .unwrap()
            .to_owned();
        let refused = send(
            &app,
            get(
                &format!("/auth/github/callback?code=good&state={csrf}"),
                Some(&cookie),
            ),
        )
        .await;
        assert_eq!(refused.location(), "/login?error=not_allowed");
    }
}
