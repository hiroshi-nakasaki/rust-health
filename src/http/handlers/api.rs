//! The `/api/v1` endpoints (API-first phase, tasks 1, 3, 4, 5
//! and 6 of 12).
//!
//! `health` is the public liveness route. Task 5 adds the first
//! real endpoints: `POST /login` (public, issues a token),
//! `POST /logout` and `GET /me` (self-scoped, behind the token
//! guard but outside the ability gate). Task 6 adds the
//! self-scoped `POST /token/refresh` (rotation in the last 60
//! minutes; reuse detection lives in the guard's resolve, so a
//! replayed rotated token revokes its family on any route). The
//! error-envelope and
//! authenticated probes from tasks 1 and 3 are gone — the real
//! 401/422/429 paths carry those tests now. The gated probes
//! (task 4) stay until the real units/persons endpoints land
//! (tasks 8 and 11); they answer `404` outside the testing
//! environment, so no probe is reachable in production.
//!
//! Every error here is raised as `ApiError` (or mapped by
//! `support::api_error::respond`) so it renders the ADR-2
//! envelope `{message, code, errors?}`.

use std::net::IpAddr;

use laravel::auth::Authenticated;
use laravel::config::app::Environment;
use laravel::db::{self, col, values};
use laravel::hash::{self, Password};
use laravel::prelude::*;
use laravel::rate_limit::{self, Limit};
use laravel::time::Timestamp;
use laravel::validation::ValidRequest;
use serde_json::json;

use crate::events::{LoginLockout, UserLoggedIn, UserLoggedOut};
use crate::http::handlers::auth::NationalCode;
use crate::models::{Unit, User};
use crate::support::api_error::ApiError;
use crate::support::{api_tokens, national_code};

/// Five failed API logins a minute, per IP and per account — the
/// web login budget (`LOGIN_LIMIT` in `handlers::auth`), under
/// its own keys so the two surfaces never share a budget.
const API_LOGIN_LIMIT: Limit = Limit::per_minute(5);

/// A bcrypt hash (cost 12, the configured default) of a password
/// nobody knows, checked when the submitted national code has no
/// account, so an unknown account takes as long to refuse as a
/// wrong password and response time does not reveal whether the
/// account exists. It is not a credential and unlocks nothing:
/// the check result is always discarded.
const DUMMY_PASSWORD_HASH: &str = "$2y$12$L6Bc/AlTQHyd9liGgGEZyOFLPHNgyxeEPfgYfBCVxJ7JIlwxyVU3u";

/// Default token name when the client sends no `device_name`.
const DEFAULT_TOKEN_NAME: &str = "api";

/// `GET /api/v1/health` — public, no auth.
pub async fn health() -> Json<serde_json::Value> {
    Json(json!({ "status": "ok" }))
}

#[laravel::input]
#[validate(anyone)]
pub struct ApiLogin {
    #[validate(required, NationalCode)]
    pub n_code: String,
    #[validate(required)]
    pub password: Password,
    /// Optional client-chosen token name (e.g. the device model),
    /// stored on the token row; absent or blank means `api`.
    #[validate(max_length(100))]
    pub device_name: Option<String>,
}

/// `POST /api/v1/login` — public. Exchanges `n_code` + `password`
/// (Persian/Arabic digits normalized, like the web login) for a
/// bearer token whose abilities are exactly the projection of
/// the user's current permissions (`api_token_abilities`, read
/// abilities only). The plaintext token is in this response
/// once and never stored or logged.
///
/// A wrong password, an unknown national code and a soft-deleted
/// account are the same `401 AUTH_INVALID_CREDENTIALS`, with no
/// hint which — and the unknown-account path still pays a bcrypt
/// check against a dummy hash, so timing does not distinguish
/// them either. Failed attempts burn both throttle budgets
/// (per-IP and per-account, keys separate from the web login);
/// exhausting either is `429 RATE_LIMITED` with `Retry-After`.
/// A successful login clears the account budget, like the web.
pub async fn login(form: ValidRequest<ApiLogin>) -> laravel::Result<Json<serde_json::Value>> {
    let n_code = national_code::normalize_national_code(&form.n_code);
    let ip = form.request().ip();

    // The limiter hashes each key before it reaches the cache,
    // so the raw national code is never stored.
    let ip_key = format!("api-login:ip:{ip}");
    let account_key = format!("api-login:account:{n_code}");

    check_login_limit(&ip_key, ip, false).await?;
    check_login_limit(&account_key, ip, true).await?;

    let user = User::query().filter(User::n_code.eq(&n_code)).first().await?;

    // Always pay one bcrypt verification: against the account's
    // hash when it exists (soft-deleted or not), against the
    // dummy hash when it does not.
    let password_matches = match &user {
        Some(user) => hash::check(&form.password, &user.password).await,
        None => {
            let _ = hash::check(&form.password, DUMMY_PASSWORD_HASH).await;
            false
        }
    };

    // Laravel Rust 0.1.4 has no automatic soft-delete filtering,
    // so a deleted account is refused explicitly — with the same
    // generic 401 as every other credential failure.
    let Some(user) = user.filter(|user| password_matches && user.deleted_at.is_none()) else {
        rate_limit::hit(&ip_key, API_LOGIN_LIMIT).await?;
        rate_limit::hit(&account_key, API_LOGIN_LIMIT).await?;
        return Err(ApiError::invalid_credentials().into_error());
    };

    rate_limit::clear(&account_key).await?;

    // Parity with the web login (`Auth::validate`): if the
    // configured bcrypt cost rose since this hash was made,
    // upgrade it now while the plaintext is at hand, so API-only
    // users are not stuck on the old cost.
    if hash::needs_rehash(&user.password) {
        let rehashed = hash::make(&form.password).await?;
        db::table("users")
            .filter(col("id").eq(user.id))
            .update(values! { password: String::from(rehashed) })
            .await?;
    }

    let abilities = api_tokens::api_token_abilities(&user).await?;
    let name = form
        .device_name
        .as_deref()
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .unwrap_or(DEFAULT_TOKEN_NAME);
    let issued = api_tokens::issue(&user, name, abilities).await?;

    // Same audit trail as the web login; a failing listener must
    // not turn a successful login into a 500.
    let logged_in = UserLoggedIn {
        user_id: user.id,
        ip,
        user_agent: form.request().header("user-agent").map(str::to_string),
    };
    if let Err(error) = logged_in.dispatch().await {
        laravel::report(error);
    }

    Ok(token_response(issued))
}

/// The one token-issuing response shape, shared by login (task 5)
/// and refresh (task 6) so the two cannot drift: exactly
/// `{token, token_type: "Bearer", expires_at, expires_in,
/// abilities}`, the plaintext shown this once, `expires_at`
/// ISO-8601 UTC and `expires_in` its remaining seconds.
fn token_response(issued: api_tokens::IssuedApiToken) -> Json<serde_json::Value> {
    let now: Timestamp = laravel::now().into();
    let expires_in = (issued.token.expires_at.as_second() - now.as_second()).max(0);

    Json(json!({
        "token": issued.plain_text_token,
        "token_type": "Bearer",
        "expires_at": issued.token.expires_at,
        "expires_in": expires_in,
        "abilities": issued.token.abilities.0,
    }))
}

/// `POST /api/v1/logout` — self-scoped, behind the token guard,
/// no ability gate. Revokes only the current token
/// (`revoked_at` on its row); the user's other tokens keep
/// working. Answers `200 {message}`. No token at all never
/// reaches here (the guard's 401); a request authenticated
/// without a token (the testing `acting_as` bypass) fails closed
/// with the same 401, because there is no token to revoke.
pub async fn logout(
    Authenticated(user): Authenticated<User>,
    request: Request,
) -> laravel::Result<Json<serde_json::Value>> {
    let Some(current) = api_tokens::current() else {
        return Err(ApiError::unauthenticated().into_error());
    };

    api_tokens::revoke(current.id).await?;

    let logged_out = UserLoggedOut {
        user_id: user.id,
        ip: request.ip(),
        user_agent: request.header("user-agent").map(str::to_string),
    };
    if let Err(error) = logged_out.dispatch().await {
        laravel::report(error);
    }

    Ok(Json(json!({ "message": "با موفقیت خارج شدید." })))
}

/// `POST /api/v1/token/refresh` — self-scoped, behind the token
/// guard, no ability gate (task 6). Rotates only the caller's
/// current token, and only in the last 60 minutes of its life:
/// earlier is `400 TOKEN_REFRESH_TOO_EARLY` with the current
/// token left valid; success answers exactly like login (the new
/// plaintext once, same family and name, abilities rebuilt from
/// current permissions, 24-hour expiry). An expired, unknown or
/// missing token never reaches here (the guard's generic 401),
/// a replayed rotated token is reuse and the guard revokes its
/// family before this runs, and the loser of two concurrent
/// refreshes gets the same generic 401 without harming the
/// winner's token. Authenticated without a token (`acting_as`)
/// fails closed with that 401 — there is nothing to rotate. No
/// grace window, no `Idempotency-Key`.
pub async fn refresh(Authenticated(user): Authenticated<User>) -> laravel::Result<Json<serde_json::Value>> {
    let Some(current) = api_tokens::current() else {
        return Err(ApiError::unauthenticated().into_error());
    };

    match api_tokens::refresh(&user, current.id).await? {
        api_tokens::RefreshOutcome::Rotated(issued) => Ok(token_response(*issued)),
        api_tokens::RefreshOutcome::TooEarly => Err(ApiError::token_refresh_too_early().into_error()),
        api_tokens::RefreshOutcome::Unauthenticated => Err(ApiError::unauthenticated().into_error()),
    }
}

/// `GET /api/v1/me` — self-scoped, behind the token guard, no
/// ability gate. Exactly `{id, name, n_code, abilities, units}`:
/// the name from the linked person, the national code masked
/// (first three + last two digits, never the full code),
/// `abilities` from the current token itself — not rebuilt from
/// permissions, so a token shows what it actually carries — and
/// every `user_units` membership as `{id, name, role,
/// is_primary}` in unit-id order. No role or permission names
/// leave the server. Authenticated without a token (`acting_as`)
/// fails closed with `401 AUTH_UNAUTHENTICATED`, never an empty
/// abilities list.
pub async fn me(Authenticated(user): Authenticated<User>) -> laravel::Result<Json<serde_json::Value>> {
    let Some(current) = api_tokens::current() else {
        return Err(ApiError::unauthenticated().into_error());
    };

    let user = User::query().with(User::person).find_or_fail(user.id).await?;
    let memberships = user
        .units()
        .joined()
        .query(|units| units.order_by(Unit::id.asc()))
        .get()
        .await?;

    Ok(Json(json!({
        "id": user.id,
        "name": user.display_name(),
        "n_code": national_code::mask_national_code(&user.n_code),
        "abilities": current.abilities,
        "units": memberships.iter().map(|unit| json!({
            "id": unit.id,
            "name": unit.name,
            "role": unit.join.role,
            "is_primary": unit.join.is_primary,
        })).collect::<Vec<_>>(),
    })))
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

/// Refuse the attempt with a 429 when an API login budget is
/// exhausted, firing the same lockout event as the web login. A
/// failing listener must not turn the lockout into a 500.
async fn check_login_limit(key: &str, ip: IpAddr, account_limited: bool) -> laravel::Result<()> {
    match rate_limit::check(key, API_LOGIN_LIMIT).await? {
        Ok(_) => Ok(()),
        Err(too_many) => {
            let retry_after_secs = too_many.retry_after().as_secs();
            let event = LoginLockout {
                ip,
                account_limited,
                retry_after_secs,
            };
            if let Err(error) = event.dispatch().await {
                laravel::report(error);
            }
            Err(ApiError::rate_limited(retry_after_secs).into_error())
        }
    }
}
