mod api_access;
mod api_logout;
mod api_rate_limit;
mod audit_denied;
mod clear_site_data;
mod handle_inertia_requests;
mod must_change_password;
mod request_id;

use laravel::http::{Next, middleware};
use laravel::prelude::*;

pub use api_access::{require_api_access, require_audit_access};
pub use api_logout::{authenticate_api_logout, require_api_logout_csrf};
pub use api_rate_limit::require_api_rate_limit;
pub use audit_denied::audit_denied_admin_mutations;
pub use clear_site_data::{CLEAR_SITE_DATA_CACHE, clear_site_data_on_logout};
pub use handle_inertia_requests::HandleInertiaRequests;
pub use must_change_password::{redirect_if_password_change_required, require_password_changed};
pub use request_id::add_request_id;

#[middleware]
pub async fn example_middleware(request: Request, next: Next) -> Response {
    next.run(request).await
}
