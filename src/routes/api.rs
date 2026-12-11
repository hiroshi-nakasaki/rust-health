use laravel::prelude::*;
use serde_json::json;

use crate::http::handlers::api;

pub fn routes(route: &mut Router) {
    // Outside v1 and untouched by the ADR-2 envelope (ADR-1).
    route.get("/version", async || Json(json!({ "laravel": laravel::VERSION })));

    // The v1 skeleton (API-first task 1 of 12): every v1 route
    // lives under this prefix from day one. Only the public health
    // route and the testing-only error probe exist so far; the
    // token guard, login/me, units and persons arrive in later
    // tasks. Errors under `/api/v1` render the ADR-2 envelope via
    // `support::api_error::respond` (registered in `src/app.rs`).
    route.prefix("/v1").group(|route| {
        route.get("/health", api::health);
        route.get("/_probe/error/{kind}", api::error_probe);
    });

    // Unknown API paths are a plain 404 here; the envelope rewrite
    // turns the `/api/v1/*` ones into `RESOURCE_NOT_FOUND` while
    // `/api/*` outside v1 keeps the framework's rendering, and the
    // web fallback keeps handling everything else.
    route.fallback(async || laravel::abort(404));
}
