//! Placeholder admin landing page.
//!
//! The first admin section (user management) lives behind `manage_users`;
//! real pages are added in later phases. This route exists so the
//! permission middleware has a real, exercised route.

/// The admin area. Reached only by signed-in users holding `manage_users`
/// (see `crate::routes::web`).
pub async fn index() -> &'static str {
    "مدیریت سیستم"
}
