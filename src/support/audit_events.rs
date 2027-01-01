//! Reading the general Audit trail (Records + Audit tasks 6
//! and 11 of 12) — the scoped query behind
//! `GET /api/v1/audit-events`, `GET /api/v1/audit-events/{id}`
//! and one record's history `GET /api/v1/records/{id}/history`
//! (contracts: audit-and-event-history v1.3 sections 8, 11
//! and 13, records-and-data-ownership v1.1 sections 8 and 11;
//! `contracts/openapi.yaml` `listAuditEvents` /
//! `getAuditEvent` / `listRecordHistory`). Writing stays with
//! the single Audit writer (`support::audit_writer`); this
//! module only reads, plus recording the read itself
//! (`audit.read`, below). The trail is append-only: no update
//! or delete path exists here or in any handler.
//!
//! Visibility is the write-time snapshot, fail-closed, with
//! no admin shortcut: `global` events (role/permission
//! subjects) are visible to every `view_audit` gate holder,
//! `units` events only when `visibility_unit_ids` intersects
//! the caller's `accessible_unit_ids`, and `hidden` events
//! are never visible through this API. An empty scope
//! therefore sees the global events only.
//!
//! Final-owner reconciliation (upstream h-dashboard
//! #2473/#2474, recorded as an explicit gap — the shared
//! contracts are silent): scope is never resolved from the
//! creation-time snapshot alone. The snapshot is a ceiling,
//! never a widening: a `units` event about a user (or with
//! no subject, where the actor is the owner the snapshot was
//! taken from) is visible only when that user's CURRENT
//! units — the person's `u_id` or a `user_units` membership,
//! soft-deleted accounts included, the same rule the
//! snapshot was taken with — also intersect the caller's
//! accessible units. A subject/actor who is gone or unit-less
//! has no provable current owner and fails closed, and an
//! event whose subject later moved INTO the caller's scope
//! stays invisible because the snapshot never named the
//! caller's units. Role/permission events have no unit owner
//! and stay `global`; unknown subject types are hidden.
//! Record subjects (task 9 of 12) follow the same shape: the
//! write-time snapshot (the record's recording/subject/
//! unit-owner units then) is the ceiling, narrowed by the
//! record's CURRENT unit relations — a record transferred
//! out of the caller's scope takes its earlier events with
//! it, a unit-less or missing record has no provable current
//! unit owner and fails closed, and nothing is ever widened
//! beyond the snapshot.
//!
//! The DTO is exactly the contract's `AuditEvent` (15 keys);
//! the visibility snapshot itself is not exposed. `changes`
//! and `authority_context` are re-masked on read
//! (`audit_writer::mask_changes_for_read` /
//! `mask_authority_for_read`) so no secret, token, password
//! or full national code can leave through this API even on
//! a legacy or directly-inserted row.
//!
//! A successful read is itself audited (audit v1.3 section
//! 8): exactly one `audit.read` row per successful list,
//! detail or record-history read, written through the single
//! writer after the page/event is fetched and before the
//! response is returned, so the read's own row never appears
//! in its own response and writing it cannot recurse. No row
//! is written for a refused read (403 gate, 404, 422) — the
//! handler never reaches the recording step. The list/detail
//! row has no subject, so the writer snapshots it from the
//! reader's own units (`units`, or `hidden` when the reader
//! has none — a global-only reader's reads are still
//! recorded, just not visible through this API). The
//! record-history row (task 11 of 12, the recorded default
//! where the contracts are silent) instead carries the
//! record as its subject, so the writer snapshots it from
//! the record's current recording/subject/unit-owner units
//! (`hidden` for a unit-less record) and it joins that
//! record's history on the NEXT read under the same
//! per-event visibility — counted explicitly, never silently
//! filtered out; its authority is `manage_records`, the gate
//! permission that admitted the history read, which is also
//! how it is told apart from a general (`view_audit`) or
//! legacy (`manage_users`) read. Every row's `changes` carry
//! only the surface (`api` | `web`), the read kind, the
//! returned count and, for a detail read, the event id read
//! — never filter values or returned content. A failed
//! `audit.read` write is fail-closed (the recorded default):
//! the read answers 500 and returns no data, so a sensitive
//! read never succeeds without its trail. The visibility
//! condition is shared with the legacy activity-log query
//! (`support::activity_log`, task 7) and the record-history
//! query below so the surfaces cannot diverge on who sees
//! what.

use std::collections::BTreeMap;

use laravel::db::{self, col};
use laravel::pagination::Paginator;
use laravel::prelude::*;
use laravel::time::Timestamp;
use serde::Serialize;
use serde_json::json;

use crate::models::{Person, Record, Unit, User};
use crate::support::access;
use crate::support::audit_writer::{
    self, AuditAction, AuditActor, AuditEvent, AuditOutcome, AuditSubject, AuthorityContext,
};

/// The filters of `GET /api/v1/audit-events` — exactly the
/// documented query parameters. The handler parses them
/// strictly (422 `AUDIT_FILTER_INVALID` on an invalid value,
/// never a silent fallback); they only narrow the visible
/// set. `from`/`to` bound `occurred_at`, inclusive.
#[derive(Debug, Default, Clone)]
pub struct AuditEventFilters {
    pub actor_user_id: Option<i64>,
    pub actor_type: Option<String>,
    pub action: Option<String>,
    pub subject_type: Option<String>,
    pub subject_id: Option<i64>,
    pub outcome: Option<String>,
    pub request_id: Option<String>,
    pub from: Option<Timestamp>,
    pub to: Option<Timestamp>,
}

/// One audit event as the API returns it — the contract DTO,
/// exactly these keys. `actor_name` is the actor person's
/// name (never a national code), `None` for a system/service
/// actor or when the actor is gone or has no person row.
#[derive(Debug, Serialize)]
pub struct AuditEventDto {
    pub id: i64,
    pub occurred_at: Timestamp,
    pub recorded_at: Timestamp,
    pub actor_type: String,
    pub actor_user_id: Option<i64>,
    pub actor_name: Option<String>,
    pub action: String,
    pub subject_type: Option<String>,
    pub subject_id: Option<i64>,
    pub outcome: String,
    pub request_id: Option<String>,
    pub description: String,
    pub changes: serde_json::Value,
    pub authority_context: Option<serde_json::Value>,
    pub ip_address: Option<String>,
}

#[derive(db::FromRow)]
struct AuditEventRow {
    id: i64,
    occurred_at: Timestamp,
    recorded_at: Timestamp,
    actor_type: String,
    user_id: Option<i64>,
    activity_type: String,
    subject_type: Option<String>,
    subject_id: Option<i64>,
    outcome: String,
    request_id: Option<String>,
    description: String,
    changes: serde_json::Value,
    authority_context: Option<serde_json::Value>,
    ip_address: Option<String>,
}

/// The user ids whose CURRENT units intersect the viewer's
/// accessible units: the person's `u_id` OR a `user_units`
/// membership inside `accessible_ids`, soft-deleted accounts
/// included — the final-owner half of the visibility rule
/// (module docs). Empty when the viewer has no scope.
async fn current_scoped_user_ids(accessible_ids: &[i64]) -> laravel::Result<Vec<i64>> {
    if accessible_ids.is_empty() {
        return Ok(Vec::new());
    }
    let mut ids: Vec<i64> = User::query()
        .filter(
            User::person.exists_where(Person::u_id.is_in(accessible_ids.to_vec()))
                | User::units.exists_where(Unit::id.is_in(accessible_ids.to_vec())),
        )
        .pluck(User::id)
        .await?;
    ids.sort_unstable();
    ids.dedup();
    Ok(ids)
}

/// The record ids whose CURRENT unit relations (recording
/// unit, subject unit or unit owner — plan gap 12) intersect
/// the viewer's accessible units: the final-owner half for a
/// `Record` subject (task 9 of 12). A unit-less record is in
/// no one's set, exactly like a unit-less user.
async fn current_scoped_record_ids(accessible_ids: &[i64]) -> laravel::Result<Vec<i64>> {
    if accessible_ids.is_empty() {
        return Ok(Vec::new());
    }
    let mut ids: Vec<i64> = Record::query()
        .filter(
            Record::recording_unit_id.is_in(accessible_ids.to_vec())
                | Record::subject_unit_id.is_in(accessible_ids.to_vec())
                | (Record::owner_type.eq(Record::OWNER_UNIT) & Record::owner_id.is_in(accessible_ids.to_vec())),
        )
        .pluck(Record::id)
        .await?;
    ids.sort_unstable();
    ids.dedup();
    Ok(ids)
}

/// The visibility condition (module docs): the snapshot is
/// the ceiling and the current/final owner must also be in
/// scope for a unit-scoped event; `hidden` and unknown
/// subjects never match. `is_in` / `db::any` on an empty set
/// match nothing, so an empty scope sees `global` only.
pub(crate) async fn visibility_condition(viewer: &User) -> laravel::Result<db::Condition> {
    let accessible_ids = access::accessible_unit_ids(viewer).await?;
    let current_user_ids = current_scoped_user_ids(&accessible_ids).await?;
    let current_record_ids = current_scoped_record_ids(&accessible_ids).await?;

    // Snapshot half: `visibility_unit_ids` intersects the
    // accessible units (one `json_contains` per unit).
    let snapshot_intersects = db::any(
        accessible_ids
            .iter()
            .map(|unit_id| col("visibility_unit_ids").json_contains(*unit_id)),
    );
    // Final-owner half for a `units` event: a user subject
    // (or the actor of a subject-less event) currently in
    // scope, or a record subject whose current unit relations
    // are in scope (task 9 of 12); role/permission subjects
    // have no unit owner.
    let current_owner_in_scope = (col("subject_type").eq("User") & col("subject_id").is_in(current_user_ids.clone()))
        | (col("subject_type").is_null() & col("user_id").is_in(current_user_ids))
        | (col("subject_type").eq("Record") & col("subject_id").is_in(current_record_ids))
        | col("subject_type").is_in(["Role", "Permission"]);

    Ok(
        (col("visibility").eq("global") & col("subject_type").is_in(["Role", "Permission"]))
            | (col("visibility").eq("units") & snapshot_intersects & current_owner_in_scope),
    )
}

fn select_columns() -> [db::Selection; 14] {
    [
        col("id").alias("id"),
        col("occurred_at").alias("occurred_at"),
        col("recorded_at").alias("recorded_at"),
        col("actor_type").alias("actor_type"),
        col("user_id").alias("user_id"),
        col("type").alias("activity_type"),
        col("subject_type").alias("subject_type"),
        col("subject_id").alias("subject_id"),
        col("outcome").alias("outcome"),
        col("request_id").alias("request_id"),
        col("description").alias("description"),
        col("changes").alias("changes"),
        col("authority_context").alias("authority_context"),
        col("ip_address").alias("ip_address"),
    ]
}

/// Rows to DTOs, with actor names in one batch query (user ->
/// person by the shared national code; the code itself never
/// leaves) and `changes`/`authority_context` re-masked.
async fn dtos(rows: Vec<AuditEventRow>) -> laravel::Result<Vec<AuditEventDto>> {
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

    Ok(rows
        .into_iter()
        .map(|row| AuditEventDto {
            actor_name: row.user_id.and_then(|actor_id| actor_names.get(&actor_id).cloned()),
            id: row.id,
            occurred_at: row.occurred_at,
            recorded_at: row.recorded_at,
            actor_type: row.actor_type,
            actor_user_id: row.user_id,
            action: row.activity_type,
            subject_type: row.subject_type,
            subject_id: row.subject_id,
            outcome: row.outcome,
            request_id: row.request_id,
            description: row.description,
            changes: audit_writer::mask_changes_for_read(&row.changes),
            authority_context: audit_writer::mask_authority_for_read(row.authority_context.as_ref()),
            ip_address: row.ip_address,
        })
        .collect())
}

/// One page of the viewer's visible events, newest first
/// (`occurred_at` then `id`, both descending — the documented
/// order). The caller owns the gate (`view_audit` fresh +
/// `audit:read`) and the page size; the paginator reads
/// `page` from the request like every other list.
pub async fn scoped_page(
    viewer: &User,
    filters: &AuditEventFilters,
    per_page: u64,
) -> laravel::Result<Paginator<AuditEventDto>> {
    let mut builder = db::table("activity_logs")
        .select(select_columns())
        .filter(visibility_condition(viewer).await?);
    if let Some(actor_user_id) = filters.actor_user_id {
        builder = builder.filter(col("user_id").eq(actor_user_id));
    }
    if let Some(actor_type) = &filters.actor_type {
        builder = builder.filter(col("actor_type").eq(actor_type.clone()));
    }
    if let Some(action) = &filters.action {
        builder = builder.filter(col("type").eq(action.clone()));
    }
    if let Some(subject_type) = &filters.subject_type {
        builder = builder.filter(col("subject_type").eq(subject_type.clone()));
    }
    if let Some(subject_id) = filters.subject_id {
        builder = builder.filter(col("subject_id").eq(subject_id));
    }
    if let Some(outcome) = &filters.outcome {
        builder = builder.filter(col("outcome").eq(outcome.clone()));
    }
    if let Some(request_id) = &filters.request_id {
        builder = builder.filter(col("request_id").eq(request_id.clone()));
    }
    if let Some(from) = filters.from {
        builder = builder.filter(col("occurred_at").ge(from));
    }
    if let Some(to) = filters.to {
        builder = builder.filter(col("occurred_at").le(to));
    }

    let page = builder
        .order_by(col("occurred_at").desc())
        .order_by(col("id").desc())
        .paginate::<AuditEventRow>(per_page)
        .await?
        .with_query_string();
    let (total, current_page) = (page.total(), page.current_page());
    let events = dtos(page.into_items()).await?;

    Ok(Paginator::new(events, total, per_page, current_page).with_query_string())
}

/// One visible event by id, or `None` — missing and outside
/// the viewer's visibility scope are the same `None`, so the
/// handler answers the identical 404 either way.
pub async fn scoped_one(viewer: &User, id: i64) -> laravel::Result<Option<AuditEventDto>> {
    let rows: Vec<AuditEventRow> = db::table("activity_logs")
        .select(select_columns())
        .filter(col("id").eq(id))
        .filter(visibility_condition(viewer).await?)
        .get()
        .await?;
    Ok(dtos(rows).await?.into_iter().next())
}

/// One page of one record's history, newest first
/// (`occurred_at` then `id`, both descending — the documented
/// order of `listRecordHistory`): exactly the audit events
/// whose subject is this record, narrowed by the same
/// per-event visibility as the general audit read (module
/// docs) — the write-time snapshot is the ceiling, the
/// record's current (final) unit relations must still be in
/// the caller's scope, `hidden` events (a unit-less record's
/// events included) are never returned and never counted in
/// `total`, and nothing is widened beyond the snapshot. The
/// ownership/assignment history tables are NOT merged in:
/// the audit trail is the one source, and the two sources
/// are proven consistent by test instead (AUD-04). The
/// caller owns the gate (`records:read` + fresh
/// `manage_records`), the record-scope check (the identical
/// `404 RECORD_NOT_FOUND` out of scope) and the page size;
/// the paginator reads `page` from the request like every
/// other list. A record in scope with no visible event is
/// an empty page, never an error.
pub async fn record_history_page(
    viewer: &User,
    record_id: i64,
    per_page: u64,
) -> laravel::Result<Paginator<AuditEventDto>> {
    let page = db::table("activity_logs")
        .select(select_columns())
        .filter(col("subject_type").eq("Record"))
        .filter(col("subject_id").eq(record_id))
        .filter(visibility_condition(viewer).await?)
        .order_by(col("occurred_at").desc())
        .order_by(col("id").desc())
        .paginate::<AuditEventRow>(per_page)
        .await?
        .with_query_string();
    let (total, current_page) = (page.total(), page.current_page());
    let events = dtos(page.into_items()).await?;

    Ok(Paginator::new(events, total, per_page, current_page).with_query_string())
}

/// Which successful read is being recorded.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AuditReadKind {
    List,
    Detail,
    /// One record's history (task 11 of 12); the row carries
    /// the record as its subject (module docs).
    History,
}

impl AuditReadKind {
    const fn as_str(self) -> &'static str {
        match self {
            Self::List => "list",
            Self::Detail => "detail",
            Self::History => "history",
        }
    }
}

/// Record one successful audit read as exactly one
/// `audit.read` row through the single writer (module docs).
/// Fail-closed: any writer error propagates and the handler
/// returns no data. `event_id` is the event read on a detail
/// read, `None` on a list read; `result_count` is how many
/// events the response carries. `surface` is `api` or `web`
/// and `authority_permission` the gate permission that
/// admitted the read (`view_audit` for the general API,
/// `manage_users` for the legacy API / web list, task 7).
/// The row has no subject, so the writer snapshots it from
/// the reader's own units.
#[allow(clippy::too_many_arguments)]
pub async fn record_read(
    viewer: &User,
    kind: AuditReadKind,
    event_id: Option<i64>,
    result_count: u64,
    surface: &'static str,
    authority_permission: &'static str,
    ip_address: Option<String>,
    user_agent: Option<String>,
) -> laravel::Result<()> {
    write_read(
        viewer,
        kind,
        None,
        event_id,
        result_count,
        surface,
        authority_permission,
        ip_address,
        user_agent,
    )
    .await
}

/// Record one successful record-history read as exactly one
/// `audit.read` row through the single writer (module docs,
/// task 11 of 12): the record is the subject, so the writer
/// snapshots the row from the record's current unit
/// relations and it appears in that record's history on the
/// next read under the same per-event visibility; the
/// authority is `manage_records`, the gate permission that
/// admitted the read. Fail-closed like [`record_read`].
pub async fn record_history_read(
    viewer: &User,
    record_id: i64,
    result_count: u64,
    ip_address: Option<String>,
    user_agent: Option<String>,
) -> laravel::Result<()> {
    write_read(
        viewer,
        AuditReadKind::History,
        Some(AuditSubject::Record(record_id)),
        None,
        result_count,
        "api",
        "manage_records",
        ip_address,
        user_agent,
    )
    .await
}

/// The one `audit.read` write behind [`record_read`] and
/// [`record_history_read`], so the surfaces cannot diverge
/// on the row's shape.
#[allow(clippy::too_many_arguments)]
async fn write_read(
    viewer: &User,
    kind: AuditReadKind,
    subject: Option<AuditSubject>,
    event_id: Option<i64>,
    result_count: u64,
    surface: &'static str,
    authority_permission: &'static str,
    ip_address: Option<String>,
    user_agent: Option<String>,
) -> laravel::Result<()> {
    let authority = match AuthorityContext::permission(authority_permission) {
        Ok(authority) => authority,
        Err(error) => return Err(laravel::Error::new(500, error)),
    };
    let mut new_values = json!({
        "surface": surface,
        "read_kind": kind.as_str(),
        "result_count": result_count,
    });
    if let Some(event_id) = event_id {
        new_values["audit_event_id"] = json!(event_id);
    }
    let mut event = AuditEvent::new(
        AuditActor::authenticated(viewer).with_authority(authority),
        AuditAction::AuditRead,
        AuditOutcome::Success,
    )
    .changes(json!({}), new_values)
    .request_metadata(ip_address, user_agent);
    if let Some(subject) = subject {
        event = event.subject(subject);
    }
    // Boxed like the user/role service's audit write: the
    // writer future is large and this runs inside a handler.
    Box::pin(audit_writer::write(event)).await?;
    Ok(())
}
