//! Permission decisions over a session's settings. Free of I/O so every rule
//! is unit tested.

use std::fmt;

use super::tools::{Action, Kind, Tool};
use crate::{service::Service, sessions::Permissions};

/// Why a call may not run. Displays as the message the agent receives.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Denial {
    Disabled,
    NotAllowed(&'static str),
    /// The session is read-only; the field names the upstream service.
    ReadOnly(&'static str),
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
        }
    }
}

/// Whether the session may call the tool at all, judging by the session
/// alone. `tools/list` shows exactly the tools that pass.
pub fn check_tool<S: Service>(
    session: &Permissions<S::Scope>,
    tool: &Tool<S>,
    service: &'static str,
) -> Result<(), Denial> {
    if !session.enabled {
        return Err(Denial::Disabled);
    }
    match tool.action {
        // Always available, so calls queued before the user changed the
        // settings can still be checked on or withdrawn.
        Action::CheckOutbox | Action::DiscardOutbox => Ok(()),
        Action::Service(_) => {
            let allowed = session
                .allowed_tools
                .as_ref()
                .is_none_or(|allowed| allowed.iter().any(|name| name == tool.name));
            if !allowed {
                Err(Denial::NotAllowed(tool.name))
            } else if tool.kind == Kind::Write && session.read_only {
                Err(Denial::ReadOnly(service))
            } else {
                Ok(())
            }
        }
    }
}

/// Whether the call goes to the user's outbox instead of running.
pub fn goes_to_outbox<S: Service>(
    outbox_enabled: bool,
    session: &Permissions<S::Scope>,
    tool: &Tool<S>,
) -> bool {
    outbox_enabled && !tool.is_builtin() && tool.kind == Kind::Write && session.use_outbox
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        mcp::tools::Registry,
        testing::{TestService, test_tools},
    };

    fn registry() -> Registry<TestService> {
        Registry::new(test_tools(), true)
    }

    fn session() -> Permissions<<TestService as Service>::Scope> {
        Permissions::default()
    }

    #[test]
    fn tool_checks() {
        let registry = registry();
        let read = registry.find("get_note").unwrap();
        let write = registry.find("create_note").unwrap();
        let waiting = registry.find("check_outbox").unwrap();
        let withdraw = registry.find("discard_outbox").unwrap();
        let check = |session: &Permissions<_>, tool| check_tool(session, tool, "Notes");
        assert_eq!(check(&session(), write), Ok(()));
        assert_eq!(check(&session(), waiting), Ok(()));
        assert_eq!(check(&session(), withdraw), Ok(()));

        let disabled = Permissions {
            enabled: false,
            use_outbox: true,
            ..session()
        };
        for tool in [read, write, waiting, withdraw] {
            assert_eq!(check(&disabled, tool), Err(Denial::Disabled));
        }

        let read_only = Permissions {
            read_only: true,
            use_outbox: true,
            ..session()
        };
        assert_eq!(check(&read_only, read), Ok(()));
        assert_eq!(check(&read_only, write), Err(Denial::ReadOnly("Notes")));
        assert!(
            Denial::ReadOnly("Notes")
                .to_string()
                .contains("change anything in Notes")
        );
        assert_eq!(check(&read_only, waiting), Ok(()));
        assert_eq!(check(&read_only, withdraw), Ok(()));

        let restricted = Permissions {
            allowed_tools: Some(vec!["create_note".into()]),
            ..session()
        };
        assert_eq!(check(&restricted, write), Ok(()));
        assert_eq!(check(&restricted, waiting), Ok(()));
        assert_eq!(
            check(&restricted, read),
            Err(Denial::NotAllowed("get_note"))
        );
    }

    #[test]
    fn the_outbox_applies_to_write_tools_when_enabled() {
        let registry = registry();
        let outboxed = Permissions {
            use_outbox: true,
            ..session()
        };
        let write = registry.find("delete_note").unwrap();
        let read = registry.find("get_note").unwrap();
        let discard = registry.find("discard_outbox").unwrap();
        assert!(goes_to_outbox(true, &outboxed, write));
        assert!(!goes_to_outbox(true, &outboxed, read));
        assert!(!goes_to_outbox(true, &outboxed, discard));
        assert!(!goes_to_outbox(false, &outboxed, write));
        assert!(!goes_to_outbox(true, &session(), write));
    }
}
