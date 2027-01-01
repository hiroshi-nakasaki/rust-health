//! Reading the audit trail on the legacy surfaces — the one
//! scoped query behind `GET /api/v1/activity-log` and the web
//! `/admin/activity-log`, so the two surfaces cannot diverge
//! on visibility. Writing goes through the single Audit
//! writer (`support::audit_writer`); this module only reads,
//! and the trail stays append-only: no update or delete path
//! exists here or in any handler (the database trigger from
//! task 2 is the last line).
//!
//! Records + Audit task 7 of 12 reconciled this query with
//! the Audit store: it now applies exactly the task-6
//! visibility condition (`support::audit_events`, shared, not
//! copied) — the write-time snapshot is a ceiling and the
//! current/final owner must still be in scope (upstream
//! h-dashboard #2473/#2474; the shared contracts are silent,
//! recorded as an explicit gap), `global` role/permission
//! events are visible to every gate holder, `hidden` and
//! unknown-subject events are never visible, `Record`
//! subjects follow the shared snapshot-ceiling + current-
//! unit-relations rule (task 9 of 12), there is no admin
//! shortcut, and an empty unit scope sees no unit-scoped
//! entries (the global role/permission entries only, exactly
//! like task 6 and like this query before). The legacy gate
//! is unchanged by design: `manage_users` + `users:read` on
//! the API, `manage_users` on the web — it is NOT widened or
//! narrowed to `view_audit`/`audit:read`, which stay the
//! general audit-events surface.
//!
//! Recorded conflict and chosen default: before this task
//! the legacy query judged visibility from the subject's
//! CURRENT units alone, so it demonstrably showed classes of
//! rows the reconciled rule hides — rows stored with
//! `visibility = 'hidden'` whose subject/actor is currently
//! in scope (the interim rows written between tasks 2 and 5
//! under the DB default, and any directly-inserted row), and
//! rows whose subject moved INTO the viewer's scope after
//! the event (snapshot never named the viewer's units). The
//! chosen default is fail-closed: those rows no longer
//! appear on the legacy/web surfaces either, matching the
//! general audit API; nothing is widened, and a subject or
//! actor who moved away, is gone or is unit-less has no
//! provable final owner and stays hidden. This narrowing is
//! deliberate and recorded here, in the README and in
//! AGENTS.md rather than silent.
//!
//! The DTO is exactly the contract's `ActivityLogEntry`
//! (unchanged keys); `outcome` and `request_id` ride along
//! `#[serde(skip)]` for the web list only and never enter
//! the API body. `old_values` / `new_values` are re-masked
//! on read (`audit_writer::mask_values_for_read`) so no
//! secret, token, password or full national code can leave
//! even on a legacy or directly-inserted row.

use std::collections::BTreeMap;

use laravel::db::{self, col};
use laravel::pagination::Paginator;
use laravel::time::Timestamp;
use serde::Serialize;

use crate::models::User;
use crate::support::audit_events;
use crate::support::audit_writer::{self, AuditAction};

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
    /// Web list only (task 7): never serialized into the API
    /// DTO, whose keys are the contract's exactly.
    #[serde(skip)]
    pub outcome: String,
    /// Web list only (task 7), like `outcome`.
    #[serde(skip)]
    pub request_id: Option<String>,
}

/// The Persian label of an audit type, for the web list —
/// the registry's own description, so every registered code
/// (including `identity.login_failed`, `audit.read`,
/// `user.access_changed` and the not-yet-emitted `record.*`
/// codes) is labelled and a future code cannot drift. An
/// unknown type shows as itself rather than hiding the entry.
pub fn activity_type_label(activity_type: &str) -> &str {
    match AuditAction::from_code(activity_type) {
        Ok(action) => action.description(),
        Err(_) => activity_type,
    }
}

/// The Persian label of an outcome, for the web list. An
/// unknown outcome shows as itself.
pub fn outcome_label(outcome: &str) -> &str {
    match outcome {
        "SUCCESS" => "موفق",
        "DENIED" => "رد شده",
        "FAILURE" => "ناموفق",
        other => other,
    }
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
    outcome: String,
    request_id: Option<String>,
}

/// One page of the viewer's visible entries, newest first
/// (`created_at` then `id`, both descending — the documented
/// legacy order, unchanged). The caller owns the gate
/// (`manage_users`, fresh) and the page size; the paginator
/// reads `page` from the request like every other list.
pub async fn scoped_page(
    viewer: &User,
    filters: &ActivityLogFilters,
    per_page: u64,
) -> laravel::Result<Paginator<ActivityLogEntry>> {
    // The shared task-6 visibility condition (module docs):
    // snapshot ceiling + current/final owner, fail-closed.
    let visible = audit_events::visibility_condition(viewer).await?;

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
            col("outcome").alias("outcome"),
            col("request_id").alias("request_id"),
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
            old_values: audit_writer::mask_values_for_read(row.old_values.as_ref()),
            new_values: audit_writer::mask_values_for_read(row.new_values.as_ref()),
            ip_address: row.ip_address,
            created_at: row.created_at,
            outcome: row.outcome,
            request_id: row.request_id,
        })
        .collect();

    Ok(Paginator::new(entries, total, per_page, current_page).with_query_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_registered_action_has_a_persian_label() {
        // Task 7 of 12: the web list labels every registry
        // code, including the ones not emitted yet.
        for action in AuditAction::ALL {
            assert_eq!(activity_type_label(action.as_str()), action.description());
            assert_ne!(activity_type_label(action.as_str()), action.as_str());
        }
        for code in [
            "identity.login_failed",
            "audit.read",
            "user.access_changed",
            "record.created",
            "record.updated",
            "record.archived",
            "record.restored",
            "record.ownership_transferred",
            "record.assigned",
        ] {
            assert_ne!(activity_type_label(code), code, "{code} is labelled");
        }
        assert_eq!(activity_type_label("unit.updated"), "unit.updated");
    }

    #[test]
    fn outcome_labels_cover_the_typed_outcomes() {
        assert_eq!(outcome_label("SUCCESS"), "موفق");
        assert_eq!(outcome_label("DENIED"), "رد شده");
        assert_eq!(outcome_label("FAILURE"), "ناموفق");
        assert_eq!(outcome_label("OTHER"), "OTHER");
    }
}
