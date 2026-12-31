//! Reading the audit trail (user/role management task 11 of
//! 12) — the one scoped query behind `GET /api/v1/activity-log`
//! and the web `/admin/activity-log`, so the two surfaces cannot
//! diverge on visibility. Writing goes through the single
//! Audit writer (Records + Audit task 5 of 12 migrated the
//! auth listeners and the user/role service onto it, and
//! added the DENIED rows — a denied admin mutation with an
//! in-scope subject appears here like any other entry, while
//! a failed-login row has no actor and no subject and stays
//! invisible to this query); this module only reads, and the
//! trail stays append-only: no update or delete path exists
//! here or in any handler.
//!
//! Visibility is fail-closed on the subject, with no admin
//! shortcut (the task-4 scope rule): an entry about a user
//! (`subject_type = "User"`) is visible only when that user is
//! in the viewer's scope — the person's `u_id` or one of the
//! user's `user_units` memberships inside
//! `accessible_unit_ids`, soft-deleted accounts included (the
//! trail is history). An empty scope therefore sees no
//! user-subject entries at all. Role- and permission-subject
//! entries are about global entities and are visible to the
//! `manage_users` holder the gate already required — the
//! recorded default of the task, since otherwise role auditing
//! would be practically hidden. Subject-less entries (login /
//! logout, which name no subject) are visible only when their
//! actor is in scope, and any other subject type is hidden:
//! an unclassified entry never leaks by default.
//!
//! The DTO is exactly the contract's `ActivityLogEntry`:
//! `old_values` / `new_values` carry ids and role/permission
//! names only, because that is all the writers ever record —
//! no password, token or full national code can appear here.

use std::collections::BTreeMap;

use laravel::db::{self, col};
use laravel::pagination::Paginator;
use laravel::prelude::*;
use laravel::time::Timestamp;
use serde::Serialize;

use crate::models::{Person, Unit, User};
use crate::support::access;

/// The filters both surfaces share — exactly the documented
/// query parameters of `GET /api/v1/activity-log`. The API
/// parses them strictly (422 on an invalid value, never a
/// silent clamp); the web list is lenient like the other admin
/// lists. Either way they only narrow the scoped set.
#[derive(Debug, Default, Clone)]
pub struct ActivityLogFilters {
    pub activity_type: Option<String>,
    pub subject_type: Option<String>,
    pub subject_id: Option<i64>,
    pub actor_user_id: Option<i64>,
    pub from: Option<Timestamp>,
    pub to: Option<Timestamp>,
}

/// One entry as both surfaces receive it — the contract DTO,
/// nothing extra. `actor_name` is the actor person's name
/// (never a national code), `None` when the actor is gone or
/// has no person row.
#[derive(Debug, Serialize)]
pub struct ActivityLogEntry {
    pub id: i64,
    pub actor_user_id: Option<i64>,
    pub actor_name: Option<String>,
    #[serde(rename = "type")]
    pub activity_type: String,
    pub subject_type: Option<String>,
    pub subject_id: Option<i64>,
    pub description: String,
    pub old_values: Option<serde_json::Value>,
    pub new_values: Option<serde_json::Value>,
    pub ip_address: Option<String>,
    pub created_at: Timestamp,
}

/// The Persian label of an audit type, for the web list. An
/// unknown type shows as itself rather than hiding the entry.
pub fn activity_type_label(activity_type: &str) -> &str {
    match activity_type {
        "login" => "ورود به سیستم",
        "identity.login_failed" => "ورود ناموفق",
        "audit.read" => "مشاهده سوابق حسابرسی",
        "logout" => "خروج از سیستم",
        "password_change" => "تغییر رمز عبور",
        "user.created" => "ساخت حساب کاربری",
        "user.updated" => "ویرایش حساب کاربری",
        "user.password_reset" => "بازنشانی رمز عبور کاربر",
        "user.deactivated" => "غیرفعال‌سازی حساب کاربری",
        "user.restored" => "بازیابی حساب کاربری",
        "user.roles_changed" => "تغییر نقش‌های کاربر",
        "user.permissions_changed" => "تغییر مجوزهای مستقیم کاربر",
        "user.units_changed" => "تغییر عضویت واحدی کاربر",
        "user.access_changed" => "ویرایش دسترسی کاربر",
        "user.role_assignment_created" => "انتساب نقش به کاربر",
        "user.role_assignment_ended" => "پایان انتساب نقش کاربر",
        "user.permission_grant_created" => "اعطای مجوز مستقیم به کاربر",
        "user.permission_grant_ended" => "پایان اعطای مجوز مستقیم کاربر",
        "role.created" => "ساخت نقش",
        "role.updated" => "ویرایش نقش",
        "role.deleted" => "حذف نقش",
        "permission.created" => "ساخت مجوز",
        "permission.updated" => "ویرایش مجوز",
        "permission.deleted" => "حذف مجوز",
        other => other,
    }
}

/// The user ids inside the viewer's organizational scope: the
/// person's `u_id` OR a `user_units` membership inside
/// `accessible_unit_ids` — the task-4 rule, soft-deleted
/// accounts included. Empty when the viewer has no scope.
async fn scoped_user_ids(viewer: &User) -> laravel::Result<Vec<i64>> {
    let accessible_ids = access::accessible_unit_ids(viewer).await?;
    if accessible_ids.is_empty() {
        return Ok(Vec::new());
    }
    let mut ids: Vec<i64> = User::query()
        .filter(
            User::person.exists_where(Person::u_id.is_in(accessible_ids.clone()))
                | User::units.exists_where(Unit::id.is_in(accessible_ids)),
        )
        .pluck(User::id)
        .await?;
    ids.sort_unstable();
    ids.dedup();
    Ok(ids)
}

#[derive(db::FromRow)]
struct ActivityLogRow {
    id: i64,
    user_id: Option<i64>,
    activity_type: String,
    subject_type: Option<String>,
    subject_id: Option<i64>,
    description: String,
    old_values: Option<serde_json::Value>,
    new_values: Option<serde_json::Value>,
    ip_address: Option<String>,
    created_at: Timestamp,
}

/// One page of the viewer's visible entries, newest first
/// (`created_at` then `id`, both descending — the documented
/// order). The caller owns the gate (`manage_users`, fresh)
/// and the page size; the paginator reads `page` from the
/// request like every other list.
pub async fn scoped_page(
    viewer: &User,
    filters: &ActivityLogFilters,
    per_page: u64,
) -> laravel::Result<Paginator<ActivityLogEntry>> {
    let scoped_ids = scoped_user_ids(viewer).await?;

    // Fail-closed subject visibility (module docs). `is_in`
    // on an empty scoped set matches nothing.
    let visible = col("subject_type").is_in(["Role", "Permission"])
        | (col("subject_type").eq("User") & col("subject_id").is_in(scoped_ids.clone()))
        | (col("subject_type").is_null() & col("user_id").is_in(scoped_ids));

    let mut builder = db::table("activity_logs")
        .select([
            col("id").alias("id"),
            col("user_id").alias("user_id"),
            col("type").alias("activity_type"),
            col("subject_type").alias("subject_type"),
            col("subject_id").alias("subject_id"),
            col("description").alias("description"),
            col("old_values").alias("old_values"),
            col("new_values").alias("new_values"),
            col("ip_address").alias("ip_address"),
            col("created_at").alias("created_at"),
        ])
        .filter(visible);
    if let Some(activity_type) = &filters.activity_type {
        builder = builder.filter(col("type").eq(activity_type.clone()));
    }
    if let Some(subject_type) = &filters.subject_type {
        builder = builder.filter(col("subject_type").eq(subject_type.clone()));
    }
    if let Some(subject_id) = filters.subject_id {
        builder = builder.filter(col("subject_id").eq(subject_id));
    }
    if let Some(actor_user_id) = filters.actor_user_id {
        builder = builder.filter(col("user_id").eq(actor_user_id));
    }
    if let Some(from) = filters.from {
        builder = builder.filter(col("created_at").ge(from));
    }
    if let Some(to) = filters.to {
        builder = builder.filter(col("created_at").le(to));
    }

    let page = builder
        .order_by(col("created_at").desc())
        .order_by(col("id").desc())
        .paginate::<ActivityLogRow>(per_page)
        .await?
        .with_query_string();
    let (total, current_page) = (page.total(), page.current_page());
    let rows = page.into_items();

    // Actor names in one batch query: user -> person by the
    // shared national code (the code itself never leaves).
    let actor_ids: Vec<i64> = rows.iter().filter_map(|row| row.user_id).collect();
    let actor_names: BTreeMap<i64, String> = if actor_ids.is_empty() {
        BTreeMap::new()
    } else {
        User::query()
            .with(User::person)
            .filter(User::id.is_in(actor_ids))
            .get()
            .await?
            .into_iter()
            .filter_map(|actor| actor.person.try_loaded().map(|person| (actor.id, person.full_name())))
            .collect()
    };

    let entries = rows
        .into_iter()
        .map(|row| ActivityLogEntry {
            actor_name: row.user_id.and_then(|actor_id| actor_names.get(&actor_id).cloned()),
            id: row.id,
            actor_user_id: row.user_id,
            activity_type: row.activity_type,
            subject_type: row.subject_type,
            subject_id: row.subject_id,
            description: row.description,
            old_values: row.old_values,
            new_values: row.new_values,
            ip_address: row.ip_address,
            created_at: row.created_at,
        })
        .collect();

    Ok(Paginator::new(entries, total, per_page, current_page).with_query_string())
}
