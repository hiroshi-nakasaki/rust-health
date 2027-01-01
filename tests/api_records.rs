use std::sync::atomic::{AtomicU32, Ordering};

use app::models::{
    ActivityLog, IdempotencyKey, Person, Record, RecordAssignmentHistory, RecordOwnershipHistory, Unit, UnitType, User,
    UserUnit,
};
use app::support::api_tokens::{self, AUDIT_READ, RECORDS_READ, RECORDS_TRANSFER, RECORDS_WRITE, USERS_READ};
use app::support::audit_writer::AuditAction;
use app::support::national_code;
use laravel::db::{self, Json, col, values};
use laravel::model::{create, joined};
use laravel::testing::TestResponse;
use laravel::testing::prelude::*;
use laravel::time::Timestamp;
use serde_json::json;
use spatie_permission::PermissionRegistrar;

// Records + Audit tasks 9-11 of 12: `POST /api/v1/records`,
// `GET /api/v1/records`, `GET /api/v1/records/{id}`, the
// five writes `PATCH /api/v1/records/{id}`,
// `POST /api/v1/records/{id}/archive|restore|
// transfer-ownership|assign` and the record history
// `GET /api/v1/records/{id}/history` (PLANNED 9 -> 6 -> 1
// -> 0), exactly per `contracts/openapi.yaml`.
// Gates `records:read|write` + fresh `manage_records`,
// attenuation-only, fail-closed without a current token,
// inside auth -> rate limit -> must-change -> gate.
// Visibility is plan gap 12 (the spec over the task
// defaults): recording/subject/unit-owner inside
// accessibleUnitIds, or a completely unit-less record for
// its personal owner/creator/assignee only; no admin
// shortcut; out of scope is the identical 404
// `RECORD_NOT_FOUND`. Creation takes the creator only from
// the authenticated account, defaults the owner to the
// creator, refuses a referenced unit outside scope with
// `403 RELATED_UNIT_OUT_OF_SCOPE` (nonexistent identically)
// and a unit-less record owned by another user with
// `422 RECORD_SCOPE_REQUIRED`, and commits the record, its
// initial history rows, exactly one `record.created` audit
// event and the idempotency record atomically. Real tokens
// (`.token(...)`) throughout; `acting_as` only pins
// fail-closed.

const RECORD_KEYS: [&str; 17] = [
    "archived_at",
    "archived_by_user_id",
    "assignee_user_id",
    "created_at",
    "creator_user_id",
    "description",
    "id",
    "owner_id",
    "owner_type",
    "recording_unit_id",
    "status",
    "subject_unit_id",
    "title",
    "type",
    "updated_at",
    "updated_by_user_id",
    "version",
];

async fn make_person(u_id: Option<i64>) -> laravel::Result<Person> {
    static NEXT: AtomicU32 = AtomicU32::new(800_000_000);
    let prefix = NEXT.fetch_add(1, Ordering::SeqCst);
    create!(Person {
        n_code: national_code::with_check_digit(prefix),
        f_name: "test".to_string(),
        l_name: "user".to_string(),
        u_id,
        status: "active".to_string(),
    })
    .await
}

async fn make_user(u_id: Option<i64>) -> laravel::Result<User> {
    let person = make_person(u_id).await?;
    create!(User::factory() {
        n_code: person.n_code.clone(),
        password: "password123".to_string(),
    })
    .await
}

async fn grant(user: &User, permissions: &[&str]) -> laravel::Result<()> {
    let registrar = laravel::resolve::<PermissionRegistrar>().await?;
    for permission in permissions {
        registrar.for_model(user)?.give_permission_to(*permission).await?;
    }
    Ok(())
}

async fn assign_role(user: &User, role_name: &str) -> laravel::Result<()> {
    let registrar = laravel::resolve::<PermissionRegistrar>().await?;
    let role = registrar.find_role(role_name, "web", None).await?;
    registrar.for_model(user)?.assign_role(&role).await
}

async fn token_for(user: &User, abilities: &[&str]) -> laravel::Result<String> {
    let issued = api_tokens::issue(
        user,
        "flutter",
        abilities.iter().map(|ability| (*ability).to_string()).collect(),
    )
    .await?;
    Ok(issued.plain_text_token)
}

/// A caller who passes both record gates.
async fn records_token(user: &User) -> laravel::Result<String> {
    grant(user, &["manage_records"]).await?;
    token_for(user, &[RECORDS_READ, RECORDS_WRITE]).await
}

/// A caller who also passes the transfer dual gate.
async fn transfer_token(user: &User) -> laravel::Result<String> {
    grant(user, &["manage_records", "transfer_record_ownership"]).await?;
    token_for(user, &[RECORDS_READ, RECORDS_WRITE, RECORDS_TRANSFER]).await
}

async fn make_unit(name: &str, parent_id: Option<i64>) -> laravel::Result<Unit> {
    create!(Unit {
        name: name.to_string(),
        parent_id,
        unit_type: UnitType::factory(),
    })
    .await
}

async fn attach_to(user: &User, unit_id: i64) -> laravel::Result<()> {
    user.units()
        .attach((
            unit_id,
            joined!(UserUnit {
                role: "staff",
                is_primary: false
            }),
        ))
        .await?;
    Ok(())
}

fn assert_envelope(response: &TestResponse, status: u16, code: &str) {
    response.assert_status(status);
    let body = response.json();
    assert_eq!(body["code"], code, "envelope code: {body}");
}

fn assert_validation(response: &TestResponse, field: &str) {
    response.assert_status(422);
    let body = response.json();
    assert_eq!(body["code"], "VALIDATION_FAILED", "validation code: {body}");
    assert!(
        body["errors"][field]
            .as_array()
            .is_some_and(|messages| !messages.is_empty()),
        "errors.{field} names the field: {body}"
    );
}

fn record_ids(response: &TestResponse) -> Vec<i64> {
    response.assert_ok();
    response.json()["data"]
        .as_array()
        .expect("data is a list")
        .iter()
        .map(|row| row["id"].as_i64().expect("record id"))
        .collect()
}

async fn record_count() -> laravel::Result<usize> {
    Ok(Record::query().get().await?.len())
}

async fn created_audits() -> laravel::Result<Vec<ActivityLog>> {
    audits_of("record.created").await
}

async fn audits_of(action: &str) -> laravel::Result<Vec<ActivityLog>> {
    let mut rows = ActivityLog::query()
        .filter(ActivityLog::activity_type.eq(action))
        .get()
        .await?;
    rows.sort_by_key(|row| row.id);
    Ok(rows)
}

/// Every `record.*` audit row, oldest first.
async fn record_audits() -> laravel::Result<Vec<ActivityLog>> {
    let mut rows = Vec::new();
    for action in [
        "record.created",
        "record.updated",
        "record.archived",
        "record.restored",
        "record.ownership_transferred",
        "record.assigned",
    ] {
        rows.extend(audits_of(action).await?);
    }
    rows.sort_by_key(|row| row.id);
    Ok(rows)
}

/// Every `audit.read` row, oldest first.
async fn audit_read_rows() -> laravel::Result<Vec<ActivityLog>> {
    audits_of("audit.read").await
}

/// The event ids of a history page, in response order.
fn history_ids(response: &TestResponse) -> Vec<i64> {
    response.assert_ok();
    response.json()["data"]
        .as_array()
        .expect("data is a list")
        .iter()
        .map(|row| row["id"].as_i64().expect("event id"))
        .collect()
}

/// The actions of a history page, in response order.
fn history_actions(response: &TestResponse) -> Vec<String> {
    response.assert_ok();
    response.json()["data"]
        .as_array()
        .expect("data is a list")
        .iter()
        .map(|row| row["action"].as_str().expect("action").to_string())
        .collect()
}

/// One directly seeded audit event about a record (the
/// writer's output shape, plus deliberately inconsistent
/// snapshots the history read must fail closed on).
struct EventSeed {
    actor: i64,
    action: &'static str,
    record_id: i64,
    visibility: &'static str,
    units: Vec<i64>,
    occurred: &'static str,
    changes: serde_json::Value,
    authority: Option<serde_json::Value>,
}

async fn insert_record_event(seed: EventSeed) -> laravel::Result<ActivityLog> {
    let occurred_at: Timestamp = seed.occurred.parse().expect("seed instant parses");
    create!(ActivityLog {
        user_id: Some(seed.actor),
        actor_type: "user".to_string(),
        activity_type: seed.action.to_string(),
        subject_type: Some("Record".to_string()),
        subject_id: Some(seed.record_id),
        outcome: "SUCCESS".to_string(),
        description: AuditAction::from_code(seed.action)
            .expect("seed action is registered")
            .description()
            .to_string(),
        old_values: Some(json!({})),
        new_values: Some(json!({})),
        changes: seed.changes,
        request_id: Some("req-seed".to_string()),
        authority_context: seed.authority,
        ip_address: Some("127.0.0.1".to_string()),
        user_agent: Some("test".to_string()),
        visibility: seed.visibility.to_string(),
        visibility_unit_ids: Json(seed.units),
        occurred_at,
        recorded_at: occurred_at,
    })
    .await
}

async fn fresh_record(id: i64) -> laravel::Result<Record> {
    Record::query().find_or_fail(id).await
}

/// One `{field, before, after}` entry of an audit row.
fn audit_change<'a>(audit: &'a ActivityLog, field: &str) -> &'a serde_json::Value {
    audit
        .changes
        .as_array()
        .expect("changes is a list")
        .iter()
        .find(|change| change["field"] == field)
        .unwrap_or_else(|| panic!("no {field} change in {}", audit.changes))
}

async fn soft_delete(user: &User) -> laravel::Result<()> {
    db::table("users")
        .filter(col("id").eq(user.id))
        .update(values! { deleted_at: laravel::now() })
        .await?;
    Ok(())
}

async fn raw_sql(sql: &'static str) -> laravel::Result<()> {
    db::transaction(async move |tx| {
        tx.query(sql).statement().await?;
        Ok::<(), laravel::Error>(())
    })
    .await
}

/// A directly seeded record (visibility/list scenarios);
/// callers override the relations a scenario needs.
#[derive(Clone, Copy)]
struct Seed {
    title: &'static str,
    creator: i64,
    owner_type: &'static str,
    owner_id: i64,
    recording: Option<i64>,
    subject: Option<i64>,
    assignee: Option<i64>,
    archived: bool,
}

async fn seed_record(seed: Seed) -> laravel::Result<Record> {
    create!(Record {
        title: seed.title.to_string(),
        creator_user_id: seed.creator,
        owner_type: seed.owner_type.to_string(),
        owner_id: seed.owner_id,
        recording_unit_id: seed.recording,
        subject_unit_id: seed.subject,
        assignee_user_id: seed.assignee,
        status: if seed.archived {
            Record::STATUS_ARCHIVED.to_string()
        } else {
            Record::STATUS_ACTIVE.to_string()
        },
        archived_at: seed.archived.then(laravel::now),
        archived_by: seed.archived.then_some(seed.creator),
    })
    .await
}

#[laravel::test]
async fn gate_fails_closed_and_must_change_comes_first(app: Application) -> laravel::Result<()> {
    let caller = make_user(None).await?;
    let token = records_token(&caller).await?;

    // No token: the identical 401 on all three operations.
    assert_envelope(&app.get("/api/v1/records").await, 401, "AUTH_UNAUTHENTICATED");
    assert_envelope(
        &app.post("/api/v1/records").json(json!({ "title": "x" })).await,
        401,
        "AUTH_UNAUTHENTICATED",
    );
    assert_envelope(&app.get("/api/v1/records/1").await, 401, "AUTH_UNAUTHENTICATED");

    // `acting_as` (no current token): fail-closed 403, even
    // though the account holds the permission.
    assert_envelope(
        &app.get("/api/v1/records").acting_as(&caller).await,
        403,
        "AUTH_FORBIDDEN",
    );
    assert_envelope(
        &app.post("/api/v1/records")
            .acting_as(&caller)
            .json(json!({ "title": "x" }))
            .await,
        403,
        "AUTH_FORBIDDEN",
    );
    assert_envelope(
        &app.get("/api/v1/records/1").acting_as(&caller).await,
        403,
        "AUTH_FORBIDDEN",
    );

    // Ability without the permission, and the permission
    // without the ability, both refuse (attenuation-only).
    let ability_only = make_user(None).await?;
    let ability_token = token_for(&ability_only, &[RECORDS_READ, RECORDS_WRITE]).await?;
    assert_envelope(
        &app.get("/api/v1/records").token(&ability_token).await,
        403,
        "AUTH_FORBIDDEN",
    );
    assert_envelope(
        &app.post("/api/v1/records")
            .token(&ability_token)
            .json(json!({ "title": "x" }))
            .await,
        403,
        "AUTH_FORBIDDEN",
    );
    let wrong_ability = token_for(&caller, &[USERS_READ]).await?;
    assert_envelope(
        &app.get("/api/v1/records").token(&wrong_ability).await,
        403,
        "AUTH_FORBIDDEN",
    );
    // The read ability alone does not create, the write
    // ability alone does not read.
    let read_only = token_for(&caller, &[RECORDS_READ]).await?;
    assert_envelope(
        &app.post("/api/v1/records")
            .token(&read_only)
            .json(json!({ "title": "x" }))
            .await,
        403,
        "AUTH_FORBIDDEN",
    );
    let write_only = token_for(&caller, &[RECORDS_WRITE]).await?;
    assert_envelope(
        &app.get("/api/v1/records").token(&write_only).await,
        403,
        "AUTH_FORBIDDEN",
    );

    // Must-change is judged before the ability gate: a flagged
    // caller gets PASSWORD_CHANGE_REQUIRED even with a token
    // that would also fail the gate.
    db::table("users")
        .filter(col("id").eq(caller.id))
        .update(values! { must_change_password: true })
        .await?;
    assert_envelope(
        &app.get("/api/v1/records").token(&wrong_ability).await,
        403,
        "PASSWORD_CHANGE_REQUIRED",
    );
    assert_envelope(
        &app.get("/api/v1/records").token(&token).await,
        403,
        "PASSWORD_CHANGE_REQUIRED",
    );
    assert_envelope(
        &app.post("/api/v1/records")
            .token(&token)
            .json(json!({ "title": "x" }))
            .await,
        403,
        "PASSWORD_CHANGE_REQUIRED",
    );
    assert_eq!(record_count().await?, 0, "no refused request created a record");
    Ok(())
}

#[laravel::test]
async fn create_defaults_creator_dto_history_and_audit(app: Application) -> laravel::Result<()> {
    let unit = make_unit("unit-a", None).await?;
    let caller = make_user(Some(unit.id)).await?;
    attach_to(&caller, unit.id).await?;
    let assignee = make_user(None).await?;
    let token = records_token(&caller).await?;

    // Minimal create: owner defaults to the creator personally,
    // recording/subject stay null (never defaulted), creator
    // comes from the authenticated account.
    let response = app
        .post("/api/v1/records")
        .token(&token)
        .header("x-request-id", "req-record-create-1")
        .json(json!({
            "title": "  گزارش بازدید  ",
            "description": "شرح گزارش",
            "assignee_user_id": assignee.id,
        }))
        .await;
    response.assert_status(201);
    assert_eq!(response.header("etag"), Some("\"1\""));
    let data = response.json()["data"].clone();
    let mut keys: Vec<&str> = data
        .as_object()
        .expect("data is an object")
        .keys()
        .map(String::as_str)
        .collect();
    keys.sort_unstable();
    assert_eq!(keys, RECORD_KEYS, "exactly the contracted DTO keys");
    assert_eq!(data["type"], "general");
    assert_eq!(data["title"], "گزارش بازدید", "title is stored trimmed");
    assert_eq!(data["description"], "شرح گزارش");
    assert_eq!(data["status"], "active");
    assert_eq!(data["version"], 1);
    assert_eq!(data["creator_user_id"], caller.id);
    assert_eq!(data["owner_type"], "user");
    assert_eq!(data["owner_id"], caller.id);
    assert_eq!(data["recording_unit_id"], json!(null));
    assert_eq!(data["subject_unit_id"], json!(null));
    assert_eq!(data["assignee_user_id"], assignee.id);
    assert_eq!(data["updated_by_user_id"], json!(null));
    assert_eq!(data["archived_at"], json!(null));
    assert_eq!(data["archived_by_user_id"], json!(null));
    let record_id = data["id"].as_i64().expect("record id");

    // Initial history rows: ownership from nobody, assignment
    // from nobody, both by the creator, no reason.
    let ownership = RecordOwnershipHistory::query().get().await?;
    assert_eq!(ownership.len(), 1);
    assert_eq!(ownership[0].record_id, record_id);
    assert_eq!(ownership[0].from_owner_type, None);
    assert_eq!(ownership[0].from_owner_id, None);
    assert_eq!(ownership[0].to_owner_type, "user");
    assert_eq!(ownership[0].to_owner_id, caller.id);
    assert_eq!(ownership[0].changed_by_user_id, caller.id);
    assert_eq!(ownership[0].reason, None);
    let assignment = RecordAssignmentHistory::query().get().await?;
    assert_eq!(assignment.len(), 1);
    assert_eq!(assignment[0].record_id, record_id);
    assert_eq!(assignment[0].from_assignee_user_id, None);
    assert_eq!(assignment[0].to_assignee_user_id, Some(assignee.id));
    assert_eq!(assignment[0].changed_by_user_id, caller.id);

    // Exactly one record.created through the single writer:
    // actor/authority/subject/request-id, presence booleans
    // only (no title/description content, no n_code), and a
    // unit-less record snapshots hidden (fail-closed).
    let audits = created_audits().await?;
    assert_eq!(audits.len(), 1);
    let audit = &audits[0];
    assert_eq!(audit.user_id, Some(caller.id));
    assert_eq!(audit.subject_type.as_deref(), Some("Record"));
    assert_eq!(audit.subject_id, Some(record_id));
    assert_eq!(audit.outcome, "SUCCESS");
    assert_eq!(audit.request_id.as_deref(), Some("req-record-create-1"));
    assert_eq!(audit.visibility, "hidden");
    assert_eq!(audit.visibility_unit_ids.0, Vec::<i64>::new());
    let authority = audit.authority_context.clone().expect("authority recorded");
    assert_eq!(authority["type"], "permission");
    assert_eq!(authority["reference"], "manage_records");
    let stored = format!(
        "{} {} {}",
        audit.changes,
        audit.old_values.clone().unwrap_or(json!(null)),
        audit.new_values.clone().unwrap_or(json!(null))
    );
    assert!(stored.contains("title_present"), "presence recorded: {stored}");
    assert!(!stored.contains("گزارش"), "no title/description content: {stored}");
    assert!(!stored.contains(&caller.n_code), "no national code: {stored}");
    let changes = audit.changes.as_array().expect("changes is a list");
    assert!(
        changes
            .iter()
            .any(|change| change["field"] == "owner_id" && change["after"] == caller.id),
        "owner change recorded: {changes:?}"
    );

    // Show returns the same DTO with the version ETag; the
    // list contains it. Reads write no audit event.
    let shown = app.get(format!("/api/v1/records/{record_id}")).token(&token).await;
    shown.assert_ok();
    assert_eq!(shown.header("etag"), Some("\"1\""));
    assert_eq!(shown.json()["data"], data);
    assert_eq!(record_ids(&app.get("/api/v1/records").token(&token).await), [record_id]);
    assert_eq!(created_audits().await?.len(), 1, "reads write no record audit");

    // A unit-owned create with recording + subject: history to
    // the unit, snapshot is the record's units, sorted.
    let subject = make_unit("unit-b", Some(unit.id)).await?;
    let response = app
        .post("/api/v1/records")
        .token(&token)
        .json(json!({
            "type": "general",
            "title": "Unit record",
            "owner_type": "unit",
            "owner_id": unit.id,
            "recording_unit_id": unit.id,
            "subject_unit_id": subject.id,
        }))
        .await;
    response.assert_status(201);
    let unit_record_id = response.json()["data"]["id"].as_i64().expect("record id");
    assert_eq!(response.json()["data"]["description"], json!(null));
    let audits = created_audits().await?;
    assert_eq!(audits.len(), 2);
    assert_eq!(audits[1].subject_id, Some(unit_record_id));
    assert_eq!(audits[1].visibility, "units");
    let mut expected_units = vec![unit.id, subject.id];
    expected_units.sort_unstable();
    assert_eq!(audits[1].visibility_unit_ids.0, expected_units);
    // No assignee: no second assignment-history row.
    assert_eq!(RecordAssignmentHistory::query().get().await?.len(), 1);
    assert_eq!(RecordOwnershipHistory::query().get().await?.len(), 2);
    Ok(())
}

#[laravel::test]
async fn create_validation_and_scope_refusals(app: Application) -> laravel::Result<()> {
    let unit = make_unit("unit-a", None).await?;
    let outside = make_unit("unit-outside", None).await?;
    let caller = make_user(Some(unit.id)).await?;
    attach_to(&caller, unit.id).await?;
    let other = make_user(None).await?;
    let token = records_token(&caller).await?;
    let post = |body: serde_json::Value| {
        let app = &app;
        let token = &token;
        async move { app.post("/api/v1/records").token(token).json(body).await }
    };

    // A client-supplied creator (and version/status/archived/
    // id/timestamps) is an unknown field: 422 naming it, never
    // silently ignored, and the stored creator is always the
    // authenticated account (proven in the create test).
    for field in [
        "creator_user_id",
        "version",
        "status",
        "archived_at",
        "archived_by",
        "archived_by_user_id",
        "id",
        "created_at",
        "updated_by_user_id",
        "n_code",
    ] {
        let mut body = json!({ "title": "x" });
        body[field] = json!(1);
        assert_validation(&post(body).await, field);
    }

    // Type/title/description strictness.
    assert_validation(&post(json!({ "title": "x", "type": "ticket" })).await, "type");
    assert_validation(&post(json!({ "title": "x", "type": null })).await, "type");
    assert_validation(&post(json!({})).await, "title");
    assert_validation(&post(json!({ "title": "   " })).await, "title");
    assert_validation(&post(json!({ "title": "x".repeat(256) })).await, "title");
    assert_validation(&post(json!({ "title": 5 })).await, "title");
    assert_validation(
        &post(json!({ "title": "x", "description": "y".repeat(20_001) })).await,
        "description",
    );
    assert_validation(&post(json!({ "title": "x", "description": 5 })).await, "description");

    // Owner pair together or not at all; enum and id shape.
    assert_validation(&post(json!({ "title": "x", "owner_type": "user" })).await, "owner_id");
    assert_validation(
        &post(json!({ "title": "x", "owner_id": caller.id })).await,
        "owner_type",
    );
    assert_validation(
        &post(json!({ "title": "x", "owner_type": "person", "owner_id": caller.id })).await,
        "owner_type",
    );
    assert_validation(
        &post(json!({ "title": "x", "owner_type": "user", "owner_id": 0 })).await,
        "owner_id",
    );
    assert_validation(
        &post(json!({ "title": "x", "recording_unit_id": "1" })).await,
        "recording_unit_id",
    );
    assert_validation(
        &post(json!({ "title": "x", "subject_unit_id": -1 })).await,
        "subject_unit_id",
    );
    assert_validation(
        &post(json!({ "title": "x", "assignee_user_id": 0 })).await,
        "assignee_user_id",
    );

    // Referenced persons must exist and be active.
    assert_validation(
        &post(json!({ "title": "x", "assignee_user_id": 999_999 })).await,
        "assignee_user_id",
    );
    let deleted = make_user(None).await?;
    db::table("users")
        .filter(col("id").eq(deleted.id))
        .update(values! { deleted_at: laravel::now() })
        .await?;
    assert_validation(
        &post(json!({ "title": "x", "assignee_user_id": deleted.id })).await,
        "assignee_user_id",
    );
    assert_validation(
        &post(json!({
            "title": "x",
            "owner_type": "user",
            "owner_id": 999_999,
            "recording_unit_id": unit.id,
        }))
        .await,
        "owner_id",
    );
    assert_validation(
        &post(json!({
            "title": "x",
            "owner_type": "user",
            "owner_id": deleted.id,
            "recording_unit_id": unit.id,
        }))
        .await,
        "owner_id",
    );

    // A referenced unit outside scope and a nonexistent unit
    // are the identical 403 (existence never leaks beyond the
    // code), for owner, recording and subject alike.
    let out_of_scope = post(json!({
        "title": "x",
        "owner_type": "unit",
        "owner_id": outside.id,
    }))
    .await;
    assert_envelope(&out_of_scope, 403, "RELATED_UNIT_OUT_OF_SCOPE");
    let nonexistent = post(json!({
        "title": "x",
        "owner_type": "unit",
        "owner_id": 999_999,
    }))
    .await;
    assert_envelope(&nonexistent, 403, "RELATED_UNIT_OUT_OF_SCOPE");
    assert_eq!(out_of_scope.json(), nonexistent.json(), "identical refusal body");
    assert_envelope(
        &post(json!({ "title": "x", "recording_unit_id": outside.id })).await,
        403,
        "RELATED_UNIT_OUT_OF_SCOPE",
    );
    assert_envelope(
        &post(json!({ "title": "x", "subject_unit_id": 999_999 })).await,
        403,
        "RELATED_UNIT_OUT_OF_SCOPE",
    );

    // A unit-less record owned by another user needs scope.
    let scope_required = post(json!({
        "title": "x",
        "owner_type": "user",
        "owner_id": other.id,
    }))
    .await;
    scope_required.assert_status(422);
    assert_eq!(scope_required.json()["code"], "RECORD_SCOPE_REQUIRED");
    assert!(
        scope_required.json()["errors"]["scope"]
            .as_array()
            .is_some_and(|messages| !messages.is_empty()),
        "errors.scope names the missing scope: {}",
        scope_required.json()
    );

    assert_eq!(record_count().await?, 0, "every refusal created nothing");
    assert_eq!(created_audits().await?.len(), 0);

    // The same other-owner record WITH a recording unit in
    // scope, and a unit owner in scope, both create.
    post(json!({
        "title": "for other",
        "owner_type": "user",
        "owner_id": other.id,
        "recording_unit_id": unit.id,
    }))
    .await
    .assert_status(201);
    post(json!({
        "title": "for unit",
        "owner_type": "unit",
        "owner_id": unit.id,
    }))
    .await
    .assert_status(201);
    assert_eq!(record_count().await?, 2);
    Ok(())
}

#[laravel::test]
async fn visibility_list_and_show_matrix(app: Application) -> laravel::Result<()> {
    let parent = make_unit("parent", None).await?;
    let child = make_unit("child", Some(parent.id)).await?;
    let outside = make_unit("outside", None).await?;
    let caller = make_user(Some(parent.id)).await?;
    attach_to(&caller, parent.id).await?;
    let other = make_user(None).await?;
    let token = records_token(&caller).await?;

    let base = Seed {
        title: "seed",
        creator: other.id,
        owner_type: "user",
        owner_id: other.id,
        recording: None,
        subject: None,
        assignee: None,
        archived: false,
    };
    // Visible through a unit relation (descendants included).
    let unit_owner = seed_record(Seed {
        owner_type: "unit",
        owner_id: parent.id,
        ..base
    })
    .await?;
    let recording_child = seed_record(Seed {
        recording: Some(child.id),
        ..base
    })
    .await?;
    let subject = seed_record(Seed {
        subject: Some(parent.id),
        ..base
    })
    .await?;
    // A unit record outside scope stays invisible even to its
    // creator and assignee (the transferred-away shape).
    let transferred = seed_record(Seed {
        creator: caller.id,
        owner_type: "unit",
        owner_id: outside.id,
        recording: Some(outside.id),
        assignee: Some(caller.id),
        ..base
    })
    .await?;
    // Unit-less: owner, creator and assignee each see it; an
    // unrelated caller does not.
    let personal_owner = seed_record(Seed {
        owner_id: caller.id,
        ..base
    })
    .await?;
    let personal_creator = seed_record(Seed {
        creator: caller.id,
        ..base
    })
    .await?;
    let personal_assignee = seed_record(Seed {
        assignee: Some(caller.id),
        ..base
    })
    .await?;
    let unrelated = seed_record(Seed { ..base }).await?;
    // Archived: out of the default list, still showable.
    let archived_unit = seed_record(Seed {
        owner_type: "unit",
        owner_id: parent.id,
        archived: true,
        ..base
    })
    .await?;
    let archived_personal = seed_record(Seed {
        owner_id: caller.id,
        archived: true,
        ..base
    })
    .await?;

    let mut listed = record_ids(&app.get("/api/v1/records?per_page=100").token(&token).await);
    listed.sort_unstable();
    let mut expected = vec![
        unit_owner.id,
        recording_child.id,
        subject.id,
        personal_owner.id,
        personal_creator.id,
        personal_assignee.id,
    ];
    expected.sort_unstable();
    assert_eq!(listed, expected, "default list is exactly the visible active set");

    let mut archived_listed = record_ids(
        &app.get("/api/v1/records?status=archived&per_page=100")
            .token(&token)
            .await,
    );
    archived_listed.sort_unstable();
    let mut expected_archived = vec![archived_unit.id, archived_personal.id];
    expected_archived.sort_unstable();
    assert_eq!(archived_listed, expected_archived);

    for visible in [
        unit_owner.id,
        recording_child.id,
        subject.id,
        personal_owner.id,
        personal_creator.id,
        personal_assignee.id,
        archived_unit.id,
        archived_personal.id,
    ] {
        app.get(format!("/api/v1/records/{visible}"))
            .token(&token)
            .await
            .assert_ok();
    }

    // Out of scope, missing, non-numeric, zero and negative
    // are the identical 404 body.
    let reference = app.get("/api/v1/records/999999").token(&token).await;
    assert_envelope(&reference, 404, "RECORD_NOT_FOUND");
    for path in [
        format!("/api/v1/records/{}", transferred.id),
        format!("/api/v1/records/{}", unrelated.id),
        "/api/v1/records/abc".to_string(),
        "/api/v1/records/0".to_string(),
        "/api/v1/records/-1".to_string(),
    ] {
        let response = app.get(&path).token(&token).await;
        assert_envelope(&response, 404, "RECORD_NOT_FOUND");
        assert_eq!(response.json(), reference.json(), "identical 404 for {path}");
    }

    // An empty unit scope sees only its unit-less personal
    // records; an admin with no memberships sees nothing (no
    // admin shortcut).
    let empty_scope = make_user(None).await?;
    let empty_token = records_token(&empty_scope).await?;
    assert_eq!(
        record_ids(&app.get("/api/v1/records").token(&empty_token).await),
        Vec::<i64>::new()
    );
    let admin = make_user(None).await?;
    assign_role(&admin, "admin").await?;
    let admin_token = token_for(&admin, &[RECORDS_READ, RECORDS_WRITE]).await?;
    assert_eq!(
        record_ids(&app.get("/api/v1/records?per_page=100").token(&admin_token).await),
        Vec::<i64>::new(),
        "admin role alone opens no record"
    );
    assert_envelope(
        &app.get(format!("/api/v1/records/{}", unit_owner.id))
            .token(&admin_token)
            .await,
        404,
        "RECORD_NOT_FOUND",
    );
    Ok(())
}

#[laravel::test]
async fn list_filters_sort_pagination_are_strict(app: Application) -> laravel::Result<()> {
    let unit = make_unit("unit-a", None).await?;
    let caller = make_user(Some(unit.id)).await?;
    attach_to(&caller, unit.id).await?;
    let other = make_user(None).await?;
    let token = records_token(&caller).await?;

    let mut ids = Vec::new();
    for (title, assignee) in [
        ("Alpha report", Some(other.id)),
        ("Alpha summary", None),
        ("Beta report", Some(caller.id)),
        ("Gamma note", None),
        ("Delta note", None),
    ] {
        let record = seed_record(Seed {
            title,
            creator: caller.id,
            owner_type: "unit",
            owner_id: unit.id,
            recording: Some(unit.id),
            subject: None,
            assignee,
            archived: false,
        })
        .await?;
        ids.push(record.id);
    }

    // Default order is created_at desc (id desc on ties); the
    // one pagination shape carries data + meta + links.
    let page = app.get("/api/v1/records?per_page=2&page=2").token(&token).await;
    page.assert_ok();
    let body = page.json();
    assert_eq!(body["meta"]["current_page"], 2);
    assert_eq!(body["meta"]["per_page"], 2);
    assert_eq!(body["meta"]["total"], 5);
    assert_eq!(body["meta"]["last_page"], 3);
    assert!(body["links"]["first"].is_string());
    assert!(body["links"]["last"].is_string());
    assert!(body["links"]["prev"].is_string());
    assert!(body["links"]["next"].is_string());
    assert_eq!(record_ids(&page), [ids[2], ids[1]]);
    assert_eq!(
        record_ids(&app.get("/api/v1/records").token(&token).await),
        [ids[4], ids[3], ids[2], ids[1], ids[0]],
        "default sort is newest first"
    );

    // Filters only narrow; search needs every word in the title.
    assert_eq!(
        record_ids(&app.get("/api/v1/records?search=Alpha%20report").token(&token).await),
        [ids[0]]
    );
    assert_eq!(
        record_ids(&app.get("/api/v1/records?search=%20%20").token(&token).await).len(),
        5,
        "a blank search is ignored"
    );
    assert_eq!(
        record_ids(
            &app.get(format!("/api/v1/records?assignee_user_id={}", other.id))
                .token(&token)
                .await
        ),
        [ids[0]]
    );
    assert_eq!(
        record_ids(
            &app.get(format!("/api/v1/records?creator_user_id={}", caller.id))
                .token(&token)
                .await
        )
        .len(),
        5
    );
    assert_eq!(
        record_ids(
            &app.get(format!(
                "/api/v1/records?owner_type=unit&owner_id={}&recording_unit_id={}&type=general&status=active",
                unit.id, unit.id
            ))
            .token(&token)
            .await
        )
        .len(),
        5
    );
    assert_eq!(
        record_ids(
            &app.get(format!("/api/v1/records?subject_unit_id={}", unit.id))
                .token(&token)
                .await
        ),
        Vec::<i64>::new()
    );

    // Allowlisted sorts both ways.
    assert_eq!(
        record_ids(&app.get("/api/v1/records?sort=title&direction=asc").token(&token).await),
        [ids[0], ids[1], ids[2], ids[4], ids[3]]
    );
    assert_eq!(
        record_ids(&app.get("/api/v1/records?sort=id&direction=asc").token(&token).await),
        ids
    );

    // Strict 422s, each naming its field; never a clamp.
    for (query, field) in [
        ("page=0", "page"),
        ("page=abc", "page"),
        ("per_page=0", "per_page"),
        ("per_page=101", "per_page"),
        ("per_page=abc", "per_page"),
        ("type=ticket", "type"),
        ("status=deleted", "status"),
        ("owner_type=person", "owner_type"),
        ("owner_id=1", "owner_type"),
        ("recording_unit_id=abc", "recording_unit_id"),
        ("subject_unit_id=0", "subject_unit_id"),
        ("assignee_user_id=-1", "assignee_user_id"),
        ("creator_user_id=1.5", "creator_user_id"),
        ("sort=owner_id", "sort"),
        ("direction=sideways", "direction"),
        ("bogus=1", "bogus"),
        ("status=active&status=archived", "status"),
    ] {
        assert_validation(&app.get(format!("/api/v1/records?{query}")).token(&token).await, field);
    }
    Ok(())
}

#[laravel::test]
async fn create_idempotency_replay_conflict_and_key_scope(app: Application) -> laravel::Result<()> {
    let caller = make_user(None).await?;
    let token = records_token(&caller).await?;
    let body = json!({ "title": "Idempotent record" });

    let first = app
        .post("/api/v1/records")
        .token(&token)
        .header("idempotency-key", "create-record-0001")
        .json(body.clone())
        .await;
    first.assert_status(201);
    let first_etag = first.header("etag").expect("ETag").to_string();

    // Same key, same body: the same 201, no second record,
    // history row or audit event.
    let replay = app
        .post("/api/v1/records")
        .token(&token)
        .header("idempotency-key", "create-record-0001")
        .json(body.clone())
        .await;
    replay.assert_status(201);
    assert_eq!(replay.json(), first.json());
    assert_eq!(replay.header("etag"), Some(first_etag.as_str()));
    assert_eq!(record_count().await?, 1);
    assert_eq!(created_audits().await?.len(), 1);
    assert_eq!(RecordOwnershipHistory::query().get().await?.len(), 1);

    // Same key, different body: 409, still one record.
    assert_envelope(
        &app.post("/api/v1/records")
            .token(&token)
            .header("idempotency-key", "create-record-0001")
            .json(json!({ "title": "Different" }))
            .await,
        409,
        "CONFLICT",
    );
    assert_eq!(record_count().await?, 1);

    // The stored row keeps only the body hash (64 hex chars),
    // never the raw request body.
    let stored = IdempotencyKey::query().first().await?.expect("key row stored");
    assert_eq!(stored.route, "POST /api/v1/records");
    assert_eq!(stored.request_hash.len(), 64);
    assert!(stored.request_hash.chars().all(|c| c.is_ascii_hexdigit()));
    assert_eq!(stored.response_status, Some(201));

    // Another user with the same key and body is independent.
    let other = make_user(None).await?;
    let other_token = records_token(&other).await?;
    let other_first = app
        .post("/api/v1/records")
        .token(&other_token)
        .header("idempotency-key", "create-record-0001")
        .json(body.clone())
        .await;
    other_first.assert_status(201);
    assert_ne!(other_first.json()["data"]["id"], first.json()["data"]["id"]);
    assert_eq!(other_first.json()["data"]["creator_user_id"], other.id);
    assert_eq!(record_count().await?, 2);

    // A malformed key is a 422 before anything is created.
    assert_validation(
        &app.post("/api/v1/records")
            .token(&token)
            .header("idempotency-key", "short")
            .json(body.clone())
            .await,
        "idempotency_key",
    );
    assert_validation(
        &app.post("/api/v1/records")
            .token(&token)
            .header("idempotency-key", "x".repeat(129))
            .json(body.clone())
            .await,
        "idempotency_key",
    );

    // A refused creation does not burn its key.
    assert_validation(
        &app.post("/api/v1/records")
            .token(&token)
            .header("idempotency-key", "create-record-0002")
            .json(json!({ "title": "" }))
            .await,
        "title",
    );
    app.post("/api/v1/records")
        .token(&token)
        .header("idempotency-key", "create-record-0002")
        .json(json!({ "title": "Second record" }))
        .await
        .assert_status(201);

    // After the 24-hour retention the key is free again, even
    // for a different body.
    db::table("idempotency_keys")
        .filter(col("user_id").eq(caller.id))
        .filter(col("key").eq("create-record-0001"))
        .update(values! { expires_at: laravel::now() - laravel::time::ToSpan::hours(1) })
        .await?;
    app.post("/api/v1/records")
        .token(&token)
        .header("idempotency-key", "create-record-0001")
        .json(json!({ "title": "Reused key record" }))
        .await
        .assert_status(201);
    assert_eq!(record_count().await?, 4);
    assert_eq!(created_audits().await?.len(), 4);
    Ok(())
}

#[laravel::test]
async fn create_is_atomic_when_audit_or_history_fails(app: Application) -> laravel::Result<()> {
    let caller = make_user(None).await?;
    let assignee = make_user(None).await?;
    let token = records_token(&caller).await?;
    let body = json!({ "title": "Atomic record", "assignee_user_id": assignee.id });

    // A failing audit write rolls the whole creation back:
    // no record, no history, no idempotency row, 500 with no
    // data — and the same key succeeds once the fault clears.
    raw_sql(
        "CREATE FUNCTION fail_record_created() RETURNS trigger AS $$ \
         BEGIN RAISE EXCEPTION 'audit unavailable'; END; $$ LANGUAGE plpgsql",
    )
    .await?;
    raw_sql(
        "CREATE TRIGGER fail_record_created BEFORE INSERT ON activity_logs \
         FOR EACH ROW WHEN (NEW.type = 'record.created') \
         EXECUTE FUNCTION fail_record_created()",
    )
    .await?;
    let failed = app
        .post("/api/v1/records")
        .token(&token)
        .header("idempotency-key", "atomic-record-0001")
        .json(body.clone())
        .await;
    assert_envelope(&failed, 500, "SERVER_ERROR");
    assert_eq!(record_count().await?, 0);
    assert_eq!(RecordOwnershipHistory::query().get().await?.len(), 0);
    assert_eq!(RecordAssignmentHistory::query().get().await?.len(), 0);
    assert_eq!(IdempotencyKey::query().get().await?.len(), 0);
    raw_sql("DROP TRIGGER fail_record_created ON activity_logs").await?;
    raw_sql("DROP FUNCTION fail_record_created()").await?;

    app.post("/api/v1/records")
        .token(&token)
        .header("idempotency-key", "atomic-record-0001")
        .json(body.clone())
        .await
        .assert_status(201);
    assert_eq!(record_count().await?, 1);
    assert_eq!(created_audits().await?.len(), 1);

    // A failing history write likewise leaves no record and
    // no audit event behind.
    raw_sql(
        "CREATE FUNCTION fail_assignment_history() RETURNS trigger AS $$ \
         BEGIN RAISE EXCEPTION 'history unavailable'; END; $$ LANGUAGE plpgsql",
    )
    .await?;
    raw_sql(
        "CREATE TRIGGER fail_assignment_history BEFORE INSERT ON record_assignment_history \
         FOR EACH ROW EXECUTE FUNCTION fail_assignment_history()",
    )
    .await?;
    let failed = app.post("/api/v1/records").token(&token).json(body).await;
    assert_envelope(&failed, 500, "SERVER_ERROR");
    assert_eq!(record_count().await?, 1, "the failed creation left no record");
    assert_eq!(created_audits().await?.len(), 1, "and no audit event");
    raw_sql("DROP TRIGGER fail_assignment_history ON record_assignment_history").await?;
    raw_sql("DROP FUNCTION fail_assignment_history()").await?;
    Ok(())
}

#[laravel::test]
async fn history_is_routed_and_audit_read_follows_the_record(app: Application) -> laravel::Result<()> {
    let unit = make_unit("unit-a", None).await?;
    let outside = make_unit("unit-outside", None).await?;
    let caller = make_user(Some(unit.id)).await?;
    attach_to(&caller, unit.id).await?;
    grant(&caller, &["manage_records", "view_audit"]).await?;
    let token = token_for(&caller, &[RECORDS_READ, RECORDS_WRITE, AUDIT_READ]).await?;

    let created = app
        .post("/api/v1/records")
        .token(&token)
        .json(json!({
            "title": "Unit record",
            "owner_type": "unit",
            "owner_id": unit.id,
            "recording_unit_id": unit.id,
        }))
        .await;
    created.assert_status(201);
    let record_id = created.json()["data"]["id"].as_i64().expect("record id");

    // The task-11 history operation is routed behind the
    // read gate: a guest answers the identical 401, and the
    // caller in scope sees the creation event (newest first,
    // one page). Its own `audit.read` row is not in its own
    // response.
    assert_envelope(
        &app.get(format!("/api/v1/records/{record_id}/history")).await,
        401,
        "AUTH_UNAUTHENTICATED",
    );
    let history = app
        .get(format!("/api/v1/records/{record_id}/history"))
        .token(&token)
        .await;
    assert_eq!(history_actions(&history), ["record.created"]);
    assert_eq!(history.json()["meta"]["total"], 1);

    // The record.created event is readable through the audit
    // API while the record's units are in scope (snapshot
    // ceiling + current owner)…
    let events = app
        .get("/api/v1/audit-events?subject_type=Record&action=record.created")
        .token(&token)
        .await;
    events.assert_ok();
    let rows = events.json()["data"].as_array().expect("data is a list").clone();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0]["subject_id"], record_id);

    // …and leaves with the record when it is transferred out
    // of scope: the snapshot never widens, the current owner
    // governs. (Direct row update: the API transfer refuses a
    // unit owner outside the caller's scope, so this shape
    // arrives only through another caller's transfer.)
    db::table("records")
        .filter(col("id").eq(record_id))
        .update(values! {
            owner_id: outside.id,
            recording_unit_id: outside.id,
        })
        .await?;
    assert_envelope(
        &app.get(format!("/api/v1/records/{record_id}")).token(&token).await,
        404,
        "RECORD_NOT_FOUND",
    );
    // The history leaves with the record too: the identical
    // 404, no event returned.
    assert_envelope(
        &app.get(format!("/api/v1/records/{record_id}/history"))
            .token(&token)
            .await,
        404,
        "RECORD_NOT_FOUND",
    );
    let events = app
        .get("/api/v1/audit-events?subject_type=Record&action=record.created")
        .token(&token)
        .await;
    events.assert_ok();
    assert_eq!(
        events.json()["data"].as_array().expect("data is a list").len(),
        0,
        "the event left with the record"
    );
    Ok(())
}

// ---------------------------------------------------------------------
// Task 10 of 12: the five record writes.
// ---------------------------------------------------------------------

#[laravel::test]
async fn write_gates_fail_closed_and_transfer_needs_the_dual_gate(app: Application) -> laravel::Result<()> {
    let unit = make_unit("unit-a", None).await?;
    let caller = make_user(Some(unit.id)).await?;
    attach_to(&caller, unit.id).await?;
    let token = records_token(&caller).await?;
    let other = make_user(None).await?;
    let record = seed_record(Seed {
        title: "gated",
        creator: caller.id,
        owner_type: "unit",
        owner_id: unit.id,
        recording: None,
        subject: None,
        assignee: None,
        archived: false,
    })
    .await?;
    let patch_path = format!("/api/v1/records/{}", record.id);
    let action_path = |action: &str| format!("/api/v1/records/{}/{action}", record.id);

    // No token: the identical 401 on all five writes.
    assert_envelope(
        &app.patch(&patch_path)
            .header("if-match", "\"1\"")
            .json(json!({ "title": "x" }))
            .await,
        401,
        "AUTH_UNAUTHENTICATED",
    );
    for action in ["archive", "restore"] {
        assert_envelope(&app.post(action_path(action)).await, 401, "AUTH_UNAUTHENTICATED");
    }
    assert_envelope(
        &app.post(action_path("transfer-ownership"))
            .json(json!({ "owner_type": "user", "owner_id": other.id, "reason": "r" }))
            .await,
        401,
        "AUTH_UNAUTHENTICATED",
    );
    assert_envelope(
        &app.post(action_path("assign"))
            .json(json!({ "assignee_user_id": other.id }))
            .await,
        401,
        "AUTH_UNAUTHENTICATED",
    );

    // `acting_as` (no current token): fail-closed 403 on all
    // five, even though the account holds `manage_records`.
    assert_envelope(
        &app.patch(&patch_path)
            .acting_as(&caller)
            .header("if-match", "\"1\"")
            .json(json!({ "title": "x" }))
            .await,
        403,
        "AUTH_FORBIDDEN",
    );
    for action in ["archive", "restore", "transfer-ownership", "assign"] {
        assert_envelope(
            &app.post(action_path(action)).acting_as(&caller).json(json!({})).await,
            403,
            "AUTH_FORBIDDEN",
        );
    }

    // Ability without the permission, and the read ability
    // alone, both refuse the writes (attenuation-only).
    let ability_only = make_user(Some(unit.id)).await?;
    attach_to(&ability_only, unit.id).await?;
    let ability_token = token_for(&ability_only, &[RECORDS_READ, RECORDS_WRITE, RECORDS_TRANSFER]).await?;
    assert_envelope(
        &app.patch(&patch_path)
            .token(&ability_token)
            .header("if-match", "\"1\"")
            .json(json!({ "title": "x" }))
            .await,
        403,
        "AUTH_FORBIDDEN",
    );
    assert_envelope(
        &app.post(action_path("archive")).token(&ability_token).await,
        403,
        "AUTH_FORBIDDEN",
    );
    let read_only = token_for(&caller, &[RECORDS_READ]).await?;
    assert_envelope(
        &app.post(action_path("assign"))
            .token(&read_only)
            .json(json!({ "assignee_user_id": other.id }))
            .await,
        403,
        "AUTH_FORBIDDEN",
    );

    // The transfer dual gate: every proper subset refuses.
    // (a) `manage_records` + `records:write` alone (the plain
    // write gate) cannot transfer.
    assert_envelope(
        &app.post(action_path("transfer-ownership"))
            .token(&token)
            .json(json!({ "owner_type": "user", "owner_id": other.id, "reason": "r" }))
            .await,
        403,
        "AUTH_FORBIDDEN",
    );
    // (b) Both permissions but no `records:transfer` ability.
    let both_perms = make_user(Some(unit.id)).await?;
    attach_to(&both_perms, unit.id).await?;
    grant(&both_perms, &["manage_records", "transfer_record_ownership"]).await?;
    let write_only = token_for(&both_perms, &[RECORDS_WRITE]).await?;
    assert_envelope(
        &app.post(action_path("transfer-ownership"))
            .token(&write_only)
            .json(json!({ "owner_type": "user", "owner_id": other.id, "reason": "r" }))
            .await,
        403,
        "AUTH_FORBIDDEN",
    );
    // (c) Both abilities but only the transfer permission: the
    // special permission never substitutes for visibility.
    let transfer_perm_only = make_user(Some(unit.id)).await?;
    attach_to(&transfer_perm_only, unit.id).await?;
    grant(&transfer_perm_only, &["transfer_record_ownership"]).await?;
    let both_abilities = token_for(&transfer_perm_only, &[RECORDS_WRITE, RECORDS_TRANSFER]).await?;
    assert_envelope(
        &app.post(action_path("transfer-ownership"))
            .token(&both_abilities)
            .json(json!({ "owner_type": "user", "owner_id": other.id, "reason": "r" }))
            .await,
        403,
        "AUTH_FORBIDDEN",
    );
    // (d) Both permissions but only the transfer ability.
    let transfer_ability_only = token_for(&both_perms, &[RECORDS_TRANSFER]).await?;
    assert_envelope(
        &app.post(action_path("transfer-ownership"))
            .token(&transfer_ability_only)
            .json(json!({ "owner_type": "user", "owner_id": other.id, "reason": "r" }))
            .await,
        403,
        "AUTH_FORBIDDEN",
    );
    assert_eq!(
        fresh_record(record.id).await?.version,
        1,
        "no refused write changed the record"
    );
    assert_eq!(record_audits().await?.len(), 0, "no refused write audited");

    // Must-change is judged before the gate, on the writes too.
    db::table("users")
        .filter(col("id").eq(caller.id))
        .update(values! { must_change_password: true })
        .await?;
    assert_envelope(
        &app.patch(&patch_path)
            .token(&read_only)
            .header("if-match", "\"1\"")
            .json(json!({ "title": "x" }))
            .await,
        403,
        "PASSWORD_CHANGE_REQUIRED",
    );
    assert_envelope(
        &app.post(action_path("archive")).token(&token).await,
        403,
        "PASSWORD_CHANGE_REQUIRED",
    );

    // The full dual gate transfers.
    let dual = token_for(&both_perms, &[RECORDS_READ, RECORDS_WRITE, RECORDS_TRANSFER]).await?;
    let transferred = app
        .post(action_path("transfer-ownership"))
        .token(&dual)
        .json(json!({ "owner_type": "user", "owner_id": other.id, "reason": "واگذاری" }))
        .await;
    transferred.assert_ok();
    assert_eq!(transferred.json()["data"]["owner_type"], "user");
    assert_eq!(transferred.json()["data"]["owner_id"], other.id);
    assert_eq!(transferred.json()["data"]["version"], 2);
    Ok(())
}

#[laravel::test]
async fn patch_edit_noop_if_match_and_strict_validation(app: Application) -> laravel::Result<()> {
    let unit = make_unit("unit-a", None).await?;
    let caller = make_user(Some(unit.id)).await?;
    attach_to(&caller, unit.id).await?;
    let second = make_user(Some(unit.id)).await?;
    attach_to(&second, unit.id).await?;
    let token = records_token(&caller).await?;
    let second_token = records_token(&second).await?;
    let record = seed_record(Seed {
        title: "عنوان نخست",
        creator: caller.id,
        owner_type: "unit",
        owner_id: unit.id,
        recording: Some(unit.id),
        subject: None,
        assignee: None,
        archived: false,
    })
    .await?;
    let path = format!("/api/v1/records/{}", record.id);
    let patch = |token: &str, if_match: Option<&str>, body: serde_json::Value| {
        let app = &app;
        let path = &path;
        let token = token.to_string();
        let if_match = if_match.map(str::to_string);
        async move {
            let request = app.patch(path).token(&token);
            let request = match &if_match {
                Some(value) => request.header("if-match", value),
                None => request,
            };
            request.json(body).await
        }
    };

    // An effective edit: title trimmed, description set,
    // version +1 exactly, last editor recorded, relations and
    // creator untouched, exactly one record.updated whose
    // changes carry changed-booleans and the final envelope —
    // never the content or a national code.
    let edited = patch(
        &token,
        Some("\"1\""),
        json!({ "title": "  عنوان تازه  ", "description": "شرح تازه" }),
    )
    .await;
    edited.assert_ok();
    assert_eq!(edited.header("etag"), Some("\"2\""));
    let data = edited.json()["data"].clone();
    assert_eq!(data["title"], "عنوان تازه");
    assert_eq!(data["description"], "شرح تازه");
    assert_eq!(data["version"], 2);
    assert_eq!(data["updated_by_user_id"], caller.id);
    assert_eq!(data["creator_user_id"], caller.id);
    assert_eq!(data["owner_type"], "unit");
    assert_eq!(data["owner_id"], unit.id);
    assert_eq!(data["recording_unit_id"], unit.id);
    let audits = audits_of("record.updated").await?;
    assert_eq!(audits.len(), 1);
    let audit = &audits[0];
    assert_eq!(audit.user_id, Some(caller.id));
    assert_eq!(audit.subject_type.as_deref(), Some("Record"));
    assert_eq!(audit.subject_id, Some(record.id));
    assert_eq!(audit.visibility, "units");
    assert_eq!(audit.visibility_unit_ids.0, [unit.id]);
    assert_eq!(audit_change(audit, "version")["before"], 1);
    assert_eq!(audit_change(audit, "version")["after"], 2);
    assert_eq!(audit_change(audit, "title_changed")["after"], true);
    assert_eq!(audit_change(audit, "description_changed")["after"], true);
    assert_eq!(audit_change(audit, "description_present")["before"], false);
    assert_eq!(audit_change(audit, "description_present")["after"], true);
    assert_eq!(audit_change(audit, "owner_id")["after"], unit.id);
    assert_eq!(audit_change(audit, "status")["after"], "active");
    let stored = format!("{} {}", audit.changes, audit.new_values.clone().unwrap_or(json!(null)));
    assert!(!stored.contains("عنوان"), "no title content in audit: {stored}");
    assert!(!stored.contains("شرح"), "no description content in audit: {stored}");
    assert!(!stored.contains(&caller.n_code), "no national code in audit: {stored}");
    let authority = audit.authority_context.clone().expect("authority recorded");
    assert_eq!(authority["reference"], "manage_records");

    // A no-op patch by another in-scope caller: 200, version
    // and last editor unchanged, no second audit row.
    let noop = patch(
        &second_token,
        Some("\"2\""),
        json!({ "title": "عنوان تازه", "description": "شرح تازه" }),
    )
    .await;
    noop.assert_ok();
    assert_eq!(noop.header("etag"), Some("\"2\""));
    assert_eq!(noop.json()["data"]["version"], 2);
    assert_eq!(noop.json()["data"]["updated_by_user_id"], caller.id);
    assert_eq!(
        audits_of("record.updated").await?.len(),
        1,
        "a no-op writes no audit row"
    );

    // Stale If-Match: 409, nothing changes, no audit row.
    assert_envelope(
        &patch(&token, Some("\"1\""), json!({ "title": "دیگر" })).await,
        409,
        "RECORD_VERSION_CONFLICT",
    );
    assert_envelope(
        &patch(&token, Some("\"0\""), json!({ "title": "دیگر" })).await,
        409,
        "RECORD_VERSION_CONFLICT",
    );
    // Missing or malformed If-Match: 422 naming if_match.
    assert_validation(&patch(&token, None, json!({ "title": "x" })).await, "if_match");
    for malformed in ["2", "\"x\"", "\"\"", "W/\"2\"", "\"2", "\"-1\"", "\"2.0\""] {
        assert_validation(
            &patch(&token, Some(malformed), json!({ "title": "x" })).await,
            "if_match",
        );
    }
    let fresh = fresh_record(record.id).await?;
    assert_eq!(fresh.title, "عنوان تازه");
    assert_eq!(fresh.version, 2);
    assert_eq!(audits_of("record.updated").await?.len(), 1);

    // Forged/unknown fields are named 422s, never ignored —
    // owner/recording/subject/assignee change only through
    // their own operations.
    for field in [
        "creator_user_id",
        "owner_type",
        "owner_id",
        "recording_unit_id",
        "subject_unit_id",
        "assignee_user_id",
        "status",
        "version",
        "archived_at",
        "archived_by_user_id",
        "updated_by_user_id",
        "id",
        "type",
        "created_at",
        "n_code",
    ] {
        let mut body = json!({ "title": "x" });
        body[field] = json!(1);
        assert_validation(&patch(&token, Some("\"2\""), body).await, field);
    }
    // At least one field; title/description strictness.
    let empty = patch(&token, Some("\"2\""), json!({})).await;
    assert_validation(&empty, "title");
    assert_validation(&empty, "description");
    assert_validation(&patch(&token, Some("\"2\""), json!({ "title": "   " })).await, "title");
    assert_validation(
        &patch(&token, Some("\"2\""), json!({ "title": "x".repeat(256) })).await,
        "title",
    );
    assert_validation(&patch(&token, Some("\"2\""), json!({ "title": null })).await, "title");
    assert_validation(
        &patch(&token, Some("\"2\""), json!({ "description": "y".repeat(20_001) })).await,
        "description",
    );
    assert_validation(
        &patch(&token, Some("\"2\""), json!({ "description": 5 })).await,
        "description",
    );
    assert_eq!(fresh_record(record.id).await?.version, 2, "refusals changed nothing");

    // Clearing the description is an effective edit; a
    // title-only edit then keeps it cleared.
    let cleared = patch(&token, Some("\"2\""), json!({ "description": null })).await;
    cleared.assert_ok();
    assert_eq!(cleared.json()["data"]["description"], json!(null));
    assert_eq!(cleared.json()["data"]["version"], 3);
    let retitled = patch(&second_token, Some("\"3\""), json!({ "title": "عنوان سوم" })).await;
    retitled.assert_ok();
    assert_eq!(retitled.json()["data"]["description"], json!(null));
    assert_eq!(retitled.json()["data"]["version"], 4);
    assert_eq!(retitled.json()["data"]["updated_by_user_id"], second.id);
    assert_eq!(audits_of("record.updated").await?.len(), 3);

    // An archived record refuses the edit — even a no-op one —
    // with the current If-Match; a stale one answers the
    // version conflict first.
    app.post(format!("/api/v1/records/{}/archive", record.id))
        .token(&token)
        .await
        .assert_ok();
    assert_eq!(fresh_record(record.id).await?.version, 5);
    assert_envelope(
        &patch(&token, Some("\"5\""), json!({ "title": "دیگر" })).await,
        409,
        "RECORD_ARCHIVED",
    );
    assert_envelope(
        &patch(&token, Some("\"5\""), json!({ "title": "عنوان سوم" })).await,
        409,
        "RECORD_ARCHIVED",
    );
    assert_envelope(
        &patch(&token, Some("\"4\""), json!({ "title": "دیگر" })).await,
        409,
        "RECORD_VERSION_CONFLICT",
    );
    assert_eq!(fresh_record(record.id).await?.version, 5);
    assert_eq!(
        audits_of("record.updated").await?.len(),
        3,
        "refused edits write no audit row"
    );
    Ok(())
}

#[laravel::test]
async fn write_scope_matrix_and_identical_404(app: Application) -> laravel::Result<()> {
    let parent = make_unit("parent", None).await?;
    let child = make_unit("child", Some(parent.id)).await?;
    let outside = make_unit("outside", None).await?;
    let caller = make_user(Some(parent.id)).await?;
    attach_to(&caller, parent.id).await?;
    let other = make_user(None).await?;
    let token = transfer_token(&caller).await?;

    let base = Seed {
        title: "seed",
        creator: other.id,
        owner_type: "user",
        owner_id: other.id,
        recording: None,
        subject: None,
        assignee: None,
        archived: false,
    };
    // Every visibility leg can write: unit owner, recording
    // (descendant), subject, and the unit-less personal
    // owner/creator/assignee.
    let unit_owner = seed_record(Seed {
        owner_type: "unit",
        owner_id: parent.id,
        ..base
    })
    .await?;
    app.patch(format!("/api/v1/records/{}", unit_owner.id))
        .token(&token)
        .header("if-match", "\"1\"")
        .json(json!({ "title": "edited" }))
        .await
        .assert_ok();
    let recording_child = seed_record(Seed {
        recording: Some(child.id),
        ..base
    })
    .await?;
    app.post(format!("/api/v1/records/{}/archive", recording_child.id))
        .token(&token)
        .await
        .assert_ok();
    let subject_archived = seed_record(Seed {
        subject: Some(parent.id),
        archived: true,
        ..base
    })
    .await?;
    app.post(format!("/api/v1/records/{}/restore", subject_archived.id))
        .token(&token)
        .await
        .assert_ok();
    let personal_owner = seed_record(Seed {
        owner_id: caller.id,
        ..base
    })
    .await?;
    app.post(format!("/api/v1/records/{}/assign", personal_owner.id))
        .token(&token)
        .json(json!({ "assignee_user_id": other.id }))
        .await
        .assert_ok();
    let personal_creator = seed_record(Seed {
        creator: caller.id,
        ..base
    })
    .await?;
    app.post(format!("/api/v1/records/{}/transfer-ownership", personal_creator.id))
        .token(&token)
        .json(json!({ "owner_type": "user", "owner_id": caller.id, "reason": "r" }))
        .await
        .assert_ok();
    let personal_assignee = seed_record(Seed {
        assignee: Some(caller.id),
        ..base
    })
    .await?;
    app.patch(format!("/api/v1/records/{}", personal_assignee.id))
        .token(&token)
        .header("if-match", "\"1\"")
        .json(json!({ "title": "edited" }))
        .await
        .assert_ok();

    // A unit record outside scope refuses every write with
    // the identical 404 — even for its creator and assignee —
    // exactly like a missing or non-numeric id.
    let transferred_away = seed_record(Seed {
        creator: caller.id,
        owner_type: "unit",
        owner_id: outside.id,
        recording: Some(outside.id),
        assignee: Some(caller.id),
        ..base
    })
    .await?;
    let reference = app
        .patch("/api/v1/records/999999")
        .token(&token)
        .header("if-match", "\"1\"")
        .json(json!({ "title": "x" }))
        .await;
    assert_envelope(&reference, 404, "RECORD_NOT_FOUND");
    let id = transferred_away.id;
    let refusals = [
        app.patch(format!("/api/v1/records/{id}"))
            .token(&token)
            .header("if-match", "\"1\"")
            .json(json!({ "title": "x" }))
            .await,
        // A missing If-Match on an out-of-scope record is the
        // 404 first, never a 422 that would confirm existence.
        app.patch(format!("/api/v1/records/{id}"))
            .token(&token)
            .json(json!({ "title": "x" }))
            .await,
        app.post(format!("/api/v1/records/{id}/archive")).token(&token).await,
        app.post(format!("/api/v1/records/{id}/restore")).token(&token).await,
        app.post(format!("/api/v1/records/{id}/transfer-ownership"))
            .token(&token)
            .json(json!({ "owner_type": "user", "owner_id": caller.id, "reason": "r" }))
            .await,
        app.post(format!("/api/v1/records/{id}/assign"))
            .token(&token)
            .json(json!({ "assignee_user_id": caller.id }))
            .await,
        app.patch("/api/v1/records/abc")
            .token(&token)
            .header("if-match", "\"1\"")
            .json(json!({ "title": "x" }))
            .await,
        app.post("/api/v1/records/0/archive").token(&token).await,
        app.post("/api/v1/records/-1/assign")
            .token(&token)
            .json(json!({ "assignee_user_id": caller.id }))
            .await,
    ];
    for refusal in &refusals {
        assert_envelope(refusal, 404, "RECORD_NOT_FOUND");
        assert_eq!(refusal.json(), reference.json(), "identical 404 body");
    }
    assert_eq!(
        fresh_record(id).await?.version,
        1,
        "out-of-scope writes changed nothing"
    );

    // An empty unit scope and an admin with no memberships
    // write nothing (no admin shortcut).
    let empty_scope = make_user(None).await?;
    let empty_token = records_token(&empty_scope).await?;
    assert_envelope(
        &app.patch(format!("/api/v1/records/{}", unit_owner.id))
            .token(&empty_token)
            .header("if-match", "\"2\"")
            .json(json!({ "title": "x" }))
            .await,
        404,
        "RECORD_NOT_FOUND",
    );
    let admin = make_user(None).await?;
    assign_role(&admin, "admin").await?;
    let admin_token = token_for(&admin, &[RECORDS_READ, RECORDS_WRITE]).await?;
    assert_envelope(
        &app.post(format!("/api/v1/records/{}/archive", unit_owner.id))
            .token(&admin_token)
            .await,
        404,
        "RECORD_NOT_FOUND",
    );
    Ok(())
}

#[laravel::test]
async fn archive_restore_lifecycle_noop_and_audit(app: Application) -> laravel::Result<()> {
    let unit = make_unit("unit-a", None).await?;
    let caller = make_user(Some(unit.id)).await?;
    attach_to(&caller, unit.id).await?;
    let token = records_token(&caller).await?;

    let created = app
        .post("/api/v1/records")
        .token(&token)
        .json(json!({
            "title": "Unit record",
            "owner_type": "unit",
            "owner_id": unit.id,
            "recording_unit_id": unit.id,
        }))
        .await;
    created.assert_status(201);
    let record_id = created.json()["data"]["id"].as_i64().expect("record id");
    let archive_path = format!("/api/v1/records/{record_id}/archive");
    let restore_path = format!("/api/v1/records/{record_id}/restore");

    // Archive with `{}`: status/archived_*/version/last-editor
    // move together, exactly one record.archived carrying the
    // final-state envelope and the record's unit snapshot.
    let archived = app.post(&archive_path).token(&token).json(json!({})).await;
    archived.assert_ok();
    assert_eq!(archived.header("etag"), Some("\"2\""));
    let data = archived.json()["data"].clone();
    assert_eq!(data["status"], "archived");
    assert!(data["archived_at"].is_string(), "archived_at set: {data}");
    assert_eq!(data["archived_by_user_id"], caller.id);
    assert_eq!(data["version"], 2);
    assert_eq!(data["updated_by_user_id"], caller.id);
    let archived_at = data["archived_at"].clone();
    let audits = audits_of("record.archived").await?;
    assert_eq!(audits.len(), 1);
    assert_eq!(audits[0].visibility, "units");
    assert_eq!(audits[0].visibility_unit_ids.0, [unit.id]);
    assert_eq!(audit_change(&audits[0], "status")["before"], "active");
    assert_eq!(audit_change(&audits[0], "status")["after"], "archived");
    assert_eq!(audit_change(&audits[0], "version")["after"], 2);
    assert_eq!(audit_change(&audits[0], "owner_id")["after"], unit.id);
    assert_eq!(audit_change(&audits[0], "archived_by_user_id")["after"], caller.id);

    // Out of the default list, in the archived list, still
    // showable.
    assert_eq!(
        record_ids(&app.get("/api/v1/records").token(&token).await),
        Vec::<i64>::new()
    );
    assert_eq!(
        record_ids(&app.get("/api/v1/records?status=archived").token(&token).await),
        [record_id]
    );
    app.get(format!("/api/v1/records/{record_id}"))
        .token(&token)
        .await
        .assert_ok();

    // Archiving again (empty body) is a no-op success: same
    // version, same archived_at, no second audit row.
    let again = app.post(&archive_path).token(&token).await;
    again.assert_ok();
    assert_eq!(again.json()["data"]["version"], 2);
    assert_eq!(again.json()["data"]["archived_at"], archived_at);
    assert_eq!(audits_of("record.archived").await?.len(), 1);

    // A non-empty body is a strict 422 naming body.
    assert_validation(
        &app.post(&archive_path)
            .token(&token)
            .json(json!({ "reason": "x" }))
            .await,
        "body",
    );
    assert_validation(&app.post(&restore_path).token(&token).json(json!([1])).await, "body");
    assert_eq!(fresh_record(record_id).await?.version, 2);

    // Restore: back to active, archived_* cleared, version +1,
    // exactly one record.restored with the final envelope.
    let restored = app.post(&restore_path).token(&token).await;
    restored.assert_ok();
    assert_eq!(restored.header("etag"), Some("\"3\""));
    assert_eq!(restored.json()["data"]["status"], "active");
    assert_eq!(restored.json()["data"]["archived_at"], json!(null));
    assert_eq!(restored.json()["data"]["archived_by_user_id"], json!(null));
    assert_eq!(restored.json()["data"]["version"], 3);
    let audits = audits_of("record.restored").await?;
    assert_eq!(audits.len(), 1);
    assert_eq!(audit_change(&audits[0], "status")["before"], "archived");
    assert_eq!(audit_change(&audits[0], "status")["after"], "active");
    assert_eq!(audit_change(&audits[0], "version")["after"], 3);
    assert_eq!(audit_change(&audits[0], "archived_by_user_id")["before"], caller.id);
    assert_eq!(audit_change(&audits[0], "archived_by_user_id")["after"], json!(null));

    // Restoring an active record is likewise a no-op success.
    let again = app.post(&restore_path).token(&token).json(json!({})).await;
    again.assert_ok();
    assert_eq!(again.json()["data"]["version"], 3);
    assert_eq!(audits_of("record.restored").await?.len(), 1);
    assert_eq!(record_ids(&app.get("/api/v1/records").token(&token).await), [record_id]);

    // A unit-less personal record archives too; its audit
    // event snapshots hidden (no personal-visibility
    // dimension, fail-closed).
    let personal = app
        .post("/api/v1/records")
        .token(&token)
        .json(json!({ "title": "Personal" }))
        .await;
    personal.assert_status(201);
    let personal_id = personal.json()["data"]["id"].as_i64().expect("record id");
    app.post(format!("/api/v1/records/{personal_id}/archive"))
        .token(&token)
        .await
        .assert_ok();
    let audits = audits_of("record.archived").await?;
    assert_eq!(audits.len(), 2);
    assert_eq!(audits[1].subject_id, Some(personal_id));
    assert_eq!(audits[1].visibility, "hidden");
    assert_eq!(audits[1].visibility_unit_ids.0, Vec::<i64>::new());
    Ok(())
}

#[laravel::test]
async fn transfer_ownership_history_audit_refusals_and_visibility(app: Application) -> laravel::Result<()> {
    let unit_a = make_unit("unit-a", None).await?;
    let unit_b = make_unit("unit-b", Some(unit_a.id)).await?;
    let outside = make_unit("outside", None).await?;
    let caller = make_user(Some(unit_a.id)).await?;
    attach_to(&caller, unit_a.id).await?;
    let assignee = make_user(None).await?;
    let other = make_user(None).await?;
    let token = transfer_token(&caller).await?;

    let created = app
        .post("/api/v1/records")
        .token(&token)
        .json(json!({
            "title": "Transferable",
            "owner_type": "unit",
            "owner_id": unit_a.id,
            "recording_unit_id": unit_a.id,
            "assignee_user_id": assignee.id,
        }))
        .await;
    created.assert_status(201);
    let record_id = created.json()["data"]["id"].as_i64().expect("record id");
    let path = format!("/api/v1/records/{record_id}/transfer-ownership");
    let transfer = |body: serde_json::Value| {
        let app = &app;
        let path = &path;
        let token = &token;
        async move { app.post(path).token(token).json(body).await }
    };

    // Unit -> unit inside scope: owner moves, creator/
    // recording/assignee do not, version +1, one ownership
    // history row (reason stored trimmed) and exactly one
    // record.ownership_transferred under the transfer
    // authority, snapshotting the FINAL units (recording +
    // new owner), reason content never in the audit changes.
    let moved = transfer(json!({
        "owner_type": "unit",
        "owner_id": unit_b.id,
        "reason": "  دلیل انتقال محرمانه  ",
    }))
    .await;
    moved.assert_ok();
    assert_eq!(moved.header("etag"), Some("\"2\""));
    let data = moved.json()["data"].clone();
    assert_eq!(data["owner_type"], "unit");
    assert_eq!(data["owner_id"], unit_b.id);
    assert_eq!(data["creator_user_id"], caller.id);
    assert_eq!(data["recording_unit_id"], unit_a.id);
    assert_eq!(data["assignee_user_id"], assignee.id);
    assert_eq!(data["version"], 2);
    assert_eq!(data["updated_by_user_id"], caller.id);
    let ownership = RecordOwnershipHistory::query().get().await?;
    assert_eq!(ownership.len(), 2, "initial row + transfer row");
    let row = ownership.iter().max_by_key(|row| row.id).expect("transfer row");
    assert_eq!(row.record_id, record_id);
    assert_eq!(row.from_owner_type.as_deref(), Some("unit"));
    assert_eq!(row.from_owner_id, Some(unit_a.id));
    assert_eq!(row.to_owner_type, "unit");
    assert_eq!(row.to_owner_id, unit_b.id);
    assert_eq!(row.changed_by_user_id, caller.id);
    assert_eq!(row.reason.as_deref(), Some("دلیل انتقال محرمانه"));
    let audits = audits_of("record.ownership_transferred").await?;
    assert_eq!(audits.len(), 1);
    let audit = &audits[0];
    assert_eq!(audit.visibility, "units");
    let mut expected_units = vec![unit_a.id, unit_b.id];
    expected_units.sort_unstable();
    assert_eq!(audit.visibility_unit_ids.0, expected_units, "final-state snapshot");
    assert_eq!(audit_change(audit, "owner_id")["before"], unit_a.id);
    assert_eq!(audit_change(audit, "owner_id")["after"], unit_b.id);
    assert_eq!(audit_change(audit, "status")["after"], "active");
    assert_eq!(audit_change(audit, "version")["after"], 2);
    assert_eq!(audit_change(audit, "reason_present")["after"], true);
    let authority = audit.authority_context.clone().expect("authority recorded");
    assert_eq!(authority["reference"], "transfer_record_ownership");
    let stored = format!("{} {}", audit.changes, audit.new_values.clone().unwrap_or(json!(null)));
    assert!(!stored.contains("محرمانه"), "no reason content in audit: {stored}");
    assert!(!stored.contains(&caller.n_code), "no national code in audit: {stored}");

    // Same owner again: no-op success, no history/audit/version.
    let noop = transfer(json!({
        "owner_type": "unit",
        "owner_id": unit_b.id,
        "reason": "again",
    }))
    .await;
    noop.assert_ok();
    assert_eq!(noop.json()["data"]["version"], 2);
    assert_eq!(RecordOwnershipHistory::query().get().await?.len(), 2);
    assert_eq!(audits_of("record.ownership_transferred").await?.len(), 1);

    // Refusals change nothing and write no success event: a
    // unit owner outside scope and a nonexistent unit are the
    // identical 403; a missing/deleted personal owner is 422;
    // the reason is required and bounded; unknown fields named.
    let out_of_scope = transfer(json!({
        "owner_type": "unit",
        "owner_id": outside.id,
        "reason": "r",
    }))
    .await;
    assert_envelope(&out_of_scope, 403, "RELATED_UNIT_OUT_OF_SCOPE");
    let nonexistent = transfer(json!({
        "owner_type": "unit",
        "owner_id": 999_999,
        "reason": "r",
    }))
    .await;
    assert_envelope(&nonexistent, 403, "RELATED_UNIT_OUT_OF_SCOPE");
    assert_eq!(out_of_scope.json(), nonexistent.json(), "identical refusal body");
    assert_validation(
        &transfer(json!({ "owner_type": "user", "owner_id": 999_999, "reason": "r" })).await,
        "owner_id",
    );
    let deleted = make_user(None).await?;
    soft_delete(&deleted).await?;
    assert_validation(
        &transfer(json!({ "owner_type": "user", "owner_id": deleted.id, "reason": "r" })).await,
        "owner_id",
    );
    assert_validation(
        &transfer(json!({ "owner_type": "user", "owner_id": other.id })).await,
        "reason",
    );
    assert_validation(
        &transfer(json!({ "owner_type": "user", "owner_id": other.id, "reason": "   " })).await,
        "reason",
    );
    assert_validation(
        &transfer(json!({
            "owner_type": "user",
            "owner_id": other.id,
            "reason": "x".repeat(501),
        }))
        .await,
        "reason",
    );
    assert_validation(
        &transfer(json!({ "owner_type": "person", "owner_id": other.id, "reason": "r" })).await,
        "owner_type",
    );
    assert_validation(
        &transfer(json!({ "owner_type": "user", "owner_id": 0, "reason": "r" })).await,
        "owner_id",
    );
    assert_validation(
        &transfer(json!({
            "owner_type": "user",
            "owner_id": other.id,
            "reason": "r",
            "creator_user_id": caller.id,
        }))
        .await,
        "creator_user_id",
    );
    assert_eq!(fresh_record(record_id).await?.version, 2);
    assert_eq!(audits_of("record.ownership_transferred").await?.len(), 1);

    // Unit -> personal owner: the caller still sees the record
    // through its recording unit; the audit snapshot is the
    // final unit set (recording only).
    let personal = transfer(json!({
        "owner_type": "user",
        "owner_id": other.id,
        "reason": "personal",
    }))
    .await;
    personal.assert_ok();
    assert_eq!(personal.json()["data"]["owner_type"], "user");
    assert_eq!(personal.json()["data"]["version"], 3);
    let audits = audits_of("record.ownership_transferred").await?;
    assert_eq!(audits.len(), 2);
    assert_eq!(audits[1].visibility_unit_ids.0, [unit_a.id]);
    assert_eq!(audit_change(&audits[1], "owner_type")["before"], "unit");
    assert_eq!(audit_change(&audits[1], "owner_type")["after"], "user");
    app.get(format!("/api/v1/records/{record_id}"))
        .token(&token)
        .await
        .assert_ok();

    // An archived record refuses transfer, even to its
    // current owner.
    app.post(format!("/api/v1/records/{record_id}/archive"))
        .token(&token)
        .await
        .assert_ok();
    assert_envelope(
        &transfer(json!({ "owner_type": "unit", "owner_id": unit_a.id, "reason": "r" })).await,
        409,
        "RECORD_ARCHIVED",
    );
    assert_envelope(
        &transfer(json!({ "owner_type": "user", "owner_id": other.id, "reason": "r" })).await,
        409,
        "RECORD_ARCHIVED",
    );
    assert_eq!(audits_of("record.ownership_transferred").await?.len(), 2);

    // Visibility follows the final owner: a second caller
    // scoped to unit A alone loses the record (and its audit
    // events) when it moves to a unit outside their scope.
    let unit_c = make_unit("unit-c", None).await?;
    let mover = make_user(None).await?;
    attach_to(&mover, unit_a.id).await?;
    attach_to(&mover, unit_c.id).await?;
    let mover_token = transfer_token(&mover).await?;
    let watcher = make_user(Some(unit_a.id)).await?;
    attach_to(&watcher, unit_a.id).await?;
    grant(&watcher, &["manage_records", "view_audit"]).await?;
    let watcher_token = token_for(&watcher, &[RECORDS_READ, RECORDS_WRITE, AUDIT_READ]).await?;
    let seeded = seed_record(Seed {
        title: "moving",
        creator: mover.id,
        owner_type: "unit",
        owner_id: unit_a.id,
        recording: None,
        subject: None,
        assignee: None,
        archived: false,
    })
    .await?;
    app.get(format!("/api/v1/records/{}", seeded.id))
        .token(&watcher_token)
        .await
        .assert_ok();
    app.post(format!("/api/v1/records/{}/transfer-ownership", seeded.id))
        .token(&mover_token)
        .json(json!({ "owner_type": "unit", "owner_id": unit_c.id, "reason": "move" }))
        .await
        .assert_ok();
    assert_envelope(
        &app.get(format!("/api/v1/records/{}", seeded.id))
            .token(&watcher_token)
            .await,
        404,
        "RECORD_NOT_FOUND",
    );
    assert_envelope(
        &app.patch(format!("/api/v1/records/{}", seeded.id))
            .token(&watcher_token)
            .header("if-match", "\"2\"")
            .json(json!({ "title": "x" }))
            .await,
        404,
        "RECORD_NOT_FOUND",
    );
    let events = app
        .get("/api/v1/audit-events?subject_type=Record&action=record.ownership_transferred")
        .token(&watcher_token)
        .await;
    events.assert_ok();
    assert!(
        events.json()["data"]
            .as_array()
            .expect("data is a list")
            .iter()
            .all(|row| row["subject_id"] != seeded.id),
        "the transfer event left with the record: {}",
        events.json()
    );

    // A former personal owner with no other leg loses the
    // record entirely after transferring it away.
    let former = make_user(None).await?;
    let former_token = transfer_token(&former).await?;
    let personal_record = seed_record(Seed {
        title: "personal",
        creator: other.id,
        owner_type: "user",
        owner_id: former.id,
        recording: None,
        subject: None,
        assignee: None,
        archived: false,
    })
    .await?;
    app.post(format!("/api/v1/records/{}/transfer-ownership", personal_record.id))
        .token(&former_token)
        .json(json!({ "owner_type": "user", "owner_id": other.id, "reason": "handover" }))
        .await
        .assert_ok();
    assert_envelope(
        &app.get(format!("/api/v1/records/{}", personal_record.id))
            .token(&former_token)
            .await,
        404,
        "RECORD_NOT_FOUND",
    );
    // The unit-less transfer event snapshots hidden.
    let audits = audits_of("record.ownership_transferred").await?;
    let last = audits.last().expect("transfer audit");
    assert_eq!(last.subject_id, Some(personal_record.id));
    assert_eq!(last.visibility, "hidden");
    Ok(())
}

#[laravel::test]
async fn assign_unassign_history_audit_noop_and_refusals(app: Application) -> laravel::Result<()> {
    let unit = make_unit("unit-a", None).await?;
    let caller = make_user(Some(unit.id)).await?;
    attach_to(&caller, unit.id).await?;
    let first = make_user(None).await?;
    let second = make_user(None).await?;
    let token = records_token(&caller).await?;
    let record = seed_record(Seed {
        title: "assignable",
        creator: caller.id,
        owner_type: "unit",
        owner_id: unit.id,
        recording: Some(unit.id),
        subject: None,
        assignee: None,
        archived: false,
    })
    .await?;
    let path = format!("/api/v1/records/{}/assign", record.id);
    let assign = |body: serde_json::Value| {
        let app = &app;
        let path = &path;
        let token = &token;
        async move { app.post(path).token(token).json(body).await }
    };

    // Assign with a reason: assignee moves, owner/creator do
    // not, version +1, one assignment-history row and exactly
    // one record.assigned (reason presence only in audit).
    let assigned = assign(json!({
        "assignee_user_id": first.id,
        "reason": "  دلیل محرمانه  ",
    }))
    .await;
    assigned.assert_ok();
    assert_eq!(assigned.header("etag"), Some("\"2\""));
    assert_eq!(assigned.json()["data"]["assignee_user_id"], first.id);
    assert_eq!(assigned.json()["data"]["owner_id"], unit.id);
    assert_eq!(assigned.json()["data"]["creator_user_id"], caller.id);
    assert_eq!(assigned.json()["data"]["version"], 2);
    assert_eq!(assigned.json()["data"]["updated_by_user_id"], caller.id);
    let history = RecordAssignmentHistory::query().get().await?;
    assert_eq!(history.len(), 1);
    assert_eq!(history[0].record_id, record.id);
    assert_eq!(history[0].from_assignee_user_id, None);
    assert_eq!(history[0].to_assignee_user_id, Some(first.id));
    assert_eq!(history[0].changed_by_user_id, caller.id);
    assert_eq!(history[0].reason.as_deref(), Some("دلیل محرمانه"));
    let audits = audits_of("record.assigned").await?;
    assert_eq!(audits.len(), 1);
    assert_eq!(audits[0].visibility_unit_ids.0, [unit.id]);
    assert_eq!(audit_change(&audits[0], "assignee_user_id")["before"], json!(null));
    assert_eq!(audit_change(&audits[0], "assignee_user_id")["after"], first.id);
    assert_eq!(audit_change(&audits[0], "reason_present")["after"], true);
    let stored = format!(
        "{} {}",
        audits[0].changes,
        audits[0].new_values.clone().unwrap_or(json!(null))
    );
    assert!(!stored.contains("محرمانه"), "no reason content in audit: {stored}");

    // Same assignee again: no-op, no history/audit/version.
    let noop = assign(json!({ "assignee_user_id": first.id, "reason": "again" })).await;
    noop.assert_ok();
    assert_eq!(noop.json()["data"]["version"], 2);
    assert_eq!(RecordAssignmentHistory::query().get().await?.len(), 1);
    assert_eq!(audits_of("record.assigned").await?.len(), 1);

    // Reassign without a reason, then unassign: history keeps
    // every step, each effective change audits once.
    let reassigned = assign(json!({ "assignee_user_id": second.id })).await;
    reassigned.assert_ok();
    assert_eq!(reassigned.json()["data"]["version"], 3);
    let unassigned = assign(json!({ "assignee_user_id": null, "reason": null })).await;
    unassigned.assert_ok();
    assert_eq!(unassigned.json()["data"]["assignee_user_id"], json!(null));
    assert_eq!(unassigned.json()["data"]["version"], 4);
    let history = RecordAssignmentHistory::query().get().await?;
    assert_eq!(history.len(), 3);
    let mut history = history;
    history.sort_by_key(|row| row.id);
    assert_eq!(history[1].from_assignee_user_id, Some(first.id));
    assert_eq!(history[1].to_assignee_user_id, Some(second.id));
    assert_eq!(history[1].reason, None);
    assert_eq!(history[2].from_assignee_user_id, Some(second.id));
    assert_eq!(history[2].to_assignee_user_id, None);
    let audits = audits_of("record.assigned").await?;
    assert_eq!(audits.len(), 3);
    assert_eq!(audit_change(&audits[1], "reason_present")["after"], false);
    assert_eq!(audit_change(&audits[2], "assignee_user_id")["after"], json!(null));

    // Unassigning an unassigned record is a no-op too.
    let noop = assign(json!({ "assignee_user_id": null })).await;
    noop.assert_ok();
    assert_eq!(noop.json()["data"]["version"], 4);
    assert_eq!(audits_of("record.assigned").await?.len(), 3);

    // Refusals: nonexistent/deleted assignee 422, the key is
    // required, unknown fields and bad shapes named — nothing
    // changes, no success event.
    assert_validation(
        &assign(json!({ "assignee_user_id": 999_999 })).await,
        "assignee_user_id",
    );
    let deleted = make_user(None).await?;
    soft_delete(&deleted).await?;
    assert_validation(
        &assign(json!({ "assignee_user_id": deleted.id })).await,
        "assignee_user_id",
    );
    assert_validation(&assign(json!({})).await, "assignee_user_id");
    assert_validation(&assign(json!({ "assignee_user_id": 0 })).await, "assignee_user_id");
    assert_validation(&assign(json!({ "assignee_user_id": "1" })).await, "assignee_user_id");
    assert_validation(
        &assign(json!({ "assignee_user_id": first.id, "owner_id": unit.id })).await,
        "owner_id",
    );
    assert_validation(
        &assign(json!({ "assignee_user_id": first.id, "reason": "x".repeat(501) })).await,
        "reason",
    );
    assert_validation(
        &assign(json!({ "assignee_user_id": first.id, "reason": 5 })).await,
        "reason",
    );
    assert_eq!(fresh_record(record.id).await?.version, 4);
    assert_eq!(audits_of("record.assigned").await?.len(), 3);

    // Assignment alone never grants visibility on a unit
    // record outside the assignee's scope.
    let outsider = make_user(None).await?;
    let outsider_token = records_token(&outsider).await?;
    assign(json!({ "assignee_user_id": outsider.id })).await.assert_ok();
    assert_envelope(
        &app.get(format!("/api/v1/records/{}", record.id))
            .token(&outsider_token)
            .await,
        404,
        "RECORD_NOT_FOUND",
    );
    assert_envelope(
        &app.patch(format!("/api/v1/records/{}", record.id))
            .token(&outsider_token)
            .header("if-match", "\"5\"")
            .json(json!({ "title": "x" }))
            .await,
        404,
        "RECORD_NOT_FOUND",
    );

    // An archived record refuses assign, even to its current
    // assignee.
    app.post(format!("/api/v1/records/{}/archive", record.id))
        .token(&token)
        .await
        .assert_ok();
    assert_envelope(
        &assign(json!({ "assignee_user_id": first.id })).await,
        409,
        "RECORD_ARCHIVED",
    );
    assert_envelope(
        &assign(json!({ "assignee_user_id": outsider.id })).await,
        409,
        "RECORD_ARCHIVED",
    );
    assert_eq!(audits_of("record.assigned").await?.len(), 4);
    Ok(())
}

#[laravel::test]
async fn writes_are_atomic_when_audit_or_history_fails(app: Application) -> laravel::Result<()> {
    let unit = make_unit("unit-a", None).await?;
    let caller = make_user(Some(unit.id)).await?;
    attach_to(&caller, unit.id).await?;
    let other = make_user(None).await?;
    let token = transfer_token(&caller).await?;
    let record = seed_record(Seed {
        title: "atomic",
        creator: caller.id,
        owner_type: "unit",
        owner_id: unit.id,
        recording: Some(unit.id),
        subject: None,
        assignee: None,
        archived: false,
    })
    .await?;
    let id = record.id;

    // A failing audit write rolls the edit back whole: no
    // title/version/last-editor change, no audit row — and
    // the same edit succeeds once the fault clears.
    raw_sql(
        "CREATE FUNCTION fail_record_updated() RETURNS trigger AS $$ \
         BEGIN RAISE EXCEPTION 'audit unavailable'; END; $$ LANGUAGE plpgsql",
    )
    .await?;
    raw_sql(
        "CREATE TRIGGER fail_record_updated BEFORE INSERT ON activity_logs \
         FOR EACH ROW WHEN (NEW.type = 'record.updated') \
         EXECUTE FUNCTION fail_record_updated()",
    )
    .await?;
    let failed = app
        .patch(format!("/api/v1/records/{id}"))
        .token(&token)
        .header("if-match", "\"1\"")
        .json(json!({ "title": "changed" }))
        .await;
    assert_envelope(&failed, 500, "SERVER_ERROR");
    let fresh = fresh_record(id).await?;
    assert_eq!(fresh.title, "atomic");
    assert_eq!(fresh.version, 1);
    assert_eq!(fresh.updated_by_user_id, None);
    assert_eq!(audits_of("record.updated").await?.len(), 0);
    raw_sql("DROP TRIGGER fail_record_updated ON activity_logs").await?;
    raw_sql("DROP FUNCTION fail_record_updated()").await?;
    app.patch(format!("/api/v1/records/{id}"))
        .token(&token)
        .header("if-match", "\"1\"")
        .json(json!({ "title": "changed" }))
        .await
        .assert_ok();
    assert_eq!(fresh_record(id).await?.version, 2);
    assert_eq!(audits_of("record.updated").await?.len(), 1);

    // A failing ownership-history write rolls the transfer
    // back: owner and version unchanged, no audit event.
    raw_sql(
        "CREATE FUNCTION fail_ownership_history() RETURNS trigger AS $$ \
         BEGIN RAISE EXCEPTION 'history unavailable'; END; $$ LANGUAGE plpgsql",
    )
    .await?;
    raw_sql(
        "CREATE TRIGGER fail_ownership_history BEFORE INSERT ON record_ownership_history \
         FOR EACH ROW EXECUTE FUNCTION fail_ownership_history()",
    )
    .await?;
    let failed = app
        .post(format!("/api/v1/records/{id}/transfer-ownership"))
        .token(&token)
        .json(json!({ "owner_type": "user", "owner_id": other.id, "reason": "r" }))
        .await;
    assert_envelope(&failed, 500, "SERVER_ERROR");
    let fresh = fresh_record(id).await?;
    assert_eq!(fresh.owner_type, "unit");
    assert_eq!(fresh.owner_id, unit.id);
    assert_eq!(fresh.version, 2);
    assert_eq!(audits_of("record.ownership_transferred").await?.len(), 0);
    raw_sql("DROP TRIGGER fail_ownership_history ON record_ownership_history").await?;
    raw_sql("DROP FUNCTION fail_ownership_history()").await?;

    // A failing assignment-history write rolls the assign
    // back the same way.
    raw_sql(
        "CREATE FUNCTION fail_assignment_history() RETURNS trigger AS $$ \
         BEGIN RAISE EXCEPTION 'history unavailable'; END; $$ LANGUAGE plpgsql",
    )
    .await?;
    raw_sql(
        "CREATE TRIGGER fail_assignment_history BEFORE INSERT ON record_assignment_history \
         FOR EACH ROW EXECUTE FUNCTION fail_assignment_history()",
    )
    .await?;
    let failed = app
        .post(format!("/api/v1/records/{id}/assign"))
        .token(&token)
        .json(json!({ "assignee_user_id": other.id }))
        .await;
    assert_envelope(&failed, 500, "SERVER_ERROR");
    let fresh = fresh_record(id).await?;
    assert_eq!(fresh.assignee_user_id, None);
    assert_eq!(fresh.version, 2);
    assert_eq!(audits_of("record.assigned").await?.len(), 0);
    raw_sql("DROP TRIGGER fail_assignment_history ON record_assignment_history").await?;
    raw_sql("DROP FUNCTION fail_assignment_history()").await?;

    // A failing audit write rolls the archive back: still
    // active at the same version, then archive succeeds.
    raw_sql(
        "CREATE FUNCTION fail_record_archived() RETURNS trigger AS $$ \
         BEGIN RAISE EXCEPTION 'audit unavailable'; END; $$ LANGUAGE plpgsql",
    )
    .await?;
    raw_sql(
        "CREATE TRIGGER fail_record_archived BEFORE INSERT ON activity_logs \
         FOR EACH ROW WHEN (NEW.type = 'record.archived') \
         EXECUTE FUNCTION fail_record_archived()",
    )
    .await?;
    let failed = app.post(format!("/api/v1/records/{id}/archive")).token(&token).await;
    assert_envelope(&failed, 500, "SERVER_ERROR");
    let fresh = fresh_record(id).await?;
    assert_eq!(fresh.status, "active");
    assert_eq!(fresh.archived_at, None);
    assert_eq!(fresh.version, 2);
    assert_eq!(audits_of("record.archived").await?.len(), 0);
    raw_sql("DROP TRIGGER fail_record_archived ON activity_logs").await?;
    raw_sql("DROP FUNCTION fail_record_archived()").await?;
    app.post(format!("/api/v1/records/{id}/archive"))
        .token(&token)
        .await
        .assert_ok();
    assert_eq!(fresh_record(id).await?.version, 3);
    assert_eq!(audits_of("record.archived").await?.len(), 1);
    Ok(())
}

// ---------------------------------------------------------------------
// Task 11 of 12: the record history + REC/AUD compliance.
// ---------------------------------------------------------------------

const EVENT_KEYS: [&str; 15] = [
    "action",
    "actor_name",
    "actor_type",
    "actor_user_id",
    "authority_context",
    "changes",
    "description",
    "id",
    "ip_address",
    "occurred_at",
    "outcome",
    "recorded_at",
    "request_id",
    "subject_id",
    "subject_type",
];

#[laravel::test]
async fn history_gate_scope_and_identical_404(app: Application) -> laravel::Result<()> {
    // REC-06 + AUD-09 (plan numbering): the history gate is
    // `records:read` + fresh `manage_records` (no separate
    // `view_audit`), attenuation-only and fail-closed without
    // a current token, must-change before the gate; the
    // record scope is judged first and every out-of-scope
    // shape is the identical 404 with no event returned.
    let unit_a = make_unit("unit-a", None).await?;
    let unit_b = make_unit("unit-b", None).await?;
    let caller = make_user(Some(unit_a.id)).await?;
    attach_to(&caller, unit_a.id).await?;
    let token = records_token(&caller).await?;
    let created = app
        .post("/api/v1/records")
        .token(&token)
        .json(json!({
            "title": "Unit record",
            "owner_type": "unit",
            "owner_id": unit_a.id,
            "recording_unit_id": unit_a.id,
        }))
        .await;
    created.assert_status(201);
    let record_id = created.json()["data"]["id"].as_i64().expect("record id");
    let history = format!("/api/v1/records/{record_id}/history");

    // Gate refusals write no audit.read.
    assert_envelope(&app.get(&history).await, 401, "AUTH_UNAUTHENTICATED");
    assert_envelope(&app.get(&history).acting_as(&caller).await, 403, "AUTH_FORBIDDEN");
    let ability_only = make_user(Some(unit_a.id)).await?;
    attach_to(&ability_only, unit_a.id).await?;
    let ability_token = token_for(&ability_only, &[RECORDS_READ]).await?;
    assert_envelope(&app.get(&history).token(&ability_token).await, 403, "AUTH_FORBIDDEN");
    let wrong_ability = token_for(&caller, &[USERS_READ]).await?;
    assert_envelope(&app.get(&history).token(&wrong_ability).await, 403, "AUTH_FORBIDDEN");
    let write_only = token_for(&caller, &[RECORDS_WRITE]).await?;
    assert_envelope(&app.get(&history).token(&write_only).await, 403, "AUTH_FORBIDDEN");
    // Must-change before the gate, even with a token that
    // would also fail the gate.
    db::table("users")
        .filter(col("id").eq(caller.id))
        .update(values! { must_change_password: true })
        .await?;
    assert_envelope(
        &app.get(&history).token(&wrong_ability).await,
        403,
        "PASSWORD_CHANGE_REQUIRED",
    );
    assert_envelope(&app.get(&history).token(&token).await, 403, "PASSWORD_CHANGE_REQUIRED");
    db::table("users")
        .filter(col("id").eq(caller.id))
        .update(values! { must_change_password: false })
        .await?;
    assert_eq!(audit_read_rows().await?.len(), 0, "a refused read writes none");

    // In scope: the creation event, exactly once audited.
    let ok = app.get(&history).token(&token).await;
    assert_eq!(history_actions(&ok), ["record.created"]);
    assert_eq!(audit_read_rows().await?.len(), 1);

    // Scope refusals: another unit's caller, the creator and
    // assignee of a unit record without unit scope, a
    // personal owner of a unit record, and an admin with no
    // memberships (no shortcut) — all the identical 404
    // body as a missing, non-numeric, zero or negative id.
    let outsider = make_user(Some(unit_b.id)).await?;
    attach_to(&outsider, unit_b.id).await?;
    let outsider_token = records_token(&outsider).await?;
    let creator = make_user(None).await?;
    let assignee = make_user(None).await?;
    let personal_owner = make_user(None).await?;
    let seeded = seed_record(Seed {
        title: "seeded unit record",
        creator: creator.id,
        owner_type: "user",
        owner_id: personal_owner.id,
        recording: Some(unit_a.id),
        subject: None,
        assignee: Some(assignee.id),
        archived: false,
    })
    .await?;
    let admin = make_user(None).await?;
    assign_role(&admin, "admin").await?;
    let admin_token = token_for(&admin, &[RECORDS_READ]).await?;

    let missing = app.get("/api/v1/records/999999/history").token(&token).await;
    assert_envelope(&missing, 404, "RECORD_NOT_FOUND");
    let missing_body = missing.json();
    for (path, bearer) in [
        (history.clone(), outsider_token.as_str()),
        (history.clone(), admin_token.as_str()),
        (
            format!("/api/v1/records/{}/history", seeded.id),
            records_token(&creator).await?.as_str(),
        ),
        (
            format!("/api/v1/records/{}/history", seeded.id),
            records_token(&assignee).await?.as_str(),
        ),
        (
            format!("/api/v1/records/{}/history", seeded.id),
            records_token(&personal_owner).await?.as_str(),
        ),
        ("/api/v1/records/abc/history".to_string(), token.as_str()),
        ("/api/v1/records/0/history".to_string(), token.as_str()),
        ("/api/v1/records/-1/history".to_string(), token.as_str()),
    ] {
        let response = app.get(&path).token(bearer).await;
        assert_envelope(&response, 404, "RECORD_NOT_FOUND");
        assert_eq!(response.json(), missing_body, "identical 404 body: {path}");
        assert!(response.json().get("data").is_none(), "no event leaks: {path}");
    }
    assert_eq!(audit_read_rows().await?.len(), 1, "a 404 writes no audit.read");

    // After a transfer out of scope the former creator's
    // history is the same 404 (the current/final owner
    // governs, never the creation snapshot).
    let mover = make_user(Some(unit_a.id)).await?;
    attach_to(&mover, unit_a.id).await?;
    attach_to(&mover, unit_b.id).await?;
    let mover_token = transfer_token(&mover).await?;
    let movable = app
        .post("/api/v1/records")
        .token(&mover_token)
        .json(json!({
            "title": "Movable",
            "owner_type": "unit",
            "owner_id": unit_a.id,
        }))
        .await;
    movable.assert_status(201);
    let movable_id = movable.json()["data"]["id"].as_i64().expect("record id");
    let before = app
        .get(format!("/api/v1/records/{movable_id}/history"))
        .token(&token)
        .await;
    assert_eq!(history_actions(&before), ["record.created"]);
    app.post(format!("/api/v1/records/{movable_id}/transfer-ownership"))
        .token(&mover_token)
        .json(json!({ "owner_type": "unit", "owner_id": unit_b.id, "reason": "move" }))
        .await
        .assert_ok();
    let after = app
        .get(format!("/api/v1/records/{movable_id}/history"))
        .token(&token)
        .await;
    assert_envelope(&after, 404, "RECORD_NOT_FOUND");
    assert_eq!(after.json(), missing_body, "identical 404 after transfer");
    Ok(())
}

#[laravel::test]
async fn history_event_visibility_snapshot_ceiling_and_total(app: Application) -> laravel::Result<()> {
    // AUD-09/AUD-10 (plan numbering): each event must pass
    // the general audit visibility on its own — snapshot
    // ceiling, current/final owner, `hidden` invisible and
    // uncounted in `total`; a record in scope with no visible
    // event is an empty page, never an error.
    let unit_a = make_unit("unit-a", None).await?;
    let unit_b = make_unit("unit-b", None).await?;
    let caller = make_user(Some(unit_a.id)).await?;
    attach_to(&caller, unit_a.id).await?;
    let token = records_token(&caller).await?;
    let record = seed_record(Seed {
        title: "history visibility",
        creator: caller.id,
        owner_type: "unit",
        owner_id: unit_a.id,
        recording: Some(unit_a.id),
        subject: Some(unit_b.id),
        assignee: None,
        archived: false,
    })
    .await?;
    let other = seed_record(Seed {
        title: "other record",
        creator: caller.id,
        owner_type: "unit",
        owner_id: unit_a.id,
        recording: Some(unit_a.id),
        subject: None,
        assignee: None,
        archived: false,
    })
    .await?;

    let visible = insert_record_event(EventSeed {
        actor: caller.id,
        action: "record.created",
        record_id: record.id,
        visibility: "units",
        units: vec![unit_a.id],
        occurred: "2026-01-03T00:00:00Z",
        changes: json!([]),
        authority: None,
    })
    .await?;
    let visible_both = insert_record_event(EventSeed {
        actor: caller.id,
        action: "record.updated",
        record_id: record.id,
        visibility: "units",
        units: vec![unit_a.id, unit_b.id],
        occurred: "2026-01-04T00:00:00Z",
        changes: json!([]),
        authority: None,
    })
    .await?;
    // Snapshot never named the caller's unit: hidden even
    // though the record is in scope now (ceiling, no widening).
    insert_record_event(EventSeed {
        actor: caller.id,
        action: "record.assigned",
        record_id: record.id,
        visibility: "units",
        units: vec![unit_b.id],
        occurred: "2026-01-05T00:00:00Z",
        changes: json!([]),
        authority: None,
    })
    .await?;
    for (action, visibility, units, occurred) in [
        ("record.archived", "hidden", Vec::new(), "2026-01-06T00:00:00Z"),
        ("record.restored", "global", Vec::new(), "2026-01-07T00:00:00Z"),
        ("record.updated", "units", Vec::new(), "2026-01-08T00:00:00Z"),
    ] {
        insert_record_event(EventSeed {
            actor: caller.id,
            action,
            record_id: record.id,
            visibility,
            units,
            occurred,
            changes: json!([]),
            authority: None,
        })
        .await?;
    }
    // Another record's event never joins this history.
    insert_record_event(EventSeed {
        actor: caller.id,
        action: "record.created",
        record_id: other.id,
        visibility: "units",
        units: vec![unit_a.id],
        occurred: "2026-01-09T00:00:00Z",
        changes: json!([]),
        authority: None,
    })
    .await?;

    let page = app
        .get(format!("/api/v1/records/{}/history", record.id))
        .token(&token)
        .await;
    assert_eq!(
        history_ids(&page),
        vec![visible_both.id, visible.id],
        "only snapshot-visible events of this record, newest first"
    );
    assert_eq!(page.json()["meta"]["total"], 2, "invisible events are not counted");

    // A caller in the subject unit only: the record is in
    // scope, the [A]-snapshot event stays hidden (not
    // counted), the [B]- and [A,B]-snapshot events are
    // visible — plus the previous read's audit.read, whose
    // snapshot carries the record's current relations [A,B].
    let subject_caller = make_user(Some(unit_b.id)).await?;
    attach_to(&subject_caller, unit_b.id).await?;
    let subject_token = records_token(&subject_caller).await?;
    let page = app
        .get(format!("/api/v1/records/{}/history", record.id))
        .token(&subject_token)
        .await;
    let actions = history_actions(&page);
    assert_eq!(actions.first().map(String::as_str), Some("audit.read"));
    assert!(actions.contains(&"record.updated".to_string()));
    assert!(actions.contains(&"record.assigned".to_string()));
    assert!(!actions.contains(&"record.created".to_string()));
    assert_eq!(page.json()["meta"]["total"], 3);

    // A unit-less record its owner can see: its events
    // snapshot `hidden`, so the history is an empty page in
    // the one pagination shape — including a directly seeded
    // `units` event, whose current owner is unprovable.
    let personal = app
        .post("/api/v1/records")
        .token(&token)
        .json(json!({ "title": "Personal" }))
        .await;
    personal.assert_status(201);
    let personal_id = personal.json()["data"]["id"].as_i64().expect("record id");
    insert_record_event(EventSeed {
        actor: caller.id,
        action: "record.updated",
        record_id: personal_id,
        visibility: "units",
        units: vec![unit_a.id],
        occurred: "2026-01-10T00:00:00Z",
        changes: json!([]),
        authority: None,
    })
    .await?;
    let empty = app
        .get(format!("/api/v1/records/{personal_id}/history"))
        .token(&token)
        .await;
    empty.assert_ok();
    assert_eq!(empty.json()["data"], json!([]));
    assert_eq!(empty.json()["meta"]["total"], 0);
    assert_eq!(empty.json()["meta"]["current_page"], 1);
    assert_eq!(empty.json()["meta"]["per_page"], 20);
    assert_eq!(empty.json()["meta"]["last_page"], 1);
    assert_eq!(empty.json()["links"]["prev"], serde_json::Value::Null);
    assert_eq!(empty.json()["links"]["next"], serde_json::Value::Null);

    // An archived record's history stays readable (REC-08).
    let archived = seed_record(Seed {
        title: "archived",
        creator: caller.id,
        owner_type: "unit",
        owner_id: unit_a.id,
        recording: Some(unit_a.id),
        subject: None,
        assignee: None,
        archived: true,
    })
    .await?;
    let event = insert_record_event(EventSeed {
        actor: caller.id,
        action: "record.archived",
        record_id: archived.id,
        visibility: "units",
        units: vec![unit_a.id],
        occurred: "2026-01-11T00:00:00Z",
        changes: json!([]),
        authority: None,
    })
    .await?;
    let page = app
        .get(format!("/api/v1/records/{}/history", archived.id))
        .token(&token)
        .await;
    assert_eq!(history_ids(&page), vec![event.id]);
    Ok(())
}

#[laravel::test]
async fn history_pagination_order_dto_masking_and_strict_422(app: Application) -> laravel::Result<()> {
    // AUD-10 (plan numbering): the one v1 pagination shape,
    // newest first with a stable id tie-break, strict 422s
    // with no silent clamp, the exact AuditEvent DTO and
    // `changes` re-masked on read.
    let unit = make_unit("unit-a", None).await?;
    let caller = make_user(Some(unit.id)).await?;
    attach_to(&caller, unit.id).await?;
    let token = records_token(&caller).await?;
    let record = seed_record(Seed {
        title: "paged history",
        creator: caller.id,
        owner_type: "unit",
        owner_id: unit.id,
        recording: Some(unit.id),
        subject: None,
        assignee: None,
        archived: false,
    })
    .await?;
    // Seeded in the future so each read's own audit.read
    // (occurred now) sorts after them: the pages below then
    // show its effect on `total` explicitly, at the tail.
    let mut seeded = Vec::new();
    for _ in 0..5 {
        seeded.push(
            insert_record_event(EventSeed {
                actor: caller.id,
                action: "record.updated",
                record_id: record.id,
                visibility: "units",
                units: vec![unit.id],
                occurred: "2099-01-01T00:00:00Z",
                changes: json!([]),
                authority: None,
            })
            .await?,
        );
    }
    let newest = insert_record_event(EventSeed {
        actor: caller.id,
        action: "record.archived",
        record_id: record.id,
        visibility: "units",
        units: vec![unit.id],
        occurred: "2099-01-02T00:00:00Z",
        changes: json!([
            { "field": "owner_id", "before": 1, "after": 2 },
            { "field": "password", "before": null, "after": "hunter2-secret" },
            { "field": "n_code", "before": null, "after": caller.n_code },
            { "field": "token", "before": null, "after": "tok-secret" },
            { "field": "email", "before": null, "after": "a@example.com" },
            { "field": "phone", "before": null, "after": "09120000000" },
        ]),
        authority: Some(json!({
            "type": "permission",
            "reference": "manage_records",
            "secret": "authority-secret",
        })),
    })
    .await?;

    let page_one = app
        .get(format!("/api/v1/records/{}/history?per_page=2", record.id))
        .token(&token)
        .await;
    assert_eq!(
        history_ids(&page_one),
        vec![newest.id, seeded[4].id],
        "newest first, id-descending tie-break"
    );
    assert_eq!(page_one.json()["meta"]["current_page"], 1);
    assert_eq!(page_one.json()["meta"]["per_page"], 2);
    assert_eq!(page_one.json()["meta"]["total"], 6);
    assert_eq!(page_one.json()["meta"]["last_page"], 3);
    assert_eq!(page_one.json()["links"]["prev"], serde_json::Value::Null);
    assert!(
        page_one.json()["links"]["next"]
            .as_str()
            .is_some_and(|link| link.contains("page=2")),
        "next link: {}",
        page_one.json()["links"]
    );

    // Exact DTO keys; changes re-masked (only the allowlisted
    // owner_id survives), malformed authority reads as null,
    // and no secret or full national code leaves.
    let row = &page_one.json()["data"][0];
    let mut keys: Vec<&str> = row
        .as_object()
        .expect("event is an object")
        .keys()
        .map(String::as_str)
        .collect();
    keys.sort_unstable();
    assert_eq!(keys, EVENT_KEYS);
    assert_eq!(row["subject_type"], "Record");
    assert_eq!(row["subject_id"], record.id);
    assert_eq!(row["actor_user_id"], caller.id);
    assert_eq!(row["actor_name"], "test user");
    assert_eq!(
        row["changes"],
        json!([{ "field": "owner_id", "before": 1, "after": 2 }])
    );
    assert_eq!(row["authority_context"], serde_json::Value::Null);
    let body = page_one.json().to_string();
    for secret in [
        "hunter2-secret",
        "tok-secret",
        "a@example.com",
        "09120000000",
        "authority-secret",
        caller.n_code.as_str(),
    ] {
        assert!(!body.contains(secret), "history leaks {secret}");
    }

    // Page 2: the first read's audit.read has joined the
    // history (total 6 -> 7, at the tail by occurred_at).
    let page_two = app
        .get(format!("/api/v1/records/{}/history?per_page=2&page=2", record.id))
        .token(&token)
        .await;
    assert_eq!(history_ids(&page_two), vec![seeded[3].id, seeded[2].id]);
    assert_eq!(page_two.json()["meta"]["total"], 7);
    assert_eq!(page_two.json()["meta"]["last_page"], 4);

    // Strict 422s, naming the field, no silent clamp; an
    // unknown or duplicated parameter is named too. None of
    // them writes an audit.read.
    let reads_before = audit_read_rows().await?.len();
    for (query, field) in [
        ("per_page=0", "per_page"),
        ("per_page=101", "per_page"),
        ("per_page=abc", "per_page"),
        ("page=0", "page"),
        ("page=-1", "page"),
        ("page=abc", "page"),
        ("page=4294967296", "page"),
        ("action=record.created", "action"),
        ("per_page=2&per_page=3", "per_page"),
    ] {
        let response = app
            .get(format!("/api/v1/records/{}/history?{query}", record.id))
            .token(&token)
            .await;
        assert_validation(&response, field);
    }
    // Scope first: the same invalid query on a missing
    // record is the identical 404, never a distinguishing 422.
    assert_envelope(
        &app.get("/api/v1/records/999999/history?per_page=0").token(&token).await,
        404,
        "RECORD_NOT_FOUND",
    );
    assert_eq!(audit_read_rows().await?.len(), reads_before, "a 422 writes none");
    Ok(())
}

#[laravel::test]
async fn history_audit_read_exactly_once_and_fail_closed(app: Application) -> laravel::Result<()> {
    // AUD-07 + AUD-08 (plan numbering): exactly one
    // `audit.read` per successful history read (subject: the
    // record, authority `manage_records`), none on
    // 403/404/422/405, fail-closed on a failed write; the
    // request id correlates the causing request, the event
    // and the read row. No update/delete route exists.
    let unit = make_unit("unit-a", None).await?;
    let caller = make_user(Some(unit.id)).await?;
    attach_to(&caller, unit.id).await?;
    let token = records_token(&caller).await?;
    let created = app
        .post("/api/v1/records")
        .token(&token)
        .header("X-Request-Id", "req-history-create-1")
        .json(json!({
            "title": "Unit record",
            "owner_type": "unit",
            "owner_id": unit.id,
            "recording_unit_id": unit.id,
        }))
        .await;
    created.assert_status(201);
    let record_id = created.json()["data"]["id"].as_i64().expect("record id");
    let history = format!("/api/v1/records/{record_id}/history");

    let first = app
        .get(&history)
        .token(&token)
        .header("X-Request-Id", "req-history-read-1")
        .await;
    assert_eq!(history_actions(&first), ["record.created"]);
    assert_eq!(first.json()["meta"]["total"], 1);
    assert_eq!(
        first.json()["data"][0]["request_id"],
        "req-history-create-1",
        "the event carries its causing request id (AUD-07)"
    );
    let reads = audit_read_rows().await?;
    assert_eq!(reads.len(), 1, "exactly one audit.read");
    let read = &reads[0];
    assert_eq!(read.user_id, Some(caller.id));
    assert_eq!(read.subject_type.as_deref(), Some("Record"));
    assert_eq!(read.subject_id, Some(record_id));
    assert_eq!(read.request_id.as_deref(), Some("req-history-read-1"));
    assert_eq!(
        read.authority_context,
        Some(json!({ "type": "permission", "reference": "manage_records" }))
    );
    assert_eq!(read.visibility, "units");
    assert_eq!(read.visibility_unit_ids.0, vec![unit.id]);
    assert_eq!(
        read.new_values,
        Some(json!({ "surface": "api", "read_kind": "history", "result_count": 1 }))
    );

    // The next read counts that row explicitly: it heads the
    // history (newest first) and total grows by exactly one.
    let second = app.get(&history).token(&token).await;
    assert_eq!(history_actions(&second), ["audit.read", "record.created"]);
    assert_eq!(second.json()["meta"]["total"], 2);
    assert_eq!(second.json()["data"][0]["subject_type"], "Record");
    assert_eq!(audit_read_rows().await?.len(), 2);

    // Refused reads write none: 403, 404, 422 and the
    // read-only 405s (AUD-08: no update/delete path).
    let wrong_ability = token_for(&caller, &[USERS_READ]).await?;
    assert_envelope(&app.get(&history).token(&wrong_ability).await, 403, "AUTH_FORBIDDEN");
    assert_envelope(
        &app.get("/api/v1/records/999999/history").token(&token).await,
        404,
        "RECORD_NOT_FOUND",
    );
    assert_validation(
        &app.get(format!("{history}?per_page=0")).token(&token).await,
        "per_page",
    );
    for response in [
        app.post(&history).token(&token).await,
        app.put(&history).token(&token).await,
        app.patch(&history).token(&token).await,
        app.delete(&history).token(&token).await,
    ] {
        response.assert_status(405);
    }
    assert_eq!(audit_read_rows().await?.len(), 2, "a refused read writes none");

    // A failed audit.read write fails the read closed: 500
    // SERVER_ERROR, no data; then recovery writes exactly one.
    raw_sql(
        "CREATE FUNCTION fail_history_read() RETURNS trigger AS $$ \
         BEGIN RAISE EXCEPTION 'audit unavailable'; END; $$ LANGUAGE plpgsql",
    )
    .await?;
    raw_sql(
        "CREATE TRIGGER fail_history_read BEFORE INSERT ON activity_logs \
         FOR EACH ROW WHEN (NEW.type = 'audit.read') \
         EXECUTE FUNCTION fail_history_read()",
    )
    .await?;
    let failed = app.get(&history).token(&token).await;
    assert_envelope(&failed, 500, "SERVER_ERROR");
    assert!(failed.json().get("data").is_none(), "no data on a failed audit.read");
    assert_eq!(audit_read_rows().await?.len(), 2);
    raw_sql("DROP TRIGGER fail_history_read ON activity_logs").await?;
    raw_sql("DROP FUNCTION fail_history_read()").await?;
    app.get(&history).token(&token).await.assert_ok();
    assert_eq!(audit_read_rows().await?.len(), 3);
    Ok(())
}

#[laravel::test]
async fn history_reconstructs_owner_and_assignee_aud04(app: Application) -> laravel::Result<()> {
    // AUD-04 + REC-04/05/08/09 (plan numbering): the
    // before/after Owner and Assignee chain is reconstructed
    // from the returned history alone (newest first, read in
    // reverse), matches the record's current state and the
    // ownership/assignment history rows, and archiving keeps
    // the history readable until restore.
    let unit_a = make_unit("unit-a", None).await?;
    let unit_b = make_unit("unit-b", None).await?;
    let caller = make_user(Some(unit_a.id)).await?;
    attach_to(&caller, unit_a.id).await?;
    attach_to(&caller, unit_b.id).await?;
    let token = transfer_token(&caller).await?;
    let assignee_one = make_user(None).await?;
    let assignee_two = make_user(None).await?;

    let created = app
        .post("/api/v1/records")
        .token(&token)
        .json(json!({
            "title": "SecretTitleXYZ",
            "owner_type": "unit",
            "owner_id": unit_a.id,
            "recording_unit_id": unit_a.id,
            "assignee_user_id": assignee_one.id,
        }))
        .await;
    created.assert_status(201);
    let record_id = created.json()["data"]["id"].as_i64().expect("record id");
    app.post(format!("/api/v1/records/{record_id}/assign"))
        .token(&token)
        .json(json!({ "assignee_user_id": assignee_two.id }))
        .await
        .assert_ok();
    app.post(format!("/api/v1/records/{record_id}/transfer-ownership"))
        .token(&token)
        .json(json!({ "owner_type": "unit", "owner_id": unit_b.id, "reason": "ReasonXYZ" }))
        .await
        .assert_ok();
    app.patch(format!("/api/v1/records/{record_id}"))
        .token(&token)
        .header("if-match", "\"3\"")
        .json(json!({ "title": "NewTitleXYZ" }))
        .await
        .assert_ok();
    app.post(format!("/api/v1/records/{record_id}/archive"))
        .token(&token)
        .await
        .assert_ok();

    // History of the archived record (REC-08), newest first.
    let page = app
        .get(format!("/api/v1/records/{record_id}/history?per_page=100"))
        .token(&token)
        .await;
    page.assert_ok();
    assert_eq!(
        history_actions(&page),
        [
            "record.archived",
            "record.updated",
            "record.ownership_transferred",
            "record.assigned",
            "record.created",
        ]
    );
    assert_eq!(page.json()["meta"]["total"], 5);
    let body = page.json().to_string();
    for content in ["SecretTitleXYZ", "NewTitleXYZ", "ReasonXYZ"] {
        assert!(!body.contains(content), "history leaks content {content}");
    }

    // Reconstruct in chronological order from the returned
    // changes alone: each step's before is the previous
    // step's after, for owner and assignee alike, and the
    // creator never changes (REC-04).
    let mut events = page.json()["data"].as_array().expect("data is a list").clone();
    events.reverse();
    let change = |event: &serde_json::Value, field: &str| {
        event["changes"]
            .as_array()
            .expect("changes is a list")
            .iter()
            .find(|entry| entry["field"] == field)
            .unwrap_or_else(|| panic!("no {field} change in {event}"))
            .clone()
    };
    let mut owner = (
        change(&events[0], "owner_type")["after"].clone(),
        change(&events[0], "owner_id")["after"].clone(),
    );
    assert_eq!(owner, (json!("unit"), json!(unit_a.id)));
    let mut assignee = change(&events[0], "assignee_user_id")["after"].clone();
    assert_eq!(assignee, json!(assignee_one.id));
    for event in &events {
        assert_eq!(
            change(event, "creator_user_id")["after"],
            json!(caller.id),
            "creator is historical and never changes"
        );
        if event["action"] == "record.ownership_transferred" {
            assert_eq!(change(event, "owner_type")["before"], owner.0);
            assert_eq!(change(event, "owner_id")["before"], owner.1);
            owner = (
                change(event, "owner_type")["after"].clone(),
                change(event, "owner_id")["after"].clone(),
            );
        }
        if event["action"] == "record.assigned" {
            assert_eq!(change(event, "assignee_user_id")["before"], assignee);
            assignee = change(event, "assignee_user_id")["after"].clone();
        }
    }
    let fresh = fresh_record(record_id).await?;
    assert_eq!(owner, (json!(fresh.owner_type), json!(fresh.owner_id)));
    assert_eq!(assignee, json!(fresh.assignee_user_id));
    assert_eq!(fresh.status, "archived");

    // The two history tables tell the same story (one audit
    // source, proven consistent — never merged).
    let mut ownership = RecordOwnershipHistory::query()
        .filter(RecordOwnershipHistory::record_id.eq(record_id))
        .get()
        .await?;
    ownership.sort_by_key(|row| row.id);
    assert_eq!(ownership.len(), 2);
    assert_eq!(ownership[0].from_owner_type, None);
    assert_eq!(
        (ownership[0].to_owner_type.as_str(), ownership[0].to_owner_id),
        ("unit", unit_a.id)
    );
    assert_eq!(
        (
            ownership[1].from_owner_type.as_deref(),
            ownership[1].from_owner_id,
            ownership[1].to_owner_type.as_str(),
            ownership[1].to_owner_id,
        ),
        (Some("unit"), Some(unit_a.id), "unit", unit_b.id)
    );
    let mut assignments = RecordAssignmentHistory::query()
        .filter(RecordAssignmentHistory::record_id.eq(record_id))
        .get()
        .await?;
    assignments.sort_by_key(|row| row.id);
    assert_eq!(assignments.len(), 2);
    assert_eq!(
        (assignments[0].from_assignee_user_id, assignments[0].to_assignee_user_id),
        (None, Some(assignee_one.id))
    );
    assert_eq!(
        (assignments[1].from_assignee_user_id, assignments[1].to_assignee_user_id),
        (Some(assignee_one.id), Some(assignee_two.id))
    );

    // Restore with the write gate (REC-09); the next history
    // counts the previous read's audit.read explicitly.
    app.post(format!("/api/v1/records/{record_id}/restore"))
        .token(&token)
        .await
        .assert_ok();
    assert_eq!(fresh_record(record_id).await?.status, "active");
    let page = app
        .get(format!("/api/v1/records/{record_id}/history?per_page=100"))
        .token(&token)
        .await;
    assert_eq!(
        history_actions(&page),
        [
            "record.restored",
            "audit.read",
            "record.archived",
            "record.updated",
            "record.ownership_transferred",
            "record.assigned",
            "record.created",
        ]
    );
    assert_eq!(page.json()["meta"]["total"], 7);
    Ok(())
}
