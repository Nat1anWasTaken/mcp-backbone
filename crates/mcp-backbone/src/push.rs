//! Web Push notifications to the dashboard PWA (RFC 8030, with VAPID per
//! RFC 8292 and aes128gcm payloads per RFC 8291), so users hear about
//! calls waiting in their outbox without keeping the dashboard open.
//!
//! The VAPID key pair is generated on first start and kept, encrypted with
//! `ENCRYPTION_KEY`, in `server_secrets`: browsers subscribe against its
//! public key, so it must survive restarts.

use std::{sync::Arc, time::Duration};

use anyhow::Context;
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use chrono::{DateTime, Utc};
use futures::future::join_all;
use serde::{Deserialize, Serialize};
use sqlx::{FromRow, PgPool};
use uuid::Uuid;
use web_push_native::{
    Auth, WebPushBuilder,
    jwt_simple::algorithms::{ECDSAP256PublicKeyLike, ES256KeyPair},
    p256::PublicKey,
};

use crate::{config::Config, crypto::sealed, state::Core};

const VAPID_SECRET: &str = "vapid_private_key";
/// How long a push service keeps an undelivered notification by default.
const DEFAULT_TTL: Duration = Duration::from_secs(60 * 60);
/// VAPID tokens may be valid for at most 24 hours.
const MAX_TTL: Duration = Duration::from_secs(12 * 60 * 60);
const SEND_TIMEOUT: Duration = Duration::from_secs(15);

/// The server's VAPID identity. Cheap to clone.
#[derive(Clone)]
pub struct Push(Arc<Vapid>);

struct Vapid {
    key_pair: ES256KeyPair,
    /// Base64url uncompressed P-256 point, the browser's `applicationServerKey`.
    public_key: String,
    /// `sub` claim: a `mailto:` or `https:` URL push services can contact.
    subject: String,
}

impl Push {
    /// Loads the VAPID key pair, generating and storing it the first time.
    pub async fn load(db: &PgPool, config: &Config) -> anyhow::Result<Self> {
        let key = &config.encryption_key;
        let stored: Option<Vec<u8>> =
            sqlx::query_scalar("SELECT value FROM server_secrets WHERE name = $1")
                .bind(VAPID_SECRET)
                .fetch_optional(db)
                .await?;
        let key_pair = match stored {
            Some(value) => {
                let raw = sealed::open(key, VAPID_SECRET.as_bytes(), &value)
                    .context("reading the stored VAPID key")?;
                ES256KeyPair::from_bytes(&raw).context("the stored VAPID key is invalid")?
            }
            None => {
                let generated = ES256KeyPair::generate();
                let value = sealed::seal(key, VAPID_SECRET.as_bytes(), &generated.to_bytes())?;
                // Another process may have won the race; use whichever key is stored.
                let value: Vec<u8> = sqlx::query_scalar(
                    "INSERT INTO server_secrets (name, value) VALUES ($1, $2)
                     ON CONFLICT (name) DO UPDATE SET name = EXCLUDED.name
                     RETURNING value",
                )
                .bind(VAPID_SECRET)
                .bind(value)
                .fetch_one(db)
                .await?;
                let raw = sealed::open(key, VAPID_SECRET.as_bytes(), &value)?;
                ES256KeyPair::from_bytes(&raw)?
            }
        };
        Ok(Self::new(key_pair, config.vapid_subject.clone()))
    }

    pub fn new(key_pair: ES256KeyPair, subject: String) -> Self {
        let public_key =
            URL_SAFE_NO_PAD.encode(key_pair.public_key().public_key().to_bytes_uncompressed());
        Self(Arc::new(Vapid {
            key_pair,
            public_key,
            subject,
        }))
    }

    /// The `applicationServerKey` browsers subscribe with.
    pub fn public_key(&self) -> &str {
        &self.0.public_key
    }
}

/// What the service worker shows. Encrypted end to end to the browser.
#[derive(Debug, Clone, Serialize)]
pub struct Notification {
    /// Notifications with the same tag replace each other.
    pub tag: String,
    pub title: String,
    pub body: String,
    /// Dashboard path to open when the notification is clicked.
    pub url: String,
    /// The notification is useless after this; also bounds its push TTL.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub expires_at: Option<DateTime<Utc>>,
}

/// A browser's `PushSubscription.toJSON()`.
#[derive(Debug, Deserialize)]
pub struct Subscription {
    pub endpoint: String,
    pub keys: SubscriptionKeys,
}

#[derive(Debug, Deserialize)]
pub struct SubscriptionKeys {
    pub p256dh: String,
    pub auth: String,
}

impl Subscription {
    /// Rejects subscriptions the server could never send to.
    pub fn validate(&self) -> Result<(), String> {
        let endpoint = url::Url::parse(&self.endpoint).map_err(|_| "endpoint is not a URL")?;
        if endpoint.scheme() != "https" {
            return Err("endpoint must be an https URL".into());
        }
        keys(&self.keys.p256dh, &self.keys.auth).map(|_| ())
    }
}

/// Saves `subscription` for the user, taking it over if another user had it.
pub async fn subscribe(
    db: &PgPool,
    user_id: Uuid,
    subscription: &Subscription,
    user_agent: Option<&str>,
) -> sqlx::Result<()> {
    sqlx::query(
        "INSERT INTO push_subscriptions (user_id, endpoint, p256dh, auth, user_agent)
         VALUES ($1, $2, $3, $4, $5)
         ON CONFLICT (endpoint) DO UPDATE
         SET user_id = EXCLUDED.user_id, p256dh = EXCLUDED.p256dh, auth = EXCLUDED.auth,
             user_agent = EXCLUDED.user_agent",
    )
    .bind(user_id)
    .bind(&subscription.endpoint)
    .bind(&subscription.keys.p256dh)
    .bind(&subscription.keys.auth)
    .bind(user_agent)
    .execute(db)
    .await?;
    Ok(())
}

/// Removes the user's subscription. Returns whether it existed.
pub async fn unsubscribe(db: &PgPool, user_id: Uuid, endpoint: &str) -> sqlx::Result<bool> {
    let result = sqlx::query("DELETE FROM push_subscriptions WHERE user_id = $1 AND endpoint = $2")
        .bind(user_id)
        .bind(endpoint)
        .execute(db)
        .await?;
    Ok(result.rows_affected() == 1)
}

#[derive(FromRow)]
struct Stored {
    id: Uuid,
    endpoint: String,
    p256dh: String,
    auth: String,
}

/// Sends `notification` to every browser the user subscribed. Returns how
/// many accepted it. Gone subscriptions are removed; other failures are only
/// logged, as notifications are best-effort.
pub async fn notify_user(
    state: &Core,
    user_id: Uuid,
    notification: &Notification,
) -> sqlx::Result<usize> {
    let subscriptions: Vec<Stored> = sqlx::query_as(
        "SELECT id, endpoint, p256dh, auth FROM push_subscriptions WHERE user_id = $1",
    )
    .bind(user_id)
    .fetch_all(&state.db)
    .await?;
    if subscriptions.is_empty() || state.push.is_none() {
        return Ok(0);
    }
    let payload = serde_json::to_vec(notification).unwrap_or_default();
    let ttl = notification
        .expires_at
        .and_then(|at| (at - Utc::now()).to_std().ok())
        .unwrap_or(DEFAULT_TTL)
        .clamp(Duration::from_secs(60), MAX_TTL);
    let sent = join_all(
        subscriptions
            .iter()
            .map(|subscription| send(state, subscription, &payload, ttl, &notification.tag)),
    )
    .await;
    let mut delivered = 0;
    for (subscription, outcome) in subscriptions.iter().zip(sent) {
        let (query, kept) = match outcome {
            Outcome::Delivered => (
                "UPDATE push_subscriptions SET last_success_at = now() WHERE id = $1",
                true,
            ),
            Outcome::Gone => ("DELETE FROM push_subscriptions WHERE id = $1", false),
            Outcome::Failed => continue,
        };
        sqlx::query(query)
            .bind(subscription.id)
            .execute(&state.db)
            .await?;
        delivered += usize::from(kept);
    }
    Ok(delivered)
}

enum Outcome {
    Delivered,
    /// The subscription expired or was revoked (404/410), or is unusable.
    Gone,
    Failed,
}

async fn send(
    state: &Core,
    subscription: &Stored,
    payload: &[u8],
    ttl: Duration,
    tag: &str,
) -> Outcome {
    let Some(push) = state.push.as_ref() else {
        return Outcome::Failed;
    };
    let vapid = &push.0;
    let id = subscription.id;
    let request = keys(&subscription.p256dh, &subscription.auth).and_then(|(public, auth)| {
        let endpoint = subscription
            .endpoint
            .parse()
            .map_err(|_| "invalid endpoint")?;
        WebPushBuilder::new(endpoint, public, auth)
            .with_valid_duration(ttl)
            .with_vapid(&vapid.key_pair, &vapid.subject)
            .build(payload)
            .map_err(|err| err.to_string())
    });
    let request = match request {
        Ok(request) => request,
        Err(err) => {
            tracing::warn!(%id, error = %err, "dropping an unusable push subscription");
            return Outcome::Gone;
        }
    };
    let (parts, body) = request.into_parts();
    let response = state
        .http
        .post(parts.uri.to_string())
        .headers(parts.headers)
        // A push service may deliver a high-urgency message while the device sleeps.
        .header("Urgency", "high")
        // A newer message with the same topic replaces an undelivered one.
        .header("Topic", topic(tag))
        .body(body)
        .timeout(SEND_TIMEOUT)
        .send()
        .await;
    match response {
        Ok(response) if response.status().is_success() => Outcome::Delivered,
        Ok(response) if matches!(response.status().as_u16(), 404 | 410) => Outcome::Gone,
        Ok(response) => {
            let status = response.status();
            let body = response.text().await.unwrap_or_default();
            tracing::warn!(%id, %status, body, "push service refused a notification");
            Outcome::Failed
        }
        Err(err) => {
            tracing::warn!(%id, error = ?err, "sending a push notification");
            Outcome::Failed
        }
    }
}

fn keys(p256dh: &str, auth: &str) -> Result<(PublicKey, Auth), String> {
    let public = URL_SAFE_NO_PAD
        .decode(p256dh.trim_end_matches('='))
        .ok()
        .and_then(|bytes| PublicKey::from_sec1_bytes(&bytes).ok())
        .ok_or("keys.p256dh is not a P-256 public key")?;
    let auth = URL_SAFE_NO_PAD
        .decode(auth.trim_end_matches('='))
        .ok()
        .filter(|bytes| bytes.len() == 16)
        .ok_or("keys.auth is not a 16-byte secret")?;
    Ok((public, Auth::clone_from_slice(&auth)))
}

/// A `Topic` header value: at most 32 base64url characters.
fn topic(tag: &str) -> String {
    tag.chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
        .take(32)
        .collect()
}

#[cfg(test)]
mod tests {
    use axum::{Json, Router, http::StatusCode, routing::post};
    use web_push_native::p256::{
        SecretKey,
        elliptic_curve::{rand_core::OsRng, sec1::ToEncodedPoint},
    };

    use super::*;
    use crate::testing;

    /// A browser subscription whose push service is a local server answering `status`.
    async fn push_service(status: StatusCode) -> Subscription {
        let app = Router::new().route("/push", post(move || async move { (status, Json(())) }));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, app).await });
        let secret = SecretKey::random(&mut OsRng);
        let point = secret.public_key().to_encoded_point(false);
        Subscription {
            endpoint: format!("http://{addr}/push"),
            keys: SubscriptionKeys {
                p256dh: URL_SAFE_NO_PAD.encode(point.as_bytes()),
                auth: URL_SAFE_NO_PAD.encode([7u8; 16]),
            },
        }
    }

    fn notification() -> Notification {
        Notification {
            tag: Uuid::new_v4().simple().to_string(),
            title: "Outbox: Send a message".into(),
            body: "hello".into(),
            url: "/outbox".into(),
            expires_at: None,
        }
    }

    #[sqlx::test(migrator = "crate::migrate::CORE")]
    async fn gone_subscriptions_are_dropped(db: PgPool) {
        let mut state = testing::state(db.clone()).core;
        state.push = Some(Push::load(&db, &state.config).await.unwrap());
        let (user_id, _) = testing::sign_in(&state, 1).await;
        let live = push_service(StatusCode::CREATED).await;
        let gone = push_service(StatusCode::GONE).await;
        subscribe(&db, user_id, &live, None).await.unwrap();
        subscribe(&db, user_id, &gone, None).await.unwrap();

        let delivered = notify_user(&state, user_id, &notification()).await.unwrap();

        assert_eq!(delivered, 1);
        let left: Vec<String> = sqlx::query_scalar("SELECT endpoint FROM push_subscriptions")
            .fetch_all(&db)
            .await
            .unwrap();
        assert_eq!(left, [live.endpoint]);
    }

    #[sqlx::test(migrator = "crate::migrate::CORE")]
    async fn the_vapid_key_survives_restarts(db: PgPool) {
        let state = testing::state(db.clone());
        let first = Push::load(&db, &state.config).await.unwrap();
        let second = Push::load(&db, &state.config).await.unwrap();
        assert_eq!(first.public_key(), second.public_key());
        // An uncompressed P-256 point.
        assert_eq!(
            URL_SAFE_NO_PAD.decode(first.public_key()).unwrap().len(),
            65
        );
    }

    #[test]
    fn topics_are_short_and_url_safe() {
        assert_eq!(topic("a1b2-c3d4:e5"), "a1b2-c3d4e5");
        assert_eq!(topic(&"x".repeat(40)).len(), 32);
    }
}
