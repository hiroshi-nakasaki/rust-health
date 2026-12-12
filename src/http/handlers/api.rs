//! The `/api/v1` skeleton (API-first phase, tasks 1, 3 and 4 of 12).
//!
//! No real endpoint lives here yet — login/me, units and persons
//! arrive in later tasks. `health` is the public liveness route the
//! skeleton is tested through; the probes exist only so the
//! ADR-2 envelope (task 1), the token guard with its
//! current-token channel (task 3) and the ability + permission
//! gate (task 4) can be feature-tested before those endpoints
//! exist, and they answer `404` outside the testing environment.
//! Remove the probes when login/me land (task 5) and the real
//! gated endpoints arrive (tasks 8 and 11), where the real
//! 401/403/422/429 paths take over their tests.

use laravel::auth::Authenticated;
use laravel::config::app::Environment;
use laravel::prelude::*;
use laravel::validation::InvalidInput;
use serde_json::json;

use crate::models::User;
use crate::support::api_error::ApiError;
use crate::support::api_tokens;

/// `GET /api/v1/health` — public, no auth.
pub async fn health() -> Json<serde_json::Value> {
    Json(json!({ "status": "ok" }))
}

/// `GET /api/v1/_probe/authenticated` — testing only, behind the
/// token guard (`Authenticate::via::<ApiTokenGuard>`, task 3).
/// Echoes the authenticated user id and the current token's id
/// and abilities, proving the guard → handler channel
/// (`api_tokens::current`) with a real bearer token before any
/// real endpoint exists. Answers `404` outside the testing
/// environment; remove it with the error probe in task 5, when
/// `me` takes over.
pub async fn authenticated_probe(Authenticated(user): Authenticated<User>) -> laravel::Result<Json<serde_json::Value>> {
    if laravel::config().app.env != Environment::Testing {
        return Err(ApiError::not_found().into_error());
    }

    let current = api_tokens::current()
        .ok_or_else(|| laravel::Error::msg("authenticated probe reached without a current token"))?;

    Ok(Json(json!({
        "user_id": user.id,
        "token_id": current.id,
        "abilities": current.abilities,
    })))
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

/// `GET /api/v1/_probe/gated/{units,persons}-read` — testing
/// only, behind the token guard and the ability + permission
/// gate (`require_api_access`, task 4) with the exact pairings
/// the real units (task 8) and persons (task 11) endpoints will
/// use. Answers `404` outside the testing environment; remove it
/// when those endpoints land.
pub async fn gated_probe() -> laravel::Result<Json<serde_json::Value>> {
    if laravel::config().app.env != Environment::Testing {
        return Err(ApiError::not_found().into_error());
    }

    Ok(Json(json!({ "ok": true })))
}
