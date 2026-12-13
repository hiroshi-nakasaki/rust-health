mod api_access;
mod api_rate_limit;
mod handle_inertia_requests;

use laravel::http::{Next, middleware};
use laravel::prelude::*;

pub use api_access::require_api_access;
pub use api_rate_limit::require_api_rate_limit;
pub use handle_inertia_requests::HandleInertiaRequests;

#[middleware]
pub async fn example_middleware(request: Request, next: Next) -> Response {
    next.run(request).await
}
