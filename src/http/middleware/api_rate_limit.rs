//! The general `/api/v1` rate limit (API-first phase, task 7
//! of 12): 60 requests a minute per user on the authenticated
//! v1 routes.
//!
//! Mount it inside `Authenticate::via::<ApiTokenGuard>()` and
//! before the ability gate (`require_api_access`, task 4), so
//! the order is auth -> rate limit -> ability: an authenticated
//! request counts even when the gate then refuses it with 403,
//! while a request with no (or an invalid) token never reaches
//! here and stays the generic 401, never a 429. The public
//! routes sit outside the guard group and are exempt: login has
//! its own 5-a-minute throttle (task 5) and health is for
//! monitoring.
//!
//! The counter is keyed by user id, not by token or IP, so all
//! of a user's devices and tokens share one budget. It is the
//! framework's token bucket (`rate_limit::attempt`): a burst of
//! 60 is allowed, then capacity returns steadily (one request
//! a second), and the 61st request in the window is refused
//! with `429 RATE_LIMITED` in the ADR-2 envelope plus
//! `Retry-After` and `X-RateLimit-*` headers. Allowed responses
//! carry `X-RateLimit-Limit` / `X-RateLimit-Remaining` too.
//!
//! A request with no current token — the testing `acting_as`
//! bypass, which skips the guard — is not counted and passes
//! through untouched, so the gate and the self-scoped handlers
//! keep failing closed on it (403 / 401) exactly as before.
//! The framework's `Throttle` middleware cannot express that:
//! it keys by the authenticated user however they authenticated,
//! so it would count (and eventually 429) token-less requests.
//!
//! The one exception is `POST /api/v1/logout` (h-dashboard
//! #2448): its cookie branch has no token, so the dual-auth
//! middleware records an `ApiLogoutContext` and this middleware
//! keys the same 60-a-minute budget on it (Bearer user first,
//! else the session user) — a cookie logout counts against the
//! same per-user budget instead of escaping it, and a Bearer
//! logout counts exactly as before. No other route sets that
//! context, so nothing else changes.

use laravel::auth::Auth;
use laravel::http::{Next, middleware};
use laravel::prelude::*;
use laravel::rate_limit::{self, Limit};

use crate::models::User;
use crate::support::api_tokens;

/// The general v1 budget: 60 authenticated requests a minute
/// per user, across every authenticated v1 route.
pub const API_V1_LIMIT_PER_MINUTE: u32 = 60;

#[middleware]
pub async fn require_api_rate_limit(auth: Auth<User>, request: Request, next: Next) -> laravel::Result<Response> {
    // Logout (h-dashboard #2448) keys on its recorded branch:
    // the Bearer user, else the session user, so the cookie
    // branch shares this budget. Everywhere else the current
    // token decides, and no token (the `acting_as` bypass)
    // passes through uncounted, as before.
    let user_id = match api_tokens::logout_context() {
        Some(context) => context.rate_limit_user_id(),
        None if api_tokens::current().is_some() => auth.user().await?.map(|user| user.id),
        None => None,
    };
    let Some(user_id) = user_id else {
        return Ok(next.run(request).await);
    };

    let key = format!("api-v1:user:{user_id}");
    let quota = match rate_limit::attempt(&key, Limit::per_minute(API_V1_LIMIT_PER_MINUTE)).await? {
        Ok(quota) => quota,
        // `TooManyAttempts` renders 429 with `Retry-After` and
        // `X-RateLimit-*`; the ADR-2 rewrite in
        // `support::api_error::respond` turns the body into the
        // `RATE_LIMITED` envelope and keeps those headers.
        Err(too_many) => return Err(too_many.into()),
    };

    Ok(next
        .run(request)
        .await
        .with_header("x-ratelimit-limit", quota.limit().to_string())
        .with_header("x-ratelimit-remaining", quota.remaining().to_string()))
}
