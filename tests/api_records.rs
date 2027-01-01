use std::sync::atomic::{AtomicU32, Ordering};

use app::models::{
    ActivityLog, IdempotencyKey, Person, Record, RecordAssignmentHistory, RecordOwnershipHistory, Unit, UnitType, User,
    UserUnit,
};
use app::support::api_tokens::{self, AUDIT_READ, RECORDS_READ, RECORDS_WRITE, USERS_READ};
use app::support::national_code;
use laravel::db::{self, col, values};
use laravel::model::{create, joined};
use laravel::testing::TestResponse;
use laravel::testing::prelude::*;
use serde_json::json;
use spatie_permission::PermissionRegistrar;

// Records + Audit task 9 of 12: `POST /api/v1/records`,
// `GET /api/v1/records` and `GET /api/v1/records/{id}`
// (PLANNED 9 -> 6), exactly per `contracts/openapi.yaml`.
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
    let mut rows = ActivityLog::query()
        .filter(ActivityLog::activity_type.eq("record.created"))
        .get()
        .await?;
    rows.sort_by_key(|row| row.id);
    Ok(rows)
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
async fn planned_writes_stay_unrouted_and_audit_read_follows_the_record(app: Application) -> laravel::Result<()> {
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

    // Task 10/11 operations do not exist yet, authenticated or
    // not: 404, or 405 where the path is routed for GET.
    assert_envelope(
        &app.patch(format!("/api/v1/records/{record_id}"))
            .token(&token)
            .json(json!({ "title": "x" }))
            .await,
        405,
        "RESOURCE_NOT_FOUND",
    );
    for action in ["archive", "restore", "transfer-ownership", "assign"] {
        assert_envelope(
            &app.post(format!("/api/v1/records/{record_id}/{action}"))
                .token(&token)
                .json(json!({}))
                .await,
            404,
            "RESOURCE_NOT_FOUND",
        );
    }
    assert_envelope(
        &app.get(format!("/api/v1/records/{record_id}/history"))
            .token(&token)
            .await,
        404,
        "RESOURCE_NOT_FOUND",
    );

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
    // governs. (Direct row update stands in for the task-10
    // transfer, which does not exist yet.)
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
