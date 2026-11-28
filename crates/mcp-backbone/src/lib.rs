#![doc = include_str!("../README.md")]

pub mod api;
mod app;
pub mod auth;
pub mod config;
pub mod crypto;
pub mod error;
pub mod links;
pub mod mcp;
pub mod migrate;
pub mod net;
pub mod oauth;
#[cfg(feature = "push")]
pub mod push;
pub mod service;
pub mod sessions;
pub mod state;
#[cfg(any(test, feature = "testing"))]
pub mod testing;
pub mod upstream;
pub mod web;

pub use app::{App, router, start_background};
pub use config::Config;
pub use error::{AppError, AppResult};
pub use mcp::{
    Decision, Definition, Denial, Effect, NoArgs, Output, RawRequest, Stop, Targets, Tool,
};
pub use service::{
    Access, AccountRequest, CallContext, Failure, Info, Linked, ListContext, Listed, NoScope,
    Refusal, Scope, Service,
};
pub use sessions::{KindDefaults, ToolAction, ToolClass, ToolPolicy};
pub use state::{AppState, Core};
pub use upstream::CallError;

// Re-exported for services' convenience and for `service_migrator!`.
pub use axum;
pub use rmcp;
pub use schemars;
pub use sqlx;
