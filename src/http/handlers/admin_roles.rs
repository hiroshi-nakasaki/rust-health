//! Web role/permission administration and the activity log
//! (`/admin/roles`, `/admin/permissions`, `/admin/activity-log`,
//! user/role management task 11 of 12) — the Inertia counterpart
//! of the task-7 API handlers, on the same task-3 service layer
//! (`support::user_role_management`), so the guards cannot
//! diverge between surfaces: delegation-ceiling delta, the
//! `admin` reservation, reserved `manage_users`/`manage_roles`,
//! permission create/delete/rename admin-only, effective
//! self-edit ban, last-admin survival, one audit row per
//! mutation and token revocation on an effective change all
//! live in the service, judged in its transaction.
//!
//! This module owns only the web side: the fresh gates
//! (`manage_roles` for roles/permissions, `manage_users` for the
//! log; guests 302 to login via the route middleware, no grant
//! 403), step-up (`current_password`, the task-10 mechanism —
//! the framework has no `auth.password_timeout`, so the recorded
//! default applies) exactly when privilege is added (creating a
//! role with permissions, adding a permission to a role,
//! creating a permission), form validation equivalent to the
//! API (machine name, required Persian label; a duplicate name
//! is a clear field error, the web form of the API's 409), and
//! the lenient list queries of the other admin pages (search,
//! pagination 20 with 10/20/50 options).
//!
//! Roles and permissions are global entities with no unit
//! scope. The activity log is scoped fail-closed through the
//! shared query (`support::activity_log`), identical to the
//! legacy API and, since Records + Audit task 7, reconciled
//! with the task-6 snapshot-ceiling + final-owner rule: no
//! admin shortcut, global role/permission entries visible to
//! the `manage_users` holder, hidden entries never. It is
//! read-only — no edit or delete route or button exists. A
//! successful list read writes exactly one `audit.read` row
//! (surface `web`, authority `manage_users`); a refused read
//! writes none and a failed write fails the page closed
//! (500, no entries). Passwords and full national codes
//! never reach these pages.

use laravel::auth::Authenticated;
use laravel::db::{self, col};
use laravel::hash::Password;
use laravel::inertia::{self, Page, props};
use laravel::pagination::Paginator;
use laravel::prelude::*;
use laravel::time::Timestamp;
use laravel::validation::{ValidRequest, invalid};
use serde::Serialize;

use crate::http::handlers::admin::{NamedOption, named_options, require_permissions, require_step_up};
use crate::http::handlers::api;
use crate::models::User;
use crate::support::activity_log::{self, ActivityLogEntry, ActivityLogFilters};
use crate::support::audit_events::{self, AuditReadKind};
use crate::support::audit_writer::AuditAction;
use crate::support::authorization;
use crate::support::user_role_management::{self, GuardError, PermissionInput, RoleInput, StepUpAction};

/// The API's machine-name rule (`^[a-z][a-z0-9_-]*$`, max 100),
/// as a clear form error on `name`.
fn validate_machine_name(name: &str) -> laravel::Result<String> {
    let name = name.trim();
    let valid = !name.is_empty()
        && name.len() <= 100
        && name.starts_with(|c: char| c.is_ascii_lowercase())
        && name
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '_' | '-'));
    if !valid {
        invalid!(name => "نام باید با حرف کوچک انگلیسی شروع شود و فقط شامل حروف کوچک، عدد، _ یا - باشد.");
    }
    Ok(name.to_string())
}

/// The required Persian label, trimmed (the API rule: 1–255
/// characters after trimming).
fn validate_label(label: &str) -> laravel::Result<String> {
    let label = label.trim();
    if label.is_empty() || label.chars().count() > 255 {
        invalid!(label => "برچسب فارسی لازم است و باید حداکثر ۲۵۵ نویسه باشد.");
    }
    Ok(label.to_string())
}

/// A service refusal as the web answer: a duplicate name, a
/// name reserved by the other name space (#2318: a role named
/// like a permission or vice versa) and a missing referenced
/// permission are clear field errors (the web form of the
/// API's 409 / 422 `VALIDATION_FAILED` / `PERMISSION_NOT_FOUND`), a
/// missing role/permission target is the identical 404, and
/// guard refusals (ceiling, admin reservation, reserved name,
/// permission admin-only, self-edit, last admin) keep the
/// API's 403 with the same Persian message. Nothing partial is
/// applied either way — the service transaction rolled back.
fn map_guard_error(error: laravel::Error) -> laravel::Result<Redirect> {
    if let Some(guard) = error.downcast_ref::<GuardError>() {
        let message = guard.to_string();
        match guard {
            GuardError::Conflict { .. } => invalid!(name => "{message}"),
            GuardError::PermissionNotFound => {
                invalid!(permission_ids => "مجوز انتخاب‌شده یافت نشد.")
            }
            GuardError::Validation { .. } | GuardError::CrossReservedName { .. } => {
                invalid!(name => "{message}")
            }
            GuardError::RoleNotFound => {
                return Err(laravel::abort(404));
            }
            _ => laravel::abort!(403, "{message}"),
        }
    }
    if db::is_unique_violation(&error) {
        invalid!(name => "نامی با این مقدار از قبل وجود دارد.");
    }
    Err(error)
}

#[derive(db::FromRow)]
struct NamedRow {
    id: i64,
    name: String,
    label: Option<String>,
    created_at: Timestamp,
    updated_at: Timestamp,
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

/// Query-string filters of the roles/permissions lists, lenient
/// like the personnel/units/admin-users lists.
#[laravel::query]
#[derive(Serialize)]
pub struct NamedFilters {
    #[validate(max_length(100))]
    pub search: Option<String>,
    #[validate(one_of(["id", "name", "label", "created_at"]))]
    pub sort: Option<String>,
    #[validate(one_of(["asc", "desc"]))]
    pub direction: Option<String>,
    pub per_page: Option<u64>,
}

#[derive(Serialize)]
pub struct AppliedNamedFilters {
    pub search: Option<String>,
    pub sort: String,
    pub direction: String,
    pub per_page: u64,
}

fn applied_named_filters(filters: &NamedFilters) -> AppliedNamedFilters {
    AppliedNamedFilters {
        search: filters.search.clone(),
        sort: filters.sort.clone().unwrap_or_else(|| "id".to_string()),
        direction: if filters.direction.as_deref() == Some("desc") {
            "desc".to_string()
        } else {
            "asc".to_string()
        },
        per_page: match filters.per_page {
            Some(10) | Some(50) => filters.per_page.unwrap(),
            _ => 20,
        },
    }
}

/// One page of a global named table (`roles`/`permissions`),
/// guard `web` only, search over name or label.
async fn named_list_page(table: &str, applied: &AppliedNamedFilters) -> laravel::Result<Paginator<NamedRow>> {
    let mut builder = db::table(table)
        .select([
            col("id"),
            col("name"),
            col("label"),
            col("created_at"),
            col("updated_at"),
        ])
        .filter(col("guard_name").eq(authorization::GUARD));
    if let Some(search) = &applied.search {
        let search = search.trim();
        if !search.is_empty() {
            builder = builder.filter(col("name").contains(search) | col("label").contains(search));
        }
    }
    builder = if applied.direction == "desc" {
        builder.order_by(col(applied.sort.as_str()).desc())
    } else {
        builder.order_by(col(applied.sort.as_str()).asc())
    };
    if applied.sort != "id" {
        builder = builder.order_by(col("id").asc());
    }
    builder.paginate::<NamedRow>(applied.per_page).await
}

// ---------------------------------------------------------------------
// Roles.
// ---------------------------------------------------------------------

#[derive(Serialize)]
pub struct RoleRow {
    pub id: i64,
    pub name: String,
    pub label: String,
    pub permissions: Vec<NamedOption>,
    pub permissions_count: i64,
    pub users_count: i64,
    pub is_reserved: bool,
    pub held_by_current: bool,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

/// Role rows with their permission sets and holder counts, in
/// batch queries (the API DTO's shape, plus the web flags).
async fn role_rows(rows: Vec<NamedRow>, current_user_id: i64) -> laravel::Result<Vec<RoleRow>> {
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
    #[derive(db::FromRow)]
    struct HolderRow {
        role_id: i64,
        model_id: i64,
    }
    let holders: Vec<HolderRow> = db::table("model_has_roles")
        .select([col("role_id"), col("model_id")])
        .filter(col("model_type").eq(authorization::USER_MORPH) & col("role_id").is_in(&role_ids))
        .get()
        .await?;

    Ok(rows
        .into_iter()
        .map(|row| {
            let mut permissions: Vec<NamedOption> = permission_rows
                .iter()
                .filter(|permission| permission.role_id == row.id)
                .map(|permission| {
                    NamedOption {
                        id: permission.id,
                        name: permission.name.clone(),
                        label: permission.label.clone(),
                    }
                    .resolved()
                })
                .collect();
            permissions.sort_by_key(|permission| permission.id);
            RoleRow {
                permissions_count: permissions.len() as i64,
                users_count: holders.iter().filter(|holder| holder.role_id == row.id).count() as i64,
                held_by_current: holders
                    .iter()
                    .any(|holder| holder.role_id == row.id && holder.model_id == current_user_id),
                is_reserved: row.name == user_role_management::ADMIN_ROLE,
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

/// The roles list (`GET /admin/roles`), behind fresh
/// `manage_roles`: Persian label, permission set/count, holder
/// count, search and pagination like the other admin lists.
/// Roles are global — no unit scope narrows this list.
pub async fn roles_index(
    Authenticated(user): Authenticated<User>,
    Query(filters): Query<NamedFilters>,
) -> laravel::Result<Page> {
    require_permissions(&user, &["manage_roles"]).await?;
    let applied = applied_named_filters(&filters);
    let page = named_list_page("roles", &applied).await?;
    let (total, current_page, per_page) = (page.total(), page.current_page(), page.per_page());
    let rows = role_rows(page.into_items(), user.id).await?;
    let roles = Paginator::new(rows, total, per_page, current_page)
        .with_path("/admin/roles")
        .appends(&applied);
    let is_admin = authorization::has_role(&user, "admin").await?;

    Ok(inertia::render(
        "admin/roles/Index",
        props! {
            roles,
            filters => applied,
            is_admin,
            current_user_id => user.id,
        },
    ))
}

/// The create-role form (`GET /admin/roles/create`), behind
/// fresh `manage_roles`.
pub async fn roles_create(Authenticated(user): Authenticated<User>) -> laravel::Result<Page> {
    require_permissions(&user, &["manage_roles"]).await?;
    let permissions = named_options("permissions").await?;
    let is_admin = authorization::has_role(&user, "admin").await?;
    Ok(inertia::render("admin/roles/Create", props! { permissions, is_admin }))
}

/// The create/edit role body: name, Persian label and the
/// complete permission set (full-sync on edit, like the API
/// `PUT /roles/{id}/permissions` plus the rename/relabel).
/// `current_password` is step-up, demanded exactly when the
/// diff adds privilege.
#[laravel::input]
#[validate(authenticated)]
pub struct RoleForm {
    #[validate(required, max_length(100))]
    pub name: String,
    #[validate(required, max_length(255))]
    pub label: String,
    #[serde(default)]
    #[validate(distinct, each(min_value(1)))]
    pub permission_ids: Vec<i64>,
    pub current_password: Option<Password>,
}

/// Create a role (`POST /admin/roles`), fresh `manage_roles`.
/// Step-up exactly when the initial permission set is
/// non-empty (privilege addition); the service judges the
/// ceiling delta, the `admin` reservation and the duplicate
/// name, and writes the one `role.created` audit row.
pub async fn roles_store(
    Authenticated(user): Authenticated<User>,
    form: ValidRequest<RoleForm>,
) -> laravel::Result<Redirect> {
    require_permissions(&user, &["manage_roles"]).await?;
    let name = validate_machine_name(&form.name)?;
    let label = validate_label(&form.label)?;
    let added = !form.permission_ids.is_empty();
    if user_role_management::requires_step_up(StepUpAction::PrivilegeChange { added }) {
        require_step_up(&user, form.current_password.as_ref()).await?;
    }

    let context = api::audit_context(form.request());
    let outcome = user_role_management::create_role(
        &user,
        &context,
        RoleInput {
            name,
            label: Some(label),
            permission_ids: form.permission_ids.clone(),
        },
    )
    .await;
    if let Err(error) = outcome {
        return map_guard_error(error);
    }

    inertia::flash("status", "نقش با موفقیت ایجاد شد.")?;
    Ok(Redirect::to("/admin/roles"))
}

/// The edit-role form (`GET /admin/roles/{id}/edit`), fresh
/// `manage_roles`. A missing or other-guard role is the
/// identical 404; the `admin` role is fully reserved for a
/// non-admin (403 here, as the service refuses the submit) and
/// immutable for everyone, so its form is refused for an admin
/// too rather than offering an edit that cannot land.
pub async fn roles_edit(Params(id): Params<String>, Authenticated(user): Authenticated<User>) -> laravel::Result<Page> {
    require_permissions(&user, &["manage_roles"]).await?;
    let Some(id) = api::parse_user_id(&id) else {
        return Err(laravel::abort(404));
    };
    let Some(row) = named_row("roles", id).await? else {
        return Err(laravel::abort(404));
    };
    if row.name == user_role_management::ADMIN_ROLE {
        laravel::abort!(403, "نقش مدیر کل رزرو شده و ویرایش آن مجاز نیست.");
    }
    let mut rows = role_rows(vec![row], user.id).await?;
    let role = rows.pop().expect("one role in, one row out");
    let permissions = named_options("permissions").await?;
    let is_admin = authorization::has_role(&user, "admin").await?;

    Ok(inertia::render(
        "admin/roles/Edit",
        props! { role, permissions, is_admin },
    ))
}

/// Full-sync edit (`PUT /admin/roles/{id}`), fresh
/// `manage_roles`: name, label and the complete permission
/// set, diffed by the service exactly like the API. Step-up
/// exactly when a permission is added; removal and neutral
/// edits need none. An effective permission change revokes
/// every holder's API tokens in the service transaction; a
/// neutral edit revokes nothing.
pub async fn roles_update(
    Params(id): Params<String>,
    Authenticated(user): Authenticated<User>,
    form: ValidRequest<RoleForm>,
) -> laravel::Result<Redirect> {
    require_permissions(&user, &["manage_roles"]).await?;
    let Some(id) = api::parse_user_id(&id) else {
        return Err(laravel::abort(404));
    };
    if named_row("roles", id).await?.is_none() {
        return Err(laravel::abort(404));
    }
    let name = validate_machine_name(&form.name)?;
    let label = validate_label(&form.label)?;

    let current_ids: Vec<i64> = db::table("role_has_permissions")
        .filter(col("role_id").eq(id))
        .pluck("permission_id")
        .await?;
    let added = form
        .permission_ids
        .iter()
        .any(|permission_id| !current_ids.contains(permission_id));
    if user_role_management::requires_step_up(StepUpAction::PrivilegeChange { added }) {
        require_step_up(&user, form.current_password.as_ref()).await?;
    }

    let context = api::audit_context(form.request());
    let outcome = user_role_management::update_role(
        &user,
        &context,
        id,
        RoleInput {
            name,
            label: Some(label),
            permission_ids: form.permission_ids.clone(),
        },
    )
    .await;
    if let Err(error) = outcome {
        return map_guard_error(error);
    }

    inertia::flash("status", "تغییرات نقش ذخیره شد.")?;
    Ok(Redirect::to("/admin/roles"))
}

/// Delete a role (`DELETE /admin/roles/{id}`), fresh
/// `manage_roles`, confirmed in the UI; no step-up (removing
/// privilege). The service refuses the `admin` role for
/// everyone, a role carrying privilege above a non-admin's
/// ceiling, and a role the actor holds; holders' tokens are
/// revoked and one `role.deleted` row is written, atomically.
pub async fn roles_destroy(
    Params(id): Params<String>,
    Authenticated(user): Authenticated<User>,
    request: Request,
) -> laravel::Result<Redirect> {
    require_permissions(&user, &["manage_roles"]).await?;
    let Some(id) = api::parse_user_id(&id) else {
        return Err(laravel::abort(404));
    };
    if named_row("roles", id).await?.is_none() {
        return Err(laravel::abort(404));
    }
    let context = api::audit_context(&request);
    if let Err(error) = user_role_management::delete_role(&user, &context, id).await {
        return map_guard_error(error);
    }

    inertia::flash("status", "نقش حذف شد.")?;
    Ok(Redirect::to("/admin/roles"))
}

// ---------------------------------------------------------------------
// Permissions.
// ---------------------------------------------------------------------

#[derive(Serialize)]
pub struct PermissionRow {
    pub id: i64,
    pub name: String,
    pub label: String,
    /// Holder roles by name/label; direct holders are a count
    /// only — naming every direct holder would bypass the
    /// scoped user list.
    pub roles: Vec<NamedOption>,
    pub roles_count: i64,
    pub users_count: i64,
    pub is_reserved: bool,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

async fn permission_rows(rows: Vec<NamedRow>) -> laravel::Result<Vec<PermissionRow>> {
    let permission_ids: Vec<i64> = rows.iter().map(|row| row.id).collect();

    #[derive(db::FromRow)]
    struct PermissionRoleRow {
        permission_id: i64,
        id: i64,
        name: String,
        label: Option<String>,
    }
    let role_rows: Vec<PermissionRoleRow> = db::table("role_has_permissions")
        .select([
            col("role_has_permissions.permission_id"),
            col("roles.id"),
            col("roles.name"),
            col("roles.label"),
        ])
        .join("roles", col("roles.id").eq(col("role_has_permissions.role_id")))
        .filter(
            col("role_has_permissions.permission_id").is_in(&permission_ids)
                & col("roles.guard_name").eq(authorization::GUARD),
        )
        .get()
        .await?;
    let direct_permission_ids: Vec<i64> = db::table("model_has_permissions")
        .filter(col("model_type").eq(authorization::USER_MORPH) & col("permission_id").is_in(&permission_ids))
        .pluck("permission_id")
        .await?;

    Ok(rows
        .into_iter()
        .map(|row| {
            let mut roles: Vec<NamedOption> = role_rows
                .iter()
                .filter(|role| role.permission_id == row.id)
                .map(|role| {
                    NamedOption {
                        id: role.id,
                        name: role.name.clone(),
                        label: role.label.clone(),
                    }
                    .resolved()
                })
                .collect();
            roles.sort_by_key(|role| role.id);
            PermissionRow {
                roles_count: roles.len() as i64,
                users_count: direct_permission_ids.iter().filter(|id| **id == row.id).count() as i64,
                is_reserved: user_role_management::RESERVED_PERMISSIONS.contains(&row.name.as_str()),
                label: row.label.clone().unwrap_or_else(|| row.name.clone()),
                id: row.id,
                name: row.name,
                roles,
                created_at: row.created_at,
                updated_at: row.updated_at,
            }
        })
        .collect())
}

/// The permissions list (`GET /admin/permissions`), behind
/// fresh `manage_roles`: Persian label, holder roles and the
/// direct-holder count, search and pagination like the roles
/// list.
pub async fn permissions_index(
    Authenticated(user): Authenticated<User>,
    Query(filters): Query<NamedFilters>,
) -> laravel::Result<Page> {
    require_permissions(&user, &["manage_roles"]).await?;
    let applied = applied_named_filters(&filters);
    let page = named_list_page("permissions", &applied).await?;
    let (total, current_page, per_page) = (page.total(), page.current_page(), page.per_page());
    let rows = permission_rows(page.into_items()).await?;
    let permissions = Paginator::new(rows, total, per_page, current_page)
        .with_path("/admin/permissions")
        .appends(&applied);
    let is_admin = authorization::has_role(&user, "admin").await?;

    Ok(inertia::render(
        "admin/permissions/Index",
        props! {
            permissions,
            filters => applied,
            is_admin,
        },
    ))
}

/// The create-permission form (`GET /admin/permissions/create`):
/// fresh `manage_roles` plus the `admin` role, since creating
/// a permission is admin-only (the service refuses the submit
/// the same way).
pub async fn permissions_create(Authenticated(user): Authenticated<User>) -> laravel::Result<Page> {
    require_permissions(&user, &["manage_roles"]).await?;
    if !authorization::has_role(&user, "admin").await? {
        laravel::abort!(403, "ساخت مجوز فقط برای مدیر کل مجاز است.");
    }
    Ok(inertia::render("admin/permissions/Create", props! {}))
}

/// The create-permission body; `current_password` is step-up,
/// always demanded here (a new permission is a new privilege
/// definition — the web rule of this task; the task-7 API
/// create has no step-up, a recorded surface difference).
#[laravel::input]
#[validate(authenticated)]
pub struct StorePermission {
    #[validate(required, max_length(100))]
    pub name: String,
    #[validate(required, max_length(255))]
    pub label: String,
    pub current_password: Option<Password>,
}

/// Create a permission (`POST /admin/permissions`), fresh
/// `manage_roles`, step-up, then the service's admin-only
/// guard and duplicate-name refusal; one `permission.created`
/// audit row.
pub async fn permissions_store(
    Authenticated(user): Authenticated<User>,
    form: ValidRequest<StorePermission>,
) -> laravel::Result<Redirect> {
    require_permissions(&user, &["manage_roles"]).await?;
    let name = validate_machine_name(&form.name)?;
    let label = validate_label(&form.label)?;
    require_step_up(&user, form.current_password.as_ref()).await?;

    let context = api::audit_context(form.request());
    let outcome = user_role_management::create_permission(
        &user,
        &context,
        PermissionInput {
            name,
            label: Some(label),
        },
    )
    .await;
    if let Err(error) = outcome {
        return map_guard_error(error);
    }

    inertia::flash("status", "مجوز با موفقیت ایجاد شد.")?;
    Ok(Redirect::to("/admin/permissions"))
}

/// The edit-permission form (`GET /admin/permissions/{id}/edit`),
/// fresh `manage_roles` (a label edit needs only that; the
/// name field is offered only to an admin on a non-reserved
/// permission, and the service enforces the same).
pub async fn permissions_edit(
    Params(id): Params<String>,
    Authenticated(user): Authenticated<User>,
) -> laravel::Result<Page> {
    require_permissions(&user, &["manage_roles"]).await?;
    let Some(id) = api::parse_user_id(&id) else {
        return Err(laravel::abort(404));
    };
    let Some(row) = named_row("permissions", id).await? else {
        return Err(laravel::abort(404));
    };
    let mut rows = permission_rows(vec![row]).await?;
    let permission = rows.pop().expect("one permission in, one row out");
    let is_admin = authorization::has_role(&user, "admin").await?;

    Ok(inertia::render(
        "admin/permissions/Edit",
        props! { permission, is_admin },
    ))
}

/// The edit-permission body: name and label, no step-up (a
/// rename adds no privilege; it revokes holders' tokens in
/// the service, a label edit revokes nothing).
#[laravel::input]
#[validate(authenticated)]
pub struct UpdatePermission {
    #[validate(required, max_length(100))]
    pub name: String,
    #[validate(required, max_length(255))]
    pub label: String,
}

/// Edit a permission (`PUT /admin/permissions/{id}`), fresh
/// `manage_roles`; the service judges rename admin-only and
/// the reserved names.
pub async fn permissions_update(
    Params(id): Params<String>,
    Authenticated(user): Authenticated<User>,
    form: ValidRequest<UpdatePermission>,
) -> laravel::Result<Redirect> {
    require_permissions(&user, &["manage_roles"]).await?;
    let Some(id) = api::parse_user_id(&id) else {
        return Err(laravel::abort(404));
    };
    if named_row("permissions", id).await?.is_none() {
        return Err(laravel::abort(404));
    }
    let name = validate_machine_name(&form.name)?;
    let label = validate_label(&form.label)?;

    let context = api::audit_context(form.request());
    let outcome = user_role_management::update_permission(
        &user,
        &context,
        id,
        PermissionInput {
            name,
            label: Some(label),
        },
    )
    .await;
    if let Err(error) = outcome {
        return map_guard_error(error);
    }

    inertia::flash("status", "تغییرات مجوز ذخیره شد.")?;
    Ok(Redirect::to("/admin/permissions"))
}

/// Delete a permission (`DELETE /admin/permissions/{id}`),
/// fresh `manage_roles`, confirmed in the UI; no step-up. The
/// service refuses non-admins and the reserved permissions,
/// revokes affected holders' tokens and writes one
/// `permission.deleted` row, atomically.
pub async fn permissions_destroy(
    Params(id): Params<String>,
    Authenticated(user): Authenticated<User>,
    request: Request,
) -> laravel::Result<Redirect> {
    require_permissions(&user, &["manage_roles"]).await?;
    let Some(id) = api::parse_user_id(&id) else {
        return Err(laravel::abort(404));
    };
    if named_row("permissions", id).await?.is_none() {
        return Err(laravel::abort(404));
    }
    let context = api::audit_context(&request);
    if let Err(error) = user_role_management::delete_permission(&user, &context, id).await {
        return map_guard_error(error);
    }

    inertia::flash("status", "مجوز حذف شد.")?;
    Ok(Redirect::to("/admin/permissions"))
}

// ---------------------------------------------------------------------
// Activity log (read-only).
// ---------------------------------------------------------------------

/// Query-string filters of the web activity log, lenient like
/// the other admin lists (an unparseable value narrows
/// nothing instead of failing the page; the API is the strict
/// surface). `from`/`to` accept a full ISO-8601 instant or a
/// `datetime-local` value, read as UTC.
#[laravel::query]
#[derive(Serialize)]
pub struct ActivityFilters {
    #[validate(max_length(100))]
    pub r#type: Option<String>,
    #[validate(max_length(100))]
    pub subject_type: Option<String>,
    pub subject_id: Option<i64>,
    pub actor_user_id: Option<i64>,
    #[validate(max_length(64))]
    pub from: Option<String>,
    #[validate(max_length(64))]
    pub to: Option<String>,
    pub per_page: Option<u64>,
}

#[derive(Serialize)]
pub struct AppliedActivityFilters {
    #[serde(rename = "type")]
    pub activity_type: Option<String>,
    pub subject_type: Option<String>,
    pub subject_id: Option<i64>,
    pub actor_user_id: Option<i64>,
    pub from: Option<String>,
    pub to: Option<String>,
    pub per_page: u64,
}

/// One log row as the page receives it: the contract DTO
/// plus the Persian type label and, since task 7, the
/// outcome (with its Persian label) and the request id —
/// web-only fields, never part of the API DTO.
#[derive(Serialize)]
pub struct ActivityRow {
    #[serde(flatten)]
    pub entry: ActivityLogEntry,
    pub type_label: String,
    pub outcome: String,
    pub outcome_label: String,
    pub request_id: Option<String>,
}

#[derive(Serialize)]
pub struct TypeOption {
    pub value: String,
    pub label: String,
}

fn parse_instant(raw: &str) -> Option<Timestamp> {
    let raw = raw.trim();
    if let Ok(instant) = raw.parse::<Timestamp>() {
        return Some(instant);
    }
    // `datetime-local`: `YYYY-MM-DDTHH:MM[:SS]`, read as UTC.
    let with_seconds = if raw.len() == 16 {
        format!("{raw}:00Z")
    } else {
        format!("{raw}Z")
    };
    with_seconds.parse::<Timestamp>().ok()
}

/// The activity log (`GET /admin/activity-log`), read-only
/// behind fresh `manage_users` (unchanged in task 7 — not
/// `view_audit`), with the legacy API's exact scope and
/// filters and the admin lists' pagination (20, options
/// 10/20/50). No edit or delete affordance exists. A
/// successful read writes exactly one `audit.read` row
/// before the page is rendered; a guest (302), a 403 or a
/// validation refusal writes none, and a failed
/// `audit.read` write fails closed: the error is reported
/// and the page answers 500 with no entries, never a silent
/// un-audited list.
pub async fn activity_log_index(
    Authenticated(user): Authenticated<User>,
    Query(filters): Query<ActivityFilters>,
    request: Request,
) -> laravel::Result<Page> {
    require_permissions(&user, &["manage_users"]).await?;

    let per_page = match filters.per_page {
        Some(10) | Some(50) => filters.per_page.unwrap(),
        _ => 20,
    };
    let applied = AppliedActivityFilters {
        activity_type: filters.r#type.clone().filter(|value| !value.trim().is_empty()),
        subject_type: filters.subject_type.clone().filter(|value| !value.trim().is_empty()),
        subject_id: filters.subject_id.filter(|id| *id > 0),
        actor_user_id: filters.actor_user_id.filter(|id| *id > 0),
        from: filters.from.clone(),
        to: filters.to.clone(),
        per_page,
    };
    let shared = ActivityLogFilters {
        activity_type: applied.activity_type.clone(),
        subject_type: applied.subject_type.clone(),
        subject_id: applied.subject_id,
        actor_user_id: applied.actor_user_id,
        from: applied.from.as_deref().and_then(parse_instant),
        to: applied.to.as_deref().and_then(parse_instant),
    };

    let page = activity_log::scoped_page(&user, &shared, per_page).await?;
    let (total, current_page) = (page.total(), page.current_page());
    let items = page.into_items();
    let context = api::audit_context(&request);
    if let Err(error) = audit_events::record_read(
        &user,
        AuditReadKind::List,
        None,
        items.len() as u64,
        "web",
        "manage_users",
        context.ip_address,
        context.user_agent,
    )
    .await
    {
        laravel::report(error);
        return Err(laravel::abort(500));
    }
    let rows: Vec<ActivityRow> = items
        .into_iter()
        .map(|entry| ActivityRow {
            type_label: activity_log::activity_type_label(&entry.activity_type).to_string(),
            outcome_label: activity_log::outcome_label(&entry.outcome).to_string(),
            outcome: entry.outcome.clone(),
            request_id: entry.request_id.clone(),
            entry,
        })
        .collect();
    let entries = Paginator::new(rows, total, per_page, current_page)
        .with_path("/admin/activity-log")
        .appends(&applied);

    // Every registered action code is filterable, including
    // `identity.login_failed`, `audit.read`,
    // `user.access_changed` and the not-yet-emitted
    // `record.*` codes (task 7) — derived from the registry
    // so the options cannot drift from the writer.
    let type_options: Vec<TypeOption> = AuditAction::ALL
        .into_iter()
        .map(|action| TypeOption {
            label: action.description().to_string(),
            value: action.as_str().to_string(),
        })
        .collect();

    Ok(inertia::render(
        "admin/activity-log/Index",
        props! {
            entries,
            filters => applied,
            type_options,
        },
    ))
}
