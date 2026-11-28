//! Permission decisions over a session's settings. Free of I/O so every rule
//! is unit tested.

use std::fmt;

use super::tools::{Kind, Tool};
use crate::{
    service::Service,
    sessions::{Permissions, ToolAction, ToolClass},
    state::Features,
};

/// Why a call may not run. Displays as the message the agent receives.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Denial {
    Disabled,
    NotAllowed(String),
    /// The session is read-only; the field names the upstream service.
    ReadOnly(&'static str),
    /// The service refused the call, with what to tell the agent.
    Service(String),
}

impl fmt::Display for Denial {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Disabled => f.write_str("This connection is disabled in the dashboard."),
            Self::NotAllowed(tool) => write!(
                f,
                "The user has not allowed this connection to use {tool}. They can change that \
                 in the dashboard."
            ),
            Self::ReadOnly(service) => write!(
                f,
                "This connection is read-only, so it cannot change anything in {service}. The \
                 user can allow write tools in the dashboard."
            ),
            Self::Service(message) => f.write_str(message),
        }
    }
}

/// What becomes of a call.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Decision {
    Run,
    /// The call waits in the user's outbox for approval.
    Outbox,
    Deny(Denial),
}

impl Decision {
    pub fn is_denied(&self) -> bool {
        matches!(self, Self::Deny(_))
    }
}

/// Where a session's action for a tool comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Source {
    /// The session's policy names the tool.
    Tool,
    /// The session's policy sets it for the tool's class.
    Class,
    /// The session's `allowed_tools` and `use_outbox`.
    Legacy,
    /// The session is read-only and the tool writes.
    ReadOnly,
    /// The session is disabled.
    Disabled,
    /// Built-in tools are always available to enabled sessions.
    Builtin,
}

impl<S: Service> Tool<S> {
    /// What the tool does, as permissions tell tools apart.
    pub fn class(&self) -> ToolClass {
        match (self.kind, self.destructive) {
            (Kind::Read, _) => ToolClass::Read,
            (Kind::Write, false) => ToolClass::Write,
            (Kind::Write, true) => ToolClass::Destructive,
        }
    }
}

/// The session's action for `tool` and where it comes from, before the
/// service has its say: the session's policy if it has one (and otherwise
/// `allowed_tools` and `use_outbox`), capped by `read_only` and `enabled`.
/// `Outbox` stays `Outbox` even when the server has no outbox;
/// [`default_decision`] decides what that means.
pub fn session_action<S: Service>(
    session: &Permissions<S::Scope>,
    tool: &Tool<S>,
) -> (ToolAction, Source) {
    if !session.enabled {
        return (ToolAction::Deny, Source::Disabled);
    }
    if tool.is_builtin() {
        return (ToolAction::Allow, Source::Builtin);
    }
    if tool.kind == Kind::Write && session.read_only {
        return (ToolAction::Deny, Source::ReadOnly);
    }
    match &session.tool_policy {
        Some(policy) => match policy.action(&tool.name, tool.class()) {
            (action, true) => (action, Source::Tool),
            (action, false) => (action, Source::Class),
        },
        None => {
            let allowed = session
                .allowed_tools
                .as_ref()
                .is_none_or(|allowed| allowed.iter().any(|name| *name == tool.name));
            let action = match (allowed, tool.kind == Kind::Write && session.use_outbox) {
                (false, _) => ToolAction::Deny,
                (true, true) => ToolAction::Outbox,
                (true, false) => ToolAction::Allow,
            };
            (action, Source::Legacy)
        }
    }
}

/// What becomes of a call of `tool`, judging by the session alone, before
/// [`Service::decide`] has its say. `tools/list` shows the tools that are
/// not denied (unless the service lists otherwise).
///
/// A session's `use_outbox` only takes effect when the server has an
/// outbox; a policy that sends a tool to the outbox of a server without one
/// denies it, since the user asked to approve its calls.
pub fn default_decision<S: Service>(
    features: Features,
    session: &Permissions<S::Scope>,
    tool: &Tool<S>,
    service: &'static str,
) -> Decision {
    let (action, source) = session_action(session, tool);
    match (action, source) {
        (ToolAction::Allow, _) => Decision::Run,
        (ToolAction::Outbox, Source::Legacy) if !features.outbox => Decision::Run,
        (ToolAction::Outbox, _) if features.outbox => Decision::Outbox,
        (ToolAction::Outbox, _) => Decision::Deny(Denial::NotAllowed(tool.name.to_string())),
        (ToolAction::Deny, Source::Disabled) => Decision::Deny(Denial::Disabled),
        (ToolAction::Deny, Source::ReadOnly) => Decision::Deny(Denial::ReadOnly(service)),
        (ToolAction::Deny, _) => Decision::Deny(Denial::NotAllowed(tool.name.to_string())),
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use sqlx::types::Json;

    use super::*;
    use crate::{
        mcp::tools::Registry,
        sessions::{KindDefaults, ToolPolicy},
        testing::{TestService, test_tools},
    };

    const OUTBOX: Features = Features {
        outbox: true,
        push: false,
    };
    const NO_OUTBOX: Features = Features {
        outbox: false,
        push: false,
    };

    fn registry() -> Registry<TestService> {
        Registry::new(test_tools(), true)
    }

    fn session() -> Permissions<<TestService as Service>::Scope> {
        Permissions::default()
    }

    fn decide(
        features: Features,
        session: &Permissions<<TestService as Service>::Scope>,
        tool: &Tool<TestService>,
    ) -> Decision {
        default_decision(features, session, tool, "Notes")
    }

    #[test]
    fn legacy_sessions() {
        let registry = registry();
        let read = registry.find("get_note").unwrap();
        let write = registry.find("create_note").unwrap();
        let waiting = registry.find("check_outbox").unwrap();
        let withdraw = registry.find("discard_outbox").unwrap();
        let run = |session: &Permissions<_>, tool| decide(OUTBOX, session, tool);
        assert_eq!(run(&session(), write), Decision::Run);
        assert_eq!(run(&session(), waiting), Decision::Run);
        assert_eq!(run(&session(), withdraw), Decision::Run);

        let disabled = Permissions {
            enabled: false,
            use_outbox: true,
            ..session()
        };
        for tool in [read, write, waiting, withdraw] {
            assert_eq!(run(&disabled, tool), Decision::Deny(Denial::Disabled));
        }

        let read_only = Permissions {
            read_only: true,
            use_outbox: true,
            ..session()
        };
        assert_eq!(run(&read_only, read), Decision::Run);
        assert_eq!(
            run(&read_only, write),
            Decision::Deny(Denial::ReadOnly("Notes"))
        );
        assert!(
            Denial::ReadOnly("Notes")
                .to_string()
                .contains("change anything in Notes")
        );
        assert_eq!(run(&read_only, waiting), Decision::Run);
        assert_eq!(run(&read_only, withdraw), Decision::Run);

        let restricted = Permissions {
            allowed_tools: Some(vec!["create_note".into()]),
            ..session()
        };
        assert_eq!(run(&restricted, write), Decision::Run);
        assert_eq!(run(&restricted, waiting), Decision::Run);
        assert_eq!(
            run(&restricted, read),
            Decision::Deny(Denial::NotAllowed("get_note".into()))
        );
    }

    #[test]
    fn the_legacy_outbox_applies_to_write_tools_when_enabled() {
        let registry = registry();
        let outboxed = Permissions {
            use_outbox: true,
            ..session()
        };
        let write = registry.find("delete_note").unwrap();
        let read = registry.find("get_note").unwrap();
        let discard = registry.find("discard_outbox").unwrap();
        assert_eq!(decide(OUTBOX, &outboxed, write), Decision::Outbox);
        assert_eq!(decide(OUTBOX, &outboxed, read), Decision::Run);
        assert_eq!(decide(OUTBOX, &outboxed, discard), Decision::Run);
        assert_eq!(decide(NO_OUTBOX, &outboxed, write), Decision::Run);
        assert_eq!(decide(OUTBOX, &session(), write), Decision::Run);
    }

    #[test]
    fn policies_set_actions_per_class_and_per_tool() {
        let registry = registry();
        let read = registry.find("get_note").unwrap();
        let write = registry.find("create_note").unwrap();
        let destructive = registry.find("delete_note").unwrap();
        assert_eq!(read.class(), ToolClass::Read);
        assert_eq!(write.class(), ToolClass::Write);
        assert_eq!(destructive.class(), ToolClass::Destructive);

        let policy = ToolPolicy {
            defaults: KindDefaults {
                read: ToolAction::Allow,
                write: ToolAction::Outbox,
                destructive: ToolAction::Deny,
            },
            tools: BTreeMap::from([("create_note".to_owned(), ToolAction::Allow)]),
        };
        let session = Permissions {
            tool_policy: Some(Json(policy)),
            // Ignored once a policy is set.
            allowed_tools: Some(vec![]),
            use_outbox: true,
            ..session()
        };
        assert_eq!(decide(OUTBOX, &session, read), Decision::Run);
        assert_eq!(session_action(&session, read).1, Source::Class);
        assert_eq!(decide(OUTBOX, &session, write), Decision::Run);
        assert_eq!(session_action(&session, write).1, Source::Tool);
        assert_eq!(
            decide(OUTBOX, &session, destructive),
            Decision::Deny(Denial::NotAllowed("delete_note".into()))
        );

        // A class sent to the outbox of a server without one is denied:
        // the user asked to approve its calls.
        let mut outboxed = session.clone();
        outboxed.tool_policy = Some(Json(ToolPolicy {
            defaults: KindDefaults {
                write: ToolAction::Outbox,
                destructive: ToolAction::Outbox,
                ..KindDefaults::default()
            },
            ..ToolPolicy::default()
        }));
        assert_eq!(decide(OUTBOX, &outboxed, destructive), Decision::Outbox);
        assert!(decide(NO_OUTBOX, &outboxed, destructive).is_denied());

        // Read-only and disabled cap any policy.
        let capped = Permissions {
            read_only: true,
            ..outboxed.clone()
        };
        assert_eq!(
            decide(OUTBOX, &capped, write),
            Decision::Deny(Denial::ReadOnly("Notes"))
        );
        assert_eq!(decide(OUTBOX, &capped, read), Decision::Run);
        let disabled = Permissions {
            enabled: false,
            ..outboxed
        };
        assert_eq!(
            decide(OUTBOX, &disabled, read),
            Decision::Deny(Denial::Disabled)
        );
    }
}
