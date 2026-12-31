//! The `X-Request-Id` correlation middleware (Records +
//! Audit task 4 of 12; audit contract v1.3 AUD-07).
//!
//! Registered once, as the outermost global middleware in
//! `src/app.rs` (`middleware.prepend`), so the same mechanism
//! covers web routes and `/api/v1/*` alike and wraps every
//! inner layer: the web/api groups (session, CSRF), the token
//! guard, the general rate limit, the must-change middleware
//! and the ability gates — whose relative order is unchanged
//! — plus the health/readiness routes and the unknown-route
//! fallbacks. Because the header is attached to whatever
//! response comes back from inside, error responses carry it
//! too (API 401/403/404/422/429, web guest 302/403/404, CSRF
//! 419, health 503), with no change to any body: the id is in
//! the header only, never in the ADR-2 error envelope.
//!
//! A client-supplied `X-Request-Id` is preserved exactly
//! only when it is the single header value and passes the
//! shared format rule in `support::request_id`; anything
//! else is replaced with a fresh generated UUID v4 and never
//! reflected. The decided id is placed in the hidden
//! per-request context before the request proceeds, so the
//! audit writer records it on every event of this request
//! (since task 5 that is every production audit row: auth
//! listeners, user/role service, DENIED events).
//!
//! Correlation only: the id never influences authentication,
//! idempotency or rate limiting, and it is not logged here.

use laravel::http::{Next, middleware};
use laravel::prelude::*;

use crate::support::request_id::{self, HEADER_NAME};

#[middleware]
pub async fn add_request_id(request: Request, next: Next) -> Response {
    let values: Vec<Option<String>> = request
        .headers()
        .get_all(HEADER_NAME)
        .iter()
        .map(|value| value.to_str().ok().map(str::to_string))
        .collect();
    let id = request_id::resolve(values.iter().map(|value| value.as_deref()));
    request_id::set_current(&id);

    next.run(request).await.with_header(HEADER_NAME, id.as_str())
}
