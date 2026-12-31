//! The `/api/v1` ability + permission gate (API-first phase,
//! task 4 of 12).
//!
//! A token ability only ever *attenuates* what its user may do,
//! it never grants anything by itself: a gated route requires
//! BOTH the ability on the current token AND one of the named
//! Spatie permissions on the user, checked fresh on every
//! request — so revoking a permission closes the API to already
//! issued tokens immediately, and a token issued with an ability
//! its user never had (or no longer has) opens nothing.
//!
//! Mount it inside `Authenticate::via::<ApiTokenGuard>()`, after
//! the guard has put the current token in the request context:
//!
//! ```ignore
//! route
//!     .get("/units", units::index)
//!     .middleware(require_api_access(UNITS_READ, &["organization"]));
//! ```
//!
//! The self-scoped routes (me, logout, refresh — tasks 5-6) do
//! not use this gate; they need a valid token, not an ability.

use laravel::auth::Auth;
use laravel::http::{Next, middleware};
use laravel::prelude::*;

use crate::models::User;
use crate::support::api_error::ApiError;
use crate::support::api_tokens::AUDIT_READ;
use crate::support::{api_tokens, authorization};

/// The gate itself: `ability` on the current token AND any
/// one of `permissions` on the authenticated user, the
/// permission checked fresh. Missing either — including no
/// current token at all, which is what the testing
/// `acting_as` bypass leaves behind — fails closed. Ability
/// matching is exact: a wildcard (`*`) ability is not
/// supported in v1 and does not pass, and neither does an
/// unrelated ability.
async fn gate_passes(
    auth: &Auth<User>,
    ability: &'static str,
    permissions: &'static [&'static str],
) -> laravel::Result<bool> {
    let has_ability = api_tokens::current().is_some_and(|current| current.abilities.iter().any(|held| held == ability));
    if !has_ability {
        return Ok(false);
    }

    let Some(user) = auth.user().await? else {
        return Ok(false);
    };

    for permission in permissions {
        if authorization::has_permission(&user, permission).await? {
            return Ok(true);
        }
    }

    Ok(false)
}

/// Require `ability` on the current token AND any one of
/// `permissions` on the authenticated user (see
/// [`gate_passes`]). A refusal is `403 AUTH_FORBIDDEN` in
/// the ADR-2 envelope.
#[middleware]
pub async fn require_api_access(
    auth: Auth<User>,
    request: Request,
    next: Next,
    ability: &'static str,
    permissions: &'static [&'static str],
) -> laravel::Result<Response> {
    if gate_passes(&auth, ability, permissions).await? {
        Ok(next.run(request).await)
    } else {
        Err(ApiError::forbidden().into_error())
    }
}

/// The independent audit-read gate (Records + Audit task 6
/// of 12; audit v1.3 section 8): `audit:read` on the current
/// token AND the fresh `view_audit` permission — the same
/// attenuation-only, fail-closed semantics as
/// [`require_api_access`] (either half alone, and
/// `acting_as` with no current token, refuse), but the
/// refusal carries the audit contract's own code, `403
/// AUDIT_ACCESS_DENIED`, instead of the generic
/// `AUTH_FORBIDDEN` (`contracts/openapi.yaml`
/// `listAuditEvents` / `getAuditEvent`).
#[middleware]
pub async fn require_audit_access(auth: Auth<User>, request: Request, next: Next) -> laravel::Result<Response> {
    if gate_passes(&auth, AUDIT_READ, &["view_audit"]).await? {
        Ok(next.run(request).await)
    } else {
        Err(ApiError::audit_access_denied().into_error())
    }
}
