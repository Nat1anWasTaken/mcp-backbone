//! Agent sessions: one connected MCP client per user, and the permissions the
//! user granted it. Shared by the dashboard API and the MCP layer.

use std::collections::BTreeMap;

use chrono::{DateTime, TimeDelta, Utc};
use serde::{Deserialize, Deserializer, Serialize};
use sqlx::{FromRow, PgPool, types::Json};
use uuid::Uuid;

use crate::{
    error::{AppError, AppResult},
    service::Scope,
};

/// Shortest and longest time a call may wait in the outbox, in minutes.
pub const OUTBOX_TTL_MINUTES: std::ops::RangeInclusive<i32> = 1..=10080;

/// What happens when a session calls a tool. Ordered from the most to the
/// least restrictive, so the stricter of two actions is their `min`.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, Default,
)]
#[serde(rename_all = "snake_case")]
pub enum ToolAction {
    /// The tool is hidden and its calls are refused.
    Deny,
    /// Calls wait in the user's outbox until the user approves them.
    Outbox,
    /// Calls run right away.
    #[default]
    Allow,
}

/// What a tool does, as permissions tell tools apart.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ToolClass {
    Read,
    /// A write that is not destructive.
    Write,
    /// A write that removes or replaces something the user cannot get back.
    Destructive,
}

/// The action for each class of tool a session's policy does not name.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct KindDefaults {
    #[serde(default)]
    pub read: ToolAction,
    #[serde(default)]
    pub write: ToolAction,
    #[serde(default)]
    pub destructive: ToolAction,
}

impl KindDefaults {
    pub fn get(&self, class: ToolClass) -> ToolAction {
        match class {
            ToolClass::Read => self.read,
            ToolClass::Write => self.write,
            ToolClass::Destructive => self.destructive,
        }
    }
}

/// Which tools a session may call and how: an action per tool, and for
/// every other tool (including tools the service adds later) the action
/// for its class. Replaces a session's `allowed_tools` and `use_outbox`
/// once set.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct ToolPolicy {
    #[serde(default)]
    pub defaults: KindDefaults,
    /// Actions for single tools, by name; they win over `defaults`.
    #[serde(default)]
    pub tools: BTreeMap<String, ToolAction>,
}

impl ToolPolicy {
    /// The action for the tool `name` of `class`, and whether the policy
    /// names the tool.
    pub fn action(&self, name: &str, class: ToolClass) -> (ToolAction, bool) {
        match self.tools.get(name) {
            Some(&action) => (action, true),
            None => (self.defaults.get(class), false),
        }
    }

    /// The policy as the user's choice when connecting an agent leaves it:
    /// with the outbox, writes the policy allows go there (reads stay
    /// as they are); without it, what the policy sends there is allowed;
    /// with no choice made, it stays as it is.
    pub fn with_outbox_choice(mut self, use_outbox: Option<bool>) -> Self {
        let defaults = &mut self.defaults;
        match use_outbox {
            Some(true) => {
                for action in [&mut defaults.write, &mut defaults.destructive] {
                    if *action == ToolAction::Allow {
                        *action = ToolAction::Outbox;
                    }
                }
            }
            Some(false) => {
                let actions = [
                    &mut defaults.read,
                    &mut defaults.write,
                    &mut defaults.destructive,
                ];
                for action in actions.into_iter().chain(self.tools.values_mut()) {
                    if *action == ToolAction::Outbox {
                        *action = ToolAction::Allow;
                    }
                }
            }
            None => {}
        }
        self
    }

    /// Whether any action sends calls to the outbox.
    pub fn uses_outbox(&self) -> bool {
        let defaults = self.defaults;
        [defaults.read, defaults.write, defaults.destructive]
            .into_iter()
            .chain(self.tools.values().copied())
            .any(|action| action == ToolAction::Outbox)
    }
}

#[derive(Debug, Clone, Serialize, FromRow)]
pub struct AgentSession<Sc> {
    pub id: Uuid,
    pub name: String,
    pub client_id: String,
    pub client_name: Option<String>,
    pub origin: Option<String>,
    pub enabled: bool,
    pub read_only: bool,
    /// `None` means every tool.
    pub allowed_tools: Option<Vec<String>>,
    pub scope: Json<Sc>,
    pub use_outbox: bool,
    /// Which tools the session may call and how; `None` for a session
    /// still governed by `allowed_tools` and `use_outbox`.
    pub tool_policy: Option<Json<ToolPolicy>>,
    pub outbox_ttl_minutes: i32,
    /// Calls of this session waiting in the outbox.
    pub outbox_count: i64,
    /// Every call this session made.
    pub call_count: i64,
    pub created_at: DateTime<Utc>,
    pub last_used_at: Option<DateTime<Utc>>,
}

/// What a session may do, read on every MCP request so dashboard changes
/// apply immediately.
#[derive(Debug, Clone, FromRow)]
pub struct Permissions<Sc> {
    pub enabled: bool,
    pub read_only: bool,
    /// `None` means every tool.
    pub allowed_tools: Option<Vec<String>>,
    pub scope: Json<Sc>,
    pub use_outbox: bool,
    /// Which tools the session may call and how. When set, it replaces
    /// `allowed_tools` and `use_outbox`.
    pub tool_policy: Option<Json<ToolPolicy>>,
    pub outbox_ttl_minutes: i32,
}

impl<Sc: Default> Default for Permissions<Sc> {
    fn default() -> Self {
        Self {
            enabled: true,
            read_only: false,
            allowed_tools: None,
            scope: Json(Sc::default()),
            use_outbox: false,
            tool_policy: None,
            outbox_ttl_minutes: 60,
        }
    }
}

impl<Sc> Permissions<Sc> {
    /// How long a write call of this session waits in the outbox.
    pub fn outbox_ttl(&self) -> TimeDelta {
        TimeDelta::minutes(self.outbox_ttl_minutes.into())
    }
}

/// A partial update from `PATCH /api/sessions/:id`; absent fields are left alone.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
#[serde(bound(deserialize = "Sc: serde::de::DeserializeOwned"))]
pub struct SessionPatch<Sc> {
    pub name: Option<String>,
    pub enabled: Option<bool>,
    pub read_only: Option<bool>,
    /// `Some(None)` (JSON `null`) grants every tool.
    #[serde(default, deserialize_with = "present")]
    pub allowed_tools: Option<Option<Vec<String>>>,
    pub scope: Option<Sc>,
    pub use_outbox: Option<bool>,
    /// `Some(None)` (JSON `null`) returns the session to `allowed_tools`
    /// and `use_outbox`.
    #[serde(default, deserialize_with = "present")]
    pub tool_policy: Option<Option<ToolPolicy>>,
    pub outbox_ttl_minutes: Option<i32>,
}

/// Maps a present field to `Some`, so `null` becomes `Some(None)` and only an
/// absent field (via `#[serde(default)]`) stays `None`.
fn present<'de, D, T>(deserializer: D) -> Result<Option<T>, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de>,
{
    T::deserialize(deserializer).map(Some)
}

impl<Sc: Scope> SessionPatch<Sc> {
    /// Normalizes the name and checks the fields only the server can.
    pub fn validate(&mut self) -> AppResult<()> {
        self.name = self.name.as_deref().map(normalize_name).transpose()?;
        if let Some(scope) = &self.scope {
            scope.validate().map_err(AppError::BadRequest)?;
        }
        if let Some(ttl) = self.outbox_ttl_minutes
            && !OUTBOX_TTL_MINUTES.contains(&ttl)
        {
            return Err(AppError::BadRequest(format!(
                "outbox_ttl_minutes must be {} to {}",
                OUTBOX_TTL_MINUTES.start(),
                OUTBOX_TTL_MINUTES.end()
            )));
        }
        Ok(())
    }
}

/// Trims a user-supplied session name and checks it is reasonable.
pub fn normalize_name(name: &str) -> AppResult<String> {
    const MAX_CHARS: usize = 100;
    let name = name.trim();
    if name.is_empty() || name.chars().count() > MAX_CHARS {
        return Err(AppError::BadRequest(format!(
            "name must be 1 to {MAX_CHARS} characters"
        )));
    }
    Ok(name.to_owned())
}

const SELECT_ACTIVE: &str = "
    SELECT s.id, s.name, s.client_id, c.client_name, s.origin, s.enabled, s.read_only,
           s.allowed_tools, s.scope, s.use_outbox, s.tool_policy, s.outbox_ttl_minutes,
           (SELECT count(*) FROM tool_calls t
            WHERE t.agent_session_id = s.id AND t.status = 'queued'
              AND t.outbox_expires_at > now()) AS outbox_count,
           (SELECT count(*) FROM tool_calls t WHERE t.agent_session_id = s.id) AS call_count,
           s.created_at, s.last_used_at
    FROM agent_sessions s
    JOIN oauth_clients c ON c.client_id = s.client_id
    WHERE s.user_id = $1 AND s.revoked_at IS NULL AND ($2::uuid IS NULL OR s.id = $2)
    ORDER BY s.created_at DESC";

/// The user's non-revoked sessions, newest first.
pub async fn list_active<Sc: Scope>(
    db: &PgPool,
    user_id: Uuid,
) -> sqlx::Result<Vec<AgentSession<Sc>>> {
    sqlx::query_as(SELECT_ACTIVE)
        .bind(user_id)
        .bind(None::<Uuid>)
        .fetch_all(db)
        .await
}

/// A non-revoked session owned by `user_id`.
pub async fn find<Sc: Scope>(
    db: &PgPool,
    user_id: Uuid,
    id: Uuid,
) -> sqlx::Result<Option<AgentSession<Sc>>> {
    sqlx::query_as(SELECT_ACTIVE)
        .bind(user_id)
        .bind(id)
        .fetch_optional(db)
        .await
}

/// The permissions of a non-revoked session owned by `user_id`.
pub async fn permissions<Sc: Scope>(
    db: &PgPool,
    user_id: Uuid,
    id: Uuid,
) -> sqlx::Result<Option<Permissions<Sc>>> {
    sqlx::query_as(
        "SELECT enabled, read_only, allowed_tools, scope, use_outbox, tool_policy,
                outbox_ttl_minutes
         FROM agent_sessions WHERE id = $1 AND user_id = $2 AND revoked_at IS NULL",
    )
    .bind(id)
    .bind(user_id)
    .fetch_optional(db)
    .await
}

/// Applies `patch` to a non-revoked session. Returns whether it exists.
pub async fn update<Sc: Scope>(
    db: &PgPool,
    user_id: Uuid,
    id: Uuid,
    patch: &SessionPatch<Sc>,
) -> sqlx::Result<bool> {
    let result = sqlx::query(
        "UPDATE agent_sessions SET
            name = COALESCE($3, name),
            enabled = COALESCE($4, enabled),
            read_only = COALESCE($5, read_only),
            allowed_tools = CASE WHEN $6 THEN $7 ELSE allowed_tools END,
            scope = COALESCE($8, scope),
            use_outbox = COALESCE($9, use_outbox),
            outbox_ttl_minutes = COALESCE($10, outbox_ttl_minutes),
            tool_policy = CASE WHEN $11 THEN $12 ELSE tool_policy END
         WHERE id = $1 AND user_id = $2 AND revoked_at IS NULL",
    )
    .bind(id)
    .bind(user_id)
    .bind(&patch.name)
    .bind(patch.enabled)
    .bind(patch.read_only)
    .bind(patch.allowed_tools.is_some())
    .bind(patch.allowed_tools.as_ref().and_then(Option::as_ref))
    .bind(patch.scope.as_ref().map(Json))
    .bind(patch.use_outbox)
    .bind(patch.outbox_ttl_minutes)
    .bind(patch.tool_policy.is_some())
    .bind(
        patch
            .tool_policy
            .as_ref()
            .and_then(Option::as_ref)
            .map(Json),
    )
    .execute(db)
    .await?;
    Ok(result.rows_affected() == 1)
}

/// Revokes a session and every credential issued to it, and expires its
/// calls waiting in the outbox. Its tool-call log is kept. Returns whether an
/// active session was revoked.
pub async fn revoke(db: &PgPool, user_id: Uuid, id: Uuid) -> sqlx::Result<bool> {
    let mut tx = db.begin().await?;
    let revoked = sqlx::query(
        "UPDATE agent_sessions SET revoked_at = now()
         WHERE id = $1 AND user_id = $2 AND revoked_at IS NULL",
    )
    .bind(id)
    .bind(user_id)
    .execute(&mut *tx)
    .await?
    .rows_affected()
        == 1;
    if revoked {
        for sql in [
            "DELETE FROM oauth_access_tokens WHERE agent_session_id = $1",
            "DELETE FROM oauth_refresh_tokens WHERE agent_session_id = $1",
            "DELETE FROM oauth_codes WHERE agent_session_id = $1",
            "UPDATE tool_calls SET status = 'expired', decided_at = now()
             WHERE agent_session_id = $1 AND status = 'queued'",
            "DELETE FROM outbox_requests o USING tool_calls t
             WHERE t.id = o.tool_call_id AND t.agent_session_id = $1 AND t.status <> 'running'",
        ] {
            sqlx::query(sql).bind(id).execute(&mut *tx).await?;
        }
    }
    tx.commit().await?;
    Ok(revoked)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::service::NoScope;

    #[test]
    fn patch_distinguishes_absent_from_null() {
        let patch: SessionPatch<NoScope> =
            serde_json::from_value(json!({"read_only": false})).unwrap();
        assert_eq!(patch.allowed_tools, None);
        let patch: SessionPatch<NoScope> =
            serde_json::from_value(json!({"allowed_tools": null})).unwrap();
        assert_eq!(patch.allowed_tools, Some(None));
        let patch: SessionPatch<NoScope> =
            serde_json::from_value(json!({"allowed_tools": ["get_note"]})).unwrap();
        assert_eq!(patch.allowed_tools, Some(Some(vec!["get_note".into()])));
        assert!(serde_json::from_value::<SessionPatch<NoScope>>(json!({"bogus": 1})).is_err());
        let patch: SessionPatch<NoScope> =
            serde_json::from_value(json!({"tool_policy": null})).unwrap();
        assert_eq!(patch.tool_policy, Some(None));
        let patch: SessionPatch<NoScope> = serde_json::from_value(json!({
            "tool_policy": {"defaults": {"destructive": "outbox"}, "tools": {"x": "deny"}}
        }))
        .unwrap();
        let policy = patch.tool_policy.unwrap().unwrap();
        assert_eq!(
            policy.action("x", ToolClass::Read),
            (ToolAction::Deny, true)
        );
        assert_eq!(
            policy.action("y", ToolClass::Destructive),
            (ToolAction::Outbox, false)
        );
        assert_eq!(
            policy.action("y", ToolClass::Write),
            (ToolAction::Allow, false)
        );
        assert!(policy.uses_outbox());
        assert!(ToolAction::Deny < ToolAction::Outbox && ToolAction::Outbox < ToolAction::Allow);
    }

    #[test]
    fn the_outbox_choice_adjusts_a_default_policy() {
        let policy = ToolPolicy {
            defaults: KindDefaults {
                read: ToolAction::Allow,
                write: ToolAction::Allow,
                destructive: ToolAction::Outbox,
            },
            tools: [("send".to_owned(), ToolAction::Outbox)].into(),
        };
        assert_eq!(policy.clone().with_outbox_choice(None), policy);
        let outboxed = policy.clone().with_outbox_choice(Some(true));
        assert_eq!(outboxed.defaults.read, ToolAction::Allow);
        assert_eq!(outboxed.defaults.write, ToolAction::Outbox);
        assert_eq!(outboxed.defaults.destructive, ToolAction::Outbox);
        let allowed = policy.with_outbox_choice(Some(false));
        assert_eq!(allowed.defaults.destructive, ToolAction::Allow);
        assert_eq!(allowed.tools["send"], ToolAction::Allow);
        assert!(!allowed.uses_outbox());
    }

    #[test]
    fn patch_validation() {
        let mut patch: SessionPatch<NoScope> =
            serde_json::from_value(json!({"name": "  Claude  ", "outbox_ttl_minutes": 5})).unwrap();
        patch.validate().unwrap();
        assert_eq!(patch.name.as_deref(), Some("Claude"));
        for bad in [json!({"name": " "}), json!({"outbox_ttl_minutes": 0})] {
            let mut patch: SessionPatch<NoScope> = serde_json::from_value(bad).unwrap();
            assert!(patch.validate().is_err());
        }
    }
}
