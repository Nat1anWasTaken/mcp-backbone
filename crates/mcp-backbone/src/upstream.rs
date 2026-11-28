//! Calling the user's upstream account outside a tool call, e.g. for a
//! dashboard endpoint, with what tool calls get: a rejected credential is
//! renewed once if the service can, and the link's health is recorded.
//!
//! Unlike tool calls (which run again only when they are not
//! [`Effect::Additive`](crate::Effect::Additive)), [`AppState::call`] always
//! runs `op` again after a renewal: the caller chooses what `op` does, so
//! it must be safe to repeat (e.g. a read).

use std::{fmt, future::Future};

use axum::http::StatusCode;
use uuid::Uuid;

use crate::{
    error::AppError,
    links::LinkStore,
    service::{Access, AccountRequest, Failure, Service},
    state::{AppState, Core},
};

/// Why [`AppState::call`] has no result.
#[derive(Debug)]
pub enum CallError<E> {
    /// The user has not linked an account.
    NotLinked,
    /// The upstream service no longer accepts the stored credential.
    NeedsRelink,
    /// The upstream service failed; the link is flagged if it rejected the
    /// credential.
    Upstream(E),
    /// The account can't be reached right now and the link is left as it
    /// is: renewing a rejected credential failed for now, or the service
    /// said so with [`Access::Unavailable`]. With what to tell the user;
    /// `503 unavailable` as an [`AppError`].
    Unavailable(String),
    Internal(anyhow::Error),
}

impl<E: fmt::Display> From<CallError<E>> for AppError {
    fn from(err: CallError<E>) -> Self {
        match err {
            CallError::NotLinked => {
                AppError::coded(StatusCode::CONFLICT, "not_linked", "No account is linked.")
            }
            CallError::NeedsRelink => AppError::coded(
                StatusCode::CONFLICT,
                "needs_relink",
                "The upstream service no longer accepts your sign-in. Sign in again.",
            ),
            CallError::Upstream(err) => AppError::Upstream(err.to_string()),
            CallError::Unavailable(message) => {
                AppError::coded(StatusCode::SERVICE_UNAVAILABLE, "unavailable", message)
            }
            CallError::Internal(err) => AppError::Internal(err),
        }
    }
}

impl<S: Service> AppState<S> {
    /// Runs `op` with `user_id`'s account. When the upstream service rejects
    /// the credential and the service can renew it, `op` runs once more
    /// with the renewed one, so `op` must be safe to repeat. When renewing
    /// fails for now, the call ends with [`CallError::Unavailable`]; only a
    /// credential that is gone, or rejected again after a renewal, flags
    /// the link `needs_relink`.
    pub async fn call<T, F, Fut>(&self, user_id: Uuid, op: F) -> Result<T, CallError<S::Error>>
    where
        F: Fn(S::Account) -> Fut,
        Fut: Future<Output = Result<T, S::Error>>,
    {
        self.call_with(AccountRequest::user(user_id), op).await
    }

    /// Like [`Self::call`], with the account [`Service::account_for`] picks
    /// to act on `target`, e.g. one of several the user linked.
    pub async fn call_for<T, F, Fut>(
        &self,
        user_id: Uuid,
        target: &S::Target,
        op: F,
    ) -> Result<T, CallError<S::Error>>
    where
        F: Fn(S::Account) -> Fut,
        Fut: Future<Output = Result<T, S::Error>>,
    {
        self.call_with(AccountRequest::target(user_id, target), op)
            .await
    }

    async fn call_with<T, F, Fut>(
        &self,
        wanted: AccountRequest<'_, S>,
        op: F,
    ) -> Result<T, CallError<S::Error>>
    where
        F: Fn(S::Account) -> Fut,
        Fut: Future<Output = Result<T, S::Error>>,
    {
        let service = &self.service;
        let user_id = wanted.user_id;
        let linked = match service.account_for(self, wanted).await {
            Ok(Access::Ready(linked)) => linked,
            Ok(Access::NotLinked) => return Err(CallError::NotLinked),
            Ok(Access::NeedsRelink) => return Err(CallError::NeedsRelink),
            Ok(Access::Unavailable(message)) => {
                tracing::warn!(%user_id, %message, "the account is unavailable");
                return Err(CallError::Unavailable(message));
            }
            Err(err) => return Err(CallError::Internal(err)),
        };
        let link = linked.link;
        let mut token_hash = linked.token_hash;
        let mut outcome = op(linked.account).await;
        if let Err(err) = &outcome
            && service.classify(err) == Failure::Unauthorized
            && service.can_refresh()
        {
            let renewed = service
                .refresh_link(self, user_id, link.as_deref(), token_hash.as_deref())
                .await;
            match renewed {
                Ok(Some(fresh)) => {
                    token_hash = fresh.token_hash;
                    outcome = op(fresh.account).await;
                }
                Ok(None) => {}
                Err(err) => {
                    tracing::error!(%user_id, error = ?err, "renewing the credential");
                    let message = format!(
                        "Couldn't renew your sign-in with {} just now; try again shortly.",
                        self.info.name
                    );
                    return Err(CallError::Unavailable(message));
                }
            }
        }
        match outcome {
            Ok(value) => {
                mark_ok(self, user_id, link.as_deref(), token_hash.as_deref()).await;
                Ok(value)
            }
            Err(err) => {
                if service.classify(&err) == Failure::Unauthorized {
                    mark_rejected(self, user_id, link.as_deref(), token_hash.as_deref()).await;
                }
                Err(CallError::Upstream(err))
            }
        }
    }
}

/// Records that the credential hashed `token_hash` of the user's link
/// `link` just worked.
pub(crate) async fn mark_ok(
    core: &Core,
    user_id: Uuid,
    link: Option<&str>,
    token_hash: Option<&str>,
) {
    let store = LinkStore::new(core);
    if let Some(hash) = token_hash
        && let Err(err) = store
            .keyed(link.unwrap_or_default())
            .mark_ok(user_id, hash)
            .await
    {
        tracing::warn!(%user_id, error = ?err, "recording a working credential");
    }
}

/// Flags the user's link `link` `needs_relink` after the upstream service
/// rejected the credential hashed `token_hash`.
pub(crate) async fn mark_rejected(
    core: &Core,
    user_id: Uuid,
    link: Option<&str>,
    token_hash: Option<&str>,
) {
    let Some(hash) = token_hash else {
        return;
    };
    let reason = format!("{} rejected the credential.", core.info.name);
    let store = LinkStore::new(core);
    match store
        .keyed(link.unwrap_or_default())
        .mark_invalid(user_id, hash, &reason)
        .await
    {
        Ok(true) => tracing::info!(%user_id, link, "credential rejected; needs re-link"),
        Ok(false) => {}
        Err(err) => tracing::warn!(%user_id, error = ?err, "flagging a link invalid"),
    }
}
