//! Dual authentication for `POST /api/v1/logout` only
//! (upstream-sync follow-up, h-dashboard #2448): the endpoint
//! accepts the Bearer token as before and, mirroring upstream's
//! Sanctum stateful branch, the web session cookie — closing the
//! server-side session like the web logout does. It is the one
//! v1 route with a session stack (`EncryptCookies` +
//! `StartSession` mounted on it in `src/routes/api.rs`); every
//! other v1 route stays Bearer-only, so no stateful-API-wide
//! cookie fallback exists.
//!
//! Why not `Authenticate::via` with a logout guard: the via
//! guard's user becomes the request's preset user, and
//! `Auth::logout()` then rotates *that* user's remember token.
//! With a Bearer user preset, a combined Bearer+cookie logout
//! would rotate the token account's remember token and never the
//! session account's. Here no preset is installed, `Auth<User>`
//! stays the session guard, and the handler's `auth.logout()`
//! has exact web-logout semantics for the session account. The
//! resolved branch travels in hidden context
//! (`api_tokens::ApiLogoutContext`), the channel the current
//! token already uses.
//!
//! Credential rules, all fail-closed:
//!
//! - An `Authorization` header is presented: the Bearer token is
//!   resolved first (`api_tokens::resolve`, so reuse detection
//!   and its family revocation apply exactly as on every other
//!   v1 route). A presented-but-invalid or malformed Bearer is
//!   the generic 401 `AUTH_UNAUTHENTICATED` — no silent fallback
//!   to the cookie, and the session is NOT closed, because
//!   credential confusion must not act on the other credential.
//! - No `Authorization` header: the session user (session
//!   cookie, or a remember cookie, which the web guard honours
//!   the same way) authenticates. A soft-deleted session user
//!   does not: the session provider does not filter
//!   `deleted_at`, so the check is explicit, like the login
//!   flow's. An invalid/expired/deleted session is never acted
//!   on — 401, session left untouched, no `Clear-Site-Data`.
//! - Both valid (possibly different accounts): the Bearer family
//!   is revoked and the session is closed, so no live credential
//!   of either kind remains.
//! - Neither: the same generic 401 envelope, no header. The
//!   session stack still sets a guest session cookie on the
//!   response; it authenticates nobody.
//!
//! The session branch additionally requires a `Cookie` header.
//! In production `Auth::user()` can only return a user the
//! session/remember cookie carried, so the header check changes
//! nothing there; it exists so the testing `acting_as` bypass
//! (a preset user, no cookies) keeps failing closed with 401
//! instead of being mistaken for a cookie logout, exactly as
//! the token-only logout behaved.
//!
//! CSRF ([`require_api_logout_csrf`]): closing a session is a
//! state-changing cookie request, so whenever a session will be
//! closed — cookie-only and combined alike — the framework's
//! `PreventRequestForgery` runs with its exact web semantics
//! (Sec-Fetch-Site same-origin, else a `_token` field or
//! `X-CSRF-TOKEN` / `X-XSRF-TOKEN` header, 419 on failure). The
//! combined case needs it too: an attacker who can set a Bearer
//! header is not a CSRF vector, but the session-close side
//! effect rides the cookie a cross-site form would send. A
//! Bearer-only request never runs it — the native client sends
//! no cookie, token or Sec-Fetch-Site in production and must not
//! be blocked — and neither does an unauthenticated one, which
//! already answered 401 above.
//!
//! Contract position: the shared contracts (unchanged since
//! 2026-12-14, f4a3254) document only Bearer logout
//! (identity-authentication-and-sessions v0.8), with no cookie
//! branch and no Clear-Site-Data — a recorded gap; the behavior
//! follows upstream #2448, keeping our `200 {message}` shape on
//! both branches where upstream answers 204.

use laravel::auth::Auth;
use laravel::http::middleware::{PreventRequestForgery, TokenMismatch};
use laravel::http::{Next, middleware};
use laravel::prelude::*;

use crate::models::User;
use crate::support::api_error::ApiError;
use crate::support::api_tokens::{self, ApiLogoutContext};

/// Resolve the logout credentials and record the branch in
/// hidden context for the CSRF check, the rate limit and the
/// handler. Runs after `EncryptCookies` + `StartSession` (the
/// session guard needs both) and before
/// [`require_api_logout_csrf`], so an invalid Bearer answers 401
/// and a cookie logout without CSRF proof answers 419, in that
/// order, with neither credential acted on.
#[middleware]
pub async fn authenticate_api_logout(auth: Auth<User>, request: Request, next: Next) -> laravel::Result<Response> {
    // A presented Authorization header is judged first and
    // alone: malformed (wrong scheme, empty token) is as invalid
    // as an unknown/expired/revoked Bearer, and none of them
    // fall back to the cookie.
    let mut token_user_id = None;
    if request.header("authorization").is_some() {
        let Some(plain_text_token) = request.bearer_token() else {
            return Err(ApiError::unauthenticated().into_error());
        };
        let Some(resolved) = api_tokens::resolve(plain_text_token).await? else {
            return Err(ApiError::unauthenticated().into_error());
        };
        api_tokens::set_current(&resolved.current);
        token_user_id = Some(resolved.user.id);
    }

    // The session half: only when cookies actually arrived (see
    // the module doc on `acting_as`), and only a live account —
    // a soft-deleted session user is an invalid session, left
    // untouched rather than closed.
    let mut session_user_id = None;
    if request.header("cookie").is_some()
        && let Some(session_user) = auth.user().await?
        && session_user.deleted_at.is_none()
    {
        session_user_id = Some(session_user.id);
    }

    if token_user_id.is_none() && session_user_id.is_none() {
        return Err(ApiError::unauthenticated().into_error());
    }

    api_tokens::set_logout_context(&ApiLogoutContext {
        token_user_id,
        session_user_id,
    });

    Ok(next.run(request).await)
}

/// CSRF protection for the session-closing half of the logout:
/// delegates to the framework `PreventRequestForgery` exactly
/// when [`authenticate_api_logout`] recorded a session to close
/// (cookie-only and combined), and passes Bearer-only requests
/// through untouched. A 419 here means nothing was revoked and
/// the session is still alive.
///
/// Since laravel-rust 0.3 the framework raises a 403
/// `TokenMismatch` (with an `X-CSRF-Error` header) instead of
/// 419. The published v1 contract pins 419
/// `CSRF_TOKEN_MISMATCH` for this branch, so the framework
/// error is translated here — at the one place it can arise
/// under `/api/v1` — and the envelope, status and OpenAPI stay
/// exactly as before. Web (non-API) CSRF failures keep the
/// framework's new 403.
#[middleware]
pub async fn require_api_logout_csrf(request: Request, next: Next) -> laravel::Result<Response> {
    let closes_session = api_tokens::logout_context().is_some_and(|context| context.session_user_id.is_some());
    if closes_session {
        match PreventRequestForgery::new().handle(request, next).await {
            Err(error) if error.is::<TokenMismatch>() => Err(ApiError::csrf_token_mismatch().into_error()),
            result => result,
        }
    } else {
        Ok(next.run(request).await)
    }
}
