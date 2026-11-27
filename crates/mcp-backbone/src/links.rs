//! The user's link to their upstream account: named secrets stored sealed,
//! and the link's health as tool calls see it.
//!
//! A service stores a link after sign-in with [`LinkStore::put`], opens its
//! secrets in [`Service::account`](crate::Service::account), and replaces
//! them after renewing with [`LinkStore::replace`]. The tool pipeline calls
//! [`LinkStore::mark_ok`] and [`LinkStore::mark_invalid`] with the outcome of
//! every call made with a [`Linked`](crate::Linked) that carries a token hash.

use std::collections::HashMap;

use anyhow::Context;
use chrono::{DateTime, Utc};
use serde::Serialize;
use serde_json::Value;
use sha2::{Digest, Sha256};
use sqlx::{FromRow, types::Json};
use uuid::Uuid;

use crate::{crypto::sealed, state::Core};

/// `last_ok_at` is bumped at most this often.
const OK_THROTTLE_SECS: i32 = 60;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, serde::Deserialize, sqlx::Type)]
#[serde(rename_all = "snake_case")]
#[sqlx(type_name = "text", rename_all = "snake_case")]
pub enum LinkState {
    Ok,
    /// A credential renewal is under way.
    Renewing,
    /// The upstream service rejects the credential; the user must sign in again.
    NeedsRelink,
}

/// Hex SHA-256 of a credential, to tell credentials apart without unsealing them.
pub fn token_hash(token: &str) -> String {
    Sha256::digest(token.as_bytes())
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// A credential to store.
pub struct NewLink<'a> {
    /// Secrets by name, e.g. `[("access_token", ...), ("refresh_token", ...)]`.
    pub secrets: &'a [(&'a str, &'a str)],
    /// Identifies the credential the account acts with; see [`token_hash`].
    pub token_hash: String,
    pub expires_at: Option<DateTime<Utc>>,
    /// Merged over the stored metadata.
    pub metadata: Value,
}

/// A stored link, with its secrets still sealed.
#[derive(Debug, FromRow)]
pub struct LinkRecord {
    pub user_id: Uuid,
    pub status: LinkState,
    pub token_hash: String,
    pub expires_at: Option<DateTime<Utc>>,
    pub last_ok_at: Option<DateTime<Utc>>,
    pub last_error: Option<String>,
    pub metadata: Json<Value>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    #[sqlx(skip)]
    secrets: HashMap<String, Vec<u8>>,
}

impl LinkRecord {
    /// The secret `name`, unsealed.
    pub fn secret(&self, core: &Core, name: &str) -> anyhow::Result<String> {
        let sealed_value = self
            .secrets
            .get(name)
            .with_context(|| format!("the link has no {name}"))?;
        let plain = sealed::open(
            &core.config.encryption_key,
            self.user_id.as_bytes(),
            sealed_value,
        )
        .with_context(|| format!("unsealing the link's {name}"))?;
        Ok(String::from_utf8(plain)?)
    }

    pub fn has_secret(&self, name: &str) -> bool {
        self.secrets.contains_key(name)
    }

    pub fn is_usable(&self) -> bool {
        self.status != LinkState::NeedsRelink
    }
}

/// The link as `/api/me` reports it by default.
#[derive(Debug, Serialize, FromRow)]
pub struct LinkStatus {
    pub status: LinkState,
    pub expires_at: Option<DateTime<Utc>>,
    pub last_ok_at: Option<DateTime<Utc>>,
    pub last_error: Option<String>,
    pub metadata: Json<Value>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

/// The `links` tables, for one server.
pub struct LinkStore<'a> {
    core: &'a Core,
}

impl<'a> LinkStore<'a> {
    pub fn new(core: &'a Core) -> Self {
        Self { core }
    }

    fn seal(&self, user_id: Uuid, secret: &str) -> anyhow::Result<Vec<u8>> {
        sealed::seal(
            &self.core.config.encryption_key,
            user_id.as_bytes(),
            secret.as_bytes(),
        )
    }

    /// Stores a fresh credential for `user_id`, replacing the link and every
    /// secret it had: the link is `ok` and has just worked.
    pub async fn put(&self, user_id: Uuid, link: &NewLink<'_>) -> anyhow::Result<()> {
        let mut tx = self.core.db.begin().await?;
        sqlx::query(
            "INSERT INTO links (user_id, status, token_hash, expires_at, last_ok_at, metadata)
             VALUES ($1, 'ok', $2, $3, now(), $4)
             ON CONFLICT (user_id) DO UPDATE SET
                 status = 'ok', token_hash = EXCLUDED.token_hash,
                 expires_at = EXCLUDED.expires_at, last_ok_at = now(), last_error = NULL,
                 metadata = links.metadata || EXCLUDED.metadata, updated_at = now()",
        )
        .bind(user_id)
        .bind(&link.token_hash)
        .bind(link.expires_at)
        .bind(Json(&link.metadata))
        .execute(&mut *tx)
        .await?;
        sqlx::query("DELETE FROM link_secrets WHERE user_id = $1")
            .bind(user_id)
            .execute(&mut *tx)
            .await?;
        for (name, secret) in link.secrets {
            sqlx::query("INSERT INTO link_secrets (user_id, name, sealed) VALUES ($1, $2, $3)")
                .bind(user_id)
                .bind(name)
                .bind(self.seal(user_id, secret)?)
                .execute(&mut *tx)
                .await?;
        }
        tx.commit().await?;
        Ok(())
    }

    /// Replaces the credential hashed `old_hash` with a renewed one: the
    /// given secrets replace theirs, others stay. Returns `false` (changing
    /// nothing) when the link no longer holds `old_hash`.
    pub async fn replace(
        &self,
        user_id: Uuid,
        old_hash: &str,
        link: &NewLink<'_>,
    ) -> anyhow::Result<bool> {
        let mut tx = self.core.db.begin().await?;
        let updated = sqlx::query(
            "UPDATE links SET status = 'ok', token_hash = $3, expires_at = $4,
                 last_error = NULL, metadata = metadata || $5, updated_at = now()
             WHERE user_id = $1 AND token_hash = $2",
        )
        .bind(user_id)
        .bind(old_hash)
        .bind(&link.token_hash)
        .bind(link.expires_at)
        .bind(Json(&link.metadata))
        .execute(&mut *tx)
        .await?
        .rows_affected()
            == 1;
        if !updated {
            return Ok(false);
        }
        for (name, secret) in link.secrets {
            sqlx::query(
                "INSERT INTO link_secrets (user_id, name, sealed) VALUES ($1, $2, $3)
                 ON CONFLICT (user_id, name) DO UPDATE SET sealed = EXCLUDED.sealed",
            )
            .bind(user_id)
            .bind(name)
            .bind(self.seal(user_id, secret)?)
            .execute(&mut *tx)
            .await?;
        }
        tx.commit().await?;
        Ok(true)
    }

    pub async fn load(&self, user_id: Uuid) -> sqlx::Result<Option<LinkRecord>> {
        let record: Option<LinkRecord> = sqlx::query_as(
            "SELECT user_id, status, token_hash, expires_at, last_ok_at, last_error, metadata,
                    created_at, updated_at
             FROM links WHERE user_id = $1",
        )
        .bind(user_id)
        .fetch_optional(&self.core.db)
        .await?;
        let Some(mut record) = record else {
            return Ok(None);
        };
        let secrets: Vec<(String, Vec<u8>)> =
            sqlx::query_as("SELECT name, sealed FROM link_secrets WHERE user_id = $1")
                .bind(user_id)
                .fetch_all(&self.core.db)
                .await?;
        record.secrets = secrets.into_iter().collect();
        Ok(Some(record))
    }

    pub async fn status(&self, user_id: Uuid) -> sqlx::Result<Option<LinkStatus>> {
        sqlx::query_as(
            "SELECT status, expires_at, last_ok_at, last_error, metadata, created_at, updated_at
             FROM links WHERE user_id = $1",
        )
        .bind(user_id)
        .fetch_optional(&self.core.db)
        .await
    }

    /// Sets the link's status while it holds the credential `token_hash`.
    /// `last_error` is replaced only when given.
    pub async fn set_status(
        &self,
        user_id: Uuid,
        token_hash: &str,
        status: LinkState,
        last_error: Option<&str>,
    ) -> sqlx::Result<bool> {
        let result = sqlx::query(
            "UPDATE links SET status = $3, last_error = COALESCE($4, last_error), updated_at = now()
             WHERE user_id = $1 AND token_hash = $2",
        )
        .bind(user_id)
        .bind(token_hash)
        .bind(status)
        .bind(last_error)
        .execute(&self.core.db)
        .await?;
        Ok(result.rows_affected() == 1)
    }

    /// Records that the credential `token_hash` just worked (at most one
    /// write a minute).
    pub async fn mark_ok(&self, user_id: Uuid, token_hash: &str) -> sqlx::Result<()> {
        sqlx::query(
            "UPDATE links SET last_ok_at = now()
             WHERE user_id = $1 AND token_hash = $2 AND status = 'ok'
               AND (last_ok_at IS NULL OR last_ok_at < now() - make_interval(secs => $3))",
        )
        .bind(user_id)
        .bind(token_hash)
        .bind(OK_THROTTLE_SECS)
        .execute(&self.core.db)
        .await?;
        Ok(())
    }

    /// Flags the link `needs_relink`, if it still holds the credential
    /// `token_hash`. Returns whether it did.
    pub async fn mark_invalid(
        &self,
        user_id: Uuid,
        token_hash: &str,
        message: &str,
    ) -> sqlx::Result<bool> {
        self.set_status(user_id, token_hash, LinkState::NeedsRelink, Some(message))
            .await
    }

    /// Removes the link and its secrets.
    pub async fn delete(&self, user_id: Uuid) -> sqlx::Result<bool> {
        let result = sqlx::query("DELETE FROM links WHERE user_id = $1")
            .bind(user_id)
            .execute(&self.core.db)
            .await?;
        Ok(result.rows_affected() == 1)
    }
}
