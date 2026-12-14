//! `Clear-Site-Data` on the web logout response (backlog section 5).
//!
//! Mirrors h-dashboard exactly: its `POST /logout` route sends
//! `Clear-Site-Data: "cache"` (#2074, pinned by its
//! `LogoutTest::test_logout_clears_the_browser_cache`) — cache only,
//! deliberately not `"cookies"` or `"storage"`. Dropping the
//! browser's HTTP cache is part of the logout contract so cached
//! authenticated pages cannot be served to the next user of a shared
//! machine; session/remember cookies are already invalidated by
//! `auth.logout()`, and no DOM storage holds session data here.
//! Directives are quoted strings per the Clear Site Data spec
//! (unquoted values are invalid and ignored); browsers honour the
//! header only in secure contexts (HTTPS).
//!
//! Mounted only on the web `POST /logout` route. The API logout
//! (`POST /api/v1/logout`) is untouched: the Flutter/native client
//! has no browser site data to clear.

use laravel::http::{Next, middleware};
use laravel::prelude::*;

#[middleware]
pub async fn clear_site_data_on_logout(request: Request, next: Next) -> Response {
    next.run(request).await.with_header("clear-site-data", "\"cache\"")
}
