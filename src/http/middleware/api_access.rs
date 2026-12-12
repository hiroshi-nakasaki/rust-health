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
use crate::support::{api_tokens, authorization};

/// Require `ability` on the current token AND any one of
/// `permissions` on the authenticated user. Missing either —
/// including no current token at all, which is what the testing
/// `acting_as` bypass leaves behind — is `403 AUTH_FORBIDDEN`
/// in the ADR-2 envelope, fail-closed. Ability matching is
/// exact: a wildcard (`*`) ability is not supported in v1 and
/// does not pass, and neither does an unrelated ability.
#[middleware]
pub async fn require_api_access(
    auth: Auth<User>,
    request: Request,
    next: Next,
    ability: &'static str,
    permissions: &'static [&'static str],
) -> laravel::Result<Response> {
    let has_ability = api_tokens::current().is_some_and(|current| current.abilities.iter().any(|held| held == ability));
    if !has_ability {
        return Err(ApiError::forbidden().into_error());
    }

    let Some(user) = auth.user().await? else {
        return Err(ApiError::forbidden().into_error());
    };

    for permission in permissions {
        if authorization::has_permission(&user, permission).await? {
            return Ok(next.run(request).await);
        }
    }

    Err(ApiError::forbidden().into_error())
}
