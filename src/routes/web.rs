use laravel::auth::{Authenticate, RedirectIfAuthenticated};
use laravel::prelude::*;
use spatie_permission::{MiddlewareKind, PermissionMiddleware, PermissionRegistrar};

use crate::http::handlers::{admin, admin_roles, auth, personnel, units, welcome};
use crate::http::middleware::{
    audit_denied_admin_mutations, clear_site_data_on_logout, redirect_if_password_change_required,
};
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

            // Admin user pages (user/role management task 10 of
            // 12): `/admin` redirects to the user list, replacing
            // the placeholder. List, reset-password, deactivate
            // and restore need `manage_users`; create and the
            // full edit additionally need `manage_roles` — the
            // API dual gate, expressed as nested groups because
            // names in one predicate are ORed. The handlers
            // re-check both grants fresh from the database.
            // Guests are redirected to /login by `Authenticate`;
            // signed-in users without the grant get 403.
            // Records + Audit task 5 of 12: the DENIED audit
            // middleware wraps both admin permission groups,
            // inside `Authenticate` (which knows the actor)
            // and the must-change redirect, so a 403 on a
            // sensitive user/role mutation writes exactly one
            // DENIED row (see `http::middleware::audit_denied`).
            route.middleware(audit_denied_admin_mutations).group(|route| {
                route
                    .middleware(PermissionMiddleware::<User>::new(
                        PermissionRegistrar::default(),
                        MiddlewareKind::Permission,
                        ["manage_users"],
                    ))
                    .group(|route| {
                        route.get("/admin", admin::index);
                        route.get("/admin/users", admin::users_index);
                        // Activity log (task 11 of 12): read-only,
                        // fresh `manage_users`, scoped like the API.
                        route.get("/admin/activity-log", admin_roles::activity_log_index);
                        route.post("/admin/users/{id}/reset-password", admin::users_reset_password);
                        route.post("/admin/users/{id}/deactivate", admin::users_deactivate);
                        route.post("/admin/users/{id}/restore", admin::users_restore);

                        route
                            .middleware(PermissionMiddleware::<User>::new(
                                PermissionRegistrar::default(),
                                MiddlewareKind::Permission,
                                ["manage_roles"],
                            ))
                            .group(|route| {
                                route.get("/admin/users/create", admin::users_create);
                                route.post("/admin/users", admin::users_store);
                                route.get("/admin/users/{id}/edit", admin::users_edit);
                                route.put("/admin/users/{id}", admin::users_update);
                            });
                    });

                // Admin role/permission pages (user/role management
                // task 11 of 12): global entities behind fresh
                // `manage_roles` alone (no unit scope, no
                // `manage_users` half); permission create/delete/
                // rename additionally needs the `admin` role, judged
                // in the service. Guests 302 to /login, no grant 403.
                route
                    .middleware(PermissionMiddleware::<User>::new(
                        PermissionRegistrar::default(),
                        MiddlewareKind::Permission,
                        ["manage_roles"],
                    ))
                    .group(|route| {
                        route.get("/admin/roles", admin_roles::roles_index);
                        route.get("/admin/roles/create", admin_roles::roles_create);
                        route.post("/admin/roles", admin_roles::roles_store);
                        route.get("/admin/roles/{id}/edit", admin_roles::roles_edit);
                        route.put("/admin/roles/{id}", admin_roles::roles_update);
                        route.delete("/admin/roles/{id}", admin_roles::roles_destroy);
                        route.get("/admin/permissions", admin_roles::permissions_index);
                        route.get("/admin/permissions/create", admin_roles::permissions_create);
                        route.post("/admin/permissions", admin_roles::permissions_store);
                        route.get("/admin/permissions/{id}/edit", admin_roles::permissions_edit);
                        route.put("/admin/permissions/{id}", admin_roles::permissions_update);
                        route.delete("/admin/permissions/{id}", admin_roles::permissions_destroy);
                    });
            });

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
