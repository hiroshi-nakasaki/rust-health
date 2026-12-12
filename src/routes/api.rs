use laravel::auth::Authenticate;
use laravel::prelude::*;
use serde_json::json;

use crate::http::handlers::api;
use crate::http::middleware::require_api_access;
use crate::support::api_tokens::{ApiTokenGuard, PERSONS_READ, UNITS_READ};

pub fn routes(route: &mut Router) {
    // Outside v1 and untouched by the ADR-2 envelope (ADR-1).
    route.get("/version", async || Json(json!({ "laravel": laravel::VERSION })));

    // The v1 skeleton (API-first tasks 1, 3 and 4 of 12): every
    // v1 route lives under this prefix from day one. So far only
    // the public health route and the testing-only probes exist
    // (error envelope, authenticated, and the two gated probes
    // behind the ability + permission gate with the pairings the
    // real units/persons endpoints will use); login/me, units
    // and persons arrive in later tasks. The self-scoped routes
    // (me, logout, refresh) will sit inside the guard group but
    // outside the gate.
    // Errors under `/api/v1` render the ADR-2 envelope via
    // `support::api_error::respond` (registered in `src/app.rs`),
    // including the guard's 401 — every token failure (missing,
    // malformed, unknown, expired, revoked, soft-deleted user)
    // is the same `AUTH_UNAUTHENTICATED`.
    route.prefix("/v1").group(|route| {
        route.get("/health", api::health);
        route.get("/_probe/error/{kind}", api::error_probe);

        route.middleware(Authenticate::via::<ApiTokenGuard>()).group(|route| {
            route.get("/_probe/authenticated", api::authenticated_probe);
            route
                .get("/_probe/gated/units-read", api::gated_probe)
                .middleware(require_api_access(UNITS_READ, &["organization"]));
            route
                .get("/_probe/gated/persons-read", api::gated_probe)
                .middleware(require_api_access(PERSONS_READ, &["kargozini", "manage_personnel"]));
        });
    });

    // Unknown API paths are a plain 404 here; the envelope rewrite
    // turns the `/api/v1/*` ones into `RESOURCE_NOT_FOUND` while
    // `/api/*` outside v1 keeps the framework's rendering, and the
    // web fallback keeps handling everything else.
    route.fallback(async || laravel::abort(404));
}
