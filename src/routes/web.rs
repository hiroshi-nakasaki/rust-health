use laravel::auth::{Authenticate, RedirectIfAuthenticated};
use laravel::prelude::*;
use spatie_permission::{MiddlewareKind, PermissionMiddleware, PermissionRegistrar};

use crate::http::handlers::{admin, auth, personnel, units, welcome};
use crate::http::middleware::{clear_site_data_on_logout, redirect_if_password_change_required};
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
        // Task 9 of 12 (`must_change_password` enforcement):
        // logout and the change-password form stay reachable
        // for a flagged user; every other authenticated page
        // sits inside the redirect middleware below, so a
        // flagged user lands on /change-password from anywhere
        // and the redirect cannot loop.
        // Web logout also sends `Clear-Site-Data: "cache"`, like
        // h-dashboard (#2074); the API logout does not.
        route
            .post("/logout", auth::logout)
            .middleware(clear_site_data_on_logout);
        route.get("/change-password", auth::show_change_password);
        route.post("/change-password", auth::change_password);

        route.middleware(redirect_if_password_change_required).group(|route| {
            route.get("/", welcome::show);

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

            // Personnel section (step 4 of 10): reading (list, create form,
            // edit form) needs `kargozini` or `manage_personnel` — the same
            // `role_or_permission:kargozini|manage_personnel` gate
            // h-dashboard checks in PHP. Names in one predicate are ORed,
            // so either grant opens the read routes.
            route
                .middleware(PermissionMiddleware::<User>::new(
                    PermissionRegistrar::default(),
                    MiddlewareKind::Permission,
                    ["kargozini", "manage_personnel"],
                ))
                .group(|route| {
                    route.get("/kargozini/persons", personnel::index);
                    route.get("/kargozini/persons/create", personnel::create);
                    route.get("/kargozini/persons/{id}/edit", personnel::edit);
                });

            // Writing (create / update / delete) needs `manage_personnel`
            // only — h-dashboard checks it separately inside the component
            // (issue #805), because the route gate is read-only. The
            // handlers are stubs in this step; steps 5–7 fill them in.
            route
                .middleware(PermissionMiddleware::<User>::new(
                    PermissionRegistrar::default(),
                    MiddlewareKind::Permission,
                    ["manage_personnel"],
                ))
                .group(|route| {
                    route.post("/kargozini/persons", personnel::store);
                    route.put("/kargozini/persons/{id}", personnel::update);
                    route.delete("/kargozini/persons/{id}", personnel::destroy);
                });

            // Units section (step 4 of 11): all nine routes behind
            // `organization` — h-dashboard gates the whole `/units*`
            // group on `role_or_permission:organization`, and there is
            // no `manage_units` permission in either app. Steps 5, 6, 8
            // and 9 filled in their handlers; only the chart (step 10)
            // is still a stub. The ticket toggle has its own gate
            // (`manage_unit_tickets`, enforced in the handler).
            route
                .middleware(PermissionMiddleware::<User>::new(
                    PermissionRegistrar::default(),
                    MiddlewareKind::Permission,
                    ["organization"],
                ))
                .group(|route| {
                    route.get("/units", units::index);
                    route.get("/units/create", units::create);
                    route.get("/units/chart", units::chart);
                    route.get("/units/{id}/edit", units::edit);
                    route.post("/units", units::store);
                    route.put("/units/{id}", units::update);
                    route.delete("/units/{id}", units::destroy);
                    route.post("/units/{id}/set-inactive", units::set_inactive);
                    route.post("/units/{id}/toggle-tickets", units::toggle_tickets);
                });
        });
    });

    route.fallback(async || laravel::abort(404));
}
