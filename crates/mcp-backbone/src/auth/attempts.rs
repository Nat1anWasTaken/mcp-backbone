//! Sign-in or link flows in progress, such as an upstream OAuth redirect or
//! a multi-step login, bound to the browser that started them.
//!
//! [`start`] stores an attempt and returns the pre-auth secret the service
//! sets as a cookie; [`take_by_state`] (for an OAuth callback) or
//! [`take`] (by ID) consumes it, once, only for that browser and only before
//! it expires. The attempt's payload is sealed.

use chrono::{DateTime, TimeDelta, Utc};
use sqlx::FromRow;
use uuid::Uuid;

use crate::{
    crypto::{hash_token, random_token, sealed},
    state::Core,
};

/// A started attempt.
pub struct Started {
    pub id: Uuid,
    /// Set as an HttpOnly cookie; the attempt can only be taken with it.
    pub preauth: String,
    /// When the attempt can no longer be taken, e.g. for the cookie's
    /// `Expires`.
    pub expires_at: DateTime<Utc>,
}

/// A consumed attempt.
pub struct Attempt {
    pub id: Uuid,
    /// The payload given to [`start`], unsealed.
    pub payload: Option<Vec<u8>>,
    pub next: Option<String>,
}

#[derive(FromRow)]
struct Row {
    id: Uuid,
    payload_sealed: Option<Vec<u8>>,
    next: Option<String>,
}

/// Stores an attempt that expires in `ttl`. `state` is the OAuth `state`
/// the callback will carry, if any.
pub async fn start(
    core: &Core,
    state: Option<&str>,
    payload: Option<&[u8]>,
    next: Option<&str>,
    ttl: TimeDelta,
) -> anyhow::Result<Started> {
    let id = Uuid::new_v4();
    let preauth = random_token();
    let expires_at = Utc::now() + ttl;
    let payload = payload
        .map(|payload| sealed::seal(&core.config.encryption_key, id.as_bytes(), payload))
        .transpose()?;
    sqlx::query(
        "INSERT INTO link_attempts (id, preauth_hash, state_hash, payload_sealed, next, expires_at)
         VALUES ($1, $2, $3, $4, $5, $6)",
    )
    .bind(id)
    .bind(hash_token(&preauth))
    .bind(state.map(hash_token))
    .bind(payload)
    .bind(next)
    .bind(expires_at)
    .execute(&core.db)
    .await?;
    Ok(Started {
        id,
        preauth,
        expires_at,
    })
}

/// Consumes the live attempt the OAuth `state` names, if this browser (its
/// `preauth` cookie) started it.
pub async fn take_by_state(
    core: &Core,
    state: &str,
    preauth: &str,
) -> anyhow::Result<Option<Attempt>> {
    let row: Option<Row> = sqlx::query_as(
        "DELETE FROM link_attempts
         WHERE state_hash = $1 AND preauth_hash = $2 AND expires_at > now()
         RETURNING id, payload_sealed, next",
    )
    .bind(hash_token(state))
    .bind(hash_token(preauth))
    .fetch_optional(&core.db)
    .await?;
    row.map(|row| open(core, row)).transpose()
}

/// Consumes the live attempt `id`, if this browser started it.
pub async fn take(core: &Core, id: Uuid, preauth: &str) -> anyhow::Result<Option<Attempt>> {
    let row: Option<Row> = sqlx::query_as(
        "DELETE FROM link_attempts
         WHERE id = $1 AND preauth_hash = $2 AND expires_at > now()
         RETURNING id, payload_sealed, next",
    )
    .bind(id)
    .bind(hash_token(preauth))
    .fetch_optional(&core.db)
    .await?;
    row.map(|row| open(core, row)).transpose()
}

/// Reads the live attempt `id` without consuming it, for flows of several
/// steps.
pub async fn peek(core: &Core, id: Uuid, preauth: &str) -> anyhow::Result<Option<Attempt>> {
    let row: Option<Row> = sqlx::query_as(
        "SELECT id, payload_sealed, next FROM link_attempts
         WHERE id = $1 AND preauth_hash = $2 AND expires_at > now()",
    )
    .bind(id)
    .bind(hash_token(preauth))
    .fetch_optional(&core.db)
    .await?;
    row.map(|row| open(core, row)).transpose()
}

fn open(core: &Core, row: Row) -> anyhow::Result<Attempt> {
    let payload = row
        .payload_sealed
        .map(|sealed_value| {
            sealed::open(
                &core.config.encryption_key,
                row.id.as_bytes(),
                &sealed_value,
            )
        })
        .transpose()?;
    Ok(Attempt {
        id: row.id,
        payload,
        next: row.next,
    })
}

#[cfg(test)]
mod tests {
    use sqlx::PgPool;

    use super::*;
    use crate::testing;

    #[sqlx::test(migrator = "crate::migrate::CORE")]
    async fn attempts_are_single_use_and_bound_to_the_browser(db: PgPool) {
        let state = testing::state(db);
        let ttl = TimeDelta::minutes(5);
        let before = Utc::now();
        let started = start(&state, Some("st"), Some(b"verifier"), Some("/x"), ttl)
            .await
            .unwrap();
        assert!(started.expires_at >= before + ttl && started.expires_at <= Utc::now() + ttl);
        let stored: DateTime<Utc> =
            sqlx::query_scalar("SELECT expires_at FROM link_attempts WHERE id = $1")
                .bind(started.id)
                .fetch_one(&state.db)
                .await
                .unwrap();
        // Postgres keeps microseconds.
        assert!((stored - started.expires_at).abs() < TimeDelta::milliseconds(1));
        assert!(
            take_by_state(&state, "st", "other")
                .await
                .unwrap()
                .is_none()
        );
        assert!(
            take_by_state(&state, "nope", &started.preauth)
                .await
                .unwrap()
                .is_none()
        );
        let peeked = peek(&state, started.id, &started.preauth)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(peeked.payload.as_deref(), Some(&b"verifier"[..]));
        let taken = take_by_state(&state, "st", &started.preauth)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(taken.id, started.id);
        assert_eq!(taken.payload.as_deref(), Some(&b"verifier"[..]));
        assert_eq!(taken.next.as_deref(), Some("/x"));
        assert!(
            take(&state, started.id, &started.preauth)
                .await
                .unwrap()
                .is_none()
        );

        let lapsed = start(&state, None, None, None, TimeDelta::seconds(-1))
            .await
            .unwrap();
        assert!(
            take(&state, lapsed.id, &lapsed.preauth)
                .await
                .unwrap()
                .is_none()
        );
    }
}
