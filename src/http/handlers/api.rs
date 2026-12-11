//! The `/api/v1` skeleton (API-first phase, task 1 of 12).
//!
//! No real endpoint lives here yet — login/me, units and persons
//! arrive in later tasks. `health` is the public liveness route the
//! skeleton is tested through; the error probe exists only so the
//! ADR-2 envelope can be feature-tested for every status before
//! those endpoints exist, and it answers `404` outside the testing
//! environment. Remove the probe when login/me land (task 5), where
//! the real 401/403/422/429 paths take over its tests.

use laravel::config::app::Environment;
use laravel::prelude::*;
use laravel::validation::InvalidInput;
use serde_json::json;

use crate::support::api_error::ApiError;

/// `GET /api/v1/health` — public, no auth (the token guard arrives
/// in task 3).
pub async fn health() -> Json<serde_json::Value> {
    Json(json!({ "status": "ok" }))
}

/// `GET /api/v1/_probe/error/{kind}` — testing only. Each kind
/// raises the error a later endpoint will raise for real, so the
/// envelope shape is pinned now: `ApiError` for the codes a status
/// alone cannot tell apart, the framework's `InvalidInput` for
/// validation, and a plain failure for the 500 (whose internal
/// message must never reach the client).
pub async fn error_probe(Params(kind): Params<String>) -> laravel::Result<Json<serde_json::Value>> {
    if laravel::config().app.env != Environment::Testing {
        return Err(ApiError::not_found().into_error());
    }

    Err(match kind.as_str() {
        "invalid-credentials" => ApiError::invalid_credentials().into_error(),
        "unauthenticated" => ApiError::unauthenticated().into_error(),
        "forbidden" => ApiError::forbidden().into_error(),
        "not-found" => ApiError::not_found().into_error(),
        "validation" => InvalidInput::new()
            .with("n_code", "کد ملی باید ۱۰ رقم و معتبر باشد.")
            .into(),
        "rate-limited" => ApiError::rate_limited(60).into_error(),
        "refresh-too-early" => ApiError::token_refresh_too_early().into_error(),
        "conflict" => ApiError::conflict().into_error(),
        "precondition-failed" => ApiError::precondition_failed().into_error(),
        "server-error" => laravel::Error::msg("probe failure: internal detail"),
        _ => ApiError::not_found().into_error(),
    })
}
