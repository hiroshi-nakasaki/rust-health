//! The records endpoints (Records + Audit task 9 of 12):
//! `POST /api/v1/records`, `GET /api/v1/records` and
//! `GET /api/v1/records/{id}`, exactly per
//! `contracts/openapi.yaml` (`createRecord`, `listRecords`,
//! `getRecord`; records-and-data-ownership v1.1, audit v1.3).
//! The write operations (PATCH/archive/restore/transfer/assign,
//! task 10) and history (task 11) do not exist yet and still
//! answer the unknown-route 404/405 envelope; PLANNED drops
//! 9 -> 6 with this task.
//!
//! Gates are the contract's, mounted in `src/routes/api.rs`
//! inside the auth -> rate limit -> must-change order: reads
//! need `records:read` + fresh `manage_records`, creation
//! `records:write` + `manage_records`, attenuation-only and
//! fail-closed without a current token (`acting_as` included).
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
//! body's SHA-256 hash is stored, never the raw body. Reads
//! write no audit event (the spec asks for none here;
//! `audit.read` belongs to the audit reads).

use std::collections::BTreeMap;

use laravel::auth::Authenticated;
use laravel::db::{self, col};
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
use crate::support::access;
use crate::support::api_error::ApiError;
use crate::support::audit_writer::{
    self, AuditAction, AuditActor, AuditEvent, AuditOutcome, AuditSubject, AuthorityContext,
};

/// One record as the v1 API returns it — an explicit DTO,
/// exactly the contract's 17 keys, never the model serialized
/// directly. `updated_by_user_id` is always null in this task:
/// the task-8 schema has no such column and no edit operation
/// exists yet, so there is no last editor to name (the column
/// lands with the task-10 writes — a recorded gap).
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
            updated_by_user_id: None,
            archived_at: record.archived_at,
            archived_by_user_id: record.archived_by,
            created_at: record.created_at,
            updated_at: record.updated_at,
        }
    }
}

/// The record `ETag`: the quoted `version`, for the task-10
/// `If-Match` precondition (plan gap 11).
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
