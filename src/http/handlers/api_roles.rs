//! Roles, permissions, assignments, grants and effective
//! access (user/role management task 7 of 12) — the 16
//! operations documented in `contracts/openapi.yaml` with
//! `x-implementation-task: 7/12`.
//!
//! Gates are exactly the contract's: roles/permissions behind
//! `roles:read|write` + `manage_roles` (permission
//! create/delete/rename additionally admin-role only, judged
//! in the service), assignment/grant creation and ending
//! behind BOTH write gates stacked (`users:write` +
//! `manage_users` AND `roles:write` + `manage_roles`), and the
//! assignment list / effective access behind `users:read` +
//! `manage_users`. Roles and permissions are global (no unit
//! scope); a target user is scoped fail-closed with no admin
//! shortcut, exactly like tasks 4–6 — out-of-scope, missing,
//! soft-deleted and non-numeric are the identical
//! `404 RESOURCE_NOT_FOUND`.
//!
//! Every mutation goes through the task-3 service layer
//! (`support::user_role_management`), which judges the
//! delegation-ceiling delta, the admin reservation, reserved
//! names, self-edit and last-admin survival on locked rows in
//! one transaction with the audit row and token revocation.
//! Handlers own strict body/query validation (422, never a
//! silent clamp), step-up for privilege addition
//! (`403 STEP_UP_REQUIRED`), `Idempotency-Key` on role
//! creation, `If-Match` on role edits, and the scope codes
//! (`SCOPE_REQUIRED` / `SCOPE_INVALID`) for assignment scope.

use std::collections::BTreeMap;

use laravel::auth::Authenticated;
use laravel::db::{self, col};
use laravel::model::create;
use laravel::prelude::*;
use laravel::time::{Timestamp, ToSpan};
use serde_json::json;
use sha2::{Digest, Sha256};

use crate::http::handlers::api::{
    ApiNamedSummary, IdempotencyReplay, audit_context, canonical_json, created_user_response, field_errors,
    find_idempotency_key, id_list, idempotency_replay, json_object_body, map_user_management_error, parse_user_id,
    positive_id, push_invalid, query_params, scoped_user_target, step_up_ok, step_up_password,
};
use crate::models::{IdempotencyKey, User};
use crate::support::activity_log::{self, ActivityLogFilters};
use crate::support::api_error::{ApiError, ApiErrorCode};
use crate::support::audit_events::{self, AuditEventFilters, AuditReadKind};
use crate::support::audit_writer::AuditAction;
use crate::support::user_role_management::{self, PermissionInput, RoleInput, StepUpAction};
use crate::support::{authorization, request_id};

// ---------------------------------------------------------------------
// DTOs and row loading. Explicit DTOs, exactly the contracted
// keys; a null label falls back to the name (the contract
// requires a string), like the task-4 user DTO.
// ---------------------------------------------------------------------

#[derive(db::FromRow)]
struct NamedRow {
    id: i64,
    name: String,
    label: Option<String>,
    created_at: Timestamp,
    updated_at: Timestamp,
}

#[derive(serde::Serialize)]
pub struct ApiRole {
    pub id: i64,
    pub name: String,
    pub label: String,
    pub permissions: Vec<ApiNamedSummary>,
    pub users_count: i64,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

#[derive(serde::Serialize)]
pub struct ApiPermission {
    pub id: i64,
    pub name: String,
    pub label: String,
    pub roles_count: i64,
    pub users_count: i64,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

fn summary(id: i64, name: String, label: Option<String>) -> ApiNamedSummary {
    ApiNamedSummary {
        label: label.unwrap_or_else(|| name.clone()),
        id,
        name,
    }
}

/// Role DTOs for a page (or one) of roles: permission sets and
/// holder counts in two batch queries, not per role.
async fn api_roles(rows: Vec<NamedRow>) -> laravel::Result<Vec<ApiRole>> {
    let role_ids: Vec<i64> = rows.iter().map(|row| row.id).collect();

    #[derive(db::FromRow)]
    struct RolePermissionRow {
        role_id: i64,
        id: i64,
        name: String,
        label: Option<String>,
    }
    let permission_rows: Vec<RolePermissionRow> = db::table("role_has_permissions")
        .select([
            col("role_has_permissions.role_id"),
            col("permissions.id"),
            col("permissions.name"),
            col("permissions.label"),
        ])
        .join(
            "permissions",
            col("permissions.id").eq(col("role_has_permissions.permission_id")),
        )
        .filter(
            col("role_has_permissions.role_id").is_in(&role_ids)
                & col("permissions.guard_name").eq(authorization::GUARD),
        )
        .get()
        .await?;
    let holder_role_ids: Vec<i64> = db::table("model_has_roles")
        .filter(col("model_type").eq(authorization::USER_MORPH) & col("role_id").is_in(&role_ids))
        .pluck("role_id")
        .await?;

    Ok(rows
        .into_iter()
        .map(|row| {
            let mut permissions: Vec<ApiNamedSummary> = permission_rows
                .iter()
                .filter(|permission| permission.role_id == row.id)
                .map(|permission| summary(permission.id, permission.name.clone(), permission.label.clone()))
                .collect();
            permissions.sort_by_key(|permission| permission.id);
            ApiRole {
                users_count: holder_role_ids.iter().filter(|id| **id == row.id).count() as i64,
                label: row.label.clone().unwrap_or_else(|| row.name.clone()),
                id: row.id,
                name: row.name,
                permissions,
                created_at: row.created_at,
                updated_at: row.updated_at,
            }
        })
        .collect())
}

/// Permission DTOs: role/direct-holder counts in two batch
/// queries.
async fn api_permissions(rows: Vec<NamedRow>) -> laravel::Result<Vec<ApiPermission>> {
    let permission_ids: Vec<i64> = rows.iter().map(|row| row.id).collect();
    let role_permission_ids: Vec<i64> = db::table("role_has_permissions")
        .filter(col("permission_id").is_in(&permission_ids))
        .pluck("permission_id")
        .await?;
    let holder_permission_ids: Vec<i64> = db::table("model_has_permissions")
        .filter(col("model_type").eq(authorization::USER_MORPH) & col("permission_id").is_in(&permission_ids))
        .pluck("permission_id")
        .await?;

    Ok(rows
        .into_iter()
        .map(|row| ApiPermission {
            roles_count: role_permission_ids.iter().filter(|id| **id == row.id).count() as i64,
            users_count: holder_permission_ids.iter().filter(|id| **id == row.id).count() as i64,
            label: row.label.clone().unwrap_or_else(|| row.name.clone()),
            id: row.id,
            name: row.name,
            created_at: row.created_at,
            updated_at: row.updated_at,
        })
        .collect())
}

async fn named_row(table: &str, id: i64) -> laravel::Result<Option<NamedRow>> {
    let rows: Vec<NamedRow> = db::table(table)
        .select([
            col("id"),
            col("name"),
            col("label"),
            col("created_at"),
            col("updated_at"),
        ])
        .filter(col("id").eq(id) & col("guard_name").eq(authorization::GUARD))
        .get()
        .await?;
    Ok(rows.into_iter().next())
}

fn role_etag(role: &ApiRole) -> String {
    format!("\"role-{}-{}\"", role.id, role.updated_at.as_second())
}

async fn role_response(role_id: i64, status: StatusCode) -> laravel::Result<Response> {
    let Some(row) = named_row("roles", role_id).await? else {
        return Err(ApiError::role_not_found().into_error());
    };
    let mut data = api_roles(vec![row]).await?;
    let data = data.pop().expect("one role in, one DTO out");
    let etag = role_etag(&data);
    Ok(Response::new((status, Json(json!({ "data": data })))).with_header("etag", etag))
}

async fn permission_response(permission_id: i64, status: StatusCode) -> laravel::Result<Response> {
    let Some(row) = named_row("permissions", permission_id).await? else {
        return Err(ApiError::permission_not_found().into_error());
    };
    let mut data = api_permissions(vec![row]).await?;
    let data = data.pop().expect("one permission in, one DTO out");
    Ok(Response::new((status, Json(json!({ "data": data })))))
}

// ---------------------------------------------------------------------
// Strict list query (roles/permissions share the shape).
// ---------------------------------------------------------------------

struct NamedListQuery {
    search: Option<String>,
    sort: String,
    descending: bool,
    per_page: u64,
}

const NAMED_SORTS: [&str; 4] = ["id", "name", "label", "created_at"];

fn parse_named_list_query(request: &Request) -> Result<NamedListQuery, ApiError> {
    let params = query_params(request);
    let mut errors: BTreeMap<String, Vec<String>> = BTreeMap::new();
    if let Some(page) = params.get("page")
        && page
            .parse::<u64>()
            .map_or(true, |page| page == 0 || page > u64::from(u32::MAX))
    {
        push_invalid(&mut errors, "page");
    }
    let per_page = match params.get("per_page") {
        None => 20,
        Some(raw) => match raw.parse::<u64>() {
            Ok(value) if (1..=100).contains(&value) => value,
            _ => {
                push_invalid(&mut errors, "per_page");
                20
            }
        },
    };
    let sort = match params.get("sort") {
        None => "id".to_string(),
        Some(raw) if NAMED_SORTS.contains(&raw.as_str()) => raw.clone(),
        Some(_) => {
            push_invalid(&mut errors, "sort");
            "id".to_string()
        }
    };
    let descending = match params.get("direction").map(String::as_str) {
        None | Some("asc") => false,
        Some("desc") => true,
        Some(_) => {
            push_invalid(&mut errors, "direction");
            false
        }
    };
    if errors.is_empty() {
        Ok(NamedListQuery {
            search: params.get("search").cloned().filter(|term| !term.trim().is_empty()),
            sort,
            descending,
            per_page,
        })
    } else {
        Err(ApiError::validation(errors))
    }
}

fn pagination_json<T>(page: &laravel::pagination::Paginator<T>, data: serde_json::Value) -> serde_json::Value {
    json!({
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
    })
}

/// One page of a global named table (`roles`/`permissions`),
/// guard `web` only, search over name or label.
async fn named_list_page(
    table: &str,
    query: &NamedListQuery,
) -> laravel::Result<laravel::pagination::Paginator<NamedRow>> {
    let mut builder = db::table(table)
        .select([
            col("id"),
            col("name"),
            col("label"),
            col("created_at"),
            col("updated_at"),
        ])
        .filter(col("guard_name").eq(authorization::GUARD));
    if let Some(search) = &query.search {
        builder = builder.filter(col("name").contains(search) | col("label").contains(search));
    }
    builder = if query.descending {
        builder.order_by(col(query.sort.as_str()).desc())
    } else {
        builder.order_by(col(query.sort.as_str()).asc())
    };
    if query.sort != "id" {
        builder = builder.order_by(col("id").asc());
    }
    builder
        .paginate::<NamedRow>(query.per_page)
        .await
        .map(|page| page.with_query_string())
}

// ---------------------------------------------------------------------
// Strict body parsing shared by role/permission writes.
// ---------------------------------------------------------------------

/// The contract machine name: `^[a-z][a-z0-9_-]*$`, max 100.
fn valid_machine_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 100
        && name.starts_with(|c: char| c.is_ascii_lowercase())
        && name
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '_' | '-'))
}

fn parse_name_label(
    object: &serde_json::Map<String, serde_json::Value>,
    required: bool,
    errors: &mut BTreeMap<String, Vec<String>>,
) -> (Option<String>, Option<String>) {
    let name = match object.get("name") {
        Some(value) => match value.as_str() {
            Some(name) if valid_machine_name(name) => Some(name.to_string()),
            _ => {
                push_invalid(errors, "name");
                None
            }
        },
        None => {
            if required {
                push_invalid(errors, "name");
            }
            None
        }
    };
    let label = match object.get("label") {
        Some(value) => match value.as_str() {
            Some(label) if (1..=255).contains(&label.trim().chars().count()) && label.chars().count() <= 255 => {
                Some(label.trim().to_string())
            }
            _ => {
                push_invalid(errors, "label");
                None
            }
        },
        None => {
            if required {
                push_invalid(errors, "label");
            }
            None
        }
    };
    (name, label)
}

fn reject_unknown_fields(
    object: &serde_json::Map<String, serde_json::Value>,
    allowed: &[&str],
    errors: &mut BTreeMap<String, Vec<String>>,
) {
    for field in object.keys() {
        if !allowed.contains(&field.as_str()) {
            push_invalid(errors, field);
        }
    }
}

// ---------------------------------------------------------------------
// Roles.
// ---------------------------------------------------------------------

/// `GET /api/v1/roles` — global list behind `roles:read` +
/// `manage_roles`, search over name/label, strict pagination.
pub async fn roles_index(request: Request) -> laravel::Result<Json<serde_json::Value>> {
    let query = match parse_named_list_query(&request) {
        Ok(query) => query,
        Err(error) => return Err(error.into_error()),
    };
    let page = named_list_page("roles", &query).await?;
    let body = pagination_json(&page, json!([]));
    let data = api_roles(page.into_items()).await?;
    let mut body = body;
    body["data"] = json!(data);
    Ok(Json(body))
}

const CREATE_ROLE_ROUTE: &str = "POST /api/v1/roles";

struct CreateRoleBody {
    name: String,
    label: String,
    permission_ids: Vec<i64>,
    current_password: Option<String>,
}

fn parse_create_role_body(body: &serde_json::Value) -> Result<CreateRoleBody, ApiError> {
    let object = body.as_object().expect("caller checked the object shape");
    let mut errors: BTreeMap<String, Vec<String>> = BTreeMap::new();
    reject_unknown_fields(
        object,
        &["name", "label", "permission_ids", "current_password"],
        &mut errors,
    );
    let (name, label) = parse_name_label(object, true, &mut errors);
    let permission_ids = match object.get("permission_ids") {
        Some(value) => id_list(value, "permission_ids", false, &mut errors),
        None => Vec::new(),
    };
    let current_password = step_up_password(object);
    if errors.is_empty() {
        Ok(CreateRoleBody {
            name: name.expect("validated"),
            label: label.expect("validated"),
            permission_ids,
            current_password,
        })
    } else {
        Err(ApiError::validation(errors))
    }
}

async fn create_role_from_body(
    user: &User,
    request: &Request,
    body: &serde_json::Value,
) -> laravel::Result<(serde_json::Value, String)> {
    let parsed = match parse_create_role_body(body) {
        Ok(parsed) => parsed,
        Err(error) => return Err(error.into_error()),
    };
    // Granting permissions to the new role is privilege
    // addition: step-up exactly when the set is non-empty.
    let added = !parsed.permission_ids.is_empty();
    if user_role_management::requires_step_up(StepUpAction::PrivilegeChange { added })
        && !step_up_ok(user, parsed.current_password.as_deref()).await
    {
        return Err(ApiError::step_up_required().into_error());
    }
    let context = audit_context(request);
    let outcome = user_role_management::create_role(
        user,
        &context,
        RoleInput {
            name: parsed.name,
            label: Some(parsed.label),
            permission_ids: parsed.permission_ids,
        },
    )
    .await;
    let role = match outcome {
        Ok(outcome) => outcome.value,
        Err(error) => return Err(map_user_management_error(error)),
    };
    let row = named_row("roles", role.id).await?.expect("the created role reloads");
    let mut data = api_roles(vec![row]).await?;
    let data = data.pop().expect("one role in, one DTO out");
    let etag = role_etag(&data);
    Ok((json!({ "data": data }), etag))
}

/// `POST /api/v1/roles` — create a role behind `roles:write` +
/// `manage_roles`, optionally with an initial permission set
/// (step-up + ceiling when non-empty; a non-admin cannot use
/// the name `admin`). Duplicate name 409 `CONFLICT`, unknown
/// permission 404 `PERMISSION_NOT_FOUND`. `Idempotency-Key`
/// behaves exactly like `POST /users` (task 5): replay returns
/// the stored 201, a different body is 409, a refusal does not
/// burn the key.
pub async fn roles_create(Authenticated(user): Authenticated<User>, request: Request) -> laravel::Result<Response> {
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
    let body = match json_object_body(&request) {
        Ok(body) => body,
        Err(error) => return Err(error.into_error()),
    };
    let request_hash = hex::encode(Sha256::digest(
        serde_json::to_string(&canonical_json(&body))
            .unwrap_or_default()
            .as_bytes(),
    ));

    let mut reservation: Option<IdempotencyKey> = None;
    if let Some(key) = &idempotency_key {
        if let Some(existing) = find_idempotency_key(user.id, CREATE_ROLE_ROUTE, key).await? {
            match idempotency_replay(&existing, &request_hash, "role") {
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
            route: CREATE_ROLE_ROUTE.to_string(),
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
                let Some(existing) = find_idempotency_key(user.id, CREATE_ROLE_ROUTE, key).await? else {
                    return Err(ApiError::conflict().into_error());
                };
                return match idempotency_replay(&existing, &request_hash, "role") {
                    IdempotencyReplay::Replay(response) => Ok(response),
                    _ => Err(ApiError::conflict().into_error()),
                };
            }
            Err(error) => return Err(error),
        }
    }

    match create_role_from_body(&user, &request, &body).await {
        Ok((response_body, etag)) => {
            if let Some(mut row) = reservation
                && let Err(error) = laravel::model::update!(row {
                    response_status: Some(201),
                    response_body: Some(response_body.clone()),
                })
                .await
            {
                eprintln!("idempotency record for role creation failed: {error}");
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

/// `GET /api/v1/roles/{role_id}` — one role with its `ETag`;
/// missing, non-numeric and other-guard ids are the identical
/// `404 ROLE_NOT_FOUND`.
pub async fn roles_show(Params(id): Params<String>) -> laravel::Result<Response> {
    let Some(id) = parse_user_id(&id) else {
        return Err(ApiError::role_not_found().into_error());
    };
    role_response(id, StatusCode::OK).await
}

fn parse_update_named_body(body: &serde_json::Value) -> Result<(Option<String>, Option<String>), ApiError> {
    let object = body.as_object().expect("caller checked the object shape");
    let mut errors: BTreeMap<String, Vec<String>> = BTreeMap::new();
    reject_unknown_fields(object, &["name", "label"], &mut errors);
    let (name, label) = parse_name_label(object, false, &mut errors);
    if object.get("name").is_none() && object.get("label").is_none() {
        push_invalid(&mut errors, "name");
        push_invalid(&mut errors, "label");
    }
    if errors.is_empty() {
        Ok((name, label))
    } else {
        Err(ApiError::validation(errors))
    }
}

async fn current_role_permission_ids(role_id: i64) -> laravel::Result<Vec<i64>> {
    let mut ids: Vec<i64> = db::table("role_has_permissions")
        .filter(col("role_id").eq(role_id))
        .pluck("permission_id")
        .await?;
    ids.sort_unstable();
    ids.dedup();
    Ok(ids)
}

/// `PATCH /api/v1/roles/{role_id}` — rename/relabel (at least
/// one), neutral so no step-up. The `admin` role can be
/// neither renamed nor relabelled by anyone and a non-admin
/// cannot edit it at all (service guards); duplicate name 409
/// `CONFLICT`; `If-Match` honoured when sent (stale 412,
/// nothing applied).
pub async fn roles_update(
    Params(id): Params<String>,
    Authenticated(user): Authenticated<User>,
    request: Request,
) -> laravel::Result<Response> {
    let Some(id) = parse_user_id(&id) else {
        return Err(ApiError::role_not_found().into_error());
    };
    let body = match json_object_body(&request) {
        Ok(body) => body,
        Err(error) => return Err(error.into_error()),
    };
    let (name, label) = match parse_update_named_body(&body) {
        Ok(parsed) => parsed,
        Err(error) => return Err(error.into_error()),
    };
    let Some(current) = named_row("roles", id).await? else {
        return Err(ApiError::role_not_found().into_error());
    };
    if let Some(if_match) = request.header("if-match") {
        let mut data = api_roles(vec![NamedRow {
            id: current.id,
            name: current.name.clone(),
            label: current.label.clone(),
            created_at: current.created_at,
            updated_at: current.updated_at,
        }])
        .await?;
        let data = data.pop().expect("one role in, one DTO out");
        if if_match.trim() != role_etag(&data) {
            return Err(ApiError::precondition_failed().into_error());
        }
    }
    let permission_ids = current_role_permission_ids(id).await?;
    let context = audit_context(&request);
    let outcome = user_role_management::update_role(
        &user,
        &context,
        id,
        RoleInput {
            name: name.unwrap_or(current.name),
            label: label.or(current.label),
            permission_ids,
        },
    )
    .await;
    if let Err(error) = outcome {
        return Err(map_user_management_error(error));
    }
    role_response(id, StatusCode::OK).await
}

/// `DELETE /api/v1/roles/{role_id}` — deletes the role, ends
/// every assignment of it and revokes holders' tokens
/// (service). `admin` is undeletable by anyone; a non-admin
/// cannot delete a role carrying a privilege they do not hold.
pub async fn roles_delete(
    Params(id): Params<String>,
    Authenticated(user): Authenticated<User>,
    request: Request,
) -> laravel::Result<Json<serde_json::Value>> {
    let Some(id) = parse_user_id(&id) else {
        return Err(ApiError::role_not_found().into_error());
    };
    let context = audit_context(&request);
    if let Err(error) = user_role_management::delete_role(&user, &context, id).await {
        return Err(map_user_management_error(error));
    }
    Ok(Json(json!({ "message": "نقش حذف شد." })))
}

/// `PUT /api/v1/roles/{role_id}/permissions` — full-sync of
/// the role's permission set. Adding a permission needs
/// step-up and passes the ceiling delta; the `admin` role's
/// set cannot change; an effective change revokes every
/// holder's tokens, a neutral re-sync revokes nothing and
/// writes no audit row. `If-Match` honoured when sent.
pub async fn roles_replace_permissions(
    Params(id): Params<String>,
    Authenticated(user): Authenticated<User>,
    request: Request,
) -> laravel::Result<Response> {
    let Some(id) = parse_user_id(&id) else {
        return Err(ApiError::role_not_found().into_error());
    };
    let body = match json_object_body(&request) {
        Ok(body) => body,
        Err(error) => return Err(error.into_error()),
    };
    let object = body.as_object().expect("caller checked the object shape");
    let mut errors: BTreeMap<String, Vec<String>> = BTreeMap::new();
    reject_unknown_fields(object, &["permission_ids", "current_password"], &mut errors);
    let permission_ids = match object.get("permission_ids") {
        Some(value) => id_list(value, "permission_ids", false, &mut errors),
        None => {
            push_invalid(&mut errors, "permission_ids");
            Vec::new()
        }
    };
    let current_password = step_up_password(object);
    if !errors.is_empty() {
        return Err(ApiError::validation(errors).into_error());
    }

    let Some(current) = named_row("roles", id).await? else {
        return Err(ApiError::role_not_found().into_error());
    };
    if let Some(if_match) = request.header("if-match") {
        let mut data = api_roles(vec![NamedRow {
            id: current.id,
            name: current.name.clone(),
            label: current.label.clone(),
            created_at: current.created_at,
            updated_at: current.updated_at,
        }])
        .await?;
        let data = data.pop().expect("one role in, one DTO out");
        if if_match.trim() != role_etag(&data) {
            return Err(ApiError::precondition_failed().into_error());
        }
    }

    let current_ids = current_role_permission_ids(id).await?;
    let added = permission_ids
        .iter()
        .any(|permission_id| !current_ids.contains(permission_id));
    if user_role_management::requires_step_up(StepUpAction::PrivilegeChange { added })
        && !step_up_ok(&user, current_password.as_deref()).await
    {
        return Err(ApiError::step_up_required().into_error());
    }

    let context = audit_context(&request);
    let outcome = user_role_management::update_role(
        &user,
        &context,
        id,
        RoleInput {
            name: current.name,
            label: current.label,
            permission_ids,
        },
    )
    .await;
    if let Err(error) = outcome {
        return Err(map_user_management_error(error));
    }
    role_response(id, StatusCode::OK).await
}

// ---------------------------------------------------------------------
// Permissions. The shared contract names only the list; the
// write side is the recorded rust-health extension, gated
// more strictly (create/delete/rename admin-role only, label
// edit under `manage_roles` — judged in the service).
// ---------------------------------------------------------------------

/// `GET /api/v1/permissions` — global list behind
/// `roles:read` + `manage_roles`.
pub async fn permissions_index(request: Request) -> laravel::Result<Json<serde_json::Value>> {
    let query = match parse_named_list_query(&request) {
        Ok(query) => query,
        Err(error) => return Err(error.into_error()),
    };
    let page = named_list_page("permissions", &query).await?;
    let mut body = pagination_json(&page, json!([]));
    let data = api_permissions(page.into_items()).await?;
    body["data"] = json!(data);
    Ok(Json(body))
}

/// `POST /api/v1/permissions` — admin-role only (service);
/// duplicate name 409 `CONFLICT`.
pub async fn permissions_create(
    Authenticated(user): Authenticated<User>,
    request: Request,
) -> laravel::Result<Response> {
    let body = match json_object_body(&request) {
        Ok(body) => body,
        Err(error) => return Err(error.into_error()),
    };
    let object = body.as_object().expect("caller checked the object shape");
    let mut errors: BTreeMap<String, Vec<String>> = BTreeMap::new();
    reject_unknown_fields(object, &["name", "label"], &mut errors);
    let (name, label) = parse_name_label(object, true, &mut errors);
    if !errors.is_empty() {
        return Err(ApiError::validation(errors).into_error());
    }
    let context = audit_context(&request);
    let outcome = user_role_management::create_permission(
        &user,
        &context,
        PermissionInput {
            name: name.expect("validated"),
            label,
        },
    )
    .await;
    let permission = match outcome {
        Ok(outcome) => outcome.value,
        Err(error) => return Err(map_user_management_error(error)),
    };
    permission_response(permission.id, StatusCode::CREATED).await
}

/// `PATCH /api/v1/permissions/{id}` — label edit under
/// `manage_roles`; renaming additionally needs the `admin`
/// role and revokes holders' tokens; the reserved permissions
/// can be relabelled but never renamed (service guards).
pub async fn permissions_update(
    Params(id): Params<String>,
    Authenticated(user): Authenticated<User>,
    request: Request,
) -> laravel::Result<Response> {
    let Some(id) = parse_user_id(&id) else {
        return Err(ApiError::permission_not_found().into_error());
    };
    let body = match json_object_body(&request) {
        Ok(body) => body,
        Err(error) => return Err(error.into_error()),
    };
    let (name, label) = match parse_update_named_body(&body) {
        Ok(parsed) => parsed,
        Err(error) => return Err(error.into_error()),
    };
    let Some(current) = named_row("permissions", id).await? else {
        return Err(ApiError::permission_not_found().into_error());
    };
    let context = audit_context(&request);
    let outcome = user_role_management::update_permission(
        &user,
        &context,
        id,
        PermissionInput {
            name: name.unwrap_or(current.name),
            label: label.or(current.label),
        },
    )
    .await;
    if let Err(error) = outcome {
        return Err(map_user_management_error(error));
    }
    permission_response(id, StatusCode::OK).await
}

/// `DELETE /api/v1/permissions/{id}` — admin-role only; ends
/// every direct grant, removes the permission from every role
/// and revokes affected holders' tokens (service). Reserved
/// permissions are undeletable.
pub async fn permissions_delete(
    Params(id): Params<String>,
    Authenticated(user): Authenticated<User>,
    request: Request,
) -> laravel::Result<Json<serde_json::Value>> {
    let Some(id) = parse_user_id(&id) else {
        return Err(ApiError::permission_not_found().into_error());
    };
    let context = audit_context(&request);
    if let Err(error) = user_role_management::delete_permission(&user, &context, id).await {
        return Err(map_user_management_error(error));
    }
    Ok(Json(json!({ "message": "مجوز حذف شد." })))
}

// ---------------------------------------------------------------------
// Assignments, grants, effective access. Target-user scope is
// fail-closed with no admin shortcut on every operation.
// ---------------------------------------------------------------------

#[derive(db::FromRow)]
struct AssignmentRow {
    id: i64,
    user_id: i64,
    role_id: i64,
    role_name: String,
    role_label: Option<String>,
    granted_by_user_id: Option<i64>,
    reason: Option<String>,
    created_at: Timestamp,
    ended_at: Option<Timestamp>,
    ended_by_user_id: Option<i64>,
}

#[derive(db::FromRow)]
struct GrantRow {
    id: i64,
    user_id: i64,
    permission_id: i64,
    permission_name: String,
    permission_label: Option<String>,
    granted_by_user_id: Option<i64>,
    reason: Option<String>,
    created_at: Timestamp,
    ended_at: Option<Timestamp>,
    ended_by_user_id: Option<i64>,
}

fn assignment_dto(row: AssignmentRow) -> serde_json::Value {
    json!({
        "id": row.id,
        "user_id": row.user_id,
        "role": summary(row.role_id, row.role_name, row.role_label),
        "granted_by_user_id": row.granted_by_user_id,
        "reason": row.reason,
        "created_at": row.created_at,
        "ended_at": row.ended_at,
        "ended_by_user_id": row.ended_by_user_id,
    })
}

fn grant_dto(row: GrantRow) -> serde_json::Value {
    json!({
        "id": row.id,
        "user_id": row.user_id,
        "permission": summary(row.permission_id, row.permission_name, row.permission_label),
        "granted_by_user_id": row.granted_by_user_id,
        "reason": row.reason,
        "created_at": row.created_at,
        "ended_at": row.ended_at,
        "ended_by_user_id": row.ended_by_user_id,
    })
}

const ASSIGNMENT_COLUMNS: [&str; 10] = [
    "id",
    "user_id",
    "role_id",
    "role_name",
    "role_label",
    "granted_by_user_id",
    "reason",
    "created_at",
    "ended_at",
    "ended_by_user_id",
];

const GRANT_COLUMNS: [&str; 10] = [
    "id",
    "user_id",
    "permission_id",
    "permission_name",
    "permission_label",
    "granted_by_user_id",
    "reason",
    "created_at",
    "ended_at",
    "ended_by_user_id",
];

async fn assignment_response(assignment_id: i64, status: StatusCode) -> laravel::Result<Response> {
    let rows: Vec<AssignmentRow> = db::table("role_assignments")
        .select(ASSIGNMENT_COLUMNS.map(col))
        .filter(col("id").eq(assignment_id))
        .get()
        .await?;
    let Some(row) = rows.into_iter().next() else {
        return Err(ApiError::not_found().into_error());
    };
    Ok(Response::new((status, Json(json!({ "data": assignment_dto(row) })))))
}

async fn grant_response(grant_id: i64, status: StatusCode) -> laravel::Result<Response> {
    let rows: Vec<GrantRow> = db::table("permission_grants")
        .select(GRANT_COLUMNS.map(col))
        .filter(col("id").eq(grant_id))
        .get()
        .await?;
    let Some(row) = rows.into_iter().next() else {
        return Err(ApiError::not_found().into_error());
    };
    Ok(Response::new((status, Json(json!({ "data": grant_dto(row) })))))
}

/// The assignment/grant create body, strictly validated.
/// `scope` problems answer their contract codes, not the
/// generic validation code: missing `scope` is
/// `SCOPE_REQUIRED`, anything but `{"type": "membership"}` is
/// `SCOPE_INVALID` (explicit per-assignment scope is a later
/// IAM phase).
struct AssignmentCreateBody {
    target_id: i64,
    reason: Option<String>,
    current_password: Option<String>,
}

fn parse_assignment_create_body(body: &serde_json::Value, id_field: &str) -> Result<AssignmentCreateBody, ApiError> {
    let object = body.as_object().expect("caller checked the object shape");
    // Scope first: its codes are the contract's, and a missing
    // or unsupported scope is never masked by another field.
    match object.get("scope") {
        None => {
            return Err(ApiError::scope_required(field_errors(
                "scope",
                "محدوده سازمانی لازم تعیین نشده است.",
            )));
        }
        Some(scope) => {
            let valid = scope.as_object().is_some_and(|scope| {
                scope.len() == 1 && scope.get("type").and_then(serde_json::Value::as_str) == Some("membership")
            });
            if !valid {
                return Err(ApiError::scope_invalid(field_errors(
                    "scope",
                    "محدوده سازمانی تعیین‌شده معتبر نیست.",
                )));
            }
        }
    }
    let mut errors: BTreeMap<String, Vec<String>> = BTreeMap::new();
    reject_unknown_fields(object, &[id_field, "scope", "reason", "current_password"], &mut errors);
    let target_id = match object.get(id_field).and_then(positive_id) {
        Some(id) => id,
        None => {
            push_invalid(&mut errors, id_field);
            0
        }
    };
    let reason = match object.get("reason") {
        None => None,
        Some(value) => match value.as_str() {
            Some(reason) if reason.chars().count() <= 500 => Some(reason.to_string()),
            _ => {
                push_invalid(&mut errors, "reason");
                None
            }
        },
    };
    let current_password = step_up_password(object);
    if errors.is_empty() {
        Ok(AssignmentCreateBody {
            target_id,
            reason,
            current_password,
        })
    } else {
        Err(ApiError::validation(errors))
    }
}

/// The end body: absent, empty, `{}` or `{"reason": ...}` —
/// anything else is one strict 422. Removing privilege needs
/// no step-up.
fn parse_end_body(request: &Request) -> Result<Option<String>, ApiError> {
    let body = match request.content() {
        None => return Ok(None),
        Some(bytes) if bytes.iter().all(|byte| byte.is_ascii_whitespace()) => return Ok(None),
        Some(bytes) => match serde_json::from_slice::<serde_json::Value>(bytes) {
            Ok(body @ serde_json::Value::Object(_)) => body,
            _ => {
                return Err(ApiError::validation(field_errors(
                    "body",
                    "بدنه درخواست باید یک شیء JSON معتبر باشد.",
                )));
            }
        },
    };
    let object = body.as_object().expect("checked above");
    let mut errors: BTreeMap<String, Vec<String>> = BTreeMap::new();
    reject_unknown_fields(object, &["reason"], &mut errors);
    let reason = match object.get("reason") {
        None => None,
        Some(value) => match value.as_str() {
            Some(reason) if reason.chars().count() <= 500 => Some(reason.to_string()),
            _ => {
                push_invalid(&mut errors, "reason");
                None
            }
        },
    };
    if errors.is_empty() {
        Ok(reason)
    } else {
        Err(ApiError::validation(errors))
    }
}

/// `GET /api/v1/users/{user_id}/role-assignments` — the grant
/// history of one user in scope behind `users:read` +
/// `manage_users`; `status` `active` (default) / `ended` /
/// `all`, strict pagination, chronological order.
pub async fn users_role_assignments(
    Params(user_id): Params<String>,
    Authenticated(user): Authenticated<User>,
    request: Request,
) -> laravel::Result<Json<serde_json::Value>> {
    let Some(user_id) = parse_user_id(&user_id) else {
        return Err(ApiError::not_found().into_error());
    };
    let params = query_params(&request);
    let mut errors: BTreeMap<String, Vec<String>> = BTreeMap::new();
    if let Some(page) = params.get("page")
        && page
            .parse::<u64>()
            .map_or(true, |page| page == 0 || page > u64::from(u32::MAX))
    {
        push_invalid(&mut errors, "page");
    }
    let per_page = match params.get("per_page") {
        None => 20,
        Some(raw) => match raw.parse::<u64>() {
            Ok(value) if (1..=100).contains(&value) => value,
            _ => {
                push_invalid(&mut errors, "per_page");
                20
            }
        },
    };
    let status = match params.get("status").map(String::as_str) {
        None => "active",
        Some(value @ ("active" | "ended" | "all")) => value,
        Some(_) => {
            push_invalid(&mut errors, "status");
            "active"
        }
    };
    if !errors.is_empty() {
        return Err(ApiError::validation(errors).into_error());
    }
    if scoped_user_target(&user, user_id, false).await?.is_none() {
        return Err(ApiError::not_found().into_error());
    }

    let mut builder = db::table("role_assignments")
        .select(ASSIGNMENT_COLUMNS.map(col))
        .filter(col("user_id").eq(user_id));
    builder = match status {
        "active" => builder.filter(col("ended_at").is_null()),
        "ended" => builder.filter(col("ended_at").is_not_null()),
        _ => builder,
    };
    let page = builder
        .order_by(col("id").asc())
        .paginate::<AssignmentRow>(per_page)
        .await?
        .with_query_string();
    let mut body = pagination_json(&page, json!([]));
    let data: Vec<serde_json::Value> = page.into_items().into_iter().map(assignment_dto).collect();
    body["data"] = json!(data);
    Ok(Json(body))
}

/// `POST /api/v1/users/{user_id}/role-assignments` — event
/// assignment behind the dual write gate. Step-up always
/// (verified before any scope answer, like reset); then scope;
/// then the service (ceiling, admin reservation, self-edit,
/// duplicate active assignment 409 `ROLE_ASSIGNMENT_CONFLICT`,
/// unknown role 404 `ROLE_NOT_FOUND`).
pub async fn users_create_role_assignment(
    Params(user_id): Params<String>,
    Authenticated(user): Authenticated<User>,
    request: Request,
) -> laravel::Result<Response> {
    let Some(user_id) = parse_user_id(&user_id) else {
        return Err(ApiError::not_found().into_error());
    };
    let body = match json_object_body(&request) {
        Ok(body) => body,
        Err(error) => return Err(error.into_error()),
    };
    let parsed = match parse_assignment_create_body(&body, "role_id") {
        Ok(parsed) => parsed,
        Err(error) => return Err(error.into_error()),
    };
    if !step_up_ok(&user, parsed.current_password.as_deref()).await {
        return Err(ApiError::step_up_required().into_error());
    }
    if scoped_user_target(&user, user_id, false).await?.is_none() {
        return Err(ApiError::not_found().into_error());
    }
    let context = audit_context(&request);
    let outcome =
        user_role_management::create_role_assignment(&user, &context, user_id, parsed.target_id, parsed.reason).await;
    let assignment_id = match outcome {
        Ok(outcome) => outcome.value,
        Err(error) => return Err(map_user_management_error(error)),
    };
    assignment_response(assignment_id, StatusCode::CREATED).await
}

/// `POST /api/v1/role-assignments/{assignment_id}/end` — end
/// one assignment behind the dual write gate, no step-up. An
/// assignment whose user is outside the caller's scope is the
/// identical 404 as a missing one; ending an ended assignment
/// is 409 `ROLE_ASSIGNMENT_CONFLICT` (service).
pub async fn role_assignments_end(
    Params(assignment_id): Params<String>,
    Authenticated(user): Authenticated<User>,
    request: Request,
) -> laravel::Result<Response> {
    let Some(assignment_id) = parse_user_id(&assignment_id) else {
        return Err(ApiError::not_found().into_error());
    };
    let reason = match parse_end_body(&request) {
        Ok(reason) => reason,
        Err(error) => return Err(error.into_error()),
    };
    let owner: Option<i64> = db::table("role_assignments")
        .filter(col("id").eq(assignment_id))
        .value("user_id")
        .await?;
    let Some(owner) = owner else {
        return Err(ApiError::not_found().into_error());
    };
    if scoped_user_target(&user, owner, false).await?.is_none() {
        return Err(ApiError::not_found().into_error());
    }
    let context = audit_context(&request);
    if let Err(error) = user_role_management::end_role_assignment(&user, &context, assignment_id, reason).await {
        return Err(map_user_management_error(error));
    }
    assignment_response(assignment_id, StatusCode::OK).await
}

/// `POST /api/v1/users/{user_id}/permission-grants` — direct
/// grant behind the dual write gate, mirroring role
/// assignment (duplicate active grant 409 `CONFLICT`, unknown
/// permission 404 `PERMISSION_NOT_FOUND`).
pub async fn users_create_permission_grant(
    Params(user_id): Params<String>,
    Authenticated(user): Authenticated<User>,
    request: Request,
) -> laravel::Result<Response> {
    let Some(user_id) = parse_user_id(&user_id) else {
        return Err(ApiError::not_found().into_error());
    };
    let body = match json_object_body(&request) {
        Ok(body) => body,
        Err(error) => return Err(error.into_error()),
    };
    let parsed = match parse_assignment_create_body(&body, "permission_id") {
        Ok(parsed) => parsed,
        Err(error) => return Err(error.into_error()),
    };
    if !step_up_ok(&user, parsed.current_password.as_deref()).await {
        return Err(ApiError::step_up_required().into_error());
    }
    if scoped_user_target(&user, user_id, false).await?.is_none() {
        return Err(ApiError::not_found().into_error());
    }
    let context = audit_context(&request);
    let outcome =
        user_role_management::create_permission_grant(&user, &context, user_id, parsed.target_id, parsed.reason).await;
    let grant_id = match outcome {
        Ok(outcome) => outcome.value,
        Err(error) => return Err(map_user_management_error(error)),
    };
    grant_response(grant_id, StatusCode::CREATED).await
}

/// `POST /api/v1/permission-grants/{grant_id}/end` — end one
/// direct grant behind the dual write gate, no step-up;
/// out-of-scope owner is the identical 404, ending an ended
/// grant is 409 `CONFLICT` (service).
pub async fn permission_grants_end(
    Params(grant_id): Params<String>,
    Authenticated(user): Authenticated<User>,
    request: Request,
) -> laravel::Result<Response> {
    let Some(grant_id) = parse_user_id(&grant_id) else {
        return Err(ApiError::not_found().into_error());
    };
    let reason = match parse_end_body(&request) {
        Ok(reason) => reason,
        Err(error) => return Err(error.into_error()),
    };
    let owner: Option<i64> = db::table("permission_grants")
        .filter(col("id").eq(grant_id))
        .value("user_id")
        .await?;
    let Some(owner) = owner else {
        return Err(ApiError::not_found().into_error());
    };
    if scoped_user_target(&user, owner, false).await?.is_none() {
        return Err(ApiError::not_found().into_error());
    }
    let context = audit_context(&request);
    if let Err(error) = user_role_management::end_permission_grant(&user, &context, grant_id, reason).await {
        return Err(map_user_management_error(error));
    }
    grant_response(grant_id, StatusCode::OK).await
}

/// `GET /api/v1/users/{user_id}/effective-access` — the
/// evaluated permission set of one user in scope behind
/// `users:read` + `manage_users`: each permission code with
/// its source (`role` with the granting role, or
/// `direct_grant`; held both ways appears once per source)
/// and the membership-derived scope. Display/diagnosis only,
/// never proof of authorization.
pub async fn users_effective_access(
    Params(user_id): Params<String>,
    Authenticated(user): Authenticated<User>,
) -> laravel::Result<Json<serde_json::Value>> {
    let Some(user_id) = parse_user_id(&user_id) else {
        return Err(ApiError::not_found().into_error());
    };
    if scoped_user_target(&user, user_id, false).await?.is_none() {
        return Err(ApiError::not_found().into_error());
    }

    let mut unit_ids: Vec<i64> = db::table("user_units")
        .filter(col("user_id").eq(user_id))
        .pluck("unit_id")
        .await?;
    unit_ids.sort_unstable();
    unit_ids.dedup();
    let scope = json!({ "type": "membership", "unit_ids": unit_ids });

    #[derive(db::FromRow)]
    struct EffectiveRow {
        code: String,
        role_id: Option<i64>,
        role_name: Option<String>,
    }
    let role_rows: Vec<EffectiveRow> = db::table("model_has_roles")
        .select([
            col("permissions.name").alias("code"),
            col("roles.id").alias("role_id"),
            col("roles.name").alias("role_name"),
        ])
        .join("roles", col("roles.id").eq(col("model_has_roles.role_id")))
        .join(
            "role_has_permissions",
            col("role_has_permissions.role_id").eq(col("roles.id")),
        )
        .join(
            "permissions",
            col("permissions.id").eq(col("role_has_permissions.permission_id")),
        )
        .filter(
            col("model_has_roles.model_type").eq(authorization::USER_MORPH)
                & col("model_has_roles.model_id").eq(user_id)
                & col("roles.guard_name").eq(authorization::GUARD)
                & col("permissions.guard_name").eq(authorization::GUARD),
        )
        .get()
        .await?;
    let direct_codes: Vec<String> = db::table("model_has_permissions")
        .select([col("permissions.name")])
        .join(
            "permissions",
            col("permissions.id").eq(col("model_has_permissions.permission_id")),
        )
        .filter(
            col("model_has_permissions.model_type").eq(authorization::USER_MORPH)
                & col("model_has_permissions.model_id").eq(user_id)
                & col("permissions.guard_name").eq(authorization::GUARD),
        )
        .pluck("name")
        .await?;

    let mut permissions: Vec<serde_json::Value> = role_rows
        .into_iter()
        .map(|row| {
            json!({
                "code": row.code,
                "source": "role",
                "role_id": row.role_id,
                "role_name": row.role_name,
                "scope": scope.clone(),
            })
        })
        .collect();
    permissions.extend(direct_codes.into_iter().map(|code| {
        json!({
            "code": code,
            "source": "direct_grant",
            "role_id": null,
            "role_name": null,
            "scope": scope.clone(),
        })
    }));
    permissions.sort_by(|a, b| {
        let key = |value: &serde_json::Value| {
            (
                value["code"].as_str().unwrap_or_default().to_string(),
                value["source"].as_str().unwrap_or_default().to_string(),
                value["role_id"].as_i64().unwrap_or(0),
            )
        };
        key(a).cmp(&key(b))
    });

    let evaluated_at: Timestamp = laravel::now().into();
    Ok(Json(json!({
        "data": {
            "user_id": user_id,
            "permissions": permissions,
            "evaluated_at": evaluated_at,
        }
    })))
}

// ---------------------------------------------------------------------
// Activity log (task 11 of 12) — the last PLANNED operation.
// ---------------------------------------------------------------------

/// Strict query of `GET /api/v1/activity-log`: exactly the
/// documented parameters. An invalid `page`/`per_page`
/// (default 20, cap 100), a non-positive id filter or an
/// unparseable `from`/`to` instant is a 422 naming the field,
/// never a silent clamp or fallback — the v1 list rule.
fn parse_activity_log_query(request: &Request) -> Result<(ActivityLogFilters, u64), ApiError> {
    let params = query_params(request);
    let mut errors: BTreeMap<String, Vec<String>> = BTreeMap::new();
    if let Some(page) = params.get("page")
        && page
            .parse::<u64>()
            .map_or(true, |page| page == 0 || page > u64::from(u32::MAX))
    {
        push_invalid(&mut errors, "page");
    }
    let per_page = match params.get("per_page") {
        None => 20,
        Some(raw) => match raw.parse::<u64>() {
            Ok(value) if (1..=100).contains(&value) => value,
            _ => {
                push_invalid(&mut errors, "per_page");
                20
            }
        },
    };
    let id_filter = |field: &str, errors: &mut BTreeMap<String, Vec<String>>| match params.get(field) {
        None => None,
        Some(raw) => match raw.parse::<i64>() {
            Ok(value) if value > 0 => Some(value),
            _ => {
                push_invalid(errors, field);
                None
            }
        },
    };
    let subject_id = id_filter("subject_id", &mut errors);
    let actor_user_id = id_filter("actor_user_id", &mut errors);
    let instant = |field: &str, errors: &mut BTreeMap<String, Vec<String>>| match params.get(field) {
        None => None,
        Some(raw) => match raw.parse::<Timestamp>() {
            Ok(value) => Some(value),
            Err(_) => {
                push_invalid(errors, field);
                None
            }
        },
    };
    let from = instant("from", &mut errors);
    let to = instant("to", &mut errors);
    let text_filter = |field: &str, errors: &mut BTreeMap<String, Vec<String>>| match params.get(field) {
        None => None,
        Some(raw) if !raw.trim().is_empty() && raw.chars().count() <= 255 => Some(raw.clone()),
        Some(_) => {
            push_invalid(errors, field);
            None
        }
    };
    let activity_type = text_filter("type", &mut errors);
    let subject_type = text_filter("subject_type", &mut errors);

    if errors.is_empty() {
        Ok((
            ActivityLogFilters {
                activity_type,
                subject_type,
                subject_id,
                actor_user_id,
                from,
                to,
            },
            per_page,
        ))
    } else {
        Err(ApiError::validation(errors))
    }
}

/// `GET /api/v1/activity-log` — one page of audit entries,
/// newest first, behind `users:read` + fresh `manage_users`
/// (the route gate, unchanged in Records + Audit task 7 —
/// not `audit:read`/`view_audit`; fail-closed without a
/// current token, so `acting_as` is refused too) and inside
/// the task-9 order auth -> rate limit -> must-change ->
/// ability. Visibility is the shared scoped query
/// (`support::activity_log`), reconciled in task 7 with the
/// task-6 snapshot-ceiling + final-owner rule, fail-closed
/// with no admin shortcut (the recorded narrowing of the
/// old current-units-only rule is in that module). A
/// successful read writes exactly one `audit.read` row
/// (authority `manage_users`, surface `api`) before
/// answering; a refused read (401/403/422) writes none, and
/// a failed `audit.read` write answers 500 `SERVER_ERROR`
/// with no data, like the general audit API. Read-only: no
/// edit or delete operation exists for the trail.
pub async fn activity_log_index(
    Authenticated(user): Authenticated<User>,
    request: Request,
) -> laravel::Result<Json<serde_json::Value>> {
    let (filters, per_page) = match parse_activity_log_query(&request) {
        Ok(parsed) => parsed,
        Err(error) => return Err(error.into_error()),
    };
    let page = activity_log::scoped_page(&user, &filters, per_page).await?;
    let mut body = pagination_json(&page, json!([]));
    let entries = page.into_items();
    record_audit_read(
        &user,
        &request,
        AuditReadKind::List,
        None,
        entries.len() as u64,
        "api",
        "manage_users",
    )
    .await?;
    body["data"] = json!(entries);
    Ok(Json(body))
}

// ---------------------------------------------------------------------
// General audit events (Records + Audit task 6 of 12).
// ---------------------------------------------------------------------

/// The documented query parameters of `GET /api/v1/audit-events`.
const AUDIT_EVENT_PARAMS: [&str; 11] = [
    "actor_user_id",
    "actor_type",
    "action",
    "subject_type",
    "subject_id",
    "outcome",
    "request_id",
    "from",
    "to",
    "page",
    "per_page",
];

/// Strict query of `GET /api/v1/audit-events`: exactly the
/// documented parameters, each validated against the contract
/// (`contracts/openapi.yaml` `listAuditEvents`). An invalid
/// filter is 422 `AUDIT_FILTER_INVALID` naming the field and
/// an invalid `page`/`per_page` (default 20, cap 100) is 422
/// `VALIDATION_FAILED` like every list — never a silent clamp
/// or fallback. Recorded strictness beyond the spec's letter,
/// fail-closed for a sensitive search: an unknown parameter
/// (a typo must not silently widen the search) and a
/// duplicated parameter are filter errors naming the
/// parameter, `action` must be a registered audit action code,
/// `subject_type` one of the known subject vocabulary
/// (`User`/`Role`/`Permission`/`Record`), `subject_id`
/// requires `subject_type`, `request_id` must pass the shared
/// correlation-id format rule, and an inverted `from`/`to`
/// range names both fields. When filter and pagination
/// errors coincide, the answer is `AUDIT_FILTER_INVALID` and
/// `errors` names every invalid field.
fn parse_audit_events_query(request: &Request) -> Result<(AuditEventFilters, u64), ApiError> {
    let params = query_params(request);
    let mut filter_errors: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut pagination_errors: BTreeMap<String, Vec<String>> = BTreeMap::new();

    // Unknown and duplicated parameters (the raw query, since
    // `query_params` keeps only the last value).
    if let Some(query) = request.uri().query() {
        let mut seen: Vec<String> = Vec::new();
        for pair in query.split('&').filter(|pair| !pair.is_empty()) {
            let key = pair.split_once('=').map_or(pair, |(key, _)| key).to_string();
            if seen.contains(&key) {
                push_invalid(&mut filter_errors, &key);
            } else {
                seen.push(key);
            }
        }
    }
    for key in params.keys() {
        if !AUDIT_EVENT_PARAMS.contains(&key.as_str()) {
            push_invalid(&mut filter_errors, key);
        }
    }

    if let Some(page) = params.get("page")
        && page
            .parse::<u64>()
            .map_or(true, |page| page == 0 || page > u64::from(u32::MAX))
    {
        push_invalid(&mut pagination_errors, "page");
    }
    let per_page = match params.get("per_page") {
        None => 20,
        Some(raw) => match raw.parse::<u64>() {
            Ok(value) if (1..=100).contains(&value) => value,
            _ => {
                push_invalid(&mut pagination_errors, "per_page");
                20
            }
        },
    };

    let id_filter = |field: &str, errors: &mut BTreeMap<String, Vec<String>>| match params.get(field) {
        None => None,
        Some(raw) => match raw.parse::<i64>() {
            Ok(value) if value > 0 => Some(value),
            _ => {
                push_invalid(errors, field);
                None
            }
        },
    };
    let actor_user_id = id_filter("actor_user_id", &mut filter_errors);
    let subject_id = id_filter("subject_id", &mut filter_errors);
    if params.contains_key("subject_id") && !params.contains_key("subject_type") {
        push_invalid(&mut filter_errors, "subject_id");
    }

    let enum_filter =
        |field: &str, allowed: &[&str], errors: &mut BTreeMap<String, Vec<String>>| match params.get(field) {
            None => None,
            Some(raw) if allowed.contains(&raw.as_str()) => Some(raw.clone()),
            Some(_) => {
                push_invalid(errors, field);
                None
            }
        };
    let actor_type = enum_filter("actor_type", &["user", "system", "service"], &mut filter_errors);
    let subject_type = enum_filter(
        "subject_type",
        &["User", "Role", "Permission", "Record"],
        &mut filter_errors,
    );
    let outcome = enum_filter("outcome", &["SUCCESS", "DENIED", "FAILURE"], &mut filter_errors);

    let action = match params.get("action") {
        None => None,
        Some(raw) if AuditAction::from_code(raw).is_ok() => Some(raw.clone()),
        Some(_) => {
            push_invalid(&mut filter_errors, "action");
            None
        }
    };
    let request_id_filter = match params.get("request_id") {
        None => None,
        Some(raw) if request_id::is_valid(raw) => Some(raw.clone()),
        Some(_) => {
            push_invalid(&mut filter_errors, "request_id");
            None
        }
    };

    let instant = |field: &str, errors: &mut BTreeMap<String, Vec<String>>| match params.get(field) {
        None => None,
        Some(raw) => match raw.parse::<Timestamp>() {
            Ok(value) => Some(value),
            Err(_) => {
                push_invalid(errors, field);
                None
            }
        },
    };
    let from = instant("from", &mut filter_errors);
    let to = instant("to", &mut filter_errors);
    if let (Some(from), Some(to)) = (from, to)
        && from > to
    {
        push_invalid(&mut filter_errors, "from");
        push_invalid(&mut filter_errors, "to");
    }

    if !filter_errors.is_empty() {
        filter_errors.extend(pagination_errors);
        Err(ApiError::audit_filter_invalid(filter_errors))
    } else if !pagination_errors.is_empty() {
        Err(ApiError::validation(pagination_errors))
    } else {
        Ok((
            AuditEventFilters {
                actor_user_id,
                actor_type,
                action,
                subject_type,
                subject_id,
                outcome,
                request_id: request_id_filter,
                from,
                to,
            },
            per_page,
        ))
    }
}

/// Record a successful audit read, fail-closed: a failed
/// `audit.read` write answers 500 `SERVER_ERROR` and the
/// handler returns no data (see `support::audit_events`).
#[allow(clippy::too_many_arguments)]
async fn record_audit_read(
    user: &User,
    request: &Request,
    kind: AuditReadKind,
    event_id: Option<i64>,
    result_count: u64,
    surface: &'static str,
    authority_permission: &'static str,
) -> laravel::Result<()> {
    let context = audit_context(request);
    if let Err(error) = audit_events::record_read(
        user,
        kind,
        event_id,
        result_count,
        surface,
        authority_permission,
        context.ip_address,
        context.user_agent,
    )
    .await
    {
        laravel::report(error);
        return Err(ApiError::new(ApiErrorCode::ServerError).into_error());
    }
    Ok(())
}

/// `GET /api/v1/audit-events` — one page of general audit
/// events, newest first, behind the independent audit gate
/// (`audit:read` + fresh `view_audit`, `403
/// AUDIT_ACCESS_DENIED`; the route middleware) inside the
/// task-9 order auth -> rate limit -> must-change -> gate.
/// Visibility is the write-time snapshot narrowed by the
/// current/final owner (`support::audit_events`), fail-closed
/// with no admin shortcut; filters only narrow that set. A
/// successful read writes exactly one `audit.read` row
/// before answering; a refused read (403/422) writes none.
/// Read-only: no edit or delete operation exists.
pub async fn audit_events_index(
    Authenticated(user): Authenticated<User>,
    request: Request,
) -> laravel::Result<Json<serde_json::Value>> {
    let (filters, per_page) = match parse_audit_events_query(&request) {
        Ok(parsed) => parsed,
        Err(error) => return Err(error.into_error()),
    };
    let page = audit_events::scoped_page(&user, &filters, per_page).await?;
    let mut body = pagination_json(&page, json!([]));
    let events = page.into_items();
    record_audit_read(
        &user,
        &request,
        AuditReadKind::List,
        None,
        events.len() as u64,
        "api",
        "view_audit",
    )
    .await?;
    body["data"] = json!(events);
    Ok(Json(body))
}

/// `GET /api/v1/audit-events/{id}` — one audit event behind
/// the same gate and visibility rule as the list. Missing,
/// out-of-scope and non-numeric ids are the identical `404
/// AUDIT_EVENT_NOT_FOUND`, so existence never leaks; a
/// successful read writes exactly one `audit.read` row, a
/// 404 writes none.
pub async fn audit_events_show(
    Params(id): Params<String>,
    Authenticated(user): Authenticated<User>,
    request: Request,
) -> laravel::Result<Json<serde_json::Value>> {
    let Some(id) = parse_user_id(&id) else {
        return Err(ApiError::audit_event_not_found().into_error());
    };
    let Some(event) = audit_events::scoped_one(&user, id).await? else {
        return Err(ApiError::audit_event_not_found().into_error());
    };
    record_audit_read(&user, &request, AuditReadKind::Detail, Some(id), 1, "api", "view_audit").await?;
    Ok(Json(json!({ "data": event })))
}
