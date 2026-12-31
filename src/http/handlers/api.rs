//! The `/api/v1` endpoints (API-first phase, tasks 1, 3, 4, 5,
//! 6, 8 and 11 of 12).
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
//! 401/422/429 paths carry those tests now. Task 8 adds the
//! read-only units group (`GET /units`, `GET /units/{id}`) and
//! removes its gated probe. Task 11 adds the read-only persons
//! group (`GET /persons`, `GET /persons/{id}`) the same way and
//! removes the last gated probe, so no probe remains. Tickets
//! task 2 adds the create-preparation pair (`GET
//! /tickets/meta`, `GET /tickets/target-units`) behind
//! `tickets:write` + `create_ticket`; no ticket endpoint itself
//! exists yet (read task 3, create task 4). User/role
//! management task 4 of 12 adds the read-only users group
//! (`GET /users`, `GET /users/person-candidates`,
//! `GET /users/{id}`) behind `users:read` + `manage_users`,
//! and task 5 of 12 adds `POST /users` behind the dual write
//! gate (`users:write` + `manage_users` AND `roles:write` +
//! `manage_roles`), with step-up and `Idempotency-Key`
//! support, delegating the mutation itself to
//! `support::user_role_management::create_user`. Task 6 of 12
//! adds the full-sync edit and the account lifecycle
//! (`PUT /users/{id}` behind the same dual gate;
//! `POST /users/{id}/reset-password`, `.../deactivate` and
//! `.../restore` behind `users:write` + `manage_users`),
//! delegating to the same service layer. Task 8 of 12 adds
//! the unit-membership full-sync (`PUT /users/{id}/units`
//! behind `users:write` + `manage_users` alone). Task 9 of 12
//! adds `must_change_password` enforcement: the flag on the
//! login/refresh and `me` responses, and the self-scoped
//! `POST /auth/password/change` — one of the three routes a
//! flagged caller's restricted token may still reach (the
//! middleware in `src/http/middleware/must_change_password.rs`
//! refuses refresh and every gated route with 403
//! `PASSWORD_CHANGE_REQUIRED`). The upstream-sync follow-up
//! (h-dashboard #2448) gives `POST /logout` a session-cookie
//! branch beside the Bearer one — the dual-auth and CSRF
//! middleware live in `src/http/middleware/api_logout.rs`, and
//! logout is the only v1 route with a session stack.
//!
//! Every error here is raised as `ApiError` (or mapped by
//! `support::api_error::respond`) so it renders the ADR-2
//! envelope `{message, code, errors?}`.

use std::collections::{BTreeMap, BTreeSet};
use std::net::IpAddr;

use laravel::auth::{Auth, Authenticated};
use laravel::db::{self, Order, col, values};
use laravel::hash::{self, Password};
use laravel::model::create;
use laravel::prelude::*;
use laravel::rate_limit::{self, Limit};
use laravel::time::{Timestamp, ToSpan};
use laravel::validation::ValidRequest;
use serde_json::json;
use sha2::{Digest, Sha256};

use crate::events::{LoginFailed, LoginLockout, UserLoggedIn, UserLoggedOut};
use crate::http::handlers::auth::{
    DUMMY_PASSWORD_HASH, NationalCode, change_password_limit, change_password_throttle_key,
};
use crate::http::middleware::CLEAR_SITE_DATA_CACHE;
use crate::models::{IdempotencyKey, Person, Ticket, Unit, User};
use crate::support::access;
use crate::support::api_error::{ApiError, ApiErrorCode};
use crate::support::user_role_management::{
    self, AuditContext, CreateUser, GuardError, StepUpAction, UnitMembership, UnitMembershipRole, UserAccessSync,
};
use crate::support::{api_tokens, authorization, national_code, tickets};

/// Five failed API logins a minute, per IP and per account — the
/// web login budget (`LOGIN_LIMIT` in `handlers::auth`), under
/// its own keys so the two surfaces never share a budget.
const API_LOGIN_LIMIT: Limit = Limit::per_minute(5);

/// Default token name when the client sends no `device_name`.
const DEFAULT_TOKEN_NAME: &str = "api";

/// `GET /api/v1/health` — public, no auth. Liveness only: it
/// proves the process answers and deliberately checks no
/// dependency, so it stays `ok` even while the database is down
/// (upstream sync task 6 of 6, h-dashboard #2279).
pub async fn health() -> Json<serde_json::Value> {
    Json(json!({ "status": "ok" }))
}

/// How long the readiness database check may take before the
/// probe answers `503` instead of hanging a load balancer.
const READINESS_TIMEOUT_SECS: i64 = 2;

/// `GET /api/v1/health/ready` — public, no auth, like liveness.
/// Readiness, separate from liveness (upstream sync task 6 of 6,
/// h-dashboard #2279): a light `SELECT 1` against the database
/// with a short timeout. A healthy database answers `200`
/// `{status: ok}`; an unreachable, failing or too-slow database
/// answers `503` with the minimal `{status: unavailable}` body —
/// no connection detail, driver error or internal message ever
/// leaves through this route. The shared contracts (unchanged
/// since 2026-12-14) are silent on readiness probes, so this is a
/// recorded rust-health local addition, documented in
/// `contracts/openapi.yaml` beside liveness.
pub async fn health_ready() -> Response {
    let check = laravel::task::timeout(READINESS_TIMEOUT_SECS.seconds(), db::query!("SELECT 1").scalar::<i32>()).await;
    readiness_response(matches!(check, Ok(Ok(Some(1)))))
}

/// The readiness answer for a finished database check: `200`
/// when the check proved the database answers, `503` otherwise.
/// Split out so the failure shape is unit-tested without taking
/// a database down.
fn readiness_response(database_ok: bool) -> Response {
    if database_ok {
        Response::new(Json(json!({ "status": "ok" })))
    } else {
        Response::new((
            StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({ "status": "unavailable" })),
        ))
    }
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
/// the user's current permissions (`api_token_abilities` —
/// including `tickets:read`/`tickets:write` since tickets task 2). The plaintext token is in this response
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
/// A flagged account (`must_change_password`, task 9 of 12)
/// still logs in: the response carries the flag and the token
/// is restricted to me/change-password/logout until the
/// password is changed.
pub async fn login(form: ValidRequest<ApiLogin>) -> laravel::Result<Json<serde_json::Value>> {
    let n_code = national_code::normalize_national_code(&form.n_code);
    let ip = form.request().ip();

    // The limiter hashes each key before it reaches the cache,
    // so the raw national code is never stored. The address budget
    // is per client network (IPv4 address, or IPv6 /64 since
    // Laravel Rust 0.5).
    let ip_key = format!("api-login:ip:{}", form.request().ip_network());
    let account_key = format!("api-login:account:{n_code}");

    let user_agent = form.request().header("user-agent").map(str::to_string);
    check_login_limit(&ip_key, ip, false, user_agent.clone()).await?;
    check_login_limit(&account_key, ip, true, user_agent.clone()).await?;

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
        // One DENIED `identity.login_failed` audit row (task 5,
        // plan gap 2), with no national code, no password and
        // no account attribution. A failing listener is
        // reported, never propagated: the 401 below is
        // identical for a wrong password, an unknown code and
        // a soft-deleted account, audit failure or not.
        let failed = LoginFailed {
            ip,
            user_agent,
            surface: "api",
        };
        if let Err(error) = failed.dispatch().await {
            laravel::report(error);
        }
        return Err(ApiError::invalid_credentials().into_error());
    };

    rate_limit::clear(&account_key).await?;

    // Parity with the web login: if the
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

    Ok(token_response(issued, user.must_change_password))
}

/// The one token-issuing response shape, shared by login (task 5)
/// and refresh (task 6) so the two cannot drift: exactly
/// `{token, token_type: "Bearer", expires_at, expires_in,
/// abilities, must_change_password}`, the plaintext shown this
/// once, `expires_at` ISO-8601 UTC and `expires_in` its
/// remaining seconds. The flag (task 9 of 12) rides both
/// answers to keep one shape: login reports the account's real
/// flag, while refresh is refused for a flagged caller before
/// it can rotate, so a refresh answer's flag is `false` in
/// practice — the value passed is still the caller's actual
/// flag, never a hardcoded constant.
fn token_response(issued: api_tokens::IssuedApiToken, must_change_password: bool) -> Json<serde_json::Value> {
    let now: Timestamp = laravel::now().into();
    let expires_in = (issued.token.expires_at.as_second() - now.as_second()).max(0);

    Json(json!({
        "token": issued.plain_text_token,
        "token_type": "Bearer",
        "expires_at": issued.token.expires_at,
        "expires_in": expires_in,
        "abilities": issued.token.abilities.0,
        "must_change_password": must_change_password,
    }))
}

/// `POST /api/v1/logout` — self-scoped, no ability gate, and
/// reachable while `must_change_password` is set. Two branches,
/// resolved by the dual-auth middleware
/// (`http::middleware::api_logout`), which records them in
/// `api_tokens::logout_context()`:
///
/// - Bearer: revokes the current token's whole family
///   (`revoked_at` on every still-active row of its `family_id`,
///   upstream-sync task 1 of 6 / h-dashboard PR #2399), so a
///   successor minted by a concurrent refresh does not survive
///   logout; the user's other families (other logins/devices)
///   keep working. No `Clear-Site-Data` — the native client has
///   no browser site data to clear.
/// - Session cookie (upstream-sync follow-up, h-dashboard
///   #2448): the web logout sequence — `auth.logout()` clears
///   the session, regenerates the session ID and CSRF token and
///   invalidates the remember-me cookies — and the response
///   carries `Clear-Site-Data: "cache"`, like the web logout.
///   CSRF protection for this branch ran in middleware before
///   the handler, so reaching here means it passed.
/// - Both: the family is revoked and the session is closed,
///   header included, even when the two credentials belong to
///   different accounts — no live credential of either kind
///   remains.
///
/// Both branches answer the same `200 {message}` (upstream
/// answers 204; our shape is kept deliberately). The activity
/// log gets exactly one `logout` row per account whose
/// credential was terminated: one row when both branches are
/// the same account, one each when they differ. A request with
/// neither credential never reaches here (the middleware's
/// 401); a missing context (route miswiring) fails closed with
/// the same 401 and terminates nothing.
pub async fn logout(auth: Auth<User>, request: Request) -> laravel::Result<Response> {
    let Some(context) = api_tokens::logout_context() else {
        return Err(ApiError::unauthenticated().into_error());
    };
    if context.token_user_id.is_none() && context.session_user_id.is_none() {
        return Err(ApiError::unauthenticated().into_error());
    }

    // The recorded session id is re-checked against the guard's
    // user before anything is terminated, so a context that
    // disagrees with the session answers the generic 401 with
    // both credentials untouched.
    if let Some(session_user_id) = context.session_user_id {
        let session_user = auth.user().await?;
        if session_user.is_none_or(|user| user.id != session_user_id || user.deleted_at.is_some()) {
            return Err(ApiError::unauthenticated().into_error());
        }
    }

    // Bearer half next, so a family that cannot be revoked
    // (the token stopped being the caller's) answers the
    // generic 401 with the session still untouched.
    if let Some(token_user_id) = context.token_user_id {
        let Some(current) = api_tokens::current() else {
            return Err(ApiError::unauthenticated().into_error());
        };
        let Some(token_user) = User::query().filter(User::id.eq(token_user_id)).first().await? else {
            return Err(ApiError::unauthenticated().into_error());
        };
        if api_tokens::revoke_family_on_logout(&token_user, current.id)
            .await?
            .is_none()
        {
            return Err(ApiError::unauthenticated().into_error());
        }
    }

    // Session half: `auth` is the session guard (the dual-auth
    // middleware installs no preset user), so this is the web
    // logout itself, remember-token rotation included.
    let closes_session = context.session_user_id.is_some();
    if closes_session {
        auth.logout().await?;
    }

    // One activity row per terminated account, deduplicated
    // when both branches are the same account; a failing
    // listener must not turn a completed logout into a 500.
    let mut logged_out_ids: Vec<i64> = Vec::new();
    for user_id in [context.token_user_id, context.session_user_id].into_iter().flatten() {
        if !logged_out_ids.contains(&user_id) {
            logged_out_ids.push(user_id);
        }
    }
    for user_id in logged_out_ids {
        let logged_out = UserLoggedOut {
            user_id,
            ip: request.ip(),
            user_agent: request.header("user-agent").map(str::to_string),
        };
        if let Err(error) = logged_out.dispatch().await {
            laravel::report(error);
        }
    }

    let response = Response::new(Json(json!({ "message": "با موفقیت خارج شدید." })));
    Ok(if closes_session {
        response.with_header("clear-site-data", CLEAR_SITE_DATA_CACHE)
    } else {
        response
    })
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
/// grace window, no `Idempotency-Key`. A flagged caller
/// (`must_change_password`, task 9 of 12) never reaches here:
/// the must-change middleware answers 403
/// `PASSWORD_CHANGE_REQUIRED` first, so a restricted token
/// cannot be rotated into a fresh one.
pub async fn refresh(Authenticated(user): Authenticated<User>) -> laravel::Result<Json<serde_json::Value>> {
    let Some(current) = api_tokens::current() else {
        return Err(ApiError::unauthenticated().into_error());
    };

    match api_tokens::refresh(&user, current.id).await? {
        api_tokens::RefreshOutcome::Rotated(issued) => Ok(token_response(*issued, user.must_change_password)),
        api_tokens::RefreshOutcome::TooEarly => Err(ApiError::token_refresh_too_early().into_error()),
        api_tokens::RefreshOutcome::Unauthenticated => Err(ApiError::unauthenticated().into_error()),
    }
}

/// `GET /api/v1/me` — self-scoped, behind the token guard, no
/// ability gate. Exactly `{id, name, n_code, abilities, units,
/// must_change_password}` (the flag added in task 9 of 12, read
/// from the reloaded row so a restricted caller can see why
/// everything else is 403):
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
        "must_change_password": user.must_change_password,
    })))
}

/// The structurally validated change-password body.
struct ChangePasswordBody {
    current_password: String,
    new_password: String,
}

/// Strict structural validation against `ChangePasswordRequest`:
/// exactly `current_password` and `new_password`, both strings;
/// unknown fields are named in one 422 `VALIDATION_FAILED`,
/// like the other hand-parsed bodies. The new password's
/// *policy* (8–1024 characters, different from the current
/// one) is not judged here — that is the service's
/// `PASSWORD_POLICY_FAILED`, so the two refusals keep their
/// distinct contract codes. Passwords are never trimmed.
fn parse_change_password_body(body: &serde_json::Value) -> Result<ChangePasswordBody, ApiError> {
    let object = body.as_object().expect("caller checked the object shape");
    let mut errors: BTreeMap<String, Vec<String>> = BTreeMap::new();

    for field in object.keys() {
        if !matches!(field.as_str(), "current_password" | "new_password") {
            push_invalid(&mut errors, field);
        }
    }
    let current_password = match object.get("current_password").and_then(serde_json::Value::as_str) {
        Some(password) => password.to_string(),
        None => {
            push_invalid(&mut errors, "current_password");
            String::new()
        }
    };
    let new_password = match object.get("new_password").and_then(serde_json::Value::as_str) {
        Some(password) => password.to_string(),
        None => {
            push_invalid(&mut errors, "new_password");
            String::new()
        }
    };

    if errors.is_empty() {
        Ok(ChangePasswordBody {
            current_password,
            new_password,
        })
    } else {
        Err(ApiError::validation(errors))
    }
}

/// The one 422 `PASSWORD_POLICY_FAILED` answer, naming
/// `new_password` — shared by the handler's policy pre-check
/// and the service refusal it mirrors.
fn password_policy_failed_error() -> laravel::Error {
    ApiError::password_policy_failed(field_errors(
        "new_password",
        "رمز عبور جدید باید دست‌کم ۸ نویسه و متفاوت از رمز فعلی باشد.",
    ))
    .into_error()
}

/// `POST /api/v1/auth/password/change` — self-scoped, behind
/// the token guard, no ability gate (user/role management task
/// 9 of 12; the shared contract's path and rules, identity
/// v0.8 section 8 — beside the flat login/logout/me naming, a
/// recorded gap). One of the three routes a flagged caller's
/// restricted token may reach, and equally open to an
/// unflagged caller changing their password voluntarily.
///
/// The mutation is the service's `change_own_password`: in one
/// transaction the current password is verified against the
/// locked fresh row, the new hash (bcrypt cost 12) is stored,
/// `must_change_password` is cleared, every API token of the
/// caller — the current one included — is revoked, and one
/// `password_change` audit row (the web flow's type, ids and
/// booleans only, ip/user-agent) is written; the raw password
/// never reaches a log, the audit trail or the response.
/// Success answers `200 {message}` like logout — the caller
/// must log in again with the new password, so there is no
/// token or profile to return.
///
/// Refusals keep their contract codes (identity v0.8
/// section 13): a wrong current password is 422
/// `CURRENT_PASSWORD_INVALID` naming `current_password`, a
/// new password outside the policy (8–1024 characters,
/// different from the current one — the create/reset bounds
/// plus the web form's rule) is 422 `PASSWORD_POLICY_FAILED`
/// naming `new_password`, and structural problems (unknown
/// fields, missing/non-string values, a non-object body) are
/// 422 `VALIDATION_FAILED`. The web form's per-account
/// throttle applies unchanged — five wrong current-password
/// guesses in 15 minutes, the same key and budget as the web
/// surface, so alternating surfaces cannot double the guesses;
/// a policy or structural refusal burns nothing (validation
/// runs first, as on the web), a wrong current password burns
/// one, success clears the budget, and an exhausted budget is
/// 429 `RATE_LIMITED` with `Retry-After` before any password
/// is checked. Authenticated without a token (`acting_as`)
/// fails closed with 401, like the other self-scoped routes.
pub async fn change_password(
    Authenticated(user): Authenticated<User>,
    request: Request,
) -> laravel::Result<Json<serde_json::Value>> {
    if api_tokens::current().is_none() {
        return Err(ApiError::unauthenticated().into_error());
    }
    let body = match json_object_body(&request) {
        Ok(body) => body,
        Err(error) => return Err(error.into_error()),
    };
    let parsed = match parse_change_password_body(&body) {
        Ok(parsed) => parsed,
        Err(error) => return Err(error.into_error()),
    };

    // Policy first, as form validation runs first on the web:
    // a policy refusal is answered before the throttle check
    // and burns no budget. The service re-checks the same
    // policy, so this pre-check cannot be bypassed into a
    // weaker one.
    if user_role_management::validate_new_password(&parsed.current_password, &parsed.new_password).is_err() {
        return Err(password_policy_failed_error());
    }

    // The shared per-account budget is checked before the
    // current password, so a locked-out account cannot burn
    // guesses probing it — the web handler's order.
    let limit = change_password_limit();
    let key = change_password_throttle_key(user.id);
    if let Err(too_many) = rate_limit::check(&key, limit).await? {
        return Err(too_many.into());
    }

    let context = audit_context(&request);
    let outcome =
        user_role_management::change_own_password(&user, &context, &parsed.current_password, &parsed.new_password)
            .await;
    if let Err(error) = outcome {
        if let Some(guard) = error.downcast_ref::<GuardError>() {
            match guard {
                GuardError::CurrentPasswordInvalid => {
                    rate_limit::hit(&key, limit).await?;
                    return Err(ApiError::current_password_invalid(field_errors(
                        "current_password",
                        "رمز عبور فعلی اشتباه است.",
                    ))
                    .into_error());
                }
                GuardError::PasswordPolicyFailed => {
                    return Err(password_policy_failed_error());
                }
                _ => {}
            }
        }
        return Err(map_user_management_error(error));
    }

    // A successful change clears the account's budget (#1719).
    rate_limit::clear(&key).await?;

    Ok(Json(json!({ "message": "رمز عبور با موفقیت تغییر کرد." })))
}

/// One unit as the v1 API returns it (task 8) — an explicit DTO,
/// never the model serialized directly, so no internal column can
/// leak by accident. Exactly these keys, in list and show alike;
/// relation names are `null` when the relation is absent and the
/// timestamps serialize as ISO-8601 UTC.
#[derive(serde::Serialize)]
pub struct ApiUnit {
    pub id: i64,
    pub name: String,
    pub description: Option<String>,
    pub unit_type_id: Option<i64>,
    pub unit_type_name: Option<String>,
    pub region_id: Option<i64>,
    pub region_name: Option<String>,
    pub parent_id: Option<i64>,
    pub parent_name: Option<String>,
    pub lat: Option<f64>,
    pub lng: Option<f64>,
    pub is_active: bool,
    pub can_receive_tickets: bool,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

impl From<Unit> for ApiUnit {
    fn from(unit: Unit) -> Self {
        Self {
            id: unit.id,
            name: unit.name,
            description: unit.description,
            unit_type_id: unit.unit_type_id,
            unit_type_name: unit.unit_type.as_ref().map(|unit_type| unit_type.name.clone()),
            region_id: unit.region_id,
            region_name: unit.region.as_ref().map(|region| region.name.clone()),
            parent_id: unit.parent_id,
            parent_name: unit.parent.as_ref().map(|parent| parent.name.clone()),
            lat: unit.lat,
            lng: unit.lng,
            is_active: unit.is_active,
            can_receive_tickets: unit.can_receive_tickets,
            created_at: unit.created_at,
            updated_at: unit.updated_at,
        }
    }
}

/// The validated query of `GET /api/v1/units`. Parsing is strict
/// by design (unlike the web list's lenient `#[laravel::query]`):
/// an invalid `page`/`per_page`, filter, sort or direction is a
/// 422 naming the field, never a silent clamp or fallback.
struct UnitsQuery {
    search: Option<String>,
    unit_type_id: Option<i64>,
    region_id: Option<i64>,
    parent_id: Option<i64>,
    is_active: Option<bool>,
    sort: String,
    descending: bool,
    per_page: u64,
}

const UNITS_SORTS: [&str; 5] = ["id", "name", "unit_type_name", "region_name", "parent_name"];

fn parse_units_query(request: &Request) -> Result<UnitsQuery, ApiError> {
    let params = query_params(request);
    let mut errors: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut invalid = |field: &str| {
        errors
            .entry(field.to_string())
            .or_default()
            .push("مقدار این فیلد معتبر نیست.".to_string());
    };

    // page is read by the paginator from the request itself; here
    // it is only validated, strictly: a positive whole number.
    if let Some(page) = params.get("page")
        && page
            .parse::<u64>()
            .map_or(true, |page| page == 0 || page > u64::from(u32::MAX))
    {
        invalid("page");
    }

    let per_page = match params.get("per_page") {
        None => 20,
        Some(raw) => match raw.parse::<u64>() {
            Ok(value) if (1..=100).contains(&value) => value,
            _ => {
                invalid("per_page");
                20
            }
        },
    };

    let mut id_filter = |field: &str| match params.get(field) {
        None => None,
        Some(raw) => match raw.parse::<i64>() {
            Ok(value) if value > 0 => Some(value),
            _ => {
                invalid(field);
                None
            }
        },
    };
    let unit_type_id = id_filter("unit_type_id");
    let region_id = id_filter("region_id");
    let parent_id = id_filter("parent_id");

    let is_active = match params.get("is_active").map(String::as_str) {
        None => None,
        Some("true") | Some("1") => Some(true),
        Some("false") | Some("0") => Some(false),
        Some(_) => {
            invalid("is_active");
            None
        }
    };

    let sort = match params.get("sort") {
        None => "id".to_string(),
        Some(raw) if UNITS_SORTS.contains(&raw.as_str()) => raw.clone(),
        Some(_) => {
            invalid("sort");
            "id".to_string()
        }
    };
    let descending = match params.get("direction").map(String::as_str) {
        None | Some("asc") => false,
        Some("desc") => true,
        Some(_) => {
            invalid("direction");
            false
        }
    };

    if errors.is_empty() {
        Ok(UnitsQuery {
            search: params.get("search").cloned().filter(|term| !term.trim().is_empty()),
            unit_type_id,
            region_id,
            parent_id,
            is_active,
            sort,
            descending,
            per_page,
        })
    } else {
        Err(ApiError::validation(errors))
    }
}

/// The raw query parameters (last value wins), percent-decoded.
/// Read directly instead of `Query<T>` so invalid values reach
/// the strict validation above instead of falling back silently.
pub(crate) fn query_params(request: &Request) -> BTreeMap<String, String> {
    let mut params = BTreeMap::new();
    let Some(query) = request.uri().query() else {
        return params;
    };
    for pair in query.split('&').filter(|pair| !pair.is_empty()) {
        let (key, value) = pair.split_once('=').unwrap_or((pair, ""));
        params.insert(percent_decode(key), percent_decode(value));
    }
    params
}

fn percent_decode(raw: &str) -> String {
    let bytes = raw.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        match bytes[index] {
            b'+' => {
                out.push(b' ');
                index += 1;
            }
            b'%' if index + 2 < bytes.len() => {
                let hex = std::str::from_utf8(&bytes[index + 1..index + 3]).unwrap_or("");
                match u8::from_str_radix(hex, 16) {
                    Ok(byte) => {
                        out.push(byte);
                        index += 3;
                    }
                    Err(_) => {
                        out.push(bytes[index]);
                        index += 1;
                    }
                }
            }
            byte => {
                out.push(byte);
                index += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// The ordering for a units sort key — the same allowlist and
/// correlated-subquery pattern as the web list
/// (`handlers::units`), duplicated here because the web handler's
/// helper is private to that module. User input never reaches
/// SQL: the key is allowlisted in `parse_units_query` first.
fn units_sort_order(sort: &str, descending: bool) -> Order {
    match sort {
        "name" => {
            if descending {
                Unit::name.desc()
            } else {
                Unit::name.asc()
            }
        }
        "unit_type_name" => reference_name_order("units", "unit_types", "unit_type_id", descending),
        "region_name" => reference_name_order("units", "regions", "region_id", descending),
        "parent_name" => {
            let name = db::table("units as parent_units")
                .select([col("parent_units.name")])
                .filter(col("parent_units.id").eq(col("units.parent_id")));
            if descending { name.desc() } else { name.asc() }
        }
        _ => {
            if descending {
                Unit::id.desc()
            } else {
                Unit::id.asc()
            }
        }
    }
}

fn reference_name_order(owner: &str, table: &str, foreign_key: &str, descending: bool) -> Order {
    let name = db::table(table)
        .select([col("name")])
        .filter(col(format!("{table}.id")).eq(col(format!("{owner}.{foreign_key}"))));
    if descending { name.desc() } else { name.asc() }
}

/// `GET /api/v1/units` — read-only units list (task 8, the end
/// of the server-side walking skeleton), behind the token guard,
/// the general rate limit and the `units:read` + `organization`
/// gate. Scoped fail-closed to the caller's accessible units
/// (`access::accessible_unit_ids`, no admin shortcut): an empty
/// scope is an empty list, and search/filters only ever narrow
/// that set (always ANDed with it). Pagination is the one v1
/// shape `{data, meta:{current_page, per_page, total,
/// last_page}, links:{first, last, prev, next}}` — `per_page`
/// defaults to 20 and caps at 100, invalid pagination/filter/
/// sort values are 422, and the default order is `id` ascending.
pub async fn units_index(
    Authenticated(user): Authenticated<User>,
    request: Request,
) -> laravel::Result<Json<serde_json::Value>> {
    let query = match parse_units_query(&request) {
        Ok(query) => query,
        Err(error) => return Err(error.into_error()),
    };

    let accessible_ids = access::accessible_unit_ids(&user).await?;
    let mut units = Unit::query()
        .with((Unit::unit_type, Unit::region, Unit::parent))
        .filter(Unit::id.is_in(accessible_ids))
        .filter(query.unit_type_id.map(|id| Unit::unit_type_id.eq(id)))
        .filter(query.region_id.map(|id| Unit::region_id.eq(id)))
        .filter(query.parent_id.map(|id| Unit::parent_id.eq(id)))
        .filter(query.is_active.map(|active| Unit::is_active.eq(active)));

    if let Some(search) = &query.search {
        let words: Vec<&str> = search.split_whitespace().collect();
        if !words.is_empty() {
            units = units.filter(db::all(words.into_iter().map(|word| Unit::name.contains(word))));
        }
    }

    units = units.order_by(units_sort_order(&query.sort, query.descending));
    if query.sort != "id" {
        // Deterministic pages: the sort column alone may tie.
        units = units.order_by(Unit::id.asc());
    }

    let page = units
        .paginate(query.per_page)
        .await?
        .with_query_string()
        .map(ApiUnit::from);

    Ok(Json(json!({
        "data": page.items(),
        "meta": {
            "current_page": page.current_page(),
            "per_page": page.per_page(),
            "total": page.total(),
            "last_page": page.last_page(),
        },
        "links": {
            "first": page.url(1),
            "last": page.url(page.last_page()),
            "prev": page.previous_page_url(),
            "next": page.next_page_url(),
        },
    })))
}

/// `GET /api/v1/units/{id}` — one unit in `{data: {...}}`, same
/// gate and scope as the list. A unit outside the caller's
/// scope, a missing id and a non-numeric id are all the exact
/// same `404 RESOURCE_NOT_FOUND` envelope — existence never
/// leaks, and there is no separate out-of-scope code.
pub async fn units_show(
    Params(id): Params<String>,
    Authenticated(user): Authenticated<User>,
) -> laravel::Result<Json<serde_json::Value>> {
    let Ok(id) = id.parse::<i64>() else {
        return Err(ApiError::not_found().into_error());
    };
    if id <= 0 || !access::accessible_unit_ids(&user).await?.contains(&id) {
        return Err(ApiError::not_found().into_error());
    }

    let unit = Unit::query()
        .with((Unit::unit_type, Unit::region, Unit::parent))
        .find(id)
        .await?;
    let Some(unit) = unit else {
        return Err(ApiError::not_found().into_error());
    };

    Ok(Json(json!({ "data": ApiUnit::from(unit) })))
}

/// One person as the v1 API returns it (task 11) — an explicit
/// DTO, never the model serialized directly. Exactly these keys,
/// in list and show alike: `n_code` masked (first three + last
/// two, like `/me`, never the full code), relation names `null`
/// when absent, `hire_date` a plain date, timestamps ISO-8601
/// UTC. `phone` and `birth_date` deliberately do not return in
/// v1 (PII minimisation, recorded default in the task 11 plan);
/// `has_user_account` is true only for an active account
/// (`deleted_at IS NULL`, checked explicitly — no automatic
/// soft-delete filtering in laravel-rust 0.1.4).
#[derive(serde::Serialize)]
pub struct ApiPerson {
    pub id: i64,
    pub n_code: String,
    pub f_name: String,
    pub l_name: String,
    pub hire_date: Option<String>,
    pub status: String,
    pub t_id: Option<i64>,
    pub tahsil_name: Option<String>,
    pub e_id: Option<i64>,
    pub estekhdam_name: Option<String>,
    pub s_id: Option<i64>,
    pub semat_name: Option<String>,
    pub r_id: Option<i64>,
    pub radif_name: Option<String>,
    pub u_id: Option<i64>,
    pub unit_name: Option<String>,
    pub has_user_account: bool,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

impl From<Person> for ApiPerson {
    fn from(person: Person) -> Self {
        Self {
            id: person.id,
            n_code: national_code::mask_national_code(&person.n_code),
            f_name: person.f_name,
            l_name: person.l_name,
            hire_date: person.hire_date.map(|date| date.to_string()),
            status: person.status,
            t_id: person.t_id,
            tahsil_name: person.tahsil.as_ref().map(|tahsil| tahsil.name.clone()),
            e_id: person.e_id,
            estekhdam_name: person.estekhdam.as_ref().map(|estekhdam| estekhdam.name.clone()),
            s_id: person.s_id,
            semat_name: person.semat.as_ref().map(|semat| semat.name.clone()),
            r_id: person.r_id,
            radif_name: person.radif.as_ref().map(|radif| radif.name.clone()),
            u_id: person.u_id,
            unit_name: person.unit.as_ref().map(|unit| unit.name.clone()),
            has_user_account: person.user.as_ref().is_some_and(|user| user.deleted_at.is_none()),
            created_at: person.created_at,
            updated_at: person.updated_at,
        }
    }
}

/// The validated query of `GET /api/v1/persons` — strict like
/// the units list: an invalid `page`/`per_page`, filter, sort
/// or direction is a 422 naming the field, never a silent clamp
/// or fallback. `n_code` is deliberately not a sort key: the
/// returned value is masked, so sorting by it would be
/// meaningless and sorting by the full code would leak its
/// order (recorded default in the task 11 plan).
struct PersonsQuery {
    search: Option<String>,
    t_id: Option<i64>,
    e_id: Option<i64>,
    s_id: Option<i64>,
    r_id: Option<i64>,
    u_id: Option<i64>,
    status: Option<String>,
    sort: String,
    descending: bool,
    per_page: u64,
}

const PERSONS_SORTS: [&str; 8] = [
    "id",
    "f_name",
    "l_name",
    "tahsil_name",
    "estekhdam_name",
    "semat_name",
    "radif_name",
    "unit_name",
];

fn parse_persons_query(request: &Request) -> Result<PersonsQuery, ApiError> {
    let params = query_params(request);
    let mut errors: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut invalid = |field: &str| {
        errors
            .entry(field.to_string())
            .or_default()
            .push("مقدار این فیلد معتبر نیست.".to_string());
    };

    if let Some(page) = params.get("page")
        && page
            .parse::<u64>()
            .map_or(true, |page| page == 0 || page > u64::from(u32::MAX))
    {
        invalid("page");
    }

    let per_page = match params.get("per_page") {
        None => 20,
        Some(raw) => match raw.parse::<u64>() {
            Ok(value) if (1..=100).contains(&value) => value,
            _ => {
                invalid("per_page");
                20
            }
        },
    };

    let mut id_filter = |field: &str| match params.get(field) {
        None => None,
        Some(raw) => match raw.parse::<i64>() {
            Ok(value) if value > 0 => Some(value),
            _ => {
                invalid(field);
                None
            }
        },
    };
    let t_id = id_filter("t_id");
    let e_id = id_filter("e_id");
    let s_id = id_filter("s_id");
    let r_id = id_filter("r_id");
    let u_id = id_filter("u_id");

    let status = match params.get("status").map(String::as_str) {
        None => None,
        Some(value @ ("active" | "inactive" | "retired")) => Some(value.to_string()),
        Some(_) => {
            invalid("status");
            None
        }
    };

    let sort = match params.get("sort") {
        None => "id".to_string(),
        Some(raw) if PERSONS_SORTS.contains(&raw.as_str()) => raw.clone(),
        Some(_) => {
            invalid("sort");
            "id".to_string()
        }
    };
    let descending = match params.get("direction").map(String::as_str) {
        None | Some("asc") => false,
        Some("desc") => true,
        Some(_) => {
            invalid("direction");
            false
        }
    };

    if errors.is_empty() {
        Ok(PersonsQuery {
            search: params.get("search").cloned().filter(|term| !term.trim().is_empty()),
            t_id,
            e_id,
            s_id,
            r_id,
            u_id,
            status,
            sort,
            descending,
            per_page,
        })
    } else {
        Err(ApiError::validation(errors))
    }
}

/// The ordering for a persons sort key — the web list's
/// allowlist minus `n_code` (see `PersonsQuery`), with the same
/// correlated-subquery pattern. User input never reaches SQL:
/// the key is allowlisted in `parse_persons_query` first.
fn persons_sort_order(sort: &str, descending: bool) -> Order {
    match sort {
        "f_name" => {
            if descending {
                Person::f_name.desc()
            } else {
                Person::f_name.asc()
            }
        }
        "l_name" => {
            if descending {
                Person::l_name.desc()
            } else {
                Person::l_name.asc()
            }
        }
        "tahsil_name" => reference_name_order("persons", "tahsils", "t_id", descending),
        "estekhdam_name" => reference_name_order("persons", "estekhdams", "e_id", descending),
        "semat_name" => reference_name_order("persons", "semats", "s_id", descending),
        "radif_name" => reference_name_order("persons", "radifs", "r_id", descending),
        "unit_name" => reference_name_order("persons", "units", "u_id", descending),
        _ => {
            if descending {
                Person::id.desc()
            } else {
                Person::id.asc()
            }
        }
    }
}

/// `GET /api/v1/persons` — read-only persons list (task 11),
/// behind the token guard, the general rate limit and the
/// `persons:read` + `kargozini`/`manage_personnel` gate (both
/// halves required; the ability only attenuates). Scoped
/// fail-closed to persons whose `u_id` is in the caller's
/// accessible units (`access::accessible_unit_ids`, no admin
/// shortcut): a person with no unit is not listed, an empty
/// scope is an empty list, and search/filters only ever narrow
/// that set (always ANDed with it — a `u_id` filter outside the
/// scope is an empty result, not an error and not a leak).
/// Search matches `n_code`/`f_name`/`l_name` like the web list,
/// Persian/Arabic digits normalized. Pagination is the one v1
/// shape; invalid pagination/filter/sort values are 422, and
/// the default order is `id` ascending.
pub async fn persons_index(
    Authenticated(user): Authenticated<User>,
    request: Request,
) -> laravel::Result<Json<serde_json::Value>> {
    let query = match parse_persons_query(&request) {
        Ok(query) => query,
        Err(error) => return Err(error.into_error()),
    };

    let accessible_ids = access::accessible_unit_ids(&user).await?;
    let mut persons = Person::query()
        .with((
            Person::tahsil,
            Person::estekhdam,
            Person::semat,
            Person::radif,
            Person::unit,
            Person::user,
        ))
        .filter(Person::u_id.is_in(accessible_ids))
        .filter(query.t_id.map(|id| Person::t_id.eq(id)))
        .filter(query.e_id.map(|id| Person::e_id.eq(id)))
        .filter(query.s_id.map(|id| Person::s_id.eq(id)))
        .filter(query.r_id.map(|id| Person::r_id.eq(id)))
        .filter(query.u_id.map(|id| Person::u_id.eq(id)))
        .filter(query.status.clone().map(|status| Person::status.eq(status)));

    if let Some(search) = &query.search {
        let normalized = national_code::normalize_national_code(search);
        let words: Vec<&str> = normalized.split_whitespace().collect();
        if !words.is_empty() {
            persons = persons.filter(db::all(words.into_iter().map(|word| {
                db::any([
                    Person::n_code.contains(word),
                    Person::f_name.contains(word),
                    Person::l_name.contains(word),
                ])
            })));
        }
    }

    persons = persons.order_by(persons_sort_order(&query.sort, query.descending));
    if query.sort != "id" {
        // Deterministic pages: the sort column alone may tie.
        persons = persons.order_by(Person::id.asc());
    }

    let page = persons
        .paginate(query.per_page)
        .await?
        .with_query_string()
        .map(ApiPerson::from);

    Ok(Json(json!({
        "data": page.items(),
        "meta": {
            "current_page": page.current_page(),
            "per_page": page.per_page(),
            "total": page.total(),
            "last_page": page.last_page(),
        },
        "links": {
            "first": page.url(1),
            "last": page.url(page.last_page()),
            "prev": page.previous_page_url(),
            "next": page.next_page_url(),
        },
    })))
}

/// `GET /api/v1/persons/{id}` — one person in `{data: {...}}`,
/// same gate and scope as the list. A person outside the
/// caller's scope (including one with no unit), a missing id
/// and a non-numeric id are all the exact same
/// `404 RESOURCE_NOT_FOUND` envelope — existence never leaks,
/// and there is no separate out-of-scope code.
pub async fn persons_show(
    Params(id): Params<String>,
    Authenticated(user): Authenticated<User>,
) -> laravel::Result<Json<serde_json::Value>> {
    let Ok(id) = id.parse::<i64>() else {
        return Err(ApiError::not_found().into_error());
    };
    if id <= 0 {
        return Err(ApiError::not_found().into_error());
    }

    let accessible_ids = access::accessible_unit_ids(&user).await?;
    let person = Person::query()
        .with((
            Person::tahsil,
            Person::estekhdam,
            Person::semat,
            Person::radif,
            Person::unit,
            Person::user,
        ))
        .filter(Person::id.eq(id))
        .filter(Person::u_id.is_in(accessible_ids))
        .first()
        .await?;
    let Some(person) = person else {
        return Err(ApiError::not_found().into_error());
    };

    Ok(Json(json!({ "data": ApiPerson::from(person) })))
}

/// One role or direct permission as the user DTO carries it
/// (user/role management task 4 of 12): exactly `{id, name,
/// label}`. The `label` column is nullable in the database
/// (PHP display metadata); the contract requires a string, so
/// a missing label falls back to the name.
#[derive(serde::Serialize)]
pub struct ApiNamedSummary {
    pub id: i64,
    pub name: String,
    pub label: String,
}

/// One unit membership as the user DTO carries it: exactly
/// `{id, name, role, is_primary}`, like `/me`.
#[derive(serde::Serialize)]
pub struct ApiUserUnit {
    pub id: i64,
    pub name: String,
    pub role: String,
    pub is_primary: bool,
}

/// One user account as the v1 API returns it (user/role
/// management task 4 of 12) — an explicit DTO, never the model
/// serialized directly. Exactly these keys, in list and show
/// alike: `n_code` masked (first three + last two, never the
/// full code), `name`/`person_id` from the linked person,
/// `is_active` false for a soft-deleted account, roles and
/// direct permissions as `{id, name, label}` summaries, unit
/// memberships as in `/me`, timestamps ISO-8601 UTC. The
/// password, `settings`, `phone` and `birth_date` never leave.
#[derive(serde::Serialize)]
pub struct ApiUser {
    pub id: i64,
    pub person_id: i64,
    pub name: String,
    pub n_code: String,
    pub is_active: bool,
    pub must_change_password: bool,
    pub roles: Vec<ApiNamedSummary>,
    pub direct_permissions: Vec<ApiNamedSummary>,
    pub units: Vec<ApiUserUnit>,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

/// One `model_has_roles` / `model_has_permissions` row joined
/// to its role/permission, for batch DTO assembly.
#[derive(db::FromRow)]
struct UserNamedRow {
    model_id: i64,
    id: i64,
    name: String,
    label: Option<String>,
}

/// One `user_units` row joined to its unit, for batch DTO
/// assembly.
#[derive(db::FromRow)]
struct UserUnitRow {
    user_id: i64,
    id: i64,
    name: String,
    role: String,
    is_primary: bool,
}

/// Assemble the DTOs for a page (or one) of users with three
/// batch queries — roles, direct permissions, unit
/// memberships — instead of three queries per user. Roles and
/// permissions are guard `web` only, like every other read of
/// those tables; each summary list is in id order. The person
/// must be eager-loaded (`.with(User::person)`).
pub(crate) async fn api_users(users: Vec<User>) -> laravel::Result<Vec<ApiUser>> {
    let user_ids: Vec<i64> = users.iter().map(|user| user.id).collect();

    let role_rows: Vec<UserNamedRow> = db::table("model_has_roles")
        .select([
            col("model_has_roles.model_id"),
            col("roles.id"),
            col("roles.name"),
            col("roles.label"),
        ])
        .join("roles", col("roles.id").eq(col("model_has_roles.role_id")))
        .filter(
            col("model_has_roles.model_type").eq(authorization::USER_MORPH)
                & col("model_has_roles.model_id").is_in(&user_ids)
                & col("roles.guard_name").eq(authorization::GUARD),
        )
        .get()
        .await?;
    let permission_rows: Vec<UserNamedRow> = db::table("model_has_permissions")
        .select([
            col("model_has_permissions.model_id"),
            col("permissions.id"),
            col("permissions.name"),
            col("permissions.label"),
        ])
        .join(
            "permissions",
            col("permissions.id").eq(col("model_has_permissions.permission_id")),
        )
        .filter(
            col("model_has_permissions.model_type").eq(authorization::USER_MORPH)
                & col("model_has_permissions.model_id").is_in(&user_ids)
                & col("permissions.guard_name").eq(authorization::GUARD),
        )
        .get()
        .await?;
    let unit_rows: Vec<UserUnitRow> = db::table("user_units")
        .select([
            col("user_units.user_id"),
            col("units.id"),
            col("units.name"),
            col("user_units.role"),
            col("user_units.is_primary"),
        ])
        .join("units", col("units.id").eq(col("user_units.unit_id")))
        .filter(col("user_units.user_id").is_in(&user_ids))
        .get()
        .await?;

    let summaries = |rows: &[UserNamedRow], user_id: i64| {
        let mut summaries: Vec<ApiNamedSummary> = rows
            .iter()
            .filter(|row| row.model_id == user_id)
            .map(|row| ApiNamedSummary {
                id: row.id,
                name: row.name.clone(),
                label: row.label.clone().unwrap_or_else(|| row.name.clone()),
            })
            .collect();
        summaries.sort_by_key(|summary| summary.id);
        summaries
    };

    Ok(users
        .into_iter()
        .map(|user| {
            let mut units: Vec<ApiUserUnit> = unit_rows
                .iter()
                .filter(|row| row.user_id == user.id)
                .map(|row| ApiUserUnit {
                    id: row.id,
                    name: row.name.clone(),
                    role: row.role.clone(),
                    is_primary: row.is_primary,
                })
                .collect();
            units.sort_by_key(|unit| unit.id);
            ApiUser {
                id: user.id,
                person_id: user.person.try_loaded().map(|person| person.id).unwrap_or(0),
                name: user.display_name(),
                n_code: national_code::mask_national_code(&user.n_code),
                is_active: user.deleted_at.is_none(),
                must_change_password: user.must_change_password,
                roles: summaries(&role_rows, user.id),
                direct_permissions: summaries(&permission_rows, user.id),
                units,
                created_at: user.created_at,
                updated_at: user.updated_at,
            }
        })
        .collect())
}

/// The validated query of `GET /api/v1/users` — strict like
/// the units/persons lists: an invalid `page`/`per_page`,
/// filter, sort or direction is a 422 naming the field, never
/// a silent clamp or fallback. `status` defaults to `all`
/// (soft-deleted accounts are listed, `is_active: false`);
/// `n_code` is not a sort key (the returned value is masked).
struct UsersQuery {
    search: Option<String>,
    status: String,
    role_id: Option<i64>,
    unit_id: Option<i64>,
    sort: String,
    descending: bool,
    per_page: u64,
}

const USERS_SORTS: [&str; 4] = ["id", "name", "created_at", "updated_at"];

fn parse_users_query(request: &Request) -> Result<UsersQuery, ApiError> {
    let params = query_params(request);
    let mut errors: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut invalid = |field: &str| {
        errors
            .entry(field.to_string())
            .or_default()
            .push("مقدار این فیلد معتبر نیست.".to_string());
    };

    if let Some(page) = params.get("page")
        && page
            .parse::<u64>()
            .map_or(true, |page| page == 0 || page > u64::from(u32::MAX))
    {
        invalid("page");
    }

    let per_page = match params.get("per_page") {
        None => 20,
        Some(raw) => match raw.parse::<u64>() {
            Ok(value) if (1..=100).contains(&value) => value,
            _ => {
                invalid("per_page");
                20
            }
        },
    };

    let mut id_filter = |field: &str| match params.get(field) {
        None => None,
        Some(raw) => match raw.parse::<i64>() {
            Ok(value) if value > 0 => Some(value),
            _ => {
                invalid(field);
                None
            }
        },
    };
    let role_id = id_filter("role_id");
    let unit_id = id_filter("unit_id");

    let status = match params.get("status").map(String::as_str) {
        None => "all".to_string(),
        Some(value @ ("active" | "inactive" | "all")) => value.to_string(),
        Some(_) => {
            invalid("status");
            "all".to_string()
        }
    };

    let sort = match params.get("sort") {
        None => "id".to_string(),
        Some(raw) if USERS_SORTS.contains(&raw.as_str()) => raw.clone(),
        Some(_) => {
            invalid("sort");
            "id".to_string()
        }
    };
    let descending = match params.get("direction").map(String::as_str) {
        None | Some("asc") => false,
        Some("desc") => true,
        Some(_) => {
            invalid("direction");
            false
        }
    };

    if errors.is_empty() {
        Ok(UsersQuery {
            search: params.get("search").cloned().filter(|term| !term.trim().is_empty()),
            status,
            role_id,
            unit_id,
            sort,
            descending,
            per_page,
        })
    } else {
        Err(ApiError::validation(errors))
    }
}

/// The search condition on the linked person, shared by the
/// users list and person-candidates: every whitespace-separated
/// word must match the person name (`f_name` or `l_name`), and
/// a word of digits (Persian/Arabic digits normalized) also
/// matches the national code. A blank search is no condition.
fn person_search_words(search: &str) -> Vec<String> {
    national_code::normalize_national_code(search)
        .split_whitespace()
        .map(str::to_string)
        .collect()
}

/// `GET /api/v1/users` — the read-only users list (user/role
/// management task 4 of 12), behind the token guard, the
/// general rate limit and the `users:read` + `manage_users`
/// gate (both halves required; the ability only attenuates).
/// Scoped fail-closed by decision 4 (person unit OR a unit
/// membership inside the caller's accessible units, no admin
/// shortcut): an empty scope is an empty list, and
/// search/filters only ever narrow that set — a `unit_id`
/// filter outside the scope is an empty page, not an error
/// and not a leak. `status` filters active/inactive/all
/// (default all). Pagination is the one v1 shape; invalid
/// pagination/filter/sort values are 422, and the default
/// order is `id` ascending (`id` ascending breaks sort ties).
pub async fn users_index(
    Authenticated(user): Authenticated<User>,
    request: Request,
) -> laravel::Result<Json<serde_json::Value>> {
    let query = match parse_users_query(&request) {
        Ok(query) => query,
        Err(error) => return Err(error.into_error()),
    };

    let accessible_ids = access::accessible_unit_ids(&user).await?;
    // Decision 4 scope: the person's unit OR any membership
    // inside the accessible units; an empty set matches nobody.
    let in_scope = || {
        User::person.exists_where(Person::u_id.is_in(accessible_ids.clone()))
            | User::units.exists_where(Unit::id.is_in(accessible_ids.clone()))
    };
    let mut users = User::query()
        .with(User::person)
        .filter(in_scope())
        .filter(match query.status.as_str() {
            "active" => Some(User::deleted_at.is_null()),
            "inactive" => Some(User::deleted_at.is_not_null()),
            _ => None,
        });

    if let Some(role_id) = query.role_id {
        let holder_ids: Vec<i64> = db::table("model_has_roles")
            .filter(col("model_type").eq(authorization::USER_MORPH) & col("role_id").eq(role_id))
            .pluck("model_id")
            .await?;
        users = users.filter(User::id.is_in(holder_ids));
    }
    if let Some(unit_id) = query.unit_id {
        // A unit outside the scope yields an empty page: the
        // filter never widens (or probes) beyond the scope.
        let member_ids: Vec<i64> = if accessible_ids.contains(&unit_id) {
            db::table("user_units")
                .filter(col("unit_id").eq(unit_id))
                .pluck("user_id")
                .await?
        } else {
            Vec::new()
        };
        users = users.filter(User::id.is_in(member_ids));
    }
    if let Some(search) = &query.search {
        let words = person_search_words(search);
        if !words.is_empty() {
            users = users.filter(db::all(words.into_iter().map(|word| {
                let name = Person::f_name.contains(&word) | Person::l_name.contains(&word);
                let person = if word.bytes().all(|byte| byte.is_ascii_digit()) {
                    name | Person::n_code.contains(&word)
                } else {
                    name
                };
                User::person.exists_where(person)
            })));
        }
    }

    users = match query.sort.as_str() {
        "name" => {
            // The person's first, then last name, via correlated
            // subqueries on the national-code join (the same
            // pattern as the reference-name sorts).
            let first = db::table("persons")
                .select([col("persons.f_name")])
                .filter(col("persons.n_code").eq(col("users.n_code")));
            let last = db::table("persons")
                .select([col("persons.l_name")])
                .filter(col("persons.n_code").eq(col("users.n_code")));
            if query.descending {
                users.order_by(first.desc()).order_by(last.desc())
            } else {
                users.order_by(first.asc()).order_by(last.asc())
            }
        }
        "created_at" => users.order_by(if query.descending {
            User::created_at.desc()
        } else {
            User::created_at.asc()
        }),
        "updated_at" => users.order_by(if query.descending {
            User::updated_at.desc()
        } else {
            User::updated_at.asc()
        }),
        _ => users.order_by(if query.descending {
            User::id.desc()
        } else {
            User::id.asc()
        }),
    };
    if query.sort != "id" {
        // Deterministic pages: the sort column alone may tie.
        users = users.order_by(User::id.asc());
    }

    let page = users.paginate(query.per_page).await?.with_query_string();
    let data = api_users(page.items().to_vec()).await?;

    Ok(Json(json!({
        "data": data,
        "meta": {
            "current_page": page.current_page(),
            "per_page": page.per_page(),
            "total": page.total(),
            "last_page": page.last_page(),
        },
        "links": {
            "first": page.url(1),
            "last": page.url(page.last_page()),
            "prev": page.previous_page_url(),
            "next": page.next_page_url(),
        },
    })))
}

/// `GET /api/v1/users/{id}` — one user in `{data: {...}}`,
/// same gate and scope as the list, with the contract's
/// `ETag` header (opaque, derived from the id and
/// `updated_at`; users have no internal version column, so
/// `updated_at` is the validator until the write task adds
/// one). This is an ordinary read: a soft-deleted account,
/// a user outside the caller's scope, a missing id and a
/// non-numeric id are all the exact same
/// `404 RESOURCE_NOT_FOUND` envelope — existence never leaks,
/// and there is no separate out-of-scope code. (Inactive
/// accounts are still visible in the list with
/// `status=inactive`; restore in task 6 resolves its target
/// separately.)
pub async fn users_show(
    Params(id): Params<String>,
    Authenticated(user): Authenticated<User>,
) -> laravel::Result<Response> {
    let Ok(id) = id.parse::<i64>() else {
        return Err(ApiError::not_found().into_error());
    };
    if id <= 0 {
        return Err(ApiError::not_found().into_error());
    }

    let accessible_ids = access::accessible_unit_ids(&user).await?;
    let in_scope = || {
        User::person.exists_where(Person::u_id.is_in(accessible_ids.clone()))
            | User::units.exists_where(Unit::id.is_in(accessible_ids.clone()))
    };
    let target = User::query()
        .with(User::person)
        .filter(User::id.eq(id))
        .filter(User::deleted_at.is_null())
        .filter(in_scope())
        .first()
        .await?;
    let Some(target) = target else {
        return Err(ApiError::not_found().into_error());
    };

    let etag = user_etag(&target);
    let mut data = api_users(vec![target]).await?;
    let data = data.pop().expect("one user in, one DTO out");
    Ok(Response::new(Json(json!({ "data": data }))).with_header("etag", etag))
}

/// One person who can be given an account, as the picker
/// returns it (user/role management task 4 of 12) — an
/// explicit DTO with exactly these keys: name, unit and
/// masked `n_code` only, never `phone` or `birth_date`.
#[derive(serde::Serialize)]
pub struct ApiPersonCandidate {
    pub person_id: i64,
    pub name: String,
    pub n_code: String,
    pub unit_id: i64,
    pub unit_name: String,
}

impl From<Person> for ApiPersonCandidate {
    fn from(person: Person) -> Self {
        Self {
            person_id: person.id,
            name: person.full_name(),
            n_code: national_code::mask_national_code(&person.n_code),
            // The scope filter guarantees a unit inside the
            // accessible set, so both are present; the
            // fallbacks only keep a broken row from panicking.
            unit_id: person.u_id.unwrap_or(0),
            unit_name: person.unit.as_ref().map(|unit| unit.name.clone()).unwrap_or_default(),
        }
    }
}

/// The validated query of `GET /api/v1/users/person-candidates`
/// — strict like the other v1 lists. Sort is `id` or `name`
/// only (the contract's allowlist for the picker).
struct PersonCandidatesQuery {
    search: Option<String>,
    unit_id: Option<i64>,
    sort: String,
    descending: bool,
    per_page: u64,
}

const PERSON_CANDIDATES_SORTS: [&str; 2] = ["id", "name"];

fn parse_person_candidates_query(request: &Request) -> Result<PersonCandidatesQuery, ApiError> {
    let params = query_params(request);
    let mut errors: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut invalid = |field: &str| {
        errors
            .entry(field.to_string())
            .or_default()
            .push("مقدار این فیلد معتبر نیست.".to_string());
    };

    if let Some(page) = params.get("page")
        && page
            .parse::<u64>()
            .map_or(true, |page| page == 0 || page > u64::from(u32::MAX))
    {
        invalid("page");
    }

    let per_page = match params.get("per_page") {
        None => 20,
        Some(raw) => match raw.parse::<u64>() {
            Ok(value) if (1..=100).contains(&value) => value,
            _ => {
                invalid("per_page");
                20
            }
        },
    };

    let unit_id = match params.get("unit_id") {
        None => None,
        Some(raw) => match raw.parse::<i64>() {
            Ok(value) if value > 0 => Some(value),
            _ => {
                invalid("unit_id");
                None
            }
        },
    };

    let sort = match params.get("sort") {
        None => "id".to_string(),
        Some(raw) if PERSON_CANDIDATES_SORTS.contains(&raw.as_str()) => raw.clone(),
        Some(_) => {
            invalid("sort");
            "id".to_string()
        }
    };
    let descending = match params.get("direction").map(String::as_str) {
        None | Some("asc") => false,
        Some("desc") => true,
        Some(_) => {
            invalid("direction");
            false
        }
    };

    if errors.is_empty() {
        Ok(PersonCandidatesQuery {
            search: params.get("search").cloned().filter(|term| !term.trim().is_empty()),
            unit_id,
            sort,
            descending,
            per_page,
        })
    } else {
        Err(ApiError::validation(errors))
    }
}

/// `GET /api/v1/users/person-candidates` — the create-account
/// picker (user/role management task 4 of 12), same gate as
/// the users list. The literal path is routed before
/// `/users/{id}`, so `person-candidates` is never read as a
/// user id. Persons whose `u_id` is inside the caller's
/// accessible units and who have NO account at all: a person
/// with a soft-deleted account is not a candidate either —
/// the plan's matrix says "without an existing account" and
/// the service layer refuses to recreate one (restore, don't
/// recreate), so offering them here would dead-end at create.
/// (The contract text says "no active account"; that wording
/// is the recorded gap, the plan/service behavior wins.)
/// Search and the `unit_id` filter only narrow the scope (a
/// unit outside it is an empty page); pagination is the one
/// v1 shape with strict 422s.
pub async fn users_person_candidates(
    Authenticated(user): Authenticated<User>,
    request: Request,
) -> laravel::Result<Json<serde_json::Value>> {
    let query = match parse_person_candidates_query(&request) {
        Ok(query) => query,
        Err(error) => return Err(error.into_error()),
    };

    let accessible_ids = access::accessible_unit_ids(&user).await?;
    let mut persons = Person::query()
        .with(Person::unit)
        .filter(Person::u_id.is_in(accessible_ids))
        .doesnt_have(Person::user)
        .filter(query.unit_id.map(|id| Person::u_id.eq(id)));

    if let Some(search) = &query.search {
        let words = person_search_words(search);
        if !words.is_empty() {
            persons = persons.filter(db::all(words.into_iter().map(|word| {
                let name = Person::f_name.contains(&word) | Person::l_name.contains(&word);
                if word.bytes().all(|byte| byte.is_ascii_digit()) {
                    name | Person::n_code.contains(&word)
                } else {
                    name
                }
            })));
        }
    }

    persons = match query.sort.as_str() {
        "name" => {
            if query.descending {
                persons.order_by(Person::f_name.desc()).order_by(Person::l_name.desc())
            } else {
                persons.order_by(Person::f_name.asc()).order_by(Person::l_name.asc())
            }
        }
        _ => persons.order_by(if query.descending {
            Person::id.desc()
        } else {
            Person::id.asc()
        }),
    };
    if query.sort != "id" {
        persons = persons.order_by(Person::id.asc());
    }

    let page = persons
        .paginate(query.per_page)
        .await?
        .with_query_string()
        .map(ApiPersonCandidate::from);

    Ok(Json(json!({
        "data": page.items(),
        "meta": {
            "current_page": page.current_page(),
            "per_page": page.per_page(),
            "total": page.total(),
            "last_page": page.last_page(),
        },
        "links": {
            "first": page.url(1),
            "last": page.url(page.last_page()),
            "prev": page.previous_page_url(),
            "next": page.next_page_url(),
        },
    })))
}

/// The route identity stored on `idempotency_keys` rows for
/// user creation. The table is generic — `(user_id, route,
/// key)` with only the SHA-256 of the canonical request body
/// and the stored response — so this endpoint reuses it
/// without any tickets-specific behaviour.
const CREATE_USER_ROUTE: &str = "POST /api/v1/users";

/// `POST /api/v1/users` — create a user account from a person
/// (user/role management task 5 of 12), behind the token
/// guard, the general rate limit and the dual write gate
/// (`users:write` + `manage_users` AND `roles:write` +
/// `manage_roles`; assigning roles/permissions is privilege
/// assignment, so both halves of both gates are required).
///
/// The handler owns everything the service layer deliberately
/// does not: strict body validation (`additionalProperties:
/// false`, no silent clamp or fix), step-up (`current_password`
/// is always required for creation — missing, empty or wrong
/// is `403 STEP_UP_REQUIRED`, never a 422, and no account is
/// created), organizational scope (the person's `u_id` inside
/// the caller's accessible units, no admin shortcut; a person
/// outside scope, with no unit, or missing is the identical
/// `404 RESOURCE_NOT_FOUND`), unit-membership scope (unknown
/// unit `422 SCOPE_INVALID`, an existing unit beyond the
/// caller's authority `403 SCOPE_OUT_OF_AUTHORITY`, an
/// inactive unit, a duplicate or more than one
/// primary `422 SCOPE_INVALID`) and `Idempotency-Key`
/// (8–128 chars, 24 hours, scoped to user + route + key;
/// replaying the same key with the same body returns the
/// same `201` without a second account or audit row, the
/// same key with a different body is `409 CONFLICT`). The
/// mutation itself — ceiling, admin reservation, transaction,
/// audit — is `user_role_management::create_user`, the one
/// mutation path; its typed `GuardError`s map onto the ADR-2
/// envelope here (unknown role `404 ROLE_NOT_FOUND`, unknown
/// permission `404 PERMISSION_NOT_FOUND`, a person who
/// already has an account, soft-deleted included, `409
/// CONFLICT`, a ceiling refusal `403 AUTH_FORBIDDEN`).
///
/// Success is `201 {data: {...}}` with the exact task-4 DTO
/// and the same `ETag` form as show. The initial password is
/// write-only: it is never returned, logged or audited, and
/// the account starts with `must_change_password: true`.
pub async fn users_create(Authenticated(user): Authenticated<User>, request: Request) -> laravel::Result<Response> {
    // The key is validated before anything else: a malformed
    // key must not create an account the client believes is
    // replay-safe.
    let idempotency_key = match request.header("idempotency-key") {
        None => None,
        Some(key) if (8..=128).contains(&key.chars().count()) => Some(key.to_string()),
        Some(_) => {
            return Err(ApiError::validation(field_errors(
                "idempotency_key",
                "کلید Idempotency-Key باید بین ۸ تا ۱۲۸ نویسه باشد.",
            ))
            .into_error());
        }
    };

    // The raw body is parsed by hand: the framework's typed
    // input would trim strings, convert empty strings to null
    // and silently ignore unknown fields, none of which this
    // contract allows (passwords are exact, unknown fields
    // are a 422, a missing step-up password is a 403).
    let body = match json_object_body(&request) {
        Ok(body) => body,
        Err(error) => return Err(error.into_error()),
    };
    let request_hash = hex::encode(Sha256::digest(
        serde_json::to_string(&canonical_json(&body))
            .unwrap_or_default()
            .as_bytes(),
    ));

    // Idempotency is resolved before validation and step-up:
    // a replay carries the identical body (step-up password
    // included, proven by the hash), so it returns the stored
    // 201 even though the person now has an account; a
    // different body under the same key is a 409 whatever it
    // contains. The reservation row is inserted before the
    // mutation so concurrent duplicates collide on the unique
    // `(user_id, route, key)` triple instead of both creating;
    // it is deleted again if creation fails, so a refused
    // request never burns the key.
    let mut reservation: Option<IdempotencyKey> = None;
    if let Some(key) = &idempotency_key {
        if let Some(existing) = find_idempotency_key(user.id, CREATE_USER_ROUTE, key).await? {
            match idempotency_replay(&existing, &request_hash, "user") {
                IdempotencyReplay::Replay(response) => return Ok(response),
                IdempotencyReplay::Conflict => return Err(ApiError::conflict().into_error()),
                IdempotencyReplay::Expired => {
                    db::table("idempotency_keys")
                        .filter(col("id").eq(existing.id))
                        .delete()
                        .await?;
                }
            }
        }
        match create!(IdempotencyKey {
            user_id: user.id,
            route: CREATE_USER_ROUTE.to_string(),
            key_value: key.clone(),
            request_hash: request_hash.clone(),
            response_status: None,
            response_body: None,
            expires_at: laravel::now() + 24.hours(),
        })
        .await
        {
            Ok(row) => reservation = Some(row),
            Err(error) if db::is_unique_violation(&error) => {
                // A concurrent request reserved the key first.
                let Some(existing) = find_idempotency_key(user.id, CREATE_USER_ROUTE, key).await? else {
                    return Err(ApiError::conflict().into_error());
                };
                return match idempotency_replay(&existing, &request_hash, "user") {
                    IdempotencyReplay::Replay(response) => Ok(response),
                    _ => Err(ApiError::conflict().into_error()),
                };
            }
            Err(error) => return Err(error),
        }
    }

    let context = audit_context(&request);
    match create_user_from_body(&user, &context, &body).await {
        Ok((response_body, etag)) => {
            if let Some(mut row) = reservation {
                // The account exists; failing to record the
                // response only degrades replay (the key stays
                // reserved until expiry), so report it and
                // still answer the 201 the client earned.
                if let Err(error) = laravel::model::update!(row {
                    response_status: Some(201),
                    response_body: Some(response_body.clone()),
                })
                .await
                {
                    laravel::report(error);
                }
            }
            Ok(created_user_response(response_body, Some(etag)))
        }
        Err(error) => {
            if let Some(row) = reservation {
                let _ = db::table("idempotency_keys")
                    .filter(col("id").eq(row.id))
                    .delete()
                    .await;
            }
            Err(error)
        }
    }
}

/// What a stored idempotency row means for this request.
pub(crate) enum IdempotencyReplay {
    /// Same body, completed: answer the stored 201 again.
    Replay(Response),
    /// Different body, or the first request is still in
    /// flight: `409 CONFLICT`.
    Conflict,
    /// Past the 24-hour retention: treat as a new request.
    Expired,
}

pub(crate) fn idempotency_replay(existing: &IdempotencyKey, request_hash: &str, etag_kind: &str) -> IdempotencyReplay {
    let now: Timestamp = laravel::now().into();
    if existing.expires_at.as_second() <= now.as_second() {
        return IdempotencyReplay::Expired;
    }
    if existing.request_hash != request_hash {
        return IdempotencyReplay::Conflict;
    }
    match (&existing.response_status, &existing.response_body) {
        (Some(201), Some(body)) => {
            IdempotencyReplay::Replay(created_user_response(body.clone(), etag_from_stored(body, etag_kind)))
        }
        _ => IdempotencyReplay::Conflict,
    }
}

pub(crate) async fn find_idempotency_key(
    user_id: i64,
    route: &str,
    key: &str,
) -> laravel::Result<Option<IdempotencyKey>> {
    IdempotencyKey::query()
        .filter(
            IdempotencyKey::user_id.eq(user_id) & IdempotencyKey::route.eq(route) & IdempotencyKey::key_value.eq(key),
        )
        .first()
        .await
}

/// The `201` answer, fresh or replayed: `{data: {...}}` plus
/// the `ETag` when it is known.
pub(crate) fn created_user_response(body: serde_json::Value, etag: Option<String>) -> Response {
    let response = Response::new((StatusCode::CREATED, Json(body)));
    match etag {
        Some(etag) => response.with_header("etag", etag),
        None => response,
    }
}

/// The ETag of a stored response, derived from its DTO the
/// same way show derives it (`user-{id}-{updated_at}`), so a
/// replay carries the identical validator.
fn etag_from_stored(body: &serde_json::Value, kind: &str) -> Option<String> {
    let data = body.get("data")?;
    let id = data.get("id")?.as_i64()?;
    let updated_at = data.get("updated_at")?.as_str()?;
    Some(format!("\"{kind}-{}-{}\"", id, iso8601_epoch_seconds(updated_at)?))
}

/// Epoch seconds of an ISO-8601 UTC timestamp as the DTO
/// serializes it (`YYYY-MM-DDTHH:MM:SS[.fraction]Z`).
fn iso8601_epoch_seconds(value: &str) -> Option<i64> {
    let (date, time) = value.split_once('T')?;
    let mut date_parts = date.split('-');
    let year: i64 = date_parts.next()?.parse().ok()?;
    let month: i64 = date_parts.next()?.parse().ok()?;
    let day: i64 = date_parts.next()?.parse().ok()?;
    let time = time.trim_end_matches('Z');
    let mut time_parts = time.split(':');
    let hour: i64 = time_parts.next()?.parse().ok()?;
    let minute: i64 = time_parts.next()?.parse().ok()?;
    let second: i64 = time_parts.next()?.split('.').next()?.parse().ok()?;

    // Days from civil date (Howard Hinnant's algorithm).
    let shifted_year = if month <= 2 { year - 1 } else { year };
    let era = shifted_year.div_euclid(400);
    let year_of_era = shifted_year - era * 400;
    let month_prime = if month > 2 { month - 3 } else { month + 9 };
    let day_of_year = (153 * month_prime + 2) / 5 + day - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    let days = era * 146_097 + day_of_era - 719_468;
    Some(days * 86_400 + hour * 3_600 + minute * 60 + second)
}

/// The canonical form hashed for idempotency: object keys in
/// sorted order at every depth and integral numbers without a
/// fractional part, so two encodings of the same body hash
/// alike. Only the hash is stored, never the body (which
/// carries two passwords).
pub(crate) fn canonical_json(value: &serde_json::Value) -> serde_json::Value {
    match value {
        serde_json::Value::Object(object) => {
            let mut keys: Vec<&String> = object.keys().collect();
            keys.sort();
            let mut canonical = serde_json::Map::new();
            for key in keys {
                canonical.insert(key.clone(), canonical_json(&object[key]));
            }
            serde_json::Value::Object(canonical)
        }
        serde_json::Value::Array(items) => serde_json::Value::Array(items.iter().map(canonical_json).collect()),
        serde_json::Value::Number(number) => match number.as_f64() {
            Some(float) if float.fract() == 0.0 && float.abs() <= 9_007_199_254_740_992.0 => {
                json!(float as i64)
            }
            _ => value.clone(),
        },
        _ => value.clone(),
    }
}

/// One field's validation errors, the shape `ApiError` wants.
pub(crate) fn field_errors(field: &str, message: &str) -> BTreeMap<String, Vec<String>> {
    BTreeMap::from([(field.to_string(), vec![message.to_string()])])
}

/// The structurally validated create body. `current_password`
/// is `None` when absent, empty, over-long or not a string —
/// all of those are the step-up refusal, not a 422.
struct CreateUserBody {
    person_id: i64,
    password: String,
    role_ids: Vec<i64>,
    permission_ids: Vec<i64>,
    memberships: Vec<UnitMembership>,
    current_password: Option<String>,
}

/// Strict structural validation of the create body against
/// `CreateUserRequest`: unknown fields, wrong types,
/// non-positive or duplicate ids, a short password and an
/// empty role list are all named in one 422. Semantic scope
/// rules (duplicate unit, more than one primary, unknown or
/// inactive unit) are judged after the person scope check so
/// they answer with their scope codes.
fn parse_create_user_body(body: &serde_json::Value) -> Result<CreateUserBody, ApiError> {
    let object = body.as_object().expect("caller checked the object shape");
    let mut errors: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let invalid = |errors: &mut BTreeMap<String, Vec<String>>, field: &str| {
        errors
            .entry(field.to_string())
            .or_default()
            .push("مقدار این فیلد معتبر نیست.".to_string());
    };

    for field in object.keys() {
        if !matches!(
            field.as_str(),
            "person_id" | "password" | "role_ids" | "direct_permission_ids" | "units" | "current_password"
        ) {
            invalid(&mut errors, field);
        }
    }

    let person_id = match object.get("person_id").and_then(positive_id) {
        Some(person_id) => person_id,
        None => {
            invalid(&mut errors, "person_id");
            0
        }
    };

    let password = match object.get("password").and_then(serde_json::Value::as_str) {
        Some(password) if (8..=1024).contains(&password.chars().count()) => password.to_string(),
        _ => {
            invalid(&mut errors, "password");
            String::new()
        }
    };

    let role_ids = match object.get("role_ids") {
        Some(value) => id_list(value, "role_ids", true, &mut errors),
        None => {
            invalid(&mut errors, "role_ids");
            Vec::new()
        }
    };
    let permission_ids = match object.get("direct_permission_ids") {
        Some(value) => id_list(value, "direct_permission_ids", false, &mut errors),
        None => Vec::new(),
    };

    let memberships = parse_unit_memberships(object.get("units"), false, &mut errors);

    let current_password = step_up_password(object);

    if errors.is_empty() {
        Ok(CreateUserBody {
            person_id,
            password,
            role_ids,
            permission_ids,
            memberships,
            current_password,
        })
    } else {
        Err(ApiError::validation(errors))
    }
}

/// A JSON integer id (`>= 1`); an integral float counts, a
/// string, boolean, fraction or non-positive number does not.
pub(crate) fn positive_id(value: &serde_json::Value) -> Option<i64> {
    if let Some(id) = value.as_i64() {
        return (id >= 1).then_some(id);
    }
    let float = value.as_f64()?;
    (float.fract() == 0.0 && (1.0..=9_007_199_254_740_992.0).contains(&float)).then_some(float as i64)
}

/// A unique list of positive ids; `nonempty` is the contract's
/// `minItems: 1` on `role_ids`.
pub(crate) fn id_list(
    value: &serde_json::Value,
    field: &str,
    nonempty: bool,
    errors: &mut BTreeMap<String, Vec<String>>,
) -> Vec<i64> {
    let invalid = |errors: &mut BTreeMap<String, Vec<String>>| {
        errors
            .entry(field.to_string())
            .or_default()
            .push("مقدار این فیلد معتبر نیست.".to_string());
    };
    let Some(items) = value.as_array() else {
        invalid(errors);
        return Vec::new();
    };
    if nonempty && items.is_empty() {
        invalid(errors);
    }
    let mut seen = BTreeSet::new();
    let mut ids = Vec::new();
    for item in items {
        match positive_id(item) {
            Some(id) if seen.insert(id) => ids.push(id),
            _ => invalid(errors),
        }
    }
    ids
}

/// One `UnitMembershipInput`: exactly `unit_id`, `role` and
/// the optional `is_primary` (default false), nothing else.
fn parse_unit_membership(value: &serde_json::Value) -> Option<UnitMembership> {
    let object = value.as_object()?;
    if object
        .keys()
        .any(|field| !matches!(field.as_str(), "unit_id" | "role" | "is_primary"))
    {
        return None;
    }
    let unit_id = positive_id(object.get("unit_id")?)?;
    let role = match object.get("role")?.as_str()? {
        "responsible" => UnitMembershipRole::Responsible,
        "staff" => UnitMembershipRole::Staff,
        _ => return None,
    };
    let is_primary = match object.get("is_primary") {
        None => false,
        Some(value) => value.as_bool()?,
    };
    Some(UnitMembership {
        unit_id,
        role,
        is_primary,
    })
}

/// Validate, scope-check and create, returning the response
/// body and its ETag. Split from `users_create` so the
/// idempotency reservation wraps exactly this work.
async fn create_user_from_body(
    user: &User,
    context: &AuditContext,
    body: &serde_json::Value,
) -> laravel::Result<(serde_json::Value, String)> {
    let parsed = match parse_create_user_body(body) {
        Ok(parsed) => parsed,
        Err(error) => return Err(error.into_error()),
    };

    // Step-up is always required for creation (the shared
    // decision in the service layer); the handler verifies
    // the caller's own password before any scope answer, so a
    // stolen token alone cannot probe persons or units.
    debug_assert!(user_role_management::requires_step_up(StepUpAction::CreateUser));
    if !step_up_ok(user, parsed.current_password.as_deref()).await {
        return Err(ApiError::step_up_required().into_error());
    }

    // Person scope, fail-closed with no admin shortcut: the
    // person's unit must be inside the accessible units. Out
    // of scope, unit-less and missing are one identical 404.
    let accessible_ids = access::accessible_unit_ids(user).await?;
    let person = Person::query()
        .filter(Person::id.eq(parsed.person_id))
        .filter(Person::u_id.is_in(accessible_ids.clone()))
        .first()
        .await?;
    if person.is_none() {
        return Err(ApiError::not_found().into_error());
    }

    validate_unit_memberships(&parsed.memberships, &accessible_ids).await?;

    let outcome = user_role_management::create_user(
        user,
        context,
        CreateUser {
            person_id: parsed.person_id,
            password: parsed.password,
            role_ids: parsed.role_ids,
            permission_ids: parsed.permission_ids,
            unit_memberships: parsed.memberships,
        },
    )
    .await;
    let created = match outcome {
        Ok(outcome) => outcome.value,
        Err(error) => return Err(map_user_management_error(error)),
    };

    let created = User::query().with(User::person).find_or_fail(created.id).await?;
    let etag = user_etag(&created);
    let mut data = api_users(vec![created]).await?;
    let data = data.pop().expect("one user in, one DTO out");
    Ok((json!({ "data": data }), etag))
}

/// A service refusal as the ADR-2 envelope: the typed
/// `GuardError` keeps its contract code and Persian message;
/// a unique-violation race on the person's national code (two
/// concurrent creations under different keys) is the same
/// `409 CONFLICT` as the sequential already-has-an-account;
/// anything else propagates as the framework error it is.
pub(crate) fn map_user_management_error(error: laravel::Error) -> laravel::Error {
    if let Some(guard) = error.downcast_ref::<GuardError>() {
        let message = guard.to_string();
        return if guard.api_code() == ApiErrorCode::ValidationFailed {
            ApiError::validation(field_errors("body", &message))
                .with_message(message)
                .into_error()
        } else {
            ApiError::new(guard.api_code()).with_message(message).into_error()
        };
    }
    if db::is_unique_violation(&error) {
        return ApiError::conflict().into_error();
    }
    error
}

/// The audit metadata handlers hand the service: request IP
/// and user-agent, never invented.
pub(crate) fn audit_context(request: &Request) -> AuditContext {
    AuditContext {
        ip_address: Some(request.ip().to_string()),
        user_agent: request.header("user-agent").map(str::to_string),
    }
}

/// The raw request body as a JSON object, parsed by hand for
/// the same reason as create (typed input would trim
/// passwords, null empty strings and ignore unknown fields).
/// Anything else — no body, invalid JSON, a non-object — is
/// one 422 naming `body`.
pub(crate) fn json_object_body(request: &Request) -> Result<serde_json::Value, ApiError> {
    match request.content().and_then(|bytes| serde_json::from_slice(bytes).ok()) {
        Some(body @ serde_json::Value::Object(_)) => Ok(body),
        _ => Err(ApiError::validation(field_errors(
            "body",
            "بدنه درخواست باید یک شیء JSON معتبر باشد.",
        ))),
    }
}

/// The contract `ETag` of a user: opaque, from the id and
/// `updated_at` (users have no internal version column, so
/// `updated_at` is the validator). Show, create and every
/// task-6 write answer this exact form, and `If-Match` on
/// the edit compares against it.
fn user_etag(user: &User) -> String {
    format!("\"user-{}-{}\"", user.id, user.updated_at.as_second())
}

/// A path id as a positive user id; anything else (missing
/// shape, non-numeric, zero, negative) is the identical 404,
/// exactly like show.
pub(crate) fn parse_user_id(raw: &str) -> Option<i64> {
    raw.parse::<i64>().ok().filter(|id| *id > 0)
}

/// Resolve a target user inside the caller's scope —
/// decision 4, fail-closed, no admin shortcut: the person's
/// `u_id` OR one of the target's `user_units` memberships
/// inside `accessible_unit_ids`. `include_deleted` is the
/// restore read (the one operation that finds soft-deleted
/// accounts); every other operation treats a soft-deleted
/// target as missing. Out of scope, missing and (unless
/// included) soft-deleted are indistinguishable here: the
/// caller answers the identical 404 for all of them. The
/// accessible set rides along for the unit-membership
/// pre-validation of the edit.
pub(crate) async fn scoped_user_target(
    caller: &User,
    id: i64,
    include_deleted: bool,
) -> laravel::Result<Option<(User, Vec<i64>)>> {
    let accessible_ids = access::accessible_unit_ids(caller).await?;
    let in_scope = || {
        User::person.exists_where(Person::u_id.is_in(accessible_ids.clone()))
            | User::units.exists_where(Unit::id.is_in(accessible_ids.clone()))
    };
    let target = User::query()
        .with(User::person)
        .filter(User::id.eq(id))
        .filter(if include_deleted {
            None
        } else {
            Some(User::deleted_at.is_null())
        })
        .filter(in_scope())
        .first()
        .await?;
    Ok(target.map(|target| (target, accessible_ids)))
}

/// The `200 {data: {...}}` answer of the task-6 writes: the
/// task-4 DTO reloaded after the mutation (soft-deleted
/// included — deactivation answers the deactivated DTO, and
/// the column-only soft delete never filters this read),
/// with the show-form `ETag`.
async fn user_dto_response(user_id: i64) -> laravel::Result<Response> {
    let target = User::query().with(User::person).find_or_fail(user_id).await?;
    let etag = user_etag(&target);
    let mut data = api_users(vec![target]).await?;
    let data = data.pop().expect("one user in, one DTO out");
    Ok(Response::new(Json(json!({ "data": data }))).with_header("etag", etag))
}

/// Step-up verification: the caller's own current password,
/// checked against the caller's hash. Missing, empty,
/// over-long, non-string (all collapsed to `None` by
/// [`step_up_password`]) and wrong are the same refusal.
pub(crate) async fn step_up_ok(caller: &User, current_password: Option<&str>) -> bool {
    match current_password {
        Some(current_password) => hash::check(current_password, &caller.password).await,
        None => false,
    }
}

/// The step-up password out of a request object: `None` when
/// absent, empty, over-long or not a string — all of those
/// are the step-up refusal (`403 STEP_UP_REQUIRED`), never
/// a 422, the decision create already recorded.
pub(crate) fn step_up_password(object: &serde_json::Map<String, serde_json::Value>) -> Option<String> {
    object
        .get("current_password")
        .and_then(serde_json::Value::as_str)
        .filter(|password| (1..=1024).contains(&password.chars().count()))
        .map(str::to_string)
}

/// One invalid field in a validation error map, the shared
/// Persian message of the strict body parsers.
pub(crate) fn push_invalid(errors: &mut BTreeMap<String, Vec<String>>, field: &str) {
    errors
        .entry(field.to_string())
        .or_default()
        .push("مقدار این فیلد معتبر نیست.".to_string());
}

/// The `units` array of a write body, strictly: every item a
/// [`parse_unit_membership`], a missing array an error only
/// when the contract requires it (the edit), never a silent
/// default.
fn parse_unit_memberships(
    value: Option<&serde_json::Value>,
    required: bool,
    errors: &mut BTreeMap<String, Vec<String>>,
) -> Vec<UnitMembership> {
    let mut memberships = Vec::new();
    match value {
        Some(units) => match units.as_array() {
            Some(items) => {
                for item in items {
                    match parse_unit_membership(item) {
                        Some(membership) => memberships.push(membership),
                        None => push_invalid(errors, "units"),
                    }
                }
            }
            None => push_invalid(errors, "units"),
        },
        None if required => push_invalid(errors, "units"),
        None => {}
    }
    memberships
}

/// Unit-membership scope, pre-validated by the handler
/// before the service (its `UnitNotFound` would be the
/// wrong code): a duplicate or more than one primary is
/// invalid on its face; then unknown or inactive units (one
/// identical 422 `SCOPE_INVALID`, so an inactive
/// out-of-authority unit is indistinguishable from a
/// missing one), then existing active units beyond the
/// caller's authority (403 `SCOPE_OUT_OF_AUTHORITY`). Every
/// desired membership must sit inside the caller's
/// accessible set — including one the target already holds:
/// keeping a membership that has fallen outside the
/// caller's scope is refused the same way, so the edit
/// never silently re-grants scope the caller no longer has
/// (the task-6 decision; removing it, or a caller whose
/// scope covers it, is the way through).
async fn validate_unit_memberships(memberships: &[UnitMembership], accessible_ids: &[i64]) -> laravel::Result<()> {
    let mut seen_units = BTreeSet::new();
    let duplicate_unit = memberships
        .iter()
        .any(|membership| !seen_units.insert(membership.unit_id));
    let primaries = memberships.iter().filter(|membership| membership.is_primary).count();
    if duplicate_unit || primaries > 1 {
        return Err(ApiError::scope_invalid(field_errors(
            "units",
            "هر واحد فقط یک بار می‌تواند باشد و فقط یک واحد اصلی مجاز است.",
        ))
        .into_error());
    }
    if !memberships.is_empty() {
        let unit_ids: Vec<i64> = memberships.iter().map(|membership| membership.unit_id).collect();
        let units = Unit::query().filter(Unit::id.is_in(unit_ids.clone())).get().await?;
        if units.len() != unit_ids.len() || units.iter().any(|unit| !unit.is_active) {
            return Err(
                ApiError::scope_invalid(field_errors("units", "یکی از واحدهای انتخاب‌شده معتبر نیست.")).into_error(),
            );
        }
        if unit_ids.iter().any(|unit_id| !accessible_ids.contains(unit_id)) {
            return Err(ApiError::scope_out_of_authority().into_error());
        }
    }
    Ok(())
}

/// The target's current role and direct-permission ids, for
/// the edit's step-up diff (the service re-judges the same
/// delta in its transaction; this read only decides whether
/// step-up is demanded at all).
pub(crate) async fn current_access_ids(user_id: i64) -> laravel::Result<(Vec<i64>, Vec<i64>)> {
    let role_ids: Vec<i64> = db::table("model_has_roles")
        .filter(col("model_type").eq(authorization::USER_MORPH) & col("model_id").eq(user_id))
        .pluck("role_id")
        .await?;
    let permission_ids: Vec<i64> = db::table("model_has_permissions")
        .filter(col("model_type").eq(authorization::USER_MORPH) & col("model_id").eq(user_id))
        .pluck("permission_id")
        .await?;
    Ok((role_ids, permission_ids))
}

/// The structurally validated edit body. `current_password`
/// is `None` when absent or unusable — that is only a
/// refusal when the diff adds privilege.
struct UpdateUserBody {
    role_ids: Vec<i64>,
    permission_ids: Vec<i64>,
    memberships: Vec<UnitMembership>,
    current_password: Option<String>,
}

/// Strict structural validation of the edit body against
/// `UpdateUserRequest`: all three sets are required arrays
/// (`role_ids` non-empty, ids unique and positive, unit
/// items exact), unknown fields named in one 422.
fn parse_update_user_body(body: &serde_json::Value) -> Result<UpdateUserBody, ApiError> {
    let object = body.as_object().expect("caller checked the object shape");
    let mut errors: BTreeMap<String, Vec<String>> = BTreeMap::new();

    for field in object.keys() {
        if !matches!(
            field.as_str(),
            "role_ids" | "direct_permission_ids" | "units" | "current_password"
        ) {
            push_invalid(&mut errors, field);
        }
    }

    let role_ids = match object.get("role_ids") {
        Some(value) => id_list(value, "role_ids", true, &mut errors),
        None => {
            push_invalid(&mut errors, "role_ids");
            Vec::new()
        }
    };
    let permission_ids = match object.get("direct_permission_ids") {
        Some(value) => id_list(value, "direct_permission_ids", false, &mut errors),
        None => {
            push_invalid(&mut errors, "direct_permission_ids");
            Vec::new()
        }
    };
    let memberships = parse_unit_memberships(object.get("units"), true, &mut errors);
    let current_password = step_up_password(object);

    if errors.is_empty() {
        Ok(UpdateUserBody {
            role_ids,
            permission_ids,
            memberships,
            current_password,
        })
    } else {
        Err(ApiError::validation(errors))
    }
}

/// `PUT /api/v1/users/{id}` — full-sync edit of a user's
/// roles, direct permissions and unit memberships
/// (user/role management task 6 of 12), behind the dual
/// write gate like create (assigning privilege is not plain
/// user editing). The three desired sets are complete; the
/// mutation is the service's one-transaction
/// `sync_user_access`, so a refusal on any aspect (ceiling
/// delta, self-edit, admin target, last admin, unknown
/// role/permission) leaves all three untouched, each
/// changed aspect writes its own audit row, an effective
/// change revokes the target's tokens once, and a neutral
/// edit writes no audit row and revokes nothing.
///
/// The handler owns scope (fail-closed, no admin shortcut;
/// out-of-scope, missing, soft-deleted and non-numeric are
/// the identical 404), `If-Match` (honoured when sent: a
/// stale ETag is 412 `PRECONDITION_FAILED` and nothing
/// changes; absent, the edit proceeds), step-up (required
/// exactly when the diff adds a role or a direct permission
/// — an unknown id counts as added, so it is refused
/// step-up first and `ROLE_NOT_FOUND` /
/// `PERMISSION_NOT_FOUND` only after step-up passes;
/// removals, neutral edits and unit-only changes need
/// none) and unit-membership scope (see
/// [`validate_unit_memberships`]). Success is
/// `200 {data: {...}}` with the task-4 DTO and its ETag.
pub async fn users_update(
    Params(id): Params<String>,
    Authenticated(user): Authenticated<User>,
    request: Request,
) -> laravel::Result<Response> {
    let Some(id) = parse_user_id(&id) else {
        return Err(ApiError::not_found().into_error());
    };
    let body = match json_object_body(&request) {
        Ok(body) => body,
        Err(error) => return Err(error.into_error()),
    };
    let parsed = match parse_update_user_body(&body) {
        Ok(parsed) => parsed,
        Err(error) => return Err(error.into_error()),
    };

    let Some((target, accessible_ids)) = scoped_user_target(&user, id, false).await? else {
        return Err(ApiError::not_found().into_error());
    };

    if let Some(if_match) = request.header("if-match")
        && if_match.trim() != user_etag(&target)
    {
        return Err(ApiError::precondition_failed().into_error());
    }

    let (current_role_ids, current_permission_ids) = current_access_ids(id).await?;
    let added = parsed
        .role_ids
        .iter()
        .any(|role_id| !current_role_ids.contains(role_id))
        || parsed
            .permission_ids
            .iter()
            .any(|permission_id| !current_permission_ids.contains(permission_id));
    if user_role_management::requires_step_up(StepUpAction::PrivilegeChange { added })
        && !step_up_ok(&user, parsed.current_password.as_deref()).await
    {
        return Err(ApiError::step_up_required().into_error());
    }

    validate_unit_memberships(&parsed.memberships, &accessible_ids).await?;

    let context = audit_context(&request);
    let outcome = user_role_management::sync_user_access(
        &user,
        &context,
        id,
        UserAccessSync {
            role_ids: parsed.role_ids,
            permission_ids: parsed.permission_ids,
            unit_memberships: parsed.memberships,
        },
    )
    .await;
    if let Err(error) = outcome {
        return Err(map_user_management_error(error));
    }
    user_dto_response(id).await
}

/// The structurally validated reset body.
struct ResetPasswordBody {
    password: String,
    current_password: Option<String>,
}

/// Strict structural validation against
/// `ResetPasswordRequest`: the new password 8–1024 chars,
/// unknown fields named; `current_password` is step-up,
/// not validation.
fn parse_reset_password_body(body: &serde_json::Value) -> Result<ResetPasswordBody, ApiError> {
    let object = body.as_object().expect("caller checked the object shape");
    let mut errors: BTreeMap<String, Vec<String>> = BTreeMap::new();

    for field in object.keys() {
        if !matches!(field.as_str(), "password" | "current_password") {
            push_invalid(&mut errors, field);
        }
    }
    let password = match object.get("password").and_then(serde_json::Value::as_str) {
        Some(password) if (8..=1024).contains(&password.chars().count()) => password.to_string(),
        _ => {
            push_invalid(&mut errors, "password");
            String::new()
        }
    };
    let current_password = step_up_password(object);

    if errors.is_empty() {
        Ok(ResetPasswordBody {
            password,
            current_password,
        })
    } else {
        Err(ApiError::validation(errors))
    }
}

/// `POST /api/v1/users/{id}/reset-password` — an
/// administrator sets a new password (task 6 of 12), behind
/// `users:write` + `manage_users`. Step-up is always
/// required and verified before any scope answer, like
/// create, so a stolen token cannot probe targets; then
/// scope is fail-closed with the identical 404. The
/// mutation is the service's `reset_user_password`
/// (`must_change_password` set, bcrypt cost 12, tokens
/// revoked, one `user.password_reset` audit row with no
/// password material; an admin target only by an admin).
/// Resetting one's own password is not access self-edit
/// and the service allows it — the scope rule still
/// applies, so the caller must be visible to themselves.
/// Success is `200 {data: {...}}` with
/// `must_change_password: true` and the ETag; neither
/// password is ever returned or logged.
pub async fn users_reset_password(
    Params(id): Params<String>,
    Authenticated(user): Authenticated<User>,
    request: Request,
) -> laravel::Result<Response> {
    let Some(id) = parse_user_id(&id) else {
        return Err(ApiError::not_found().into_error());
    };
    let body = match json_object_body(&request) {
        Ok(body) => body,
        Err(error) => return Err(error.into_error()),
    };
    let parsed = match parse_reset_password_body(&body) {
        Ok(parsed) => parsed,
        Err(error) => return Err(error.into_error()),
    };

    debug_assert!(user_role_management::requires_step_up(StepUpAction::ResetPassword));
    if !step_up_ok(&user, parsed.current_password.as_deref()).await {
        return Err(ApiError::step_up_required().into_error());
    }
    if scoped_user_target(&user, id, false).await?.is_none() {
        return Err(ApiError::not_found().into_error());
    }

    let context = audit_context(&request);
    let outcome = user_role_management::reset_user_password(&user, &context, id, &parsed.password).await;
    if let Err(error) = outcome {
        return Err(map_user_management_error(error));
    }
    user_dto_response(id).await
}

/// The structurally validated deactivate body. `reason` is
/// accepted and validated but deliberately not persisted:
/// the audit trail carries ids, names and booleans only
/// (task 3), never free-text label content, so the
/// contract's "recorded in the audit trail" is a recorded
/// gap — the schema description now says so.
struct DeactivateUserBody {
    current_password: Option<String>,
}

/// Strict structural validation against
/// `DeactivateUserRequest`: unknown fields named, `reason`
/// a string of at most 500 chars when present;
/// `current_password` is step-up, not validation.
fn parse_deactivate_user_body(body: &serde_json::Value) -> Result<DeactivateUserBody, ApiError> {
    let object = body.as_object().expect("caller checked the object shape");
    let mut errors: BTreeMap<String, Vec<String>> = BTreeMap::new();

    for field in object.keys() {
        if !matches!(field.as_str(), "current_password" | "reason") {
            push_invalid(&mut errors, field);
        }
    }
    if let Some(reason) = object.get("reason")
        && !matches!(reason.as_str(), Some(reason) if reason.chars().count() <= 500)
    {
        push_invalid(&mut errors, "reason");
    }
    let current_password = step_up_password(object);

    if errors.is_empty() {
        Ok(DeactivateUserBody { current_password })
    } else {
        Err(ApiError::validation(errors))
    }
}

/// `POST /api/v1/users/{id}/deactivate` — soft-delete an
/// account (task 6 of 12), behind `users:write` +
/// `manage_users`. Step-up is always required and verified
/// before any scope answer, like create; then scope is
/// fail-closed with the identical 404 (an already
/// deactivated target is that same 404, never a conflict
/// that would leak its state). The mutation is the
/// service's `deactivate_user`: login refused, every API
/// token revoked in the same transaction, one
/// `user.deactivated` audit row; self-deactivation, an
/// admin target by a non-admin and the last active admin
/// are refused 403 `AUTH_FORBIDDEN`. Success is
/// `200 {data: {...}}` with `is_active: false` and the
/// ETag.
pub async fn users_deactivate(
    Params(id): Params<String>,
    Authenticated(user): Authenticated<User>,
    request: Request,
) -> laravel::Result<Response> {
    let Some(id) = parse_user_id(&id) else {
        return Err(ApiError::not_found().into_error());
    };
    let body = match json_object_body(&request) {
        Ok(body) => body,
        Err(error) => return Err(error.into_error()),
    };
    let parsed = match parse_deactivate_user_body(&body) {
        Ok(parsed) => parsed,
        Err(error) => return Err(error.into_error()),
    };

    debug_assert!(user_role_management::requires_step_up(StepUpAction::DeactivateUser));
    if !step_up_ok(&user, parsed.current_password.as_deref()).await {
        return Err(ApiError::step_up_required().into_error());
    }
    if scoped_user_target(&user, id, false).await?.is_none() {
        return Err(ApiError::not_found().into_error());
    }

    let context = audit_context(&request);
    let outcome = user_role_management::deactivate_user(&user, &context, id).await;
    if let Err(error) = outcome {
        return Err(map_user_management_error(error));
    }
    user_dto_response(id).await
}

/// `POST /api/v1/users/{id}/restore` — clear a soft delete
/// (task 6 of 12), behind `users:write` + `manage_users`,
/// no step-up. The contract declares no request body: an
/// absent/empty body or `{}` is accepted, anything else is
/// one 422 naming `body` (strict like every other write,
/// never silently ignored). This is the one operation that
/// finds soft-deleted accounts; out-of-scope, missing and
/// non-numeric are still the identical 404. The mutation
/// is the service's `restore_user`: old tokens stay
/// revoked (stray rows are deleted, never revived), one
/// `user.restored` audit row, an admin target only by an
/// admin — and restoring an already active user is a no-op
/// success with no audit row and no revocation. Success is
/// `200 {data: {...}}` with `is_active: true` and the
/// ETag.
pub async fn users_restore(
    Params(id): Params<String>,
    Authenticated(user): Authenticated<User>,
    request: Request,
) -> laravel::Result<Response> {
    let Some(id) = parse_user_id(&id) else {
        return Err(ApiError::not_found().into_error());
    };
    let body_ok = match request.content() {
        None => true,
        Some(bytes) if bytes.iter().all(|byte| byte.is_ascii_whitespace()) => true,
        Some(bytes) => matches!(
            serde_json::from_slice::<serde_json::Value>(bytes),
            Ok(serde_json::Value::Object(object)) if object.is_empty()
        ),
    };
    if !body_ok {
        return Err(
            ApiError::validation(field_errors("body", "بدنه درخواست باید یک شیء JSON معتبر باشد.")).into_error(),
        );
    }

    debug_assert!(!user_role_management::requires_step_up(StepUpAction::RestoreUser));
    if scoped_user_target(&user, id, true).await?.is_none() {
        return Err(ApiError::not_found().into_error());
    }

    let context = audit_context(&request);
    let outcome = user_role_management::restore_user(&user, &context, id).await;
    if let Err(error) = outcome {
        return Err(map_user_management_error(error));
    }
    user_dto_response(id).await
}

/// Strict structural validation against
/// `ReplaceUserUnitsRequest`: `units` is the one required
/// field and every item is exact; unknown fields are named
/// in one 422. There is no `current_password`: the contract
/// requires no step-up here (unit membership is scope, not
/// privilege addition — the task-6 unit-only edit needs
/// none either), so sending one is an unknown field.
fn parse_replace_user_units_body(body: &serde_json::Value) -> Result<Vec<UnitMembership>, ApiError> {
    let object = body.as_object().expect("caller checked the object shape");
    let mut errors: BTreeMap<String, Vec<String>> = BTreeMap::new();

    for field in object.keys() {
        if field != "units" {
            push_invalid(&mut errors, field);
        }
    }
    let memberships = parse_unit_memberships(object.get("units"), true, &mut errors);

    if errors.is_empty() {
        Ok(memberships)
    } else {
        Err(ApiError::validation(errors))
    }
}

/// `PUT /api/v1/users/{id}/units` — full-sync replace of a
/// user's unit memberships (user/role management task 8 of
/// 12), behind `users:write` + `manage_users` alone (no
/// roles half: membership grants no privilege by itself).
/// The desired set is complete — an empty list removes
/// every membership — each item carries an explicit
/// `responsible`|`staff` role and at most one `is_primary`;
/// with none primary the previous primary stays when it is
/// still in the set, otherwise the first unit becomes
/// primary (the service's `resolve_memberships`, writing
/// `is_primary` only through `User::set_primary_unit`).
///
/// The handler owns scope (decision 4, fail-closed, no
/// admin shortcut: the target is visible only when
/// `persons.u_id` OR a `user_units` membership is inside
/// `accessible_unit_ids`; out-of-scope, missing,
/// soft-deleted and non-numeric are the identical 404) and
/// unit-membership scope (see [`validate_unit_memberships`]:
/// duplicate, more than one primary, unknown or inactive
/// unit 422 `SCOPE_INVALID`; an active unit beyond the
/// caller's authority 403 `SCOPE_OUT_OF_AUTHORITY`,
/// including keeping a membership that has fallen outside
/// it). No step-up: the contract declares no
/// `current_password` for this operation. The mutation is
/// the service's `sync_user_units` in one transaction —
/// `manage_users` re-checked fresh, self-edit refused even
/// for an admin, an admin target only by an admin, an
/// effective change revoking every API token of the target
/// and writing one `user.units_changed` audit row (unit
/// ids, roles and primary flags only), a no-op (the
/// resolved set identical, roles and primary included)
/// revoking nothing and writing no audit row. Success is
/// `200 {data: {...}}` with the task-4 DTO and its ETag
/// (fresh after an effective change, unchanged on a no-op).
pub async fn users_replace_units(
    Params(id): Params<String>,
    Authenticated(user): Authenticated<User>,
    request: Request,
) -> laravel::Result<Response> {
    let Some(id) = parse_user_id(&id) else {
        return Err(ApiError::not_found().into_error());
    };
    let body = match json_object_body(&request) {
        Ok(body) => body,
        Err(error) => return Err(error.into_error()),
    };
    let memberships = match parse_replace_user_units_body(&body) {
        Ok(memberships) => memberships,
        Err(error) => return Err(error.into_error()),
    };

    let Some((_target, accessible_ids)) = scoped_user_target(&user, id, false).await? else {
        return Err(ApiError::not_found().into_error());
    };

    validate_unit_memberships(&memberships, &accessible_ids).await?;

    let context = audit_context(&request);
    let outcome = user_role_management::sync_user_units(&user, &context, id, memberships).await;
    if let Err(error) = outcome {
        return Err(map_user_management_error(error));
    }
    user_dto_response(id).await
}

/// `GET /api/v1/tickets/meta` — the ticket vocabulary a create
/// form needs (tickets task 2), behind the token guard, the
/// general rate limit and the `tickets:write` + `create_ticket`
/// gate, like h-dashboard. Exactly
/// `{data:{statuses:[{value,label}],priorities:[{value,label}]}}`
/// with the official Persian labels from `Ticket`; no legacy
/// `medium`/`high` priority ever returns.
pub async fn tickets_meta() -> Json<serde_json::Value> {
    Json(json!({
        "data": {
            "statuses": Ticket::STATUSES.iter().map(|status| json!({
                "value": status,
                "label": Ticket::status_label(status),
            })).collect::<Vec<_>>(),
            "priorities": Ticket::PRIORITIES.iter().map(|priority| json!({
                "value": priority,
                "label": Ticket::priority_label(priority),
            })).collect::<Vec<_>>(),
        }
    }))
}

/// One eligible ticket destination as the picker returns it
/// (tickets task 2) — an explicit DTO with exactly these keys,
/// relation names `null` when absent, so the picker can show the
/// hierarchy. Nothing else about the unit is serialized.
#[derive(serde::Serialize)]
pub struct ApiTicketTargetUnit {
    pub id: i64,
    pub name: String,
    pub unit_type_id: Option<i64>,
    pub unit_type_name: Option<String>,
    pub parent_id: Option<i64>,
    pub parent_name: Option<String>,
    pub region_id: Option<i64>,
    pub region_name: Option<String>,
}

impl From<Unit> for ApiTicketTargetUnit {
    fn from(unit: Unit) -> Self {
        Self {
            id: unit.id,
            name: unit.name,
            unit_type_id: unit.unit_type_id,
            unit_type_name: unit.unit_type.as_ref().map(|unit_type| unit_type.name.clone()),
            parent_id: unit.parent_id,
            parent_name: unit.parent.as_ref().map(|parent| parent.name.clone()),
            region_id: unit.region_id,
            region_name: unit.region.as_ref().map(|region| region.name.clone()),
        }
    }
}

/// The validated query of `GET /api/v1/tickets/target-units` —
/// strict like the other v1 lists: an invalid `page`/`per_page`
/// is a 422 naming the field, never a silent clamp.
struct TargetUnitsQuery {
    search: Option<String>,
    per_page: u64,
}

fn parse_target_units_query(request: &Request) -> Result<TargetUnitsQuery, ApiError> {
    let params = query_params(request);
    let mut errors: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut invalid = |field: &str| {
        errors
            .entry(field.to_string())
            .or_default()
            .push("مقدار این فیلد معتبر نیست.".to_string());
    };

    if let Some(page) = params.get("page")
        && page
            .parse::<u64>()
            .map_or(true, |page| page == 0 || page > u64::from(u32::MAX))
    {
        invalid("page");
    }

    let per_page = match params.get("per_page") {
        None => 20,
        Some(raw) => match raw.parse::<u64>() {
            Ok(value) if (1..=100).contains(&value) => value,
            _ => {
                invalid("per_page");
                20
            }
        },
    };

    if errors.is_empty() {
        Ok(TargetUnitsQuery {
            search: params.get("search").cloned().filter(|term| !term.trim().is_empty()),
            per_page,
        })
    } else {
        Err(ApiError::validation(errors))
    }
}

/// `GET /api/v1/tickets/target-units` — the destination picker
/// (tickets task 2), same gate as meta. Only eligible
/// destinations (`support::tickets`, the one shared predicate
/// the create validator will use): `can_receive_tickets` and
/// active, never the caller's own unit — including units
/// outside the caller's accessible scope, because creation is
/// cross-unit. Search matches `name` (every word, like the
/// units list); pagination is the one v1 shape, `per_page`
/// default 20 cap 100 with strict 422s, order `id` ascending.
pub async fn tickets_target_units(
    Authenticated(user): Authenticated<User>,
    request: Request,
) -> laravel::Result<Json<serde_json::Value>> {
    let query = match parse_target_units_query(&request) {
        Ok(query) => query,
        Err(error) => return Err(error.into_error()),
    };

    let eligible_ids = tickets::eligible_target_unit_ids(&user).await?;
    let mut units = Unit::query()
        .with((Unit::unit_type, Unit::region, Unit::parent))
        .filter(Unit::id.is_in(eligible_ids));

    if let Some(search) = &query.search {
        let words: Vec<&str> = search.split_whitespace().collect();
        if !words.is_empty() {
            units = units.filter(db::all(words.into_iter().map(|word| Unit::name.contains(word))));
        }
    }

    let page = units
        .order_by(Unit::id.asc())
        .paginate(query.per_page)
        .await?
        .with_query_string()
        .map(ApiTicketTargetUnit::from);

    Ok(Json(json!({
        "data": page.items(),
        "meta": {
            "current_page": page.current_page(),
            "per_page": page.per_page(),
            "total": page.total(),
            "last_page": page.last_page(),
        },
        "links": {
            "first": page.url(1),
            "last": page.url(page.last_page()),
            "prev": page.previous_page_url(),
            "next": page.next_page_url(),
        },
    })))
}

/// Refuse the attempt with a 429 when an API login budget is
/// exhausted, firing the same lockout event as the web login. A
/// failing listener must not turn the lockout into a 500.
async fn check_login_limit(
    key: &str,
    ip: IpAddr,
    account_limited: bool,
    user_agent: Option<String>,
) -> laravel::Result<()> {
    match rate_limit::check(key, API_LOGIN_LIMIT).await? {
        Ok(_) => Ok(()),
        Err(too_many) => {
            let retry_after_secs = too_many.retry_after().as_secs();
            let event = LoginLockout {
                ip,
                account_limited,
                retry_after_secs,
                user_agent,
                surface: "api",
            };
            if let Err(error) = event.dispatch().await {
                laravel::report(error);
            }
            Err(ApiError::rate_limited(retry_after_secs).into_error())
        }
    }
}

#[cfg(test)]
mod readiness_tests {
    use super::readiness_response;
    use laravel::prelude::StatusCode;

    #[test]
    fn readiness_is_200_only_when_the_database_answers() {
        assert_eq!(readiness_response(true).status(), StatusCode::OK);
        assert_eq!(
            readiness_response(false).status(),
            StatusCode::SERVICE_UNAVAILABLE,
            "a failed or timed-out database check is a 503, never a 200 or a 500"
        );
    }
}
