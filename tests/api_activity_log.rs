use std::sync::atomic::{AtomicU32, Ordering};

use app::models::{ActivityLog, Person, Unit, UnitType, User, UserUnit};
use app::support::api_tokens::{self, USERS_READ, USERS_WRITE};
use app::support::national_code;
use laravel::db::{self, Json, col, values};
use laravel::model::{create, joined};
use laravel::testing::TestResponse;
use laravel::testing::prelude::*;
use serde_json::json;
use spatie_permission::PermissionRegistrar;

// User/role management task 11 of 12: `GET /api/v1/activity-log`,
// the last PLANNED operation (PLANNED 1 -> 0). Gate
// `users:read` + fresh `manage_users`, fail-closed without a
// current token (`acting_as` included), inside the task-9 order
// auth -> rate limit -> must-change -> ability. Visibility was
// fail-closed on the subject with no admin shortcut; Records +
// Audit task 7 of 12 reconciled it with the task-6
// snapshot-ceiling + final-owner rule (seeded rows below carry
// the writer's snapshot, and every successful read now writes
// exactly one `audit.read` row that later reads in this file
// must count — the full matrix lives in
// `tests/activity_log_compat.rs`). Strict filters/pagination
// (422, never a silent clamp), the exact contract DTO,
// read-only. Real tokens (`.token(...)`) throughout.

const ENTRY_KEYS: [&str; 11] = [
    "actor_name",
    "actor_user_id",
    "created_at",
    "description",
    "id",
    "ip_address",
    "new_values",
    "old_values",
    "subject_id",
    "subject_type",
    "type",
];

async fn make_person(u_id: Option<i64>) -> laravel::Result<Person> {
    static NEXT: AtomicU32 = AtomicU32::new(600_000_000);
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

async fn make_unit(name: &str) -> laravel::Result<Unit> {
    create!(Unit {
        name: name.to_string(),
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

/// Seed one row with the visibility snapshot the Audit
/// writer would have taken (task 7: the legacy query judges
/// the snapshot ceiling + final owner, so a row seeded
/// without a snapshot is `hidden` and stays invisible).
async fn insert_log(
    actor_id: Option<i64>,
    activity_type: &str,
    subject_type: Option<&str>,
    subject_id: Option<i64>,
    visibility: &str,
    units: Vec<i64>,
) -> laravel::Result<ActivityLog> {
    create!(ActivityLog {
        user_id: actor_id,
        activity_type: activity_type.to_string(),
        subject_type: subject_type.map(str::to_string),
        subject_id,
        description: "رویداد آزمایشی".to_string(),
        old_values: Some(json!({ "role_id": 3, "name": "before_name" })),
        new_values: Some(json!({ "role_id": 3, "name": "after_name" })),
        ip_address: Some("127.0.0.1".to_string()),
        user_agent: Some("test".to_string()),
        visibility: visibility.to_string(),
        visibility_unit_ids: Json(units),
    })
    .await
}

/// The `audit.read` rows written so far, newest first — every
/// successful read in this file adds exactly one (task 7).
async fn audit_read_ids_desc() -> laravel::Result<Vec<i64>> {
    let mut ids: Vec<i64> = ActivityLog::query()
        .filter(ActivityLog::activity_type.eq("audit.read"))
        .pluck(ActivityLog::id)
        .await?;
    ids.sort_unstable_by(|a, b| b.cmp(a));
    Ok(ids)
}

fn assert_envelope(response: &TestResponse, status: u16, code: &str) {
    response.assert_status(status);
    let body = response.json();
    assert_eq!(body["code"], code, "envelope code: {body}");
}

fn assert_validation(response: &TestResponse, field: &str) {
    response.assert_status(422);
    let body = response.json();
    assert_eq!(body["code"], "VALIDATION_FAILED");
    assert!(
        body["errors"][field]
            .as_array()
            .is_some_and(|messages| !messages.is_empty()),
        "errors.{field} names the field: {body}"
    );
}

fn entry_ids(response: &TestResponse) -> Vec<i64> {
    response.assert_ok();
    response.json()["data"]
        .as_array()
        .expect("data is a list")
        .iter()
        .map(|row| row["id"].as_i64().expect("entry id"))
        .collect()
}

#[laravel::test]
async fn gate_fails_closed_and_must_change_comes_first(app: Application) -> laravel::Result<()> {
    let viewer = make_user(None).await?;
    grant(&viewer, &["manage_users"]).await?;
    let token = token_for(&viewer, &[USERS_READ]).await?;

    // No token: the identical 401. `acting_as` (no current
    // token): fail-closed 403.
    assert_envelope(&app.get("/api/v1/activity-log").await, 401, "AUTH_UNAUTHENTICATED");
    assert_envelope(
        &app.get("/api/v1/activity-log").acting_as(&viewer).await,
        403,
        "AUTH_FORBIDDEN",
    );

    // Ability without the permission, and the permission
    // without the ability, both refuse.
    let ability_only = make_user(None).await?;
    let ability_token = token_for(&ability_only, &[USERS_READ]).await?;
    assert_envelope(
        &app.get("/api/v1/activity-log").token(&ability_token).await,
        403,
        "AUTH_FORBIDDEN",
    );
    let wrong_ability = token_for(&viewer, &[USERS_WRITE]).await?;
    assert_envelope(
        &app.get("/api/v1/activity-log").token(&wrong_ability).await,
        403,
        "AUTH_FORBIDDEN",
    );

    // Both halves pass.
    app.get("/api/v1/activity-log").token(&token).await.assert_ok();

    // The permission is fresh: revoking it closes the endpoint
    // to the already issued token.
    db::table("model_has_permissions")
        .filter(col("model_id").eq(viewer.id))
        .delete()
        .await?;
    assert_envelope(
        &app.get("/api/v1/activity-log").token(&token).await,
        403,
        "AUTH_FORBIDDEN",
    );
    grant(&viewer, &["manage_users"]).await?;

    // Must-change ordering: a flagged caller is refused with
    // PASSWORD_CHANGE_REQUIRED before the ability gate — even
    // with a token that also lacks the ability.
    db::table("users")
        .filter(col("id").eq(viewer.id))
        .update(values! { must_change_password: true })
        .await?;
    assert_envelope(
        &app.get("/api/v1/activity-log").token(&token).await,
        403,
        "PASSWORD_CHANGE_REQUIRED",
    );
    assert_envelope(
        &app.get("/api/v1/activity-log").token(&wrong_ability).await,
        403,
        "PASSWORD_CHANGE_REQUIRED",
    );

    Ok(())
}

#[laravel::test]
async fn scope_filters_pagination_and_exact_dto(app: Application) -> laravel::Result<()> {
    let root = make_unit("root-unit").await?;
    let outside = make_unit("outside-unit").await?;
    let viewer = make_user(Some(root.id)).await?;
    grant(&viewer, &["manage_users"]).await?;
    attach_to(&viewer, root.id).await?;
    let token = token_for(&viewer, &[USERS_READ]).await?;
    let in_scope = make_user(Some(root.id)).await?;
    let out_scope = make_user(Some(outside.id)).await?;
    // A membership-only in-scope user (person elsewhere).
    let member = make_user(Some(outside.id)).await?;
    attach_to(&member, root.id).await?;

    let expert: Option<i64> = db::table("roles").filter(col("name").eq("expert")).value("id").await?;
    let expert = expert.expect("expert role");
    let calendar: Option<i64> = db::table("permissions")
        .filter(col("name").eq("calendar"))
        .value("id")
        .await?;
    let calendar = calendar.expect("calendar permission");

    let user_in = insert_log(
        Some(viewer.id),
        "user.created",
        Some("User"),
        Some(in_scope.id),
        "units",
        vec![root.id],
    )
    .await?;
    let user_out = insert_log(
        Some(viewer.id),
        "user.created",
        Some("User"),
        Some(out_scope.id),
        "units",
        vec![outside.id],
    )
    .await?;
    let user_member = insert_log(
        Some(viewer.id),
        "user.updated",
        Some("User"),
        Some(member.id),
        "units",
        vec![outside.id, root.id],
    )
    .await?;
    let role_row = insert_log(
        Some(viewer.id),
        "role.created",
        Some("Role"),
        Some(expert),
        "global",
        vec![],
    )
    .await?;
    let permission_row = insert_log(
        Some(viewer.id),
        "permission.created",
        Some("Permission"),
        Some(calendar),
        "global",
        vec![],
    )
    .await?;
    let login_in = insert_log(Some(in_scope.id), "login", None, None, "units", vec![root.id]).await?;
    let login_out = insert_log(Some(out_scope.id), "login", None, None, "units", vec![outside.id]).await?;
    let unit_row = insert_log(
        Some(viewer.id),
        "unit.updated",
        Some("Unit"),
        Some(root.id),
        "units",
        vec![root.id],
    )
    .await?;

    let response = app.get("/api/v1/activity-log").token(&token).await;
    let ids = entry_ids(&response);
    assert_eq!(
        ids,
        vec![login_in.id, permission_row.id, role_row.id, user_member.id, user_in.id],
        "visible set, newest first"
    );
    for hidden in [user_out.id, login_out.id, unit_row.id] {
        assert!(!ids.contains(&hidden), "entry {hidden} hidden");
    }

    // Exact DTO keys and values; no password, no full n_code,
    // no token material anywhere in the body.
    let body = response.json();
    let first = &body["data"][0];
    let mut keys: Vec<&str> = first
        .as_object()
        .expect("entry object")
        .keys()
        .map(String::as_str)
        .collect();
    keys.sort_unstable();
    assert_eq!(keys, ENTRY_KEYS);
    assert_eq!(first["type"], "login");
    assert_eq!(first["actor_user_id"], in_scope.id);
    assert_eq!(first["actor_name"], "test user");
    assert_eq!(first["subject_type"], serde_json::Value::Null);
    assert_eq!(first["ip_address"], "127.0.0.1");
    assert!(first["created_at"].is_string());
    let raw = body.to_string();
    assert!(!raw.contains(&in_scope.n_code), "full n_code leaked: {raw}");
    assert!(!raw.contains("password"), "password leaked: {raw}");
    assert_eq!(body["meta"]["total"], 5);
    assert_eq!(body["meta"]["per_page"], 20);
    assert!(body["links"]["first"].is_string());

    // Filters.
    let filtered = app.get("/api/v1/activity-log?type=role.created").token(&token).await;
    assert_eq!(entry_ids(&filtered), vec![role_row.id]);
    let filtered = app.get("/api/v1/activity-log?subject_type=User").token(&token).await;
    assert_eq!(entry_ids(&filtered), vec![user_member.id, user_in.id]);
    let filtered = app
        .get(format!(
            "/api/v1/activity-log?subject_type=User&subject_id={}",
            out_scope.id
        ))
        .token(&token)
        .await;
    assert!(entry_ids(&filtered).is_empty(), "filters never widen the scope");
    // The actor filter also matches the `audit.read` rows
    // the successful reads above wrote (task 7: exactly one
    // per successful read, actor = the viewer, newest first).
    let reads_so_far = audit_read_ids_desc().await?;
    assert_eq!(reads_so_far.len(), 4, "one audit.read per successful read");
    let filtered = app
        .get(format!("/api/v1/activity-log?actor_user_id={}", viewer.id))
        .token(&token)
        .await;
    let mut expected = reads_so_far;
    expected.extend([permission_row.id, role_row.id, user_member.id, user_in.id]);
    assert_eq!(entry_ids(&filtered), expected);
    let filtered = app
        .get("/api/v1/activity-log?from=2020-01-01T00:00:00Z&to=2999-01-01T00:00:00Z")
        .token(&token)
        .await;
    // 5 seeded entries + the 5 `audit.read` rows so far.
    assert_eq!(entry_ids(&filtered).len(), 10);
    let filtered = app
        .get("/api/v1/activity-log?to=2020-01-01T00:00:00Z")
        .token(&token)
        .await;
    assert!(entry_ids(&filtered).is_empty());

    // Pagination: one v1 shape, page 2 continues the order.
    // The newest entries are the `audit.read` rows of the
    // successful reads above (7 so far, task 7), so the
    // pages walk through them first: 5 seeded + 7 reads.
    let reads = audit_read_ids_desc().await?;
    assert_eq!(reads.len(), 7);
    let page_one = app.get("/api/v1/activity-log?per_page=2").token(&token).await;
    assert_eq!(entry_ids(&page_one), vec![reads[0], reads[1]]);
    assert_eq!(page_one.json()["meta"]["total"], 12);
    assert_eq!(page_one.json()["meta"]["last_page"], 6);
    // Page 2 is fetched after page 1's own `audit.read`
    // landed at the head, shifting the window by one.
    let page_two = app.get("/api/v1/activity-log?per_page=2&page=2").token(&token).await;
    assert_eq!(entry_ids(&page_two), vec![reads[1], reads[2]]);

    // Invalid values are 422 naming the field, never clamped.
    for (query, field) in [
        ("per_page=0", "per_page"),
        ("per_page=101", "per_page"),
        ("per_page=abc", "per_page"),
        ("page=0", "page"),
        ("page=-1", "page"),
        ("subject_id=0", "subject_id"),
        ("subject_id=abc", "subject_id"),
        ("actor_user_id=-2", "actor_user_id"),
        ("from=not-a-date", "from"),
        ("to=2026-13-40T99:99:99Z", "to"),
        ("type=", "type"),
    ] {
        assert_validation(
            &app.get(format!("/api/v1/activity-log?{query}")).token(&token).await,
            field,
        );
    }

    // Empty scope sees only role/permission rows; an admin
    // with no memberships gets the same (no shortcut).
    let empty_viewer = make_user(None).await?;
    grant(&empty_viewer, &["manage_users"]).await?;
    let empty_token = token_for(&empty_viewer, &[USERS_READ]).await?;
    let ids = entry_ids(&app.get("/api/v1/activity-log").token(&empty_token).await);
    assert_eq!(ids, vec![permission_row.id, role_row.id]);

    let admin = make_user(None).await?;
    assign_role(&admin, "admin").await?;
    let admin_token = token_for(&admin, &[USERS_READ]).await?;
    let ids = entry_ids(&app.get("/api/v1/activity-log").token(&admin_token).await);
    assert_eq!(ids, vec![permission_row.id, role_row.id], "no admin shortcut");

    // Read-only: no write operation exists.
    app.post("/api/v1/activity-log").token(&token).await.assert_status(405);
    app.delete("/api/v1/activity-log")
        .token(&token)
        .await
        .assert_status(405);

    Ok(())
}
