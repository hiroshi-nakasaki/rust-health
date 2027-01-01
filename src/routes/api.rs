use laravel::auth::Authenticate;
use laravel::cookie::EncryptCookies;
use laravel::prelude::*;
use laravel::session::StartSession;
use serde_json::json;

use crate::http::handlers::{api, api_records, api_roles};
use crate::http::middleware::{
    audit_denied_admin_mutations, authenticate_api_logout, require_api_access, require_api_logout_csrf,
    require_api_rate_limit, require_audit_access, require_password_changed,
};
use crate::support::api_tokens::{
    ApiTokenGuard, PERSONS_READ, RECORDS_READ, RECORDS_TRANSFER, RECORDS_WRITE, ROLES_READ, ROLES_WRITE, TICKETS_WRITE,
    UNITS_READ, USERS_READ, USERS_WRITE,
};

pub fn routes(route: &mut Router) {
    // Outside v1 and untouched by the ADR-2 envelope (ADR-1).
    route.get("/version", async || Json(json!({ "laravel": laravel::VERSION })));

    // The v1 API (API-first tasks 1, 3, 4, 5, 6, 7, 8 and 11 of 12):
    // every v1 route lives under this prefix from day one.
    // Public: health and login (issues a token) — both exempt
    // from the general rate limit, login keeping its own
    // throttle. Logout sits in its own stack beside the guard
    // group (upstream-sync follow-up, h-dashboard #2448): the
    // web session stack (`EncryptCookies` -> `StartSession`,
    // this route only), the dual-auth middleware (Bearer and/or
    // session cookie, fail-closed on a presented-but-invalid
    // Bearer), CSRF protection whenever a session will be
    // closed, then the same general rate limit — self-scoped,
    // no ability, and outside the must-change middleware below
    // so a flagged caller can always log out. Behind the token
    // guard, the self-scoped me/token-refresh need a valid
    // token but no ability — and the guard's resolve is also
    // where a replayed rotated token is caught as reuse and its
    // family revoked (task 6), on any of these routes (the
    // logout dual-auth resolves through the same function, so
    // reuse is caught there too). Inside the guard, the general
    // 60-a-minute per-user rate limit (task 7) wraps everything,
    // and the ability gate sits inside it, so the order is
    // auth -> rate limit -> ability and a gated 403 still counts.
    // Task 8 adds the read-only units group behind
    // `require_api_access(UNITS_READ, ["organization"])` and
    // task 11 the read-only persons group behind
    // `require_api_access(PERSONS_READ, ["kargozini",
    // "manage_personnel"])`, each removing its gated probe.
    // Tickets task 2 adds the create-preparation pair
    // (`/tickets/meta`, `/tickets/target-units`) behind
    // `require_api_access(TICKETS_WRITE, ["create_ticket"])`.
    // User/role management task 4 of 12 adds the read-only
    // users group behind
    // `require_api_access(USERS_READ, ["manage_users"])`; the
    // literal `/users/person-candidates` is declared before
    // `/users/{id}` so it is never read as a user id. Task 5
    // of 12 adds `POST /users` behind BOTH write gates stacked
    // (`USERS_WRITE` + `manage_users` and `ROLES_WRITE` +
    // `manage_roles`): creating an account assigns roles and
    // direct permissions, which is privilege assignment, so
    // either gate alone refusing is a 403. Task 6 of 12
    // adds the full-sync edit `PUT /users/{id}` behind the
    // same dual gate, and the lifecycle trio
    // (`reset-password` / `deactivate` / `restore`) behind
    // `USERS_WRITE` + `manage_users` alone. Task 7 of 12 adds
    // roles/permissions CRUD behind `ROLES_READ|WRITE` +
    // `manage_roles` (global, no unit scope), the event-sourced
    // assignment/grant create/end operations behind BOTH write
    // gates stacked like create, and the assignment list /
    // effective access behind `USERS_READ` + `manage_users`.
    // Task 8 of 12 adds the unit-membership full-sync
    // `PUT /users/{id}/units` behind `USERS_WRITE` +
    // `manage_users` alone (membership is scope, not
    // privilege assignment, so no roles half). Task 9 of 12
    // adds `must_change_password` enforcement: a flagged
    // caller's token reaches only `GET /me`,
    // `POST /auth/password/change` (the shared contract's
    // path, identity v0.8 section 8 — beside the flat
    // login/logout/me naming, a recorded gap) and
    // `POST /logout`; refresh and every gated route answer
    // 403 `PASSWORD_CHANGE_REQUIRED` from
    // `require_password_changed`, mounted between the rate
    // limit and the ability gates.
    // Errors under
    // `/api/v1` render the ADR-2 envelope via
    // `support::api_error::respond` (registered in `src/app.rs`),
    // including the guard's 401 — every token failure (missing,
    // malformed, unknown, expired, revoked, soft-deleted user)
    // is the same `AUTH_UNAUTHENTICATED`.
    route.prefix("/v1").group(|route| {
        route.get("/health", api::health);
        // Readiness beside liveness (upstream sync task 6 of 6):
        // public and rate-limit-exempt like health, but it checks
        // the database and answers 503 while it is unreachable.
        route.get("/health/ready", api::health_ready);
        route.post("/login", api::login);

        // Logout (h-dashboard #2448): nested groups run
        // outer-first, so the order is EncryptCookies ->
        // StartSession -> dual-auth -> conditional CSRF -> rate
        // limit -> handler. This is the only v1 route with a
        // session stack; no other route becomes
        // cookie-authenticatable.
        route.middleware(EncryptCookies::default()).group(|route| {
            route.middleware(StartSession).group(|route| {
                route.middleware(authenticate_api_logout).group(|route| {
                    route.middleware(require_api_logout_csrf).group(|route| {
                        route.post("/logout", api::logout).middleware(require_api_rate_limit);
                    });
                });
            });
        });

        route.middleware(Authenticate::via::<ApiTokenGuard>()).group(|route| {
            route.middleware(require_api_rate_limit).group(|route| {
                // Task 9 of 12: the exempt self-scoped trio a
                // flagged (`must_change_password`) caller may still
                // reach — profile, the change itself, and logout
                // (in its own stack above).
                route.get("/me", api::me);
                route.post("/auth/password/change", api::change_password);
                // Everything else authenticated — refresh and
                // every gated route — sits inside the must-change
                // middleware, so the order is auth -> rate limit
                // -> must-change -> ability gate.
                // Records + Audit task 5 of 12: the DENIED
                // audit middleware wraps the must-change layer
                // and every ability gate, inside the token
                // guard that knows the actor, so a 403 on a
                // sensitive user/role mutation writes exactly
                // one DENIED row (see
                // `http::middleware::audit_denied`).
                route.middleware(audit_denied_admin_mutations).group(|route| {
                    route.middleware(require_password_changed).group(|route| {
                        route.post("/token/refresh", api::refresh);
                        route
                            .get("/units", api::units_index)
                            .middleware(require_api_access(UNITS_READ, &["organization"]));
                        route
                            .get("/units/{id}", api::units_show)
                            .middleware(require_api_access(UNITS_READ, &["organization"]));
                        route
                            .get("/persons", api::persons_index)
                            .middleware(require_api_access(PERSONS_READ, &["kargozini", "manage_personnel"]));
                        route
                            .get("/persons/{id}", api::persons_show)
                            .middleware(require_api_access(PERSONS_READ, &["kargozini", "manage_personnel"]));
                        route
                            .get("/users", api::users_index)
                            .middleware(require_api_access(USERS_READ, &["manage_users"]));
                        route
                            .post("/users", api::users_create)
                            .middleware(require_api_access(USERS_WRITE, &["manage_users"]))
                            .middleware(require_api_access(ROLES_WRITE, &["manage_roles"]));
                        route
                            .get("/users/person-candidates", api::users_person_candidates)
                            .middleware(require_api_access(USERS_READ, &["manage_users"]));
                        route
                            .get("/users/{id}", api::users_show)
                            .middleware(require_api_access(USERS_READ, &["manage_users"]));
                        route
                            .put("/users/{id}", api::users_update)
                            .middleware(require_api_access(USERS_WRITE, &["manage_users"]))
                            .middleware(require_api_access(ROLES_WRITE, &["manage_roles"]));
                        route
                            .post("/users/{id}/reset-password", api::users_reset_password)
                            .middleware(require_api_access(USERS_WRITE, &["manage_users"]));
                        route
                            .post("/users/{id}/deactivate", api::users_deactivate)
                            .middleware(require_api_access(USERS_WRITE, &["manage_users"]));
                        route
                            .post("/users/{id}/restore", api::users_restore)
                            .middleware(require_api_access(USERS_WRITE, &["manage_users"]));
                        route
                            .put("/users/{id}/units", api::users_replace_units)
                            .middleware(require_api_access(USERS_WRITE, &["manage_users"]));
                        route
                            .get("/users/{user_id}/role-assignments", api_roles::users_role_assignments)
                            .middleware(require_api_access(USERS_READ, &["manage_users"]));
                        route
                            .post(
                                "/users/{user_id}/role-assignments",
                                api_roles::users_create_role_assignment,
                            )
                            .middleware(require_api_access(USERS_WRITE, &["manage_users"]))
                            .middleware(require_api_access(ROLES_WRITE, &["manage_roles"]));
                        route
                            .post(
                                "/users/{user_id}/permission-grants",
                                api_roles::users_create_permission_grant,
                            )
                            .middleware(require_api_access(USERS_WRITE, &["manage_users"]))
                            .middleware(require_api_access(ROLES_WRITE, &["manage_roles"]));
                        route
                            .get("/users/{user_id}/effective-access", api_roles::users_effective_access)
                            .middleware(require_api_access(USERS_READ, &["manage_users"]));
                        route
                            .get("/roles", api_roles::roles_index)
                            .middleware(require_api_access(ROLES_READ, &["manage_roles"]));
                        route
                            .post("/roles", api_roles::roles_create)
                            .middleware(require_api_access(ROLES_WRITE, &["manage_roles"]));
                        route
                            .get("/roles/{role_id}", api_roles::roles_show)
                            .middleware(require_api_access(ROLES_READ, &["manage_roles"]));
                        route
                            .patch("/roles/{role_id}", api_roles::roles_update)
                            .middleware(require_api_access(ROLES_WRITE, &["manage_roles"]));
                        route
                            .delete("/roles/{role_id}", api_roles::roles_delete)
                            .middleware(require_api_access(ROLES_WRITE, &["manage_roles"]));
                        route
                            .put("/roles/{role_id}/permissions", api_roles::roles_replace_permissions)
                            .middleware(require_api_access(ROLES_WRITE, &["manage_roles"]));
                        route
                            .get("/permissions", api_roles::permissions_index)
                            .middleware(require_api_access(ROLES_READ, &["manage_roles"]));
                        route
                            .post("/permissions", api_roles::permissions_create)
                            .middleware(require_api_access(ROLES_WRITE, &["manage_roles"]));
                        route
                            .patch("/permissions/{id}", api_roles::permissions_update)
                            .middleware(require_api_access(ROLES_WRITE, &["manage_roles"]));
                        route
                            .delete("/permissions/{id}", api_roles::permissions_delete)
                            .middleware(require_api_access(ROLES_WRITE, &["manage_roles"]));
                        route
                            .post("/role-assignments/{assignment_id}/end", api_roles::role_assignments_end)
                            .middleware(require_api_access(USERS_WRITE, &["manage_users"]))
                            .middleware(require_api_access(ROLES_WRITE, &["manage_roles"]));
                        route
                            .post("/permission-grants/{grant_id}/end", api_roles::permission_grants_end)
                            .middleware(require_api_access(USERS_WRITE, &["manage_users"]))
                            .middleware(require_api_access(ROLES_WRITE, &["manage_roles"]));
                        route
                            .get("/activity-log", api_roles::activity_log_index)
                            .middleware(require_api_access(USERS_READ, &["manage_users"]));
                        // Records + Audit task 6 of 12: the
                        // general audit read pair behind the
                        // independent audit gate (`audit:read`
                        // + fresh `view_audit`, refusal `403
                        // AUDIT_ACCESS_DENIED`), in the same
                        // auth -> rate limit -> must-change ->
                        // gate order. Read-only: no edit or
                        // delete route exists for audit events.
                        route
                            .get("/audit-events", api_roles::audit_events_index)
                            .middleware(require_audit_access);
                        route
                            .get("/audit-events/{id}", api_roles::audit_events_show)
                            .middleware(require_audit_access);
                        // Records + Audit tasks 9-11 of 12: the
                        // records create/list/show trio, the
                        // five writes and the record history
                        // behind `records:read|write` + fresh
                        // `manage_records`, in the same order;
                        // ownership transfer stacks BOTH gates
                        // (`records:write` + `manage_records`
                        // and `records:transfer` +
                        // `transfer_record_ownership`), so
                        // either half alone refusing is a 403.
                        // History (task 11) is read-only and
                        // needs no separate `view_audit`.
                        route
                            .get("/records", api_records::records_index)
                            .middleware(require_api_access(RECORDS_READ, &["manage_records"]));
                        route
                            .post("/records", api_records::records_create)
                            .middleware(require_api_access(RECORDS_WRITE, &["manage_records"]));
                        route
                            .get("/records/{id}", api_records::records_show)
                            .middleware(require_api_access(RECORDS_READ, &["manage_records"]));
                        route
                            .patch("/records/{id}", api_records::records_update)
                            .middleware(require_api_access(RECORDS_WRITE, &["manage_records"]));
                        route
                            .post("/records/{id}/archive", api_records::records_archive)
                            .middleware(require_api_access(RECORDS_WRITE, &["manage_records"]));
                        route
                            .post("/records/{id}/restore", api_records::records_restore)
                            .middleware(require_api_access(RECORDS_WRITE, &["manage_records"]));
                        route
                            .post(
                                "/records/{id}/transfer-ownership",
                                api_records::records_transfer_ownership,
                            )
                            .middleware(require_api_access(RECORDS_WRITE, &["manage_records"]))
                            .middleware(require_api_access(RECORDS_TRANSFER, &["transfer_record_ownership"]));
                        route
                            .post("/records/{id}/assign", api_records::records_assign)
                            .middleware(require_api_access(RECORDS_WRITE, &["manage_records"]));
                        route
                            .get("/records/{id}/history", api_records::records_history)
                            .middleware(require_api_access(RECORDS_READ, &["manage_records"]));
                        route
                            .get("/tickets/meta", api::tickets_meta)
                            .middleware(require_api_access(TICKETS_WRITE, &["create_ticket"]));
                        route
                            .get("/tickets/target-units", api::tickets_target_units)
                            .middleware(require_api_access(TICKETS_WRITE, &["create_ticket"]));
                    });
                });
            });
        });
    });

    // Unknown API paths are a plain 404 here; the envelope rewrite
    // turns the `/api/v1/*` ones into `RESOURCE_NOT_FOUND` while
    // `/api/*` outside v1 keeps the framework's rendering, and the
    // web fallback keeps handling everything else.
    route.fallback(async || laravel::abort(404));
}
