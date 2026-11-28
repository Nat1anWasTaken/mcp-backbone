//! The user's link to their upstream account: named secrets stored sealed,
//! and the link's health as tool calls see it.
//!
//! A service stores a link after sign-in with [`LinkStore::put`], opens its
//! secrets in [`Service::account`](crate::Service::account), and replaces
//! them after renewing with [`LinkStore::replace`]. The tool pipeline calls
//! [`LinkStore::mark_ok`] and [`LinkStore::mark_invalid`] with the outcome of
//! every call made with a [`Linked`](crate::Linked) that carries a token hash.
//!
//! Renewals of one user's credential must not run at once (a rotating
//! refresh token works only once): hold [`LinkStore::lock`] while renewing,
//! and reload the link under it.
//!
//! A service that links several upstream accounts per user (e.g. one per
//! workspace) keeps each under its own key: [`LinkStore::keyed`] gives a
//! store for one key, with the same methods. [`LinkStore::new`] works with
//! key `""`, a user's only link.

use std::{borrow::Cow, collections::HashMap};

use anyhow::Context;
use chrono::{DateTime, Utc};
use serde::Serialize;
use serde_json::Value;
use sha2::{Digest, Sha256};
use sqlx::{FromRow, types::Json};
use tokio::sync::OwnedMutexGuard;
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
    /// Replaces the stored metadata with [`LinkStore::put`]; merged over it
    /// with [`LinkStore::replace`].
    pub metadata: Value,
}

/// A stored link, with its secrets still sealed.
#[derive(Debug, FromRow)]
pub struct LinkRecord {
    pub user_id: Uuid,
    /// Which of the user's links it is; `""` for a service's only link.
    pub key: String,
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
            &associated_data(self.user_id, &self.key),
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

/// One of the user's links as `GET /api/links` reports it.
#[derive(Debug, Serialize, FromRow)]
pub struct KeyedLinkStatus {
    pub key: String,
    #[sqlx(flatten)]
    #[serde(flatten)]
    pub status: LinkStatus,
}

/// What secrets are sealed with: the user ID for key `""` (as before links
/// had keys), and the user ID and the key otherwise, so secrets cannot be
/// moved from one link to another.
fn associated_data(user_id: Uuid, key: &str) -> Vec<u8> {
    let mut data = user_id.as_bytes().to_vec();
    if !key.is_empty() {
        data.push(0);
        data.extend_from_slice(key.as_bytes());
    }
    data
}

/// The `links` tables, for one server, working with one key of each user's
/// links.
pub struct LinkStore<'a> {
    core: &'a Core,
    key: Cow<'a, str>,
}

impl<'a> LinkStore<'a> {
    /// The store of each user's only link (key `""`).
    pub fn new(core: &'a Core) -> Self {
        Self {
            core,
            key: Cow::Borrowed(""),
        }
    }

    /// The store of the links with `key`, e.g. a workspace ID, for services
    /// that link several upstream accounts per user.
    pub fn keyed(&self, key: impl Into<Cow<'a, str>>) -> LinkStore<'a> {
        LinkStore {
            core: self.core,
            key: key.into(),
        }
    }

    /// The key this store works with.
    pub fn key(&self) -> &str {
        &self.key
    }

    /// Every link of `user_id`'s, by key.
    pub async fn list(&self, user_id: Uuid) -> sqlx::Result<Vec<KeyedLinkStatus>> {
        sqlx::query_as(
            "SELECT key, status, expires_at, last_ok_at, last_error, metadata, created_at,
                    updated_at
             FROM links WHERE user_id = $1 ORDER BY created_at, key",
        )
        .bind(user_id)
        .fetch_all(&self.core.db)
        .await
    }

    fn seal(&self, user_id: Uuid, secret: &str) -> anyhow::Result<Vec<u8>> {
        sealed::seal(
            &self.core.config.encryption_key,
            &associated_data(user_id, &self.key),
            secret.as_bytes(),
        )
    }

    /// Stores a fresh credential for `user_id`, replacing the link, its
    /// metadata and every secret it had: the link is `ok` and has just
    /// worked.
    pub async fn put(&self, user_id: Uuid, link: &NewLink<'_>) -> anyhow::Result<()> {
        self.store(user_id, link, false).await
    }

    /// Like [`Self::put`], but secrets the new link does not name stay, e.g.
    /// an optional secret the user does not supply again when re-linking.
    pub async fn put_keeping(&self, user_id: Uuid, link: &NewLink<'_>) -> anyhow::Result<()> {
        self.store(user_id, link, true).await
    }

    async fn store(&self, user_id: Uuid, link: &NewLink<'_>, keep: bool) -> anyhow::Result<()> {
        let mut tx = self.core.db.begin().await?;
        sqlx::query(
            "INSERT INTO links (user_id, status, token_hash, expires_at, last_ok_at, metadata, key)
             VALUES ($1, 'ok', $2, $3, now(), $4, $5)
             ON CONFLICT (user_id, key) DO UPDATE SET
                 status = 'ok', token_hash = EXCLUDED.token_hash,
                 expires_at = EXCLUDED.expires_at, last_ok_at = now(), last_error = NULL,
                 metadata = EXCLUDED.metadata, updated_at = now()",
        )
        .bind(user_id)
        .bind(&link.token_hash)
        .bind(link.expires_at)
        .bind(Json(&link.metadata))
        .bind(self.key.as_ref())
        .execute(&mut *tx)
        .await?;
        if !keep {
            sqlx::query("DELETE FROM link_secrets WHERE user_id = $1 AND key = $2")
                .bind(user_id)
                .bind(self.key.as_ref())
                .execute(&mut *tx)
                .await?;
        }
        for (name, secret) in link.secrets {
            sqlx::query(
                "INSERT INTO link_secrets (user_id, key, name, sealed) VALUES ($1, $4, $2, $3)
                 ON CONFLICT (user_id, key, name) DO UPDATE SET sealed = EXCLUDED.sealed",
            )
            .bind(user_id)
            .bind(name)
            .bind(self.seal(user_id, secret)?)
            .bind(self.key.as_ref())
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
             WHERE user_id = $1 AND token_hash = $2 AND key = $6",
        )
        .bind(user_id)
        .bind(old_hash)
        .bind(&link.token_hash)
        .bind(link.expires_at)
        .bind(Json(&link.metadata))
        .bind(self.key.as_ref())
        .execute(&mut *tx)
        .await?
        .rows_affected()
            == 1;
        if !updated {
            return Ok(false);
        }
        for (name, secret) in link.secrets {
            sqlx::query(
                "INSERT INTO link_secrets (user_id, key, name, sealed) VALUES ($1, $4, $2, $3)
                 ON CONFLICT (user_id, key, name) DO UPDATE SET sealed = EXCLUDED.sealed",
            )
            .bind(user_id)
            .bind(name)
            .bind(self.seal(user_id, secret)?)
            .bind(self.key.as_ref())
            .execute(&mut *tx)
            .await?;
        }
        tx.commit().await?;
        Ok(true)
    }

    /// The link and its secrets, read from one snapshot, so a concurrent
    /// [`Self::replace`] can't pair new secrets with the old hash.
    pub async fn load(&self, user_id: Uuid) -> sqlx::Result<Option<LinkRecord>> {
        let mut tx = self.core.db.begin().await?;
        sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ, READ ONLY")
            .execute(&mut *tx)
            .await?;
        let record: Option<LinkRecord> = sqlx::query_as(
            "SELECT user_id, key, status, token_hash, expires_at, last_ok_at, last_error,
                    metadata, created_at, updated_at
             FROM links WHERE user_id = $1 AND key = $2",
        )
        .bind(user_id)
        .bind(self.key.as_ref())
        .fetch_optional(&mut *tx)
        .await?;
        let Some(mut record) = record else {
            return Ok(None);
        };
        let secrets: Vec<(String, Vec<u8>)> =
            sqlx::query_as("SELECT name, sealed FROM link_secrets WHERE user_id = $1 AND key = $2")
                .bind(user_id)
                .bind(self.key.as_ref())
                .fetch_all(&mut *tx)
                .await?;
        tx.commit().await?;
        record.secrets = secrets.into_iter().collect();
        Ok(Some(record))
    }

    /// Holds `user_id`'s lock (see [`Core::user_lock`]) until the guard is
    /// dropped, for work on the link that must not run twice at once, such
    /// as renewing a credential: take it, [`load`](Self::load) the link,
    /// and if it no longer holds the stale credential another call renewed
    /// it already. The lock is per process, so it assumes one server
    /// instance per database.
    ///
    /// A keyed store's lock is the link's own (see [`Core::link_lock`]), so
    /// one user's links renew independently.
    pub async fn lock(&self, user_id: Uuid) -> OwnedMutexGuard<()> {
        self.core.link_lock(user_id, &self.key).lock_owned().await
    }

    pub async fn status(&self, user_id: Uuid) -> sqlx::Result<Option<LinkStatus>> {
        sqlx::query_as(
            "SELECT status, expires_at, last_ok_at, last_error, metadata, created_at, updated_at
             FROM links WHERE user_id = $1 AND key = $2",
        )
        .bind(user_id)
        .bind(self.key.as_ref())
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
             WHERE user_id = $1 AND token_hash = $2 AND key = $5",
        )
        .bind(user_id)
        .bind(token_hash)
        .bind(status)
        .bind(last_error)
        .bind(self.key.as_ref())
        .execute(&self.core.db)
        .await?;
        Ok(result.rows_affected() == 1)
    }

    /// Records that the credential `token_hash` just worked (at most one
    /// write a minute). A link flagged `needs_relink` while it holds that
    /// credential is `ok` again, its error cleared.
    pub async fn mark_ok(&self, user_id: Uuid, token_hash: &str) -> sqlx::Result<()> {
        sqlx::query(
            "UPDATE links SET last_ok_at = now(), status = 'ok',
                 last_error = CASE WHEN status = 'needs_relink' THEN NULL ELSE last_error END,
                 updated_at = CASE WHEN status = 'needs_relink' THEN now() ELSE updated_at END
             WHERE user_id = $1 AND token_hash = $2 AND key = $4
               AND (status = 'needs_relink'
                    OR (status = 'ok' AND (last_ok_at IS NULL
                                           OR last_ok_at < now() - make_interval(secs => $3))))",
        )
        .bind(user_id)
        .bind(token_hash)
        .bind(OK_THROTTLE_SECS)
        .bind(self.key.as_ref())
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
        let result = sqlx::query("DELETE FROM links WHERE user_id = $1 AND key = $2")
            .bind(user_id)
            .bind(self.key.as_ref())
            .execute(&self.core.db)
            .await?;
        Ok(result.rows_affected() == 1)
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use serde_json::json;
    use sqlx::PgPool;

    use super::*;
    use crate::testing;

    fn link<'a>(secrets: &'a [(&'a str, &'a str)], metadata: Value) -> NewLink<'a> {
        NewLink {
            secrets,
            token_hash: token_hash(secrets[0].1),
            expires_at: None,
            metadata,
        }
    }

    async fn user(core: &Core) -> Uuid {
        testing::sign_in(core, 1).await.0
    }

    #[sqlx::test(migrator = "crate::migrate::CORE")]
    async fn put_replaces_the_link_and_put_keeping_keeps_other_secrets(db: PgPool) {
        let state = testing::state(db);
        let store = LinkStore::new(&state);
        let user_id = user(&state).await;
        let first = [("access_token", "a1"), ("cookie", "c1")];
        store
            .put(
                user_id,
                &link(&first, json!({ "name": "old", "stale": true })),
            )
            .await
            .unwrap();

        // A re-link replaces the metadata: stale keys don't survive.
        store
            .put(
                user_id,
                &link(&[("access_token", "a2")], json!({ "name": "new" })),
            )
            .await
            .unwrap();
        let record = store.load(user_id).await.unwrap().unwrap();
        assert_eq!(record.metadata.0, json!({ "name": "new" }));
        assert_eq!(record.secret(&state, "access_token").unwrap(), "a2");
        assert!(!record.has_secret("cookie"));

        // Unless asked, other secrets go; with put_keeping they stay.
        store.put(user_id, &link(&first, json!({}))).await.unwrap();
        store
            .put_keeping(user_id, &link(&[("access_token", "a3")], json!({ "n": 3 })))
            .await
            .unwrap();
        let record = store.load(user_id).await.unwrap().unwrap();
        assert_eq!(record.token_hash, token_hash("a3"));
        assert_eq!(record.secret(&state, "access_token").unwrap(), "a3");
        assert_eq!(record.secret(&state, "cookie").unwrap(), "c1");
        assert_eq!(record.metadata.0, json!({ "n": 3 }));

        // A renewal still merges its metadata.
        let renewed = link(&[("access_token", "a4")], json!({ "renewed": true }));
        assert!(
            store
                .replace(user_id, &token_hash("a3"), &renewed)
                .await
                .unwrap()
        );
        let record = store.load(user_id).await.unwrap().unwrap();
        assert_eq!(record.metadata.0, json!({ "n": 3, "renewed": true }));
        assert_eq!(record.secret(&state, "cookie").unwrap(), "c1");
    }

    #[sqlx::test(migrator = "crate::migrate::CORE")]
    async fn a_flagged_credential_that_works_again_is_ok(db: PgPool) {
        let state = testing::state(db);
        let store = LinkStore::new(&state);
        let user_id = user(&state).await;
        store
            .put(user_id, &link(&[("access_token", "a1")], json!({})))
            .await
            .unwrap();
        let hash = token_hash("a1");
        assert!(
            store
                .mark_invalid(user_id, &hash, "rejected")
                .await
                .unwrap()
        );

        // Another credential working says nothing about this one.
        store.mark_ok(user_id, &token_hash("other")).await.unwrap();
        let status = store.status(user_id).await.unwrap().unwrap();
        assert_eq!(status.status, LinkState::NeedsRelink);

        store.mark_ok(user_id, &hash).await.unwrap();
        let status = store.status(user_id).await.unwrap().unwrap();
        assert_eq!(status.status, LinkState::Ok);
        assert_eq!(status.last_error, None);

        // A renewal under way is left to finish.
        store
            .set_status(user_id, &hash, LinkState::Renewing, None)
            .await
            .unwrap();
        store.mark_ok(user_id, &hash).await.unwrap();
        let status = store.status(user_id).await.unwrap().unwrap();
        assert_eq!(status.status, LinkState::Renewing);
    }

    #[sqlx::test(migrator = "crate::migrate::CORE")]
    async fn loads_never_pair_secrets_with_another_hash(db: PgPool) {
        let state = testing::state(db);
        let user_id = user(&state).await;
        LinkStore::new(&state)
            .put(user_id, &link(&[("access_token", "t0")], json!({})))
            .await
            .unwrap();
        let renewer = {
            let state = state.clone();
            tokio::spawn(async move {
                let store = LinkStore::new(&state);
                for n in 1..=200 {
                    let token = format!("t{n}");
                    let secrets = [("access_token", token.as_str())];
                    let renewed = link(&secrets, json!({}));
                    let old = token_hash(&format!("t{}", n - 1));
                    assert!(store.replace(user_id, &old, &renewed).await.unwrap());
                }
            })
        };
        let store = LinkStore::new(&state);
        while !renewer.is_finished() {
            let record = store.load(user_id).await.unwrap().unwrap();
            let token = record.secret(&state, "access_token").unwrap();
            assert_eq!(record.token_hash, token_hash(&token));
        }
        renewer.await.unwrap();
    }

    #[sqlx::test(migrator = "crate::migrate::CORE")]
    async fn users_can_keep_several_links_apart(db: PgPool) {
        let state = testing::state(db);
        let store = LinkStore::new(&state);
        let user_id = user(&state).await;
        let work = store.keyed("work");
        let home = store.keyed("home");
        work.put(
            user_id,
            &link(&[("access_token", "w1")], json!({ "name": "Work" })),
        )
        .await
        .unwrap();
        home.put(user_id, &link(&[("access_token", "h1")], json!({})))
            .await
            .unwrap();
        store
            .put(user_id, &link(&[("access_token", "only")], json!({})))
            .await
            .unwrap();

        let record = work.load(user_id).await.unwrap().unwrap();
        assert_eq!(record.key, "work");
        assert_eq!(record.secret(&state, "access_token").unwrap(), "w1");
        assert_eq!(
            store
                .load(user_id)
                .await
                .unwrap()
                .unwrap()
                .secret(&state, "access_token")
                .unwrap(),
            "only"
        );

        // Health is per link.
        assert!(
            work.mark_invalid(user_id, &token_hash("w1"), "no")
                .await
                .unwrap()
        );
        assert!(
            !home
                .mark_invalid(user_id, &token_hash("w1"), "no")
                .await
                .unwrap()
        );
        let links = store.list(user_id).await.unwrap();
        let states: Vec<_> = links
            .iter()
            .map(|link| (link.key.as_str(), link.status.status))
            .collect();
        assert_eq!(
            states,
            [
                ("work", LinkState::NeedsRelink),
                ("home", LinkState::Ok),
                ("", LinkState::Ok)
            ]
        );

        // A secret moved to another link no longer opens.
        sqlx::query(
            "UPDATE link_secrets SET sealed = (SELECT sealed FROM link_secrets
                                               WHERE user_id = $1 AND key = 'work')
             WHERE user_id = $1 AND key = 'home'",
        )
        .bind(user_id)
        .execute(&state.db)
        .await
        .unwrap();
        let moved = home.load(user_id).await.unwrap().unwrap();
        assert!(moved.secret(&state, "access_token").is_err());

        // Each link renews and goes on its own.
        let renewed = link(&[("access_token", "w2")], json!({}));
        assert!(
            !home
                .replace(user_id, &token_hash("w1"), &renewed)
                .await
                .unwrap()
        );
        assert!(
            work.replace(user_id, &token_hash("w1"), &renewed)
                .await
                .unwrap()
        );
        assert!(home.delete(user_id).await.unwrap());
        let keys: Vec<_> = store
            .list(user_id)
            .await
            .unwrap()
            .into_iter()
            .map(|l| l.key)
            .collect();
        assert_eq!(keys, ["work", ""]);
        let held = work.lock(user_id).await;
        let other = tokio::time::timeout(Duration::from_millis(50), store.lock(user_id)).await;
        assert!(other.is_ok(), "another link's lock is free");
        drop(held);
    }

    #[sqlx::test(migrator = "crate::migrate::CORE")]
    async fn the_user_lock_serializes_work_on_a_link(db: PgPool) {
        let state = testing::state(db);
        let store = LinkStore::new(&state);
        let user_id = Uuid::new_v4();
        let held = store.lock(user_id).await;
        let waiting = tokio::time::timeout(Duration::from_millis(50), store.lock(user_id)).await;
        assert!(waiting.is_err(), "a second lock waits");
        // Other users are not held up.
        drop(store.lock(Uuid::new_v4()).await);
        drop(held);
        drop(store.lock(user_id).await);
    }
}
