use laravel::auth::{Authenticate, RedirectIfAuthenticated};
use laravel::prelude::*;
use spatie_permission::{MiddlewareKind, PermissionMiddleware, PermissionRegistrar};

use crate::http::handlers::{admin, auth, welcome};
use crate::models::User;

pub fn routes(route: &mut Router) {
    // Login is guest-only: a signed-in user visiting /login goes to `/`.
    // There is deliberately no /register route — like h-dashboard, where
    // it is commented out, accounts are created only via seeder/admin.
    route.middleware(RedirectIfAuthenticated).group(|route| {
        route.get("/login", auth::show_login);
        route.post("/login", auth::login);
    });

    // `/` is behind `Authenticate`, like h-dashboard, where it lives
    // inside the `auth` group: guests get a 302 to /login. h-dashboard
    // sends a signed-in user on to `/dashboard` (302); there is no
    // dashboard here yet, so a signed-in user sees the Welcome page —
    // the post-login landing — and the redirect is revisited when the
    // dashboard lands.
    route.middleware(Authenticate).group(|route| {
        route.get("/", welcome::show);
        route.post("/logout", auth::logout);
        route.get("/change-password", auth::show_change_password);
        route.post("/change-password", auth::change_password);

        // Admin area: the first section is user management, so it
        // requires `manage_users` — the same grant h-dashboard checks
        // in PHP. Guests are redirected to /login by `Authenticate`;
        // signed-in users without the grant get 403.
        route
            .get("/admin", admin::index)
            .middleware(PermissionMiddleware::<User>::new(
                PermissionRegistrar::default(),
                MiddlewareKind::Permission,
                ["manage_users"],
            ));
    });

    route.fallback(async || laravel::abort(404));
}
