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
//! exists yet (read task 3, create task 4).
//!
//! Every error here is raised as `ApiError` (or mapped by
//! `support::api_error::respond`) so it renders the ADR-2
//! envelope `{message, code, errors?}`.

use std::collections::BTreeMap;
use std::net::IpAddr;

use laravel::auth::Authenticated;
use laravel::db::{self, Order, col, values};
use laravel::hash::{self, Password};
use laravel::prelude::*;
use laravel::rate_limit::{self, Limit};
use laravel::time::Timestamp;
use laravel::validation::ValidRequest;
use serde_json::json;

use crate::events::{LoginLockout, UserLoggedIn, UserLoggedOut};
use crate::http::handlers::auth::NationalCode;
use crate::models::{Person, Ticket, Unit, User};
use crate::support::access;
use crate::support::api_error::ApiError;
use crate::support::{api_tokens, national_code, tickets};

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
fn query_params(request: &Request) -> BTreeMap<String, String> {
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
