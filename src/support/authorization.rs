//! Role/permission checks for the signed-in [`User`], backed by
//! `spatie-laravel-permission` (the Rust port of h-dashboard's
//! `spatie/laravel-permission`).
//!
//! The guard is `web`, like h-dashboard, and the subject's morph name is
//! PHP's `App\Models\User`, so grants written here are readable by the PHP
//! app (and vice versa) when the two share a database. A [`Subject`]
//! never authenticates anyone: handlers get the user from the session
//! guard first and only then build the subject from that user.
//!
//! Unknown permissions deny: [`has_permission`] returns `false` (never an
//! error) for a permission name that has no row, so a typo or a removed
//! permission fails closed instead of crashing the request. Database
//! failures still error — they are never turned into a denial or a grant.

use spatie_permission::{PermissionRegistrar, Subject};

use crate::models::User;

/// The authorization namespace, matching h-dashboard's Spatie guard.
pub const GUARD: &str = "web";

/// The morph name stored in `model_has_roles` / `model_has_permissions`,
/// matching PHP's `App\Models\User` class name exactly.
pub const USER_MORPH: &str = "App\\Models\\User";

/// Build the permission subject for an authenticated user.
///
/// Uses the `morph` set on [`User`], so this stays in sync with what the
/// registrar stores in the pivot tables.
pub fn subject_for(user: &User) -> Subject {
    Subject::for_model(user, GUARD)
}

/// Fail-closed permission check: `true` only when the user holds the
/// permission directly or through a role.
///
/// An unknown permission name returns `false`; use
/// [`PermissionRegistrar`] directly when the caller needs the
/// does-not-exist error instead.
pub async fn has_permission(user: &User, permission: &str) -> laravel::Result<bool> {
    let registrar = laravel::resolve::<PermissionRegistrar>().await?;
    registrar.for_model(user)?.check_permission_to(permission).await
}

/// Fail-closed role check: unknown role names return `false`.
pub async fn has_role(user: &User, role: &str) -> laravel::Result<bool> {
    let registrar = laravel::resolve::<PermissionRegistrar>().await?;
    registrar.for_model(user)?.has_role(role).await
}
