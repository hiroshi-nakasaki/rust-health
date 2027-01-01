//! The records endpoints (Records + Audit tasks 9-11 of 12):
//! `POST /api/v1/records`, `GET /api/v1/records`,
//! `GET /api/v1/records/{id}`, the five writes
//! `PATCH /api/v1/records/{id}`,
//! `POST /api/v1/records/{id}/archive|restore|
//! transfer-ownership|assign` and the record history
//! `GET /api/v1/records/{id}/history`, exactly per
//! `contracts/openapi.yaml` (`createRecord`, `listRecords`,
//! `getRecord`, `updateRecord`, `archiveRecord`,
//! `restoreRecord`, `transferRecordOwnership`, `assignRecord`,
//! `listRecordHistory`; records-and-data-ownership v1.1,
//! audit v1.3). History (task 11) is the last PLANNED
//! operation: PLANNED drops 9 -> 6 -> 1 -> 0.
//!
//! Gates are the contract's, mounted in `src/routes/api.rs`
//! inside the auth -> rate limit -> must-change order: reads
//! need `records:read` + fresh `manage_records`, creation and
//! the writes `records:write` + `manage_records`, and
//! ownership transfer the dual gate `records:write` +
//! `records:transfer` with `manage_records` +
//! `transfer_record_ownership` together — attenuation-only and
//! fail-closed without a current token (`acting_as` included).
//! The write permission is also re-checked fresh inside the
//! locked transaction, so a revocation landing between the
//! gate middleware and the commit still refuses.
//!
//! Visibility (plan gap 12, the spec over the task defaults):
//! a record is visible when its recording unit, subject unit
//! or unit owner is inside the caller's `accessible_unit_ids`,
//! or when it is completely unit-less (no recording unit, no
//! subject unit, a personal owner) and the caller is that
//! owner, its creator or its assignee. Assignee/creator status
//! alone never opens a unit record outside scope — after a
//! transfer out of scope the former creator/assignee sees the
//! identical `404 RECORD_NOT_FOUND` as a missing record — and
//! there is no admin shortcut. Archived records leave the
//! default list (`status=active`) but stay showable.
//!
//! Creation: the creator comes only from the authenticated
//! account (any client-supplied creator/version/status/
//! archived field is an unknown field, 422 naming it); the
//! owner defaults to the creator personally and
//! `owner_type`/`owner_id` are given together or not at all;
//! recording/subject units are never defaulted. A referenced
//! unit (owner, recording or subject) outside the accessible
//! units — or not existing, identically — is
//! `403 RELATED_UNIT_OUT_OF_SCOPE`; a unit-less record owned
//! by someone other than the creator needs a recording or
//! subject unit, else `422 RECORD_SCOPE_REQUIRED` naming
//! `scope`; a personal owner or assignee must be an existing
//! active account (`deleted_at IS NULL`), else 422. The record,
//! its initial ownership-history row, its initial
//! assignment-history row (only when an assignee is given),
//! exactly one `record.created` audit event through the single
//! writer, and the idempotency record commit in ONE
//! transaction, fail-closed: any failure rolls all of it back.
//! `Idempotency-Key` behaves like `POST /users`: optional,
//! 8-128 characters, kept 24 hours per (user, route, key);
//! same key and body replays the stored 201 (with its `ETag`),
//! a different body is `409 CONFLICT`, and only the canonical
//! body's SHA-256 hash is stored, never the raw body. The
//! record list/show reads write no audit event (the spec
//! asks for none there); the history read does (below).
//!
//! Writes (task 10): every operation judges visibility on the
//! fresh row locked `FOR UPDATE` inside its transaction
//! (current/final owner governs, never the creation snapshot),
//! so a concurrent transfer/archive cannot be bypassed with a
//! stale scope. PATCH edits `title`/`description` only, behind
//! the required version `If-Match` (missing/malformed 422
//! naming `if_match`, stale 409 `RECORD_VERSION_CONFLICT`);
//! archive/restore take no body; transfer requires a `reason`
//! and assign an explicit `assignee_user_id` (null unassigns).
//! A no-op (unchanged patch, already-archived archive,
//! already-active restore, same-owner transfer, same-assignee
//! assign) is a 200 success with version, `updated_by_user_id`,
//! history and audit all untouched; PATCH/transfer/assign on
//! an archived record refuse 409 `RECORD_ARCHIVED` even when
//! they would be no-ops. Every effective mutation increments
//! `version` by exactly one, sets `updated_by_user_id` to the
//! actor (migration `000016`), writes its history row where
//! the operation has one (ownership/assignment) and exactly
//! one audit event through the single writer — record row
//! first, so the writer's visibility snapshot carries the
//! final state — all in the one transaction, fail-closed.
//! Audit `changes` carry envelope ids/status/version and
//! presence/changed booleans only, never title, description
//! or reason content, a secret, or a national code.
//!
//! History (task 11): `GET /api/v1/records/{id}/history`
//! answers the audit events whose subject is the record —
//! the one source, never merged with the ownership/
//! assignment history tables — newest first in the one v1
//! pagination shape, behind the read gate (`records:read` +
//! fresh `manage_records`, no separate `view_audit`). The
//! record's own visibility is judged first (out of scope,
//! missing and non-numeric ids are the identical
//! `404 RECORD_NOT_FOUND`, no event leaks), then each event
//! must pass the general audit visibility on its own: the
//! write-time snapshot is the ceiling, the record's current
//! (final) unit relations govern, `hidden` events are
//! invisible and uncounted in `total`, and there is no admin
//! shortcut — so a unit-less record its owner can see still
//! answers an empty page, because its events snapshot
//! `hidden` (the audit trail has no personal-visibility
//! dimension; recorded, fail-closed). Archiving never breaks
//! the history. Exactly one `audit.read` row (subject: the
//! record, authority `manage_records`, `read_kind: history`)
//! is written per successful read before answering, so it
//! joins the history on the next read and is counted there
//! explicitly; a refused read (403/404/422) writes none, and
//! a failed write answers 500 `SERVER_ERROR` with no data,
//! like the general audit read. No update or delete route
//! exists for the history or the audit trail.

use std::collections::BTreeMap;

use laravel::auth::Authenticated;
use laravel::db::{self, col, values};
use laravel::model::create;
use laravel::prelude::*;
use laravel::time::{Timestamp, ToSpan};
use serde_json::json;
use sha2::{Digest, Sha256};

use crate::http::handlers::api::{
    audit_context, canonical_json, field_errors, find_idempotency_key, json_object_body, positive_id, push_invalid,
    query_params,
};
use crate::models::{IdempotencyKey, Record, RecordAssignmentHistory, RecordOwnershipHistory, User};
use crate::support::api_error::{ApiError, ApiErrorCode};
use crate::support::audit_events;
use crate::support::audit_writer::{
    self, AuditAction, AuditActor, AuditEvent, AuditOutcome, AuditSubject, AuthorityContext,
};
use crate::support::{access, authorization};

/// One record as the v1 API returns it — an explicit DTO,
/// exactly the contract's 17 keys, never the model serialized
/// directly. `updated_by_user_id` is the last editor
/// (migration `000016`, task 10): the actor of the last
/// effective mutation, null until the first one.
/// `archived_by_user_id` maps the `archived_by` column. No
/// national code, secret or token ever appears here.
#[derive(serde::Serialize)]
pub struct ApiRecord {
    pub id: i64,
    #[serde(rename = "type")]
    pub record_type: String,
    pub title: String,
    pub description: Option<String>,
    pub status: String,
    pub version: i64,
    pub creator_user_id: i64,
    pub owner_type: String,
    pub owner_id: i64,
    pub recording_unit_id: Option<i64>,
    pub subject_unit_id: Option<i64>,
    pub assignee_user_id: Option<i64>,
    pub updated_by_user_id: Option<i64>,
    pub archived_at: Option<Timestamp>,
    pub archived_by_user_id: Option<i64>,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

impl From<Record> for ApiRecord {
    fn from(record: Record) -> Self {
        Self {
            id: record.id,
            record_type: record.record_type,
            title: record.title,
            description: record.description,
            status: record.status,
            version: record.version,
            creator_user_id: record.creator_user_id,
            owner_type: record.owner_type,
            owner_id: record.owner_id,
            recording_unit_id: record.recording_unit_id,
            subject_unit_id: record.subject_unit_id,
            assignee_user_id: record.assignee_user_id,
            updated_by_user_id: record.updated_by_user_id,
            archived_at: record.archived_at,
            archived_by_user_id: record.archived_by,
            created_at: record.created_at,
            updated_at: record.updated_at,
        }
    }
}

/// The record `ETag`: the quoted `version`, for the edit
/// operation's `If-Match` precondition (plan gap 11).
fn record_etag(version: i64) -> String {
    format!("\"{version}\"")
}

/// The visibility condition (module docs, plan gap 12) as one
/// query condition, shared by list and show so the two cannot
/// diverge. `is_in` on an empty accessible set matches
/// nothing, so an empty unit scope sees only its unit-less
/// personal/creator/assignee records — never everything.
fn visibility_condition(user_id: i64, accessible_ids: &[i64]) -> db::Condition {
    let unit_scoped = Record::recording_unit_id.is_in(accessible_ids.to_vec())
        | Record::subject_unit_id.is_in(accessible_ids.to_vec())
        | (Record::owner_type.eq(Record::OWNER_UNIT) & Record::owner_id.is_in(accessible_ids.to_vec()));
    let unit_less_personal = Record::recording_unit_id.is_null()
        & Record::subject_unit_id.is_null()
        & Record::owner_type.eq(Record::OWNER_USER)
        & (Record::owner_id.eq(user_id) | Record::creator_user_id.eq(user_id) | Record::assignee_user_id.eq(user_id));
    unit_scoped | unit_less_personal
}

/// The same visibility rule judged on one already-loaded row —
/// the write operations lock the record `FOR UPDATE` first and
/// judge scope on that fresh state (current/final owner
/// governs, never a creation snapshot), so this must stay the
/// exact twin of [`visibility_condition`].
fn record_visible(record: &Record, user_id: i64, accessible_ids: &[i64]) -> bool {
    let unit_scoped = record
        .recording_unit_id
        .is_some_and(|unit_id| accessible_ids.contains(&unit_id))
        || record
            .subject_unit_id
            .is_some_and(|unit_id| accessible_ids.contains(&unit_id))
        || (record.owner_type == Record::OWNER_UNIT && accessible_ids.contains(&record.owner_id));
    let unit_less_personal = record.recording_unit_id.is_none()
        && record.subject_unit_id.is_none()
        && record.owner_type == Record::OWNER_USER
        && (record.owner_id == user_id
            || record.creator_user_id == user_id
            || record.assignee_user_id == Some(user_id));
    unit_scoped || unit_less_personal
}

/// The audit `changes` envelope of one record state (task 10):
/// ids, status and version plus free-text presence booleans —
/// never title/description content, a secret, or a national
/// code. The writer's allowlist admits exactly these fields.
fn record_envelope(record: &Record) -> serde_json::Value {
    json!({
        "status": record.status,
        "version": record.version,
        "owner_type": record.owner_type,
        "owner_id": record.owner_id,
        "creator_user_id": record.creator_user_id,
        "recording_unit_id": record.recording_unit_id,
        "subject_unit_id": record.subject_unit_id,
        "assignee_user_id": record.assignee_user_id,
        "updated_by_user_id": record.updated_by_user_id,
        "archived_by_user_id": record.archived_by,
        "title_present": true,
        "description_present": record.description.is_some(),
    })
}

// ---------------------------------------------------------------------
// List.
// ---------------------------------------------------------------------

/// The documented query parameters of `GET /api/v1/records`.
const RECORD_LIST_PARAMS: [&str; 13] = [
    "search",
    "type",
    "status",
    "recording_unit_id",
    "subject_unit_id",
    "owner_type",
    "owner_id",
    "assignee_user_id",
    "creator_user_id",
    "sort",
    "direction",
    "page",
    "per_page",
];

const RECORD_SORTS: [&str; 4] = ["id", "created_at", "updated_at", "title"];

/// The validated query of `GET /api/v1/records`. Parsing is
/// strict: an invalid page/per_page, filter, sort or direction
/// is a 422 naming the field, never a silent clamp or
/// fallback; an unknown or duplicated parameter is likewise a
/// 422 naming it (the audit-list strictness pattern, so a typo
/// cannot silently widen the search).
struct RecordsQuery {
    search: Option<String>,
    record_type: Option<String>,
    status: String,
    recording_unit_id: Option<i64>,
    subject_unit_id: Option<i64>,
    owner_type: Option<String>,
    owner_id: Option<i64>,
    assignee_user_id: Option<i64>,
    creator_user_id: Option<i64>,
    sort: String,
    descending: bool,
    per_page: u64,
}

fn parse_records_query(request: &Request) -> Result<RecordsQuery, ApiError> {
    let params = query_params(request);
    let mut errors: BTreeMap<String, Vec<String>> = BTreeMap::new();

    if let Some(query) = request.uri().query() {
        let mut seen: Vec<String> = Vec::new();
        for pair in query.split('&').filter(|pair| !pair.is_empty()) {
            let key = pair.split_once('=').map_or(pair, |(key, _)| key).to_string();
            if seen.contains(&key) {
                push_invalid(&mut errors, &key);
            } else {
                seen.push(key);
            }
        }
    }
    for key in params.keys() {
        if !RECORD_LIST_PARAMS.contains(&key.as_str()) {
            push_invalid(&mut errors, key);
        }
    }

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
    let recording_unit_id = id_filter("recording_unit_id", &mut errors);
    let subject_unit_id = id_filter("subject_unit_id", &mut errors);
    let owner_id = id_filter("owner_id", &mut errors);
    let assignee_user_id = id_filter("assignee_user_id", &mut errors);
    let creator_user_id = id_filter("creator_user_id", &mut errors);

    let record_type = match params.get("type").map(String::as_str) {
        None => None,
        Some(Record::TYPE_GENERAL) => Some(Record::TYPE_GENERAL.to_string()),
        Some(_) => {
            push_invalid(&mut errors, "type");
            None
        }
    };
    let status = match params.get("status").map(String::as_str) {
        None => Record::STATUS_ACTIVE.to_string(),
        Some(status) if Record::STATUSES.contains(&status) => status.to_string(),
        Some(_) => {
            push_invalid(&mut errors, "status");
            Record::STATUS_ACTIVE.to_string()
        }
    };
    let owner_type = match params.get("owner_type").map(String::as_str) {
        None => None,
        Some(owner_type) if Record::OWNER_TYPES.contains(&owner_type) => Some(owner_type.to_string()),
        Some(_) => {
            push_invalid(&mut errors, "owner_type");
            None
        }
    };
    // `owner_id` names a user or a unit only together with
    // `owner_type` (the contract's wording); alone it is a 422
    // naming the missing half, never a guess at the kind.
    if owner_id.is_some() && !params.contains_key("owner_type") {
        push_invalid(&mut errors, "owner_type");
    }

    let sort = match params.get("sort") {
        None => "created_at".to_string(),
        Some(raw) if RECORD_SORTS.contains(&raw.as_str()) => raw.clone(),
        Some(_) => {
            push_invalid(&mut errors, "sort");
            "created_at".to_string()
        }
    };
    let descending = match params.get("direction").map(String::as_str) {
        None => true,
        Some("desc") => true,
        Some("asc") => false,
        Some(_) => {
            push_invalid(&mut errors, "direction");
            true
        }
    };

    if errors.is_empty() {
        Ok(RecordsQuery {
            search: params.get("search").cloned().filter(|term| !term.trim().is_empty()),
            record_type,
            status,
            recording_unit_id,
            subject_unit_id,
            owner_type,
            owner_id,
            assignee_user_id,
            creator_user_id,
            sort,
            descending,
            per_page,
        })
    } else {
        Err(ApiError::validation(errors))
    }
}

fn records_sort_order(sort: &str, descending: bool) -> db::Order {
    match (sort, descending) {
        ("id", true) => Record::id.desc(),
        ("id", false) => Record::id.asc(),
        ("updated_at", true) => Record::updated_at.desc(),
        ("updated_at", false) => Record::updated_at.asc(),
        ("title", true) => Record::title.desc(),
        ("title", false) => Record::title.asc(),
        (_, false) => Record::created_at.asc(),
        _ => Record::created_at.desc(),
    }
}

/// `GET /api/v1/records` — one page of the records visible to
/// the caller (module docs), in the one v1 pagination shape.
/// Search and filters only narrow the visible set (always
/// ANDed with it); archived records are excluded unless
/// `status=archived` asks for them.
pub async fn records_index(
    Authenticated(user): Authenticated<User>,
    request: Request,
) -> laravel::Result<Json<serde_json::Value>> {
    let query = match parse_records_query(&request) {
        Ok(query) => query,
        Err(error) => return Err(error.into_error()),
    };

    let accessible_ids = access::accessible_unit_ids(&user).await?;
    let mut records = Record::query()
        .filter(visibility_condition(user.id, &accessible_ids))
        .filter(Record::status.eq(query.status.clone()))
        .filter(
            query
                .record_type
                .clone()
                .map(|record_type| Record::record_type.eq(record_type)),
        )
        .filter(query.recording_unit_id.map(|id| Record::recording_unit_id.eq(id)))
        .filter(query.subject_unit_id.map(|id| Record::subject_unit_id.eq(id)))
        .filter(
            query
                .owner_type
                .clone()
                .map(|owner_type| Record::owner_type.eq(owner_type)),
        )
        .filter(query.owner_id.map(|id| Record::owner_id.eq(id)))
        .filter(query.assignee_user_id.map(|id| Record::assignee_user_id.eq(id)))
        .filter(query.creator_user_id.map(|id| Record::creator_user_id.eq(id)));

    if let Some(search) = &query.search {
        let words: Vec<&str> = search.split_whitespace().collect();
        if !words.is_empty() {
            records = records.filter(db::all(words.into_iter().map(|word| Record::title.contains(word))));
        }
    }

    records = records.order_by(records_sort_order(&query.sort, query.descending));
    if query.sort != "id" {
        // Deterministic pages: the sort column alone may tie.
        // The tie-break follows the sort direction, so the
        // default newest-first list is id-descending within one
        // created_at, like the audit list.
        records = records.order_by(if query.descending {
            Record::id.desc()
        } else {
            Record::id.asc()
        });
    }

    let page = records
        .paginate(query.per_page)
        .await?
        .with_query_string()
        .map(ApiRecord::from);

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

/// `GET /api/v1/records/{id}` — one visible record with its
/// version `ETag`. Out of scope, missing, non-numeric, zero
/// and negative ids are the identical `404 RECORD_NOT_FOUND`
/// body, so existence never leaks. An archived record the
/// caller can see is still shown.
pub async fn records_show(
    Params(id): Params<String>,
    Authenticated(user): Authenticated<User>,
) -> laravel::Result<Response> {
    let Ok(id) = id.parse::<i64>() else {
        return Err(ApiError::record_not_found().into_error());
    };
    if id <= 0 {
        return Err(ApiError::record_not_found().into_error());
    }

    let accessible_ids = access::accessible_unit_ids(&user).await?;
    let record = Record::query()
        .filter(Record::id.eq(id))
        .filter(visibility_condition(user.id, &accessible_ids))
        .first()
        .await?;
    let Some(record) = record else {
        return Err(ApiError::record_not_found().into_error());
    };

    let etag = record_etag(record.version);
    Ok(Response::new(Json(json!({ "data": ApiRecord::from(record) }))).with_header("etag", etag))
}

// ---------------------------------------------------------------------
// History (task 11 of 12).
// ---------------------------------------------------------------------

/// The documented query parameters of
/// `GET /api/v1/records/{id}/history` — pagination only; the
/// contract documents no filter for this operation.
const RECORD_HISTORY_PARAMS: [&str; 2] = ["page", "per_page"];

/// The strict pagination query of the history read: an
/// invalid `page`/`per_page` (default 20, cap 100), an
/// unknown parameter or a duplicated parameter is a 422
/// `VALIDATION_FAILED` naming the field, never a silent
/// clamp or fallback (the records/audit list strictness
/// pattern, so a typo cannot silently widen the read).
fn parse_record_history_query(request: &Request) -> Result<u64, ApiError> {
    let params = query_params(request);
    let mut errors: BTreeMap<String, Vec<String>> = BTreeMap::new();

    if let Some(query) = request.uri().query() {
        let mut seen: Vec<String> = Vec::new();
        for pair in query.split('&').filter(|pair| !pair.is_empty()) {
            let key = pair.split_once('=').map_or(pair, |(key, _)| key).to_string();
            if seen.contains(&key) {
                push_invalid(&mut errors, &key);
            } else {
                seen.push(key);
            }
        }
    }
    for key in params.keys() {
        if !RECORD_HISTORY_PARAMS.contains(&key.as_str()) {
            push_invalid(&mut errors, key);
        }
    }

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

    if errors.is_empty() {
        Ok(per_page)
    } else {
        Err(ApiError::validation(errors))
    }
}

/// `GET /api/v1/records/{id}/history` — one page of the
/// record's audit events, newest first, behind the read gate
/// (`records:read` + fresh `manage_records`; the route
/// middleware, inside auth -> rate limit -> must-change ->
/// gate) with no separate `view_audit`. The record's
/// visibility is judged first: out of scope, missing,
/// non-numeric, zero and negative ids are the identical
/// `404 RECORD_NOT_FOUND` and no event is returned. Each
/// event must then pass the general audit visibility on its
/// own (snapshot ceiling + current/final owner, `hidden`
/// invisible and uncounted — `support::audit_events`), so a
/// record in scope with no visible event answers an empty
/// page in the one v1 pagination shape, archived or not. A
/// successful read writes exactly one `audit.read` row
/// (subject: the record) before answering; a refused read
/// writes none, and a failed write is 500 `SERVER_ERROR`
/// with no data. Read-only: no update or delete route
/// exists for the history.
pub async fn records_history(
    Params(id): Params<String>,
    Authenticated(user): Authenticated<User>,
    request: Request,
) -> laravel::Result<Json<serde_json::Value>> {
    // Scope first: an out-of-scope or missing record answers
    // the identical 404 before the query is even judged, so
    // a malformed pagination value cannot distinguish them
    // (the `If-Match` ordering of the writes).
    let Ok(id) = id.parse::<i64>() else {
        return Err(ApiError::record_not_found().into_error());
    };
    if id <= 0 {
        return Err(ApiError::record_not_found().into_error());
    }

    let accessible_ids = access::accessible_unit_ids(&user).await?;
    let record = Record::query()
        .filter(Record::id.eq(id))
        .filter(visibility_condition(user.id, &accessible_ids))
        .first()
        .await?;
    if record.is_none() {
        return Err(ApiError::record_not_found().into_error());
    }

    let per_page = match parse_record_history_query(&request) {
        Ok(per_page) => per_page,
        Err(error) => return Err(error.into_error()),
    };

    let page = audit_events::record_history_page(&user, id, per_page).await?;
    let body = json!({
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
    });
    let context = audit_context(&request);
    if let Err(error) = audit_events::record_history_read(
        &user,
        id,
        page.items().len() as u64,
        context.ip_address,
        context.user_agent,
    )
    .await
    {
        laravel::report(error);
        return Err(ApiError::new(ApiErrorCode::ServerError).into_error());
    }
    Ok(Json(body))
}

// ---------------------------------------------------------------------
// Create.
// ---------------------------------------------------------------------

const CREATE_RECORD_ROUTE: &str = "POST /api/v1/records";

/// The structurally validated create body. Reference and scope
/// rules (existing active owner/assignee, related units in
/// scope, scope required) are judged inside the transaction
/// on locked rows, not here.
struct CreateRecordBody {
    title: String,
    description: Option<String>,
    owner_type: Option<String>,
    owner_id: Option<i64>,
    recording_unit_id: Option<i64>,
    subject_unit_id: Option<i64>,
    assignee_user_id: Option<i64>,
}

fn parse_create_record_body(body: &serde_json::Value) -> Result<CreateRecordBody, ApiError> {
    let object = body.as_object().expect("caller checked the object shape");
    let mut errors: BTreeMap<String, Vec<String>> = BTreeMap::new();

    // Unknown fields are named, never silently ignored — this
    // is what refuses a client-supplied creator (and version,
    // status, archived_*, id, timestamps) with a 422.
    for field in object.keys() {
        if ![
            "type",
            "title",
            "description",
            "owner_type",
            "owner_id",
            "recording_unit_id",
            "subject_unit_id",
            "assignee_user_id",
        ]
        .contains(&field.as_str())
        {
            push_invalid(&mut errors, field);
        }
    }

    // `type` defaults to the one reference type of this phase;
    // anything else (including null) is a 422.
    match object.get("type") {
        None => {}
        Some(value) if value.as_str() == Some(Record::TYPE_GENERAL) => {}
        Some(_) => push_invalid(&mut errors, "type"),
    }

    let title = match object.get("title") {
        Some(value) => match value.as_str() {
            Some(title) if (1..=255).contains(&title.trim().chars().count()) && title.chars().count() <= 255 => {
                Some(title.trim().to_string())
            }
            _ => {
                push_invalid(&mut errors, "title");
                None
            }
        },
        None => {
            push_invalid(&mut errors, "title");
            None
        }
    };

    let description = match object.get("description") {
        None | Some(serde_json::Value::Null) => None,
        Some(value) => match value.as_str() {
            Some(description) if description.chars().count() <= 20_000 => Some(description.to_string()),
            _ => {
                push_invalid(&mut errors, "description");
                None
            }
        },
    };

    // Owner pair: together or not at all.
    let owner_type = match object.get("owner_type") {
        None => None,
        Some(value) => match value.as_str() {
            Some(owner_type) if Record::OWNER_TYPES.contains(&owner_type) => Some(owner_type.to_string()),
            _ => {
                push_invalid(&mut errors, "owner_type");
                None
            }
        },
    };
    let owner_id = match object.get("owner_id") {
        None => None,
        Some(value) => match positive_id(value) {
            Some(id) => Some(id),
            None => {
                push_invalid(&mut errors, "owner_id");
                None
            }
        },
    };
    if object.get("owner_type").is_some() != object.get("owner_id").is_some() {
        // Name the missing half of the pair.
        if object.get("owner_type").is_none() {
            push_invalid(&mut errors, "owner_type");
        } else {
            push_invalid(&mut errors, "owner_id");
        }
    }

    let optional_id = |field: &str, errors: &mut BTreeMap<String, Vec<String>>| match object.get(field) {
        None | Some(serde_json::Value::Null) => None,
        Some(value) => match positive_id(value) {
            Some(id) => Some(id),
            None => {
                push_invalid(errors, field);
                None
            }
        },
    };
    let recording_unit_id = optional_id("recording_unit_id", &mut errors);
    let subject_unit_id = optional_id("subject_unit_id", &mut errors);
    let assignee_user_id = optional_id("assignee_user_id", &mut errors);

    if errors.is_empty() {
        Ok(CreateRecordBody {
            title: title.expect("validated"),
            description,
            owner_type,
            owner_id,
            recording_unit_id,
            subject_unit_id,
            assignee_user_id,
        })
    } else {
        Err(ApiError::validation(errors))
    }
}

/// What a stored idempotency row means for this request,
/// record-flavoured (the replay carries the record `ETag`,
/// derived from the stored DTO's version).
enum RecordReplay {
    Replay(Response),
    Conflict,
    Expired,
}

fn record_replay(existing: &IdempotencyKey, request_hash: &str) -> RecordReplay {
    let now: Timestamp = laravel::now().into();
    if existing.expires_at.as_second() <= now.as_second() {
        return RecordReplay::Expired;
    }
    if existing.request_hash != request_hash {
        return RecordReplay::Conflict;
    }
    match (&existing.response_status, &existing.response_body) {
        (Some(201), Some(body)) => {
            let response = Response::new((StatusCode::CREATED, Json(body.clone())));
            let response = match body["data"]["version"].as_i64() {
                Some(version) => response.with_header("etag", record_etag(version)),
                None => response,
            };
            RecordReplay::Replay(response)
        }
        _ => RecordReplay::Conflict,
    }
}

/// `POST /api/v1/records` — create a general record (module
/// docs). The key is validated before anything else, replay is
/// resolved before body validation (a replay carries the
/// identical body, proven by the hash; a different body under
/// the same key is a 409 whatever it contains), and a refused
/// creation never burns the key: the idempotency row commits
/// in the same transaction as the record itself.
pub async fn records_create(Authenticated(user): Authenticated<User>, request: Request) -> laravel::Result<Response> {
    let idempotency_key = match request.header("idempotency-key") {
        None => None,
        Some(key)
            if (8..=128).contains(&key.chars().count()) && !key.chars().any(|character| character.is_control()) =>
        {
            Some(key.to_string())
        }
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

    if let Some(key) = &idempotency_key
        && let Some(existing) = find_idempotency_key(user.id, CREATE_RECORD_ROUTE, key).await?
    {
        match record_replay(&existing, &request_hash) {
            RecordReplay::Replay(response) => return Ok(response),
            RecordReplay::Conflict => return Err(ApiError::conflict().into_error()),
            RecordReplay::Expired => {
                db::table("idempotency_keys")
                    .filter(col("id").eq(existing.id))
                    .delete()
                    .await?;
            }
        }
    }

    let parsed = match parse_create_record_body(&body) {
        Ok(parsed) => parsed,
        Err(error) => return Err(error.into_error()),
    };
    let context = audit_context(&request);

    match create_record(&user, &context, parsed, idempotency_key.as_deref(), &request_hash).await {
        Ok(response_body) => {
            let etag = record_etag(response_body["data"]["version"].as_i64().unwrap_or(1));
            Ok(Response::new((StatusCode::CREATED, Json(response_body))).with_header("etag", etag))
        }
        Err(error) if idempotency_key.is_some() && db::is_unique_violation(&error) => {
            // A concurrent request with the same key committed
            // first (the unique (user_id, route, key) triple);
            // this transaction rolled back whole, so replay or
            // conflict from the winner's row, never a second
            // record.
            let key = idempotency_key.expect("checked above");
            let Some(existing) = find_idempotency_key(user.id, CREATE_RECORD_ROUTE, &key).await? else {
                return Err(error);
            };
            match record_replay(&existing, &request_hash) {
                RecordReplay::Replay(response) => Ok(response),
                _ => Err(ApiError::conflict().into_error()),
            }
        }
        Err(error) => Err(error),
    }
}

/// The atomic creation (module docs): reference/scope rules
/// judged on locked rows inside the transaction, then the
/// record, its initial history rows, the one `record.created`
/// audit event and the idempotency record, all or nothing.
async fn create_record(
    user: &User,
    context: &crate::support::user_role_management::AuditContext,
    parsed: CreateRecordBody,
    idempotency_key: Option<&str>,
    request_hash: &str,
) -> laravel::Result<serde_json::Value> {
    let actor = user.clone();
    let context = context.clone();
    let idempotency_key = idempotency_key.map(str::to_string);
    let request_hash = request_hash.to_string();

    Box::pin(db::transaction(async move |_| {
        // Lock every involved account row in id order first
        // (the user/role service's order), then the scope
        // locks (hierarchy advisory + actor memberships, the
        // unit/personnel writes' order): the actor row is
        // already locked by then, and neither established
        // order can cycle against this one.
        let mut user_ids = vec![actor.id];
        if parsed.owner_type.as_deref() == Some(Record::OWNER_USER)
            && let Some(owner_id) = parsed.owner_id
        {
            user_ids.push(owner_id);
        }
        if let Some(assignee_id) = parsed.assignee_user_id {
            user_ids.push(assignee_id);
        }
        user_ids.sort_unstable();
        user_ids.dedup();
        let _locked_users: Vec<i64> = db::table("users")
            .filter(col("id").is_in(user_ids))
            .order_by("id")
            .lock_for_update()
            .pluck("id")
            .await?;
        access::lock_scope_write(&actor).await?;

        // The creator is the authenticated account, re-read
        // under lock: an account deactivated since the token
        // resolved cannot create.
        let creator_active = User::query()
            .filter(User::id.eq(actor.id))
            .filter(User::deleted_at.is_null())
            .first()
            .await?
            .is_some();
        if !creator_active {
            return Err(ApiError::unauthenticated().into_error());
        }

        let owner_type = parsed
            .owner_type
            .clone()
            .unwrap_or_else(|| Record::OWNER_USER.to_string());
        let owner_id = parsed.owner_id.unwrap_or(actor.id);

        // Referenced persons must exist and be active; the
        // combination is judged together (records v1.1
        // section 5), not id by id in isolation.
        let mut errors: BTreeMap<String, Vec<String>> = BTreeMap::new();
        if owner_type == Record::OWNER_USER && owner_id != actor.id {
            let active = User::query()
                .filter(User::id.eq(owner_id))
                .filter(User::deleted_at.is_null())
                .first()
                .await?
                .is_some();
            if !active {
                push_invalid(&mut errors, "owner_id");
            }
        }
        if let Some(assignee_id) = parsed.assignee_user_id {
            let active = User::query()
                .filter(User::id.eq(assignee_id))
                .filter(User::deleted_at.is_null())
                .first()
                .await?
                .is_some();
            if !active {
                push_invalid(&mut errors, "assignee_user_id");
            }
        }
        if !errors.is_empty() {
            return Err(ApiError::validation(errors).into_error());
        }

        // Referenced units must be inside the caller's
        // accessible units; outside and nonexistent are the
        // identical 403, so existence never leaks beyond the
        // code itself.
        let accessible_ids = access::accessible_unit_ids(&actor).await?;
        let referenced_units = [
            (owner_type == Record::OWNER_UNIT).then_some(owner_id),
            parsed.recording_unit_id,
            parsed.subject_unit_id,
        ];
        if referenced_units
            .into_iter()
            .flatten()
            .any(|unit_id| !accessible_ids.contains(&unit_id))
        {
            return Err(ApiError::related_unit_out_of_scope().into_error());
        }

        // A unit-less record may only be personal to its
        // creator (plan gap 12): another personal owner needs
        // a recording or subject unit to scope it.
        if owner_type == Record::OWNER_USER
            && owner_id != actor.id
            && parsed.recording_unit_id.is_none()
            && parsed.subject_unit_id.is_none()
        {
            return Err(ApiError::record_scope_required(field_errors(
                "scope",
                "رکورد بدون واحد سازمانی فقط می‌تواند متعلق به سازنده آن باشد؛ واحد ثبت‌کننده یا موضوع را تعیین کنید.",
            ))
            .into_error());
        }

        let record = create!(Record {
            record_type: Record::TYPE_GENERAL.to_string(),
            title: parsed.title.clone(),
            description: parsed.description.clone(),
            status: Record::STATUS_ACTIVE.to_string(),
            version: 1,
            creator_user_id: actor.id,
            owner_type: owner_type.clone(),
            owner_id,
            recording_unit_id: parsed.recording_unit_id,
            subject_unit_id: parsed.subject_unit_id,
            assignee_user_id: parsed.assignee_user_id,
        })
        .await?;

        // Initial relations, same transaction: ownership from
        // nobody to the initial owner, and assignment from
        // nobody only when an initial assignee was given.
        create!(RecordOwnershipHistory {
            record_id: record.id,
            from_owner_type: None,
            from_owner_id: None,
            to_owner_type: owner_type.clone(),
            to_owner_id: owner_id,
            changed_by_user_id: actor.id,
            reason: None,
        })
        .await?;
        if let Some(assignee_id) = parsed.assignee_user_id {
            create!(RecordAssignmentHistory {
                record_id: record.id,
                from_assignee_user_id: None,
                to_assignee_user_id: Some(assignee_id),
                changed_by_user_id: actor.id,
                reason: None,
            })
            .await?;
        }

        // Exactly one audit event, through the single writer,
        // in this transaction: a writer failure rolls the
        // record back with it. Changes carry envelope ids and
        // presence booleans only — never title/description
        // content, a secret, or a national code.
        let authority =
            AuthorityContext::permission("manage_records").map_err(|error| laravel::Error::new(500, error))?;
        Box::pin(audit_writer::write(
            AuditEvent::new(
                AuditActor::authenticated(&actor).with_authority(authority),
                AuditAction::RecordCreated,
                AuditOutcome::Success,
            )
            .subject(AuditSubject::Record(record.id))
            .changes(
                json!({}),
                json!({
                    "status": Record::STATUS_ACTIVE,
                    "version": 1,
                    "owner_type": owner_type,
                    "owner_id": owner_id,
                    "creator_user_id": actor.id,
                    "recording_unit_id": parsed.recording_unit_id,
                    "subject_unit_id": parsed.subject_unit_id,
                    "assignee_user_id": parsed.assignee_user_id,
                    "title_present": true,
                    "description_present": parsed.description.is_some(),
                }),
            )
            .request_metadata(context.ip_address.clone(), context.user_agent.clone()),
        ))
        .await?;

        let response_body = json!({ "data": ApiRecord::from(record) });

        // The idempotency record commits with the record: a
        // replay can never answer for a creation that rolled
        // back, and a refused creation leaves no key behind.
        if let Some(key) = &idempotency_key {
            create!(IdempotencyKey {
                user_id: actor.id,
                route: CREATE_RECORD_ROUTE.to_string(),
                key_value: key.clone(),
                request_hash: request_hash.clone(),
                response_status: Some(201),
                response_body: Some(response_body.clone()),
                expires_at: laravel::now() + 24.hours(),
            })
            .await?;
        }

        Ok::<_, laravel::Error>(response_body)
    }))
    .await
}

// ---------------------------------------------------------------------
// Writes (task 10 of 12): PATCH, archive, restore,
// transfer-ownership, assign.
// ---------------------------------------------------------------------

/// One structurally validated write. Reference/scope/state
/// rules are judged inside the transaction on locked rows,
/// not here; the raw `If-Match` rides along so its refusal is
/// judged after scope, like the user edit.
#[derive(Clone)]
enum RecordWrite {
    Patch {
        title: Option<String>,
        description: Option<Option<String>>,
        if_match: Option<String>,
    },
    Archive,
    Restore,
    Transfer {
        owner_type: String,
        owner_id: i64,
        reason: String,
    },
    Assign {
        assignee_user_id: Option<i64>,
        reason: Option<String>,
    },
}

impl RecordWrite {
    /// The audit action of an effective mutation.
    fn action(&self) -> AuditAction {
        match self {
            Self::Patch { .. } => AuditAction::RecordUpdated,
            Self::Archive => AuditAction::RecordArchived,
            Self::Restore => AuditAction::RecordRestored,
            Self::Transfer { .. } => AuditAction::RecordOwnershipTransferred,
            Self::Assign { .. } => AuditAction::RecordAssigned,
        }
    }

    /// The permission the actor acts under: the special
    /// transfer permission for a transfer (the distinguishing
    /// half of its dual gate), `manage_records` otherwise.
    fn authority_permission(&self) -> &'static str {
        match self {
            Self::Transfer { .. } => "transfer_record_ownership",
            _ => "manage_records",
        }
    }

    /// The other account whose row the transaction locks (the
    /// new personal owner / the new assignee), when there is
    /// one.
    fn target_user_id(&self) -> Option<i64> {
        match self {
            Self::Transfer {
                owner_type, owner_id, ..
            } if owner_type == Record::OWNER_USER => Some(*owner_id),
            Self::Assign { assignee_user_id, .. } => *assignee_user_id,
            _ => None,
        }
    }
}

/// A path id as a positive record id; anything else is the
/// identical 404, exactly like show.
fn parse_record_id(raw: &str) -> Option<i64> {
    raw.parse::<i64>().ok().filter(|id| *id > 0)
}

fn reject_unknown(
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

/// Strict structural validation against `UpdateRecordRequest`:
/// `title` and/or `description` only (owner, recording/subject
/// unit, assignee, creator, version, status, archived_* are
/// unknown fields, 422 naming each — never silently ignored),
/// at least one present, `description: null` clears.
fn parse_patch_record_body(body: &serde_json::Value) -> Result<(Option<String>, Option<Option<String>>), ApiError> {
    let object = body.as_object().expect("caller checked the object shape");
    let mut errors: BTreeMap<String, Vec<String>> = BTreeMap::new();
    reject_unknown(object, &["title", "description"], &mut errors);

    let title = match object.get("title") {
        None => None,
        Some(value) => match value.as_str() {
            Some(title) if (1..=255).contains(&title.trim().chars().count()) && title.chars().count() <= 255 => {
                Some(title.trim().to_string())
            }
            _ => {
                push_invalid(&mut errors, "title");
                None
            }
        },
    };
    let description = match object.get("description") {
        None => None,
        Some(serde_json::Value::Null) => Some(None),
        Some(value) => match value.as_str() {
            Some(description) if description.chars().count() <= 20_000 => Some(Some(description.to_string())),
            _ => {
                push_invalid(&mut errors, "description");
                None
            }
        },
    };
    if object.get("title").is_none() && object.get("description").is_none() {
        push_invalid(&mut errors, "title");
        push_invalid(&mut errors, "description");
    }

    if errors.is_empty() {
        Ok((title, description))
    } else {
        Err(ApiError::validation(errors))
    }
}

/// Strict structural validation against
/// `TransferRecordOwnershipRequest`: the new owner pair and
/// the required reason (stored trimmed; records v1.1
/// section 6 — an ownership change needs a recorded reason).
fn parse_transfer_record_body(body: &serde_json::Value) -> Result<(String, i64, String), ApiError> {
    let object = body.as_object().expect("caller checked the object shape");
    let mut errors: BTreeMap<String, Vec<String>> = BTreeMap::new();
    reject_unknown(object, &["owner_type", "owner_id", "reason"], &mut errors);

    let owner_type = match object.get("owner_type") {
        Some(value) => match value.as_str() {
            Some(owner_type) if Record::OWNER_TYPES.contains(&owner_type) => Some(owner_type.to_string()),
            _ => {
                push_invalid(&mut errors, "owner_type");
                None
            }
        },
        None => {
            push_invalid(&mut errors, "owner_type");
            None
        }
    };
    let owner_id = match object.get("owner_id") {
        Some(value) => match positive_id(value) {
            Some(id) => Some(id),
            None => {
                push_invalid(&mut errors, "owner_id");
                None
            }
        },
        None => {
            push_invalid(&mut errors, "owner_id");
            None
        }
    };
    let reason = match object.get("reason") {
        Some(value) => match value.as_str() {
            Some(reason) if (1..=500).contains(&reason.trim().chars().count()) && reason.chars().count() <= 500 => {
                Some(reason.trim().to_string())
            }
            _ => {
                push_invalid(&mut errors, "reason");
                None
            }
        },
        None => {
            push_invalid(&mut errors, "reason");
            None
        }
    };

    if errors.is_empty() {
        Ok((
            owner_type.expect("validated"),
            owner_id.expect("validated"),
            reason.expect("validated"),
        ))
    } else {
        Err(ApiError::validation(errors))
    }
}

/// Strict structural validation against `AssignRecordRequest`:
/// `assignee_user_id` is required and may be null (unassign);
/// `reason` is optional/nullable, stored trimmed, blank as
/// null.
fn parse_assign_record_body(body: &serde_json::Value) -> Result<(Option<i64>, Option<String>), ApiError> {
    let object = body.as_object().expect("caller checked the object shape");
    let mut errors: BTreeMap<String, Vec<String>> = BTreeMap::new();
    reject_unknown(object, &["assignee_user_id", "reason"], &mut errors);

    let assignee_user_id = match object.get("assignee_user_id") {
        None => {
            push_invalid(&mut errors, "assignee_user_id");
            None
        }
        Some(serde_json::Value::Null) => None,
        Some(value) => match positive_id(value) {
            Some(id) => Some(id),
            None => {
                push_invalid(&mut errors, "assignee_user_id");
                None
            }
        },
    };
    let reason = match object.get("reason") {
        None | Some(serde_json::Value::Null) => None,
        Some(value) => match value.as_str() {
            Some(reason) if reason.chars().count() <= 500 => {
                let reason = reason.trim();
                (!reason.is_empty()).then(|| reason.to_string())
            }
            _ => {
                push_invalid(&mut errors, "reason");
                None
            }
        },
    };

    if errors.is_empty() {
        Ok((assignee_user_id, reason))
    } else {
        Err(ApiError::validation(errors))
    }
}

/// The archive/restore body: absent, empty or `{}` only (the
/// contract declares no request body) — anything else is one
/// strict 422 naming `body`, never silently ignored, the
/// `POST /users/{id}/restore` pattern.
fn empty_body_only(request: &Request) -> Result<(), ApiError> {
    let body_ok = match request.content() {
        None => true,
        Some(bytes) if bytes.iter().all(|byte| byte.is_ascii_whitespace()) => true,
        Some(bytes) => matches!(
            serde_json::from_slice::<serde_json::Value>(bytes),
            Ok(serde_json::Value::Object(object)) if object.is_empty()
        ),
    };
    if body_ok {
        Ok(())
    } else {
        Err(ApiError::validation(field_errors(
            "body",
            "بدنه درخواست باید یک شیء JSON معتبر باشد.",
        )))
    }
}

/// The required record `If-Match`: the quoted version from the
/// last read (plan gap 11). Missing or malformed is a 422
/// naming `if_match`; the stale check itself judges the fresh
/// locked row in the transaction.
fn parse_record_if_match(raw: Option<&str>) -> Result<i64, ApiError> {
    let invalid = || {
        ApiError::validation(field_errors(
            "if_match",
            "هدر If-Match باید نسخه رکورد به صورت ETag نقل‌قولی باشد.",
        ))
    };
    let Some(raw) = raw else {
        return Err(invalid());
    };
    let Some(digits) = raw.strip_prefix('"').and_then(|rest| rest.strip_suffix('"')) else {
        return Err(invalid());
    };
    if digits.is_empty() || !digits.bytes().all(|byte| byte.is_ascii_digit()) {
        return Err(invalid());
    }
    digits.parse::<i64>().map_err(|_| invalid())
}

/// One write's answer: `200 {data: DTO}` with the version
/// `ETag` (a no-op answers the current version).
fn record_write_response(record: Record) -> Response {
    let etag = record_etag(record.version);
    Response::new(Json(json!({ "data": ApiRecord::from(record) }))).with_header("etag", etag)
}

/// `PATCH /api/v1/records/{id}` — edit title/description only,
/// behind the required version `If-Match` (module docs).
pub async fn records_update(
    Params(id): Params<String>,
    Authenticated(user): Authenticated<User>,
    request: Request,
) -> laravel::Result<Response> {
    let Some(id) = parse_record_id(&id) else {
        return Err(ApiError::record_not_found().into_error());
    };
    let body = match json_object_body(&request) {
        Ok(body) => body,
        Err(error) => return Err(error.into_error()),
    };
    let (title, description) = match parse_patch_record_body(&body) {
        Ok(parsed) => parsed,
        Err(error) => return Err(error.into_error()),
    };
    let write = RecordWrite::Patch {
        title,
        description,
        if_match: request.header("if-match").map(str::to_string),
    };
    let record = mutate_record(&user, &audit_context(&request), id, write).await?;
    Ok(record_write_response(record))
}

/// `POST /api/v1/records/{id}/archive` — archive an active
/// record; archiving an already-archived one is a no-op
/// success (module docs).
pub async fn records_archive(
    Params(id): Params<String>,
    Authenticated(user): Authenticated<User>,
    request: Request,
) -> laravel::Result<Response> {
    let Some(id) = parse_record_id(&id) else {
        return Err(ApiError::record_not_found().into_error());
    };
    if let Err(error) = empty_body_only(&request) {
        return Err(error.into_error());
    }
    let record = mutate_record(&user, &audit_context(&request), id, RecordWrite::Archive).await?;
    Ok(record_write_response(record))
}

/// `POST /api/v1/records/{id}/restore` — restore an archived
/// record to active; restoring an already-active one is a
/// no-op success (module docs).
pub async fn records_restore(
    Params(id): Params<String>,
    Authenticated(user): Authenticated<User>,
    request: Request,
) -> laravel::Result<Response> {
    let Some(id) = parse_record_id(&id) else {
        return Err(ApiError::record_not_found().into_error());
    };
    if let Err(error) = empty_body_only(&request) {
        return Err(error.into_error());
    }
    let record = mutate_record(&user, &audit_context(&request), id, RecordWrite::Restore).await?;
    Ok(record_write_response(record))
}

/// `POST /api/v1/records/{id}/transfer-ownership` — transfer
/// ownership to a user or unit, behind the dual gate, with a
/// required reason (module docs).
pub async fn records_transfer_ownership(
    Params(id): Params<String>,
    Authenticated(user): Authenticated<User>,
    request: Request,
) -> laravel::Result<Response> {
    let Some(id) = parse_record_id(&id) else {
        return Err(ApiError::record_not_found().into_error());
    };
    let body = match json_object_body(&request) {
        Ok(body) => body,
        Err(error) => return Err(error.into_error()),
    };
    let (owner_type, owner_id, reason) = match parse_transfer_record_body(&body) {
        Ok(parsed) => parsed,
        Err(error) => return Err(error.into_error()),
    };
    let write = RecordWrite::Transfer {
        owner_type,
        owner_id,
        reason,
    };
    let record = mutate_record(&user, &audit_context(&request), id, write).await?;
    Ok(record_write_response(record))
}

/// `POST /api/v1/records/{id}/assign` — set or clear the
/// assignee, keeping the assignment history (module docs).
pub async fn records_assign(
    Params(id): Params<String>,
    Authenticated(user): Authenticated<User>,
    request: Request,
) -> laravel::Result<Response> {
    let Some(id) = parse_record_id(&id) else {
        return Err(ApiError::record_not_found().into_error());
    };
    let body = match json_object_body(&request) {
        Ok(body) => body,
        Err(error) => return Err(error.into_error()),
    };
    let (assignee_user_id, reason) = match parse_assign_record_body(&body) {
        Ok(parsed) => parsed,
        Err(error) => return Err(error.into_error()),
    };
    let write = RecordWrite::Assign {
        assignee_user_id,
        reason,
    };
    let record = mutate_record(&user, &audit_context(&request), id, write).await?;
    Ok(record_write_response(record))
}

/// The atomic write (module docs): scope, state and reference
/// rules judged on locked rows inside the transaction, then
/// the record update, its history row (transfer/assign) and
/// exactly one audit event, all or nothing. A no-op returns
/// the locked row untouched; every refusal rolls back with
/// nothing changed and no success event.
async fn mutate_record(
    user: &User,
    context: &crate::support::user_role_management::AuditContext,
    record_id: i64,
    write: RecordWrite,
) -> laravel::Result<Record> {
    let actor = user.clone();
    let context = context.clone();

    Box::pin(db::transaction(async move |_| {
        // Lock order, the create pattern: involved account rows
        // in id order first, then the scope locks (hierarchy
        // advisory + actor + memberships), then the record row
        // itself FOR UPDATE — scope and state are judged on
        // that fresh row, so a concurrent transfer/archive
        // cannot slip a stale scope past the check.
        let mut user_ids = vec![actor.id];
        if let Some(target_id) = write.target_user_id() {
            user_ids.push(target_id);
        }
        user_ids.sort_unstable();
        user_ids.dedup();
        let _locked_users: Vec<i64> = db::table("users")
            .filter(col("id").is_in(user_ids))
            .order_by("id")
            .lock_for_update()
            .pluck("id")
            .await?;
        access::lock_scope_write(&actor).await?;

        // The actor, re-read under lock: an account deactivated
        // since the token resolved cannot write, and the write
        // permission is re-checked fresh so a revocation since
        // the gate middleware still refuses (fail-closed).
        let actor_active = User::query()
            .filter(User::id.eq(actor.id))
            .filter(User::deleted_at.is_null())
            .first()
            .await?
            .is_some();
        if !actor_active {
            return Err(ApiError::unauthenticated().into_error());
        }
        if !authorization::has_permission(&actor, "manage_records").await?
            || (matches!(write, RecordWrite::Transfer { .. })
                && !authorization::has_permission(&actor, "transfer_record_ownership").await?)
        {
            return Err(ApiError::forbidden().into_error());
        }

        let _locked_record: Option<i64> = db::table("records")
            .filter(col("id").eq(record_id))
            .lock_for_update()
            .value("id")
            .await?;
        let accessible_ids = access::accessible_unit_ids(&actor).await?;
        let Some(record) = Record::query().filter(Record::id.eq(record_id)).first().await? else {
            return Err(ApiError::record_not_found().into_error());
        };
        if !record_visible(&record, actor.id, &accessible_ids) {
            return Err(ApiError::record_not_found().into_error());
        }

        // State and no-op judgement, per operation. An archived
        // record refuses patch/transfer/assign before the
        // no-op check; a no-op returns the row untouched (no
        // version, history or audit change).
        let before = record_envelope(&record);
        let now: Timestamp = laravel::now().into();
        let mut after = record.clone();
        let mut extra_changes = json!({});
        match &write {
            RecordWrite::Patch {
                title,
                description,
                if_match,
            } => {
                let expected = match parse_record_if_match(if_match.as_deref()) {
                    Ok(expected) => expected,
                    Err(error) => return Err(error.into_error()),
                };
                if expected != record.version {
                    return Err(ApiError::record_version_conflict().into_error());
                }
                if record.is_archived() {
                    return Err(ApiError::record_archived().into_error());
                }
                let new_title = title.clone().unwrap_or_else(|| record.title.clone());
                let new_description = description.clone().unwrap_or_else(|| record.description.clone());
                if new_title == record.title && new_description == record.description {
                    return Ok(record);
                }
                extra_changes = json!({
                    "title_changed": new_title != record.title,
                    "description_changed": new_description != record.description,
                });
                after.title = new_title;
                after.description = new_description;
            }
            RecordWrite::Archive => {
                if record.is_archived() {
                    return Ok(record);
                }
                after.status = Record::STATUS_ARCHIVED.to_string();
                after.archived_at = Some(now);
                after.archived_by = Some(actor.id);
            }
            RecordWrite::Restore => {
                if !record.is_archived() {
                    return Ok(record);
                }
                after.status = Record::STATUS_ACTIVE.to_string();
                after.archived_at = None;
                after.archived_by = None;
            }
            RecordWrite::Transfer {
                owner_type,
                owner_id,
                reason,
            } => {
                if record.is_archived() {
                    return Err(ApiError::record_archived().into_error());
                }
                if record.owner_type == *owner_type && record.owner_id == *owner_id {
                    return Ok(record);
                }
                // The new owner reference, judged together with
                // the caller's scope: a unit owner outside the
                // accessible units — or not existing,
                // identically — is the related-unit 403; a
                // personal owner must be an existing active
                // account, else 422 naming the field.
                if owner_type == Record::OWNER_UNIT {
                    if !accessible_ids.contains(owner_id) {
                        return Err(ApiError::related_unit_out_of_scope().into_error());
                    }
                } else {
                    let active = User::query()
                        .filter(User::id.eq(*owner_id))
                        .filter(User::deleted_at.is_null())
                        .first()
                        .await?
                        .is_some();
                    if !active {
                        return Err(
                            ApiError::validation(field_errors("owner_id", "مقدار این فیلد معتبر نیست.")).into_error(),
                        );
                    }
                }
                extra_changes = json!({ "reason_present": !reason.is_empty() });
                after.owner_type = owner_type.clone();
                after.owner_id = *owner_id;
            }
            RecordWrite::Assign {
                assignee_user_id,
                reason,
            } => {
                if record.is_archived() {
                    return Err(ApiError::record_archived().into_error());
                }
                if record.assignee_user_id == *assignee_user_id {
                    return Ok(record);
                }
                if let Some(assignee_id) = assignee_user_id {
                    let active = User::query()
                        .filter(User::id.eq(*assignee_id))
                        .filter(User::deleted_at.is_null())
                        .first()
                        .await?
                        .is_some();
                    if !active {
                        return Err(ApiError::validation(field_errors(
                            "assignee_user_id",
                            "مقدار این فیلد معتبر نیست.",
                        ))
                        .into_error());
                    }
                }
                extra_changes = json!({ "reason_present": reason.is_some() });
                after.assignee_user_id = *assignee_user_id;
            }
        }

        // The effective mutation: version +1 exactly, the actor
        // as last editor, `updated_at` moving with it. The
        // record row is updated FIRST so the audit writer's
        // visibility snapshot reads the final state.
        after.version = record.version + 1;
        after.updated_by_user_id = Some(actor.id);
        after.updated_at = now;
        db::table("records")
            .filter(col("id").eq(record.id))
            .update(values! {
                title: after.title.clone(),
                description: after.description.clone(),
                status: after.status.clone(),
                version: after.version,
                owner_type: after.owner_type.clone(),
                owner_id: after.owner_id,
                assignee_user_id: after.assignee_user_id,
                updated_by_user_id: after.updated_by_user_id,
                archived_at: after.archived_at,
                archived_by: after.archived_by,
                updated_at: after.updated_at,
            })
            .await?;

        // The operation's history row, same transaction: a
        // failure here rolls the record update back with it.
        match &write {
            RecordWrite::Transfer {
                owner_type,
                owner_id,
                reason,
            } => {
                create!(RecordOwnershipHistory {
                    record_id: record.id,
                    from_owner_type: Some(record.owner_type.clone()),
                    from_owner_id: Some(record.owner_id),
                    to_owner_type: owner_type.clone(),
                    to_owner_id: *owner_id,
                    changed_by_user_id: actor.id,
                    reason: Some(reason.clone()),
                })
                .await?;
            }
            RecordWrite::Assign {
                assignee_user_id,
                reason,
            } => {
                create!(RecordAssignmentHistory {
                    record_id: record.id,
                    from_assignee_user_id: record.assignee_user_id,
                    to_assignee_user_id: *assignee_user_id,
                    changed_by_user_id: actor.id,
                    reason: reason.clone(),
                })
                .await?;
            }
            _ => {}
        }

        // Exactly one audit event through the single writer:
        // the before/after envelope (final-state snapshot
        // included) plus the operation's presence/changed
        // booleans — never content, a secret, or a national
        // code. A writer failure rolls everything back.
        let mut after_changes = record_envelope(&after);
        if let (Some(after_map), Some(extra_map)) = (after_changes.as_object_mut(), extra_changes.as_object()) {
            for (field, value) in extra_map {
                after_map.insert(field.clone(), value.clone());
            }
        }
        let authority = AuthorityContext::permission(write.authority_permission())
            .map_err(|error| laravel::Error::new(500, error))?;
        Box::pin(audit_writer::write(
            AuditEvent::new(
                AuditActor::authenticated(&actor).with_authority(authority),
                write.action(),
                AuditOutcome::Success,
            )
            .subject(AuditSubject::Record(record.id))
            .changes(before, after_changes)
            .request_metadata(context.ip_address.clone(), context.user_agent.clone()),
        ))
        .await?;

        // Answer the stored row, re-read inside the
        // transaction, so the DTO (timestamps included) is
        // exactly what a later show returns.
        let stored = Record::query()
            .filter(Record::id.eq(record.id))
            .first()
            .await?
            .expect("the record was just updated in this transaction");
        Ok::<_, laravel::Error>(stored)
    }))
    .await
}
