use std::sync::atomic::{AtomicU32, Ordering};

use app::models::{ActivityLog, Person, Unit, UnitType, User, UserUnit};
use app::support::api_tokens::{self, AUDIT_READ, USERS_READ};
use app::support::audit_writer::AuditAction;
use app::support::national_code;
use laravel::db::{self, Json, col, values};
use laravel::model::{create, joined};
use laravel::testing::TestResponse;
use laravel::testing::prelude::*;
use laravel::time::Timestamp;
use serde_json::json;
use spatie_permission::PermissionRegistrar;

// Records + Audit task 6 of 12: `GET /api/v1/audit-events` and
// `GET /api/v1/audit-events/{id}` (PLANNED 11 -> 9). Gate
// `audit:read` + fresh `view_audit`, refusal `403
// AUDIT_ACCESS_DENIED`, fail-closed without a current token
// (`acting_as` included), inside the task-9 order auth ->
// rate limit -> must-change -> gate (AUD-08). Visibility is
// the write-time snapshot as a ceiling narrowed by the
// subject's current (final) units — global role/permission
// events for every gate holder, unit-scoped events only on
// snapshot ∩ accessibleUnitIds with the current owner still
// in scope, hidden/unknown never, no admin shortcut
// (AUD-02/03/06; upstream #2473/#2474 final-owner gap).
// Out-of-scope, missing and non-numeric are the identical
// `404 AUDIT_EVENT_NOT_FOUND` (AUD-10). Strict filters
// (`422 AUDIT_FILTER_INVALID`) and pagination (`422
// VALIDATION_FAILED`), the exact 15-key DTO with `changes`
// re-masked on read (AUD-06), read-only, and exactly one
// `audit.read` per successful read, none for a refused one,
// fail-closed on a failed write (AUD-09). Real tokens
// (`.token(...)`) throughout.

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

async fn make_person(u_id: Option<i64>) -> laravel::Result<Person> {
    static NEXT: AtomicU32 = AtomicU32::new(700_000_000);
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
        password: "password",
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

async fn audit_token(user: &User) -> laravel::Result<String> {
    grant(user, &["view_audit"]).await?;
    token_for(user, &[AUDIT_READ]).await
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

/// One seeded audit row, written directly (the writer's own
/// output shape, plus deliberately inconsistent rows the read
/// must fail closed on).
struct Seed {
    actor: Option<i64>,
    actor_type: &'static str,
    action: &'static str,
    subject_type: Option<&'static str>,
    subject_id: Option<i64>,
    outcome: &'static str,
    visibility: &'static str,
    units: Vec<i64>,
    request_id: Option<&'static str>,
    occurred: &'static str,
    changes: serde_json::Value,
    authority: Option<serde_json::Value>,
}

impl Default for Seed {
    fn default() -> Self {
        Self {
            actor: None,
            actor_type: "user",
            action: "user.created",
            subject_type: None,
            subject_id: None,
            outcome: "SUCCESS",
            visibility: "hidden",
            units: Vec::new(),
            request_id: None,
            occurred: "2026-01-01T00:00:00Z",
            changes: json!([]),
            authority: None,
        }
    }
}

async fn insert_event(seed: Seed) -> laravel::Result<ActivityLog> {
    let occurred_at: Timestamp = seed.occurred.parse().expect("seed instant parses");
    create!(ActivityLog {
        user_id: seed.actor,
        actor_type: seed.actor_type.to_string(),
        activity_type: seed.action.to_string(),
        subject_type: seed.subject_type.map(str::to_string),
        subject_id: seed.subject_id,
        outcome: seed.outcome.to_string(),
        description: AuditAction::from_code(seed.action)
            .expect("seed action is registered")
            .description()
            .to_string(),
        old_values: Some(json!({})),
        new_values: Some(json!({})),
        changes: seed.changes,
        request_id: seed.request_id.map(str::to_string),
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

async fn audit_read_rows() -> laravel::Result<Vec<ActivityLog>> {
    let mut rows = ActivityLog::query()
        .filter(ActivityLog::activity_type.eq("audit.read"))
        .get()
        .await?;
    rows.sort_by_key(|row| row.id);
    Ok(rows)
}

fn assert_envelope(response: &TestResponse, status: u16, code: &str) {
    response.assert_status(status);
    let body = response.json();
    assert_eq!(body["code"], code, "envelope code: {body}");
}

fn assert_filter_invalid(response: &TestResponse, field: &str) {
    response.assert_status(422);
    let body = response.json();
    assert_eq!(body["code"], "AUDIT_FILTER_INVALID", "filter code: {body}");
    assert!(
        body["errors"][field]
            .as_array()
            .is_some_and(|messages| !messages.is_empty()),
        "errors.{field} names the field: {body}"
    );
}

fn event_ids(response: &TestResponse) -> Vec<i64> {
    response.assert_ok();
    response.json()["data"]
        .as_array()
        .expect("data is a list")
        .iter()
        .map(|row| row["id"].as_i64().expect("event id"))
        .collect()
}

#[laravel::test]
async fn gate_fails_closed_with_the_audit_code_and_must_change_first(app: Application) -> laravel::Result<()> {
    // AUD-08: the independent gate, either half alone refuses.
    let viewer = make_user(None).await?;
    let token = audit_token(&viewer).await?;

    // No token: the identical 401. `acting_as` (no current
    // token): fail-closed 403 with the audit code, list and
    // detail alike.
    assert_envelope(&app.get("/api/v1/audit-events").await, 401, "AUTH_UNAUTHENTICATED");
    assert_envelope(
        &app.get("/api/v1/audit-events").acting_as(&viewer).await,
        403,
        "AUDIT_ACCESS_DENIED",
    );
    assert_envelope(
        &app.get("/api/v1/audit-events/1").acting_as(&viewer).await,
        403,
        "AUDIT_ACCESS_DENIED",
    );

    // Ability without the permission, and the permission
    // without the ability, both refuse with the audit code.
    let ability_only = make_user(None).await?;
    let ability_token = token_for(&ability_only, &[AUDIT_READ]).await?;
    assert_envelope(
        &app.get("/api/v1/audit-events").token(&ability_token).await,
        403,
        "AUDIT_ACCESS_DENIED",
    );
    let wrong_ability = token_for(&viewer, &[USERS_READ]).await?;
    assert_envelope(
        &app.get("/api/v1/audit-events").token(&wrong_ability).await,
        403,
        "AUDIT_ACCESS_DENIED",
    );
    assert_eq!(audit_read_rows().await?.len(), 0, "a refused read writes no audit.read");

    // Both halves pass; exactly one audit.read, hidden because
    // the reader has no units (recorded, not visible here).
    let response = app.get("/api/v1/audit-events").token(&token).await;
    response.assert_ok();
    assert_eq!(response.json()["data"], json!([]));
    let reads = audit_read_rows().await?;
    assert_eq!(reads.len(), 1);
    assert_eq!(reads[0].visibility, "hidden");
    assert_eq!(reads[0].user_id, Some(viewer.id));

    // The permission is fresh: revoking it closes the endpoint
    // to the already issued token.
    db::table("model_has_permissions")
        .filter(col("model_id").eq(viewer.id))
        .delete()
        .await?;
    assert_envelope(
        &app.get("/api/v1/audit-events").token(&token).await,
        403,
        "AUDIT_ACCESS_DENIED",
    );
    grant(&viewer, &["view_audit"]).await?;

    // Must-change ordering: a flagged caller is refused with
    // PASSWORD_CHANGE_REQUIRED before the gate — even with a
    // token that also lacks the ability.
    db::table("users")
        .filter(col("id").eq(viewer.id))
        .update(values! { must_change_password: true })
        .await?;
    assert_envelope(
        &app.get("/api/v1/audit-events").token(&token).await,
        403,
        "PASSWORD_CHANGE_REQUIRED",
    );
    assert_envelope(
        &app.get("/api/v1/audit-events").token(&wrong_ability).await,
        403,
        "PASSWORD_CHANGE_REQUIRED",
    );
    assert_eq!(
        audit_read_rows().await?.len(),
        1,
        "still exactly the one successful read"
    );

    Ok(())
}

#[laravel::test]
async fn visibility_is_snapshot_ceiling_narrowed_by_current_owner(app: Application) -> laravel::Result<()> {
    // AUD-02/03/06/10 + upstream #2473/#2474: the snapshot
    // never widens, the current (final) owner must still be in
    // scope, an unprovable owner fails closed.
    let root = make_unit("root-unit", None).await?;
    let child = make_unit("child-unit", Some(root.id)).await?;
    let outside = make_unit("outside-unit", None).await?;
    let viewer = make_user(Some(root.id)).await?;
    attach_to(&viewer, root.id).await?;
    let token = audit_token(&viewer).await?;

    let in_scope = make_user(Some(child.id)).await?;
    let member = make_user(Some(outside.id)).await?;
    attach_to(&member, root.id).await?;
    let out_scope = make_user(Some(outside.id)).await?;
    let moved_away = make_user(Some(outside.id)).await?;
    let moved_in = make_user(Some(root.id)).await?;
    let unitless = make_user(None).await?;

    let expert: Option<i64> = db::table("roles").filter(col("name").eq("expert")).value("id").await?;
    let expert = expert.expect("expert role");
    let calendar: Option<i64> = db::table("permissions")
        .filter(col("name").eq("calendar"))
        .value("id")
        .await?;
    let calendar = calendar.expect("calendar permission");

    let global_role = insert_event(Seed {
        actor: Some(viewer.id),
        action: "role.created",
        subject_type: Some("Role"),
        subject_id: Some(expert),
        visibility: "global",
        occurred: "2026-01-01T00:00:01Z",
        ..Seed::default()
    })
    .await?;
    let global_permission = insert_event(Seed {
        actor: Some(viewer.id),
        action: "permission.created",
        subject_type: Some("Permission"),
        subject_id: Some(calendar),
        visibility: "global",
        occurred: "2026-01-01T00:00:02Z",
        ..Seed::default()
    })
    .await?;
    // A global row about a user is not a shape the writer
    // makes; it must not widen past the unit rule.
    let global_user = insert_event(Seed {
        actor: Some(viewer.id),
        subject_type: Some("User"),
        subject_id: Some(in_scope.id),
        visibility: "global",
        occurred: "2026-01-01T00:00:03Z",
        ..Seed::default()
    })
    .await?;
    let user_in = insert_event(Seed {
        actor: Some(viewer.id),
        subject_type: Some("User"),
        subject_id: Some(in_scope.id),
        visibility: "units",
        units: vec![child.id],
        occurred: "2026-01-01T00:00:04Z",
        ..Seed::default()
    })
    .await?;
    let user_member = insert_event(Seed {
        actor: Some(viewer.id),
        action: "user.updated",
        subject_type: Some("User"),
        subject_id: Some(member.id),
        visibility: "units",
        units: vec![root.id],
        occurred: "2026-01-01T00:00:05Z",
        ..Seed::default()
    })
    .await?;
    let user_out = insert_event(Seed {
        actor: Some(viewer.id),
        subject_type: Some("User"),
        subject_id: Some(out_scope.id),
        visibility: "units",
        units: vec![outside.id],
        occurred: "2026-01-01T00:00:06Z",
        ..Seed::default()
    })
    .await?;
    // Snapshot named the viewer's unit, but the subject has
    // since moved away: the final owner governs (#2473).
    let user_moved_away = insert_event(Seed {
        actor: Some(viewer.id),
        subject_type: Some("User"),
        subject_id: Some(moved_away.id),
        visibility: "units",
        units: vec![root.id],
        occurred: "2026-01-01T00:00:07Z",
        ..Seed::default()
    })
    .await?;
    // The subject moved INTO the viewer's scope after the
    // event: the snapshot never named it, so it stays hidden.
    let user_moved_in = insert_event(Seed {
        actor: Some(viewer.id),
        subject_type: Some("User"),
        subject_id: Some(moved_in.id),
        visibility: "units",
        units: vec![outside.id],
        occurred: "2026-01-01T00:00:08Z",
        ..Seed::default()
    })
    .await?;
    // Unprovable current owner: subject gone, subject unit-less.
    let user_gone = insert_event(Seed {
        actor: Some(viewer.id),
        subject_type: Some("User"),
        subject_id: Some(999_999),
        visibility: "units",
        units: vec![root.id],
        occurred: "2026-01-01T00:00:09Z",
        ..Seed::default()
    })
    .await?;
    let user_unitless = insert_event(Seed {
        actor: Some(viewer.id),
        subject_type: Some("User"),
        subject_id: Some(unitless.id),
        visibility: "units",
        units: vec![root.id],
        occurred: "2026-01-01T00:00:10Z",
        ..Seed::default()
    })
    .await?;
    let hidden_user = insert_event(Seed {
        actor: Some(viewer.id),
        subject_type: Some("User"),
        subject_id: Some(in_scope.id),
        visibility: "hidden",
        occurred: "2026-01-01T00:00:11Z",
        ..Seed::default()
    })
    .await?;
    let login_in = insert_event(Seed {
        actor: Some(in_scope.id),
        action: "login",
        visibility: "units",
        units: vec![child.id],
        occurred: "2026-01-01T00:00:12Z",
        ..Seed::default()
    })
    .await?;
    // Subject-less, snapshot in scope, but the actor's current
    // units are outside: final owner governs here too.
    let login_moved_away = insert_event(Seed {
        actor: Some(out_scope.id),
        action: "login",
        visibility: "units",
        units: vec![root.id],
        occurred: "2026-01-01T00:00:13Z",
        ..Seed::default()
    })
    .await?;
    let unknown_subject = insert_event(Seed {
        actor: Some(viewer.id),
        subject_type: Some("Unit"),
        subject_id: Some(root.id),
        visibility: "units",
        units: vec![root.id],
        occurred: "2026-01-01T00:00:14Z",
        ..Seed::default()
    })
    .await?;
    let record_subject = insert_event(Seed {
        actor: Some(viewer.id),
        action: "record.created",
        subject_type: Some("Record"),
        subject_id: Some(1),
        visibility: "units",
        units: vec![root.id],
        occurred: "2026-01-01T00:00:15Z",
        ..Seed::default()
    })
    .await?;
    let failed_login = insert_event(Seed {
        actor_type: "system",
        action: "identity.login_failed",
        outcome: "DENIED",
        visibility: "hidden",
        occurred: "2026-01-01T00:00:16Z",
        ..Seed::default()
    })
    .await?;

    // The first read: exactly the visible set, newest first,
    // and its own audit.read is not in its own response.
    let response = app.get("/api/v1/audit-events").token(&token).await;
    let ids = event_ids(&response);
    assert_eq!(
        ids,
        vec![
            login_in.id,
            user_member.id,
            user_in.id,
            global_permission.id,
            global_role.id
        ],
        "visible set, newest first"
    );
    assert_eq!(response.json()["meta"]["total"], 5);
    for hidden in [
        global_user.id,
        user_out.id,
        user_moved_away.id,
        user_moved_in.id,
        user_gone.id,
        user_unitless.id,
        hidden_user.id,
        login_moved_away.id,
        unknown_subject.id,
        record_subject.id,
        failed_login.id,
    ] {
        assert!(!ids.contains(&hidden), "event {hidden} hidden");
    }

    // Detail: visible events answer, everything else is the
    // identical 404 — out of scope, hidden, missing,
    // non-numeric, zero and negative alike (AUD-10).
    for visible in [global_role.id, user_in.id, login_in.id] {
        let detail = app.get(format!("/api/v1/audit-events/{visible}")).token(&token).await;
        detail.assert_ok();
        assert_eq!(detail.json()["data"]["id"], visible);
    }
    let not_found = app.get("/api/v1/audit-events/999999").token(&token).await;
    assert_envelope(&not_found, 404, "AUDIT_EVENT_NOT_FOUND");
    for path in [
        format!("/api/v1/audit-events/{}", user_out.id),
        format!("/api/v1/audit-events/{}", user_moved_away.id),
        format!("/api/v1/audit-events/{}", hidden_user.id),
        format!("/api/v1/audit-events/{}", failed_login.id),
        "/api/v1/audit-events/abc".to_string(),
        "/api/v1/audit-events/0".to_string(),
        "/api/v1/audit-events/-3".to_string(),
    ] {
        let response = app.get(&path).token(&token).await;
        assert_envelope(&response, 404, "AUDIT_EVENT_NOT_FOUND");
        assert_eq!(response.json(), not_found.json(), "identical 404 body for {path}");
    }

    // Empty scope sees the global events only; an admin with
    // no memberships gets the same (no admin shortcut).
    let empty_viewer = make_user(None).await?;
    let empty_token = audit_token(&empty_viewer).await?;
    let ids = event_ids(&app.get("/api/v1/audit-events").token(&empty_token).await);
    assert_eq!(
        ids,
        vec![global_permission.id, global_role.id],
        "empty scope: global only"
    );

    let admin = make_user(None).await?;
    assign_role(&admin, "admin").await?;
    let admin_token = token_for(&admin, &[AUDIT_READ]).await?;
    let ids = event_ids(&app.get("/api/v1/audit-events").token(&admin_token).await);
    assert_eq!(ids, vec![global_permission.id, global_role.id], "no admin shortcut");

    Ok(())
}

#[laravel::test]
async fn filters_pagination_exact_dto_and_read_masking(app: Application) -> laravel::Result<()> {
    // AUD-06: strict filters/pagination, the exact DTO, and
    // `changes`/`authority_context` re-masked on read.
    let root = make_unit("filter-root", None).await?;
    let viewer = make_user(Some(root.id)).await?;
    attach_to(&viewer, root.id).await?;
    let token = audit_token(&viewer).await?;
    let subject = make_user(Some(root.id)).await?;
    let expert: Option<i64> = db::table("roles").filter(col("name").eq("expert")).value("id").await?;
    let expert = expert.expect("expert role");

    // A row carrying secrets in stored changes/authority (a
    // legacy or directly-inserted row): the DTO must re-mask.
    let sensitive = insert_event(Seed {
        actor: Some(viewer.id),
        subject_type: Some("User"),
        subject_id: Some(subject.id),
        visibility: "units",
        units: vec![root.id],
        request_id: Some("req-sensitive-1"),
        occurred: "2026-02-01T10:00:00Z",
        changes: json!([
            { "field": "name", "before": "before_name", "after": "after_name" },
            { "field": "password", "before": "old-secret", "after": "new-secret" },
            { "field": "n_code", "before": null, "after": subject.n_code },
            { "field": "unit_memberships", "before": [],
              "after": [{ "unit_id": root.id, "token": "tok-secret", "email": "a@example.com" }] },
        ]),
        authority: Some(json!({ "type": "permission", "reference": "manage_users", "token": "tok-secret" })),
        ..Seed::default()
    })
    .await?;
    let denied = insert_event(Seed {
        actor: Some(viewer.id),
        action: "user.updated",
        subject_type: Some("User"),
        subject_id: Some(subject.id),
        outcome: "DENIED",
        visibility: "units",
        units: vec![root.id],
        request_id: Some("req-denied-1"),
        occurred: "2026-02-02T10:00:00Z",
        authority: Some(json!({ "type": "permission", "reference": "manage_users" })),
        ..Seed::default()
    })
    .await?;
    let system_event = insert_event(Seed {
        actor_type: "system",
        action: "role.updated",
        subject_type: Some("Role"),
        subject_id: Some(expert),
        visibility: "global",
        request_id: Some("req-system-1"),
        occurred: "2026-02-03T10:00:00Z",
        ..Seed::default()
    })
    .await?;
    // Five global role.created rows for pagination.
    let mut role_rows = Vec::new();
    for minute in 0..5 {
        role_rows.push(
            insert_event(Seed {
                actor: Some(viewer.id),
                action: "role.created",
                subject_type: Some("Role"),
                subject_id: Some(expert),
                visibility: "global",
                occurred: match minute {
                    0 => "2026-02-04T10:00:00Z",
                    1 => "2026-02-04T10:01:00Z",
                    2 => "2026-02-04T10:02:00Z",
                    3 => "2026-02-04T10:03:00Z",
                    _ => "2026-02-04T10:04:00Z",
                },
                ..Seed::default()
            })
            .await?
            .id,
        );
    }

    // Actor filter first (no audit.read exists yet to join it).
    let filtered = app
        .get(format!(
            "/api/v1/audit-events?actor_user_id={}&action=user.created",
            viewer.id
        ))
        .token(&token)
        .await;
    assert_eq!(event_ids(&filtered), vec![sensitive.id]);

    // Exact DTO keys and masked values on the detail read.
    let detail = app
        .get(format!("/api/v1/audit-events/{}", sensitive.id))
        .token(&token)
        .await;
    detail.assert_ok();
    let data = &detail.json()["data"];
    let mut keys: Vec<&str> = data
        .as_object()
        .expect("event object")
        .keys()
        .map(String::as_str)
        .collect();
    keys.sort_unstable();
    assert_eq!(keys, EVENT_KEYS);
    assert_eq!(data["action"], "user.created");
    assert_eq!(data["actor_type"], "user");
    assert_eq!(data["actor_user_id"], viewer.id);
    assert_eq!(data["actor_name"], "test user");
    assert_eq!(data["subject_type"], "User");
    assert_eq!(data["subject_id"], subject.id);
    assert_eq!(data["outcome"], "SUCCESS");
    assert_eq!(data["request_id"], "req-sensitive-1");
    assert_eq!(data["ip_address"], "127.0.0.1");
    assert!(data["occurred_at"].is_string() && data["recorded_at"].is_string());
    assert_eq!(
        data["changes"],
        json!([
            { "field": "name", "before": "before_name", "after": "after_name" },
            { "field": "unit_memberships", "before": [], "after": [{ "unit_id": root.id }] },
        ]),
        "changes re-masked on read"
    );
    assert_eq!(
        data["authority_context"],
        serde_json::Value::Null,
        "malformed authority reads as null"
    );
    let raw = detail.json().to_string();
    for leaked in [
        "old-secret",
        "new-secret",
        "tok-secret",
        "a@example.com",
        &subject.n_code,
        "password",
    ] {
        assert!(!raw.contains(leaked), "leaked {leaked}: {raw}");
    }

    // The remaining filters, each excluding audit.read by
    // construction (specific action/outcome/actor type/
    // request id, or a past time range).
    let cases: Vec<(String, Vec<i64>)> = vec![
        ("actor_type=system".to_string(), vec![system_event.id]),
        ("action=role.updated".to_string(), vec![system_event.id]),
        (
            format!("subject_type=User&subject_id={}&outcome=DENIED", subject.id),
            vec![denied.id],
        ),
        (
            "subject_type=Role&action=role.updated".to_string(),
            vec![system_event.id],
        ),
        ("outcome=DENIED".to_string(), vec![denied.id]),
        ("request_id=req-system-1".to_string(), vec![system_event.id]),
        (
            "from=2026-02-02T10:00:00Z&to=2026-02-03T10:00:00Z".to_string(),
            vec![system_event.id, denied.id],
        ),
        ("to=2026-02-01T09:59:59Z".to_string(), vec![]),
    ];
    for (query, expected) in cases {
        let filtered = app.get(format!("/api/v1/audit-events?{query}")).token(&token).await;
        assert_eq!(event_ids(&filtered), expected, "filter {query}");
    }
    // Filters never widen the scope.
    let filtered = app
        .get("/api/v1/audit-events?subject_type=User&subject_id=999999")
        .token(&token)
        .await;
    assert!(event_ids(&filtered).is_empty());

    // Pagination: one v1 shape, newest first across pages.
    let newest_first: Vec<i64> = role_rows.iter().rev().copied().collect();
    let page_one = app
        .get("/api/v1/audit-events?action=role.created&per_page=2")
        .token(&token)
        .await;
    assert_eq!(event_ids(&page_one), newest_first[0..2].to_vec());
    let body = page_one.json();
    assert_eq!(body["meta"]["total"], 5);
    assert_eq!(body["meta"]["per_page"], 2);
    assert_eq!(body["meta"]["current_page"], 1);
    assert_eq!(body["meta"]["last_page"], 3);
    assert!(body["links"]["first"].is_string() && body["links"]["next"].is_string());
    assert_eq!(body["links"]["prev"], serde_json::Value::Null);
    let page_three = app
        .get("/api/v1/audit-events?action=role.created&per_page=2&page=3")
        .token(&token)
        .await;
    assert_eq!(event_ids(&page_three), newest_first[4..5].to_vec());
    assert_eq!(page_three.json()["links"]["next"], serde_json::Value::Null);

    // Invalid filters are 422 AUDIT_FILTER_INVALID naming the
    // field; invalid pagination is 422 VALIDATION_FAILED;
    // neither writes an audit.read.
    let reads_before = audit_read_rows().await?.len();
    for (query, field) in [
        ("actor_user_id=0", "actor_user_id"),
        ("actor_user_id=abc", "actor_user_id"),
        ("actor_type=robot", "actor_type"),
        ("actor_type=", "actor_type"),
        ("action=user.exploded", "action"),
        ("action=", "action"),
        ("subject_type=Unit", "subject_type"),
        ("subject_id=5", "subject_id"),
        ("subject_type=User&subject_id=0", "subject_id"),
        ("outcome=MAYBE", "outcome"),
        ("outcome=success", "outcome"),
        ("request_id=has%20space", "request_id"),
        ("request_id=", "request_id"),
        ("from=not-a-date", "from"),
        ("to=2026-13-40T99:99:99Z", "to"),
        ("unknown_param=1", "unknown_param"),
        ("outcome=SUCCESS&outcome=DENIED", "outcome"),
    ] {
        assert_filter_invalid(
            &app.get(format!("/api/v1/audit-events?{query}")).token(&token).await,
            field,
        );
    }
    // An inverted range names both fields.
    let inverted = app
        .get("/api/v1/audit-events?from=2026-02-03T00:00:00Z&to=2026-02-02T00:00:00Z")
        .token(&token)
        .await;
    assert_filter_invalid(&inverted, "from");
    assert_filter_invalid(&inverted, "to");
    for (query, field) in [
        ("per_page=0", "per_page"),
        ("per_page=101", "per_page"),
        ("per_page=abc", "per_page"),
        ("page=0", "page"),
        ("page=-1", "page"),
    ] {
        let response = app.get(format!("/api/v1/audit-events?{query}")).token(&token).await;
        response.assert_status(422);
        assert_eq!(response.json()["code"], "VALIDATION_FAILED", "pagination code: {query}");
        assert!(
            response.json()["errors"][field]
                .as_array()
                .is_some_and(|m| !m.is_empty()),
            "errors.{field} names the field: {query}"
        );
    }
    // Filter + pagination errors together: the audit code,
    // naming every invalid field.
    let both = app
        .get("/api/v1/audit-events?outcome=MAYBE&per_page=0")
        .token(&token)
        .await;
    assert_filter_invalid(&both, "outcome");
    assert_filter_invalid(&both, "per_page");
    assert_eq!(
        audit_read_rows().await?.len(),
        reads_before,
        "a 422 writes no audit.read"
    );

    // Read-only: no write operation exists on either path.
    for response in [
        app.post("/api/v1/audit-events").token(&token).await,
        app.put("/api/v1/audit-events").token(&token).await,
        app.delete("/api/v1/audit-events").token(&token).await,
        app.patch(format!("/api/v1/audit-events/{}", sensitive.id))
            .token(&token)
            .await,
        app.delete(format!("/api/v1/audit-events/{}", sensitive.id))
            .token(&token)
            .await,
    ] {
        response.assert_status(405);
    }
    assert_eq!(
        audit_read_rows().await?.len(),
        reads_before,
        "a 405 writes no audit.read"
    );

    Ok(())
}

async fn raw_sql(sql: &'static str) -> laravel::Result<()> {
    db::transaction(async move |tx| {
        tx.query(sql).statement().await?;
        Ok::<(), laravel::Error>(())
    })
    .await
}

#[laravel::test]
async fn audit_read_is_exactly_one_per_success_and_fail_closed(app: Application) -> laravel::Result<()> {
    // AUD-09: reading the audit trail is itself audited,
    // exactly once per successful read, and a failed write
    // fails the read closed with no data returned.
    let root = make_unit("read-root", None).await?;
    let viewer = make_user(Some(root.id)).await?;
    attach_to(&viewer, root.id).await?;
    let token = audit_token(&viewer).await?;
    let expert: Option<i64> = db::table("roles").filter(col("name").eq("expert")).value("id").await?;
    let global = insert_event(Seed {
        actor: Some(viewer.id),
        action: "role.created",
        subject_type: Some("Role"),
        subject_id: expert,
        visibility: "global",
        occurred: "2026-03-01T10:00:00Z",
        ..Seed::default()
    })
    .await?;

    // List read: one audit.read with the reader as actor, the
    // view_audit authority, the supplied request id, a units
    // snapshot from the reader, and only coarse read metadata.
    let response = app
        .get("/api/v1/audit-events")
        .header("X-Request-Id", "req-audit-read-1")
        .token(&token)
        .await;
    assert_eq!(
        event_ids(&response),
        vec![global.id],
        "own audit.read not in own response"
    );
    let reads = audit_read_rows().await?;
    assert_eq!(reads.len(), 1);
    let read = &reads[0];
    assert_eq!(read.user_id, Some(viewer.id));
    assert_eq!(read.actor_type, "user");
    assert_eq!(read.outcome, "SUCCESS");
    assert_eq!(read.subject_type, None);
    assert_eq!(read.request_id.as_deref(), Some("req-audit-read-1"));
    assert_eq!(
        read.authority_context,
        Some(json!({ "type": "permission", "reference": "view_audit" }))
    );
    assert_eq!(read.visibility, "units");
    assert_eq!(read.visibility_unit_ids.0, vec![root.id]);
    assert_eq!(
        read.new_values,
        Some(json!({ "surface": "api", "read_kind": "list", "result_count": 1 }))
    );

    // Detail read: a second row naming the event read.
    app.get(format!("/api/v1/audit-events/{}", global.id))
        .token(&token)
        .await
        .assert_ok();
    let reads = audit_read_rows().await?;
    assert_eq!(reads.len(), 2);
    assert_eq!(
        reads[1].new_values,
        Some(json!({
            "surface": "api",
            "read_kind": "detail",
            "result_count": 1,
            "audit_event_id": global.id,
        }))
    );

    // The audit.read rows are themselves visible to the
    // reader's scope, and to nobody outside it.
    let own = app.get("/api/v1/audit-events?action=audit.read").token(&token).await;
    assert_eq!(event_ids(&own).len(), 2);
    let outsider = make_user(None).await?;
    let outsider_token = audit_token(&outsider).await?;
    let other = app
        .get("/api/v1/audit-events?action=audit.read")
        .token(&outsider_token)
        .await;
    assert!(
        event_ids(&other).is_empty(),
        "audit.read rows stay in the reader's scope"
    );

    // Refused reads write none: 403, 404, 422.
    let wrong_ability = token_for(&viewer, &[USERS_READ]).await?;
    assert_envelope(
        &app.get("/api/v1/audit-events").token(&wrong_ability).await,
        403,
        "AUDIT_ACCESS_DENIED",
    );
    assert_envelope(
        &app.get("/api/v1/audit-events/999999").token(&token).await,
        404,
        "AUDIT_EVENT_NOT_FOUND",
    );
    assert_filter_invalid(
        &app.get("/api/v1/audit-events?outcome=MAYBE").token(&token).await,
        "outcome",
    );
    let reads_before_failure = audit_read_rows().await?.len();

    // A failed audit.read write fails the read closed: 500
    // SERVER_ERROR, no data, list and detail alike.
    raw_sql(
        "CREATE FUNCTION fail_audit_read() RETURNS trigger AS $$ \
         BEGIN RAISE EXCEPTION 'audit unavailable'; END; $$ LANGUAGE plpgsql",
    )
    .await?;
    raw_sql(
        "CREATE TRIGGER fail_audit_read BEFORE INSERT ON activity_logs \
         FOR EACH ROW WHEN (NEW.type = 'audit.read') \
         EXECUTE FUNCTION fail_audit_read()",
    )
    .await?;
    for path in [
        "/api/v1/audit-events".to_string(),
        format!("/api/v1/audit-events/{}", global.id),
    ] {
        let response = app.get(&path).token(&token).await;
        assert_envelope(&response, 500, "SERVER_ERROR");
        assert!(
            response.json().get("data").is_none(),
            "no data on a failed audit.read: {path}"
        );
    }
    assert_eq!(audit_read_rows().await?.len(), reads_before_failure);

    raw_sql("DROP TRIGGER fail_audit_read ON activity_logs").await?;
    raw_sql("DROP FUNCTION fail_audit_read()").await?;

    // And the read works again, exactly one more row.
    app.get("/api/v1/audit-events").token(&token).await.assert_ok();
    assert_eq!(audit_read_rows().await?.len(), reads_before_failure + 1);

    Ok(())
}
