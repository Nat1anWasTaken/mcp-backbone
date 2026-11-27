//! Runtime configuration the framework itself needs, read once from the
//! environment at startup. Services read their own settings with
//! [`required`] and [`optional`].

use std::{net::SocketAddr, path::PathBuf};

use anyhow::{Context, Result, bail};
use base64::{Engine, engine::general_purpose::STANDARD};
use url::Url;

use crate::service::Info;

#[derive(Clone, Debug)]
pub struct Config {
    pub bind_addr: SocketAddr,
    /// Externally visible origin, without a trailing slash (e.g. `https://notes-mcp.example.com`).
    pub public_url: String,
    pub database_url: String,
    /// Logins or emails (lowercase) allowed to sign in. Empty means anyone.
    pub allowed_users: Vec<String>,
    /// Key for encrypting secrets at rest (linked credentials, outbox requests).
    pub encryption_key: [u8; 32],
    /// Directory containing the built dashboard SPA.
    pub web_dist: PathBuf,
    /// The VAPID `sub` claim: a `mailto:` or `https:` URL push services can contact.
    pub vapid_subject: String,
}

impl Config {
    /// Reads `PUBLIC_URL`, `DATABASE_URL`, `ENCRYPTION_KEY`, `BIND_ADDR`,
    /// `WEB_DIST`, `VAPID_SUBJECT` and `ALLOWED_USERS` (or the first of the
    /// service's [`Info::allowlist_env`] aliases that is set).
    pub fn from_env(info: &Info) -> Result<Self> {
        let public_url = required("PUBLIC_URL")?.trim_end_matches('/').to_owned();
        Url::parse(&public_url).context("PUBLIC_URL is not a valid URL")?;

        let encryption_key = parse_key(&required("ENCRYPTION_KEY")?)?;
        let allowlist = std::iter::once("ALLOWED_USERS")
            .chain(info.allowlist_env.iter().copied())
            .find_map(optional);

        Ok(Self {
            bind_addr: optional("BIND_ADDR")
                .unwrap_or_else(|| "0.0.0.0:8080".into())
                .parse()
                .context("BIND_ADDR is not a socket address")?,
            database_url: required("DATABASE_URL")?,
            allowed_users: allowlist.as_deref().map(parse_list).unwrap_or_default(),
            encryption_key,
            web_dist: optional("WEB_DIST")
                .unwrap_or_else(|| "web/dist".into())
                .into(),
            vapid_subject: optional("VAPID_SUBJECT").unwrap_or_else(|| public_url.clone()),
            public_url,
        })
    }

    /// A configuration for tests, served at `public_url`.
    pub fn for_tests(public_url: &str) -> Self {
        Self {
            bind_addr: "127.0.0.1:0".parse().expect("valid address"),
            public_url: public_url.to_owned(),
            database_url: String::new(),
            allowed_users: Vec::new(),
            encryption_key: [7; 32],
            web_dist: "web/dist".into(),
            vapid_subject: public_url.to_owned(),
        }
    }

    /// The canonical MCP resource identifier (RFC 8707 / RFC 9728).
    pub fn mcp_resource(&self) -> String {
        format!("{}/mcp", self.public_url)
    }

    /// The host name of `public_url`; empty only for a `Config` built by hand
    /// with an invalid URL.
    pub fn public_host(&self) -> String {
        Url::parse(&self.public_url)
            .ok()
            .and_then(|url| url.host_str().map(str::to_owned))
            .unwrap_or_default()
    }

    /// Whether `value` names the MCP resource in an RFC 8707 `resource` parameter.
    /// Tolerates a trailing slash and the bare origin, which some clients send.
    pub fn is_mcp_resource(&self, value: &str) -> bool {
        let value = value.strip_suffix('/').unwrap_or(value);
        value == self.mcp_resource() || value == self.public_url
    }

    /// Cookies get the `Secure` attribute when the dashboard is served over https.
    pub fn secure_cookies(&self) -> bool {
        self.public_url.starts_with("https://")
    }

    /// Whether a browser `Origin` header names this server, compared as
    /// serialized origins so case and explicit default ports don't matter.
    pub fn is_own_origin(&self, origin: &str) -> bool {
        serialized_origin(origin).is_some_and(|o| Some(o) == serialized_origin(&self.public_url))
    }

    /// The dashboard allowlist rule: a user may sign in when the list is
    /// empty or names their login or email. Queries that re-check it for an
    /// existing session use [`user_allowed_sql!`], its SQL twin.
    pub fn is_user_allowed(&self, login: Option<&str>, email: Option<&str>) -> bool {
        self.allowed_users.is_empty()
            || [login, email]
                .into_iter()
                .flatten()
                .any(|id| self.allowed_users.contains(&id.to_lowercase()))
    }
}

/// SQL form of [`Config::is_user_allowed`], for `concat!` into a query that
/// aliases `users` as `u` and binds `allowed_users` as `$2`.
macro_rules! user_allowed_sql {
    () => {
        "(cardinality($2::text[]) = 0 OR lower(u.login) = ANY($2) OR lower(u.email) = ANY($2))"
    };
}
pub(crate) use user_allowed_sql;

fn parse_key(value: &str) -> Result<[u8; 32]> {
    STANDARD
        .decode(value)
        .context("ENCRYPTION_KEY must be base64")?
        .try_into()
        .ok()
        .context("ENCRYPTION_KEY must decode to exactly 32 bytes")
}

/// A comma-separated list, trimmed and lowercased, without empty entries.
pub fn parse_list(value: &str) -> Vec<String> {
    value
        .split(',')
        .map(|s| s.trim().to_lowercase())
        .filter(|s| !s.is_empty())
        .collect()
}

/// `None` for unparsable URLs and opaque origins such as `null`.
fn serialized_origin(url: &str) -> Option<String> {
    let origin = Url::parse(url).ok()?.origin();
    origin.is_tuple().then(|| origin.ascii_serialization())
}

/// An environment variable that must be set to something non-blank.
pub fn required(key: &str) -> Result<String> {
    match optional(key) {
        Some(v) => Ok(v),
        None => bail!("missing required environment variable {key}"),
    }
}

/// An environment variable, unless it is unset or blank.
pub fn optional(key: &str) -> Option<String> {
    std::env::var(key).ok().filter(|v| !v.trim().is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn origins_compare_normalized() {
        let ours = serialized_origin("https://Notes-MCP.example.com:443");
        assert_eq!(ours.as_deref(), Some("https://notes-mcp.example.com"));
        assert_eq!(serialized_origin("https://notes-mcp.example.com"), ours);
        assert_ne!(serialized_origin("http://notes-mcp.example.com"), ours);
        assert_ne!(
            serialized_origin("https://notes-mcp.example.com:8443"),
            ours
        );
        assert_eq!(serialized_origin("null"), None);
    }

    #[test]
    fn allowlist_matches_login_or_email() {
        let mut config = Config::for_tests("https://x.example");
        assert!(config.is_user_allowed(None, None));
        config.allowed_users = parse_list(" Alice , bob@example.com,,");
        assert_eq!(config.allowed_users, ["alice", "bob@example.com"]);
        assert!(config.is_user_allowed(Some("ALICE"), None));
        assert!(config.is_user_allowed(Some("x"), Some("Bob@example.com")));
        assert!(!config.is_user_allowed(Some("carol"), None));
    }

    #[test]
    fn keys_must_be_32_bytes() {
        assert!(parse_key(&STANDARD.encode([1u8; 32])).is_ok());
        assert!(parse_key(&STANDARD.encode([1u8; 16])).is_err());
        assert!(parse_key("not base64!").is_err());
    }
}
