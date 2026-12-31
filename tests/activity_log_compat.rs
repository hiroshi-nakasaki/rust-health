use std::sync::atomic::{AtomicU32, Ordering};

use app::models::{ActivityLog, Person, Unit, UnitType, User, UserUnit};
use app::support::api_tokens::{self, USERS_READ, USERS_WRITE};
use app::support::audit_writer::AuditAction;
use app::support::national_code;
use laravel::db::{self, Json, col};
use laravel::model::{create, joined};
use laravel::testing::TestResponse;
use laravel::testing::prelude::*;
use serde_json::json;
use spatie_permission::PermissionRegistrar;

// Records + Audit task 7 of 12: activity-log legacy + web
// compatibility on the same Audit store. The legacy gate is
// unchanged (`users:read` + fresh `manage_users` on the API,
// fresh `manage_users` on the web — never `audit:read` /
// `view_audit`), the filters/pagination/DTO are unchanged,
// and visibility is reconciled with the task-6 rule: the
// write-time snapshot is a ceiling and the current/final
// owner must still be in scope, fail-closed, no admin
// shortcut. That deliberately narrows the old legacy rule
// (current units alone): `hidden` rows and moved-into-scope
// rows that the legacy query used to show stay hidden now.
// A successful legacy API or web list read writes exactly one
// `audit.read` (surface `api`/`web`, authority
// `manage_users`); a refused read writes none and a failed
// write fails the read closed with no data. The web list
// labels every registered action code and shows outcome +
// request id; old/new values are re-masked on read on both
// surfaces. No update/delete path exists on either surface.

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

/// One seeded audit row with an explicit visibility snapshot
/// (the writer's output shape, plus deliberately inconsistent
/// rows the read must fail closed on).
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
    old_values: serde_json::Value,
    new_values: serde_json::Value,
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
            old_values: json!({ "role_id": 3, "name": "before_name" }),
            new_values: json!({ "role_id": 3, "name": "after_name" }),
        }
    }
}

async fn insert_event(seed: Seed) -> laravel::Result<ActivityLog> {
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
        old_values: Some(seed.old_values),
        new_values: Some(seed.new_values),
        request_id: seed.request_id.map(str::to_string),
        ip_address: Some("127.0.0.1".to_string()),
        user_agent: Some("test".to_string()),
        visibility: seed.visibility.to_string(),
        visibility_unit_ids: Json(seed.units),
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

fn entry_ids(response: &TestResponse) -> Vec<i64> {
    response.assert_ok();
    response.json()["data"]
        .as_array()
        .expect("data is a list")
        .iter()
        .map(|row| row["id"].as_i64().expect("entry id"))
        .collect()
}

fn web_row_ids(response: &TestResponse) -> Vec<i64> {
    response.assert_ok();
    let mut captured = Vec::new();
    response
        .assert_inertia()
        .satisfies("entries.data", |rows: Vec<serde_json::Value>| {
            captured = rows.iter().map(|row| row["id"].as_i64().unwrap()).collect();
            true
        });
    captured
}

async fn raw_sql(sql: &'static str) -> laravel::Result<()> {
    db::transaction(async move |tx| {
        tx.query(sql).statement().await?;
        Ok::<(), laravel::Error>(())
    })
    .await
}

async fn fail_audit_read_writes() -> laravel::Result<()> {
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
    .await
}

async fn allow_audit_read_writes() -> laravel::Result<()> {
    raw_sql("DROP TRIGGER fail_audit_read ON activity_logs").await?;
    raw_sql("DROP FUNCTION fail_audit_read()").await
}

#[laravel::test]
async fn legacy_visibility_is_snapshot_ceiling_plus_final_owner(app: Application) -> laravel::Result<()> {
    let root = make_unit("compat-root").await?;
    let outside = make_unit("compat-outside").await?;
    let viewer = make_user(Some(root.id)).await?;
    grant(&viewer, &["manage_users"]).await?;
    attach_to(&viewer, root.id).await?;
    // No `view_audit` anywhere: the legacy gate is unchanged.
    let token = token_for(&viewer, &[USERS_READ]).await?;
    let in_scope = make_user(Some(root.id)).await?;
    let out_scope = make_user(Some(outside.id)).await?;
    let unitless = make_user(None).await?;
    let expert: Option<i64> = db::table("roles").filter(col("name").eq("expert")).value("id").await?;
    let expert = expert.expect("expert role");
    let calendar: Option<i64> = db::table("permissions")
        .filter(col("name").eq("calendar"))
        .value("id")
        .await?;
    let calendar = calendar.expect("calendar permission");

    let user = |subject: &User, visibility: &'static str, units: Vec<i64>| Seed {
        actor: Some(viewer.id),
        subject_type: Some("User"),
        subject_id: Some(subject.id),
        visibility,
        units,
        ..Seed::default()
    };

    // Visible: snapshot and final owner both in scope.
    let user_in = insert_event(user(&in_scope, "units", vec![root.id])).await?;
    // Hidden: moved away (snapshot names root, subject now
    // outside), moved in (subject now in root, snapshot never
    // named it — the old legacy rule showed this row), gone,
    // unit-less, `hidden` snapshot (the old rule showed this
    // one too), and a `global` row about a user.
    let moved_away = insert_event(user(&out_scope, "units", vec![root.id])).await?;
    let moved_in = insert_event(user(&in_scope, "units", vec![outside.id])).await?;
    let gone = insert_event(Seed {
        actor: Some(viewer.id),
        subject_type: Some("User"),
        subject_id: Some(999_999_999),
        visibility: "units",
        units: vec![root.id],
        ..Seed::default()
    })
    .await?;
    let unitless_row = insert_event(user(&unitless, "units", vec![root.id])).await?;
    let hidden_row = insert_event(user(&in_scope, "hidden", vec![])).await?;
    let global_user = insert_event(user(&in_scope, "global", vec![])).await?;
    // Global role/permission rows are visible to the gate
    // holder; a `hidden` role row and a unit-scoped role row
    // whose snapshot misses the scope are not.
    let role_global = insert_event(Seed {
        actor: Some(viewer.id),
        action: "role.created",
        subject_type: Some("Role"),
        subject_id: Some(expert),
        visibility: "global",
        ..Seed::default()
    })
    .await?;
    let permission_global = insert_event(Seed {
        actor: Some(viewer.id),
        action: "permission.created",
        subject_type: Some("Permission"),
        subject_id: Some(calendar),
        visibility: "global",
        ..Seed::default()
    })
    .await?;
    let role_hidden = insert_event(Seed {
        actor: Some(viewer.id),
        action: "role.updated",
        subject_type: Some("Role"),
        subject_id: Some(expert),
        visibility: "hidden",
        ..Seed::default()
    })
    .await?;
    let role_units_out = insert_event(Seed {
        actor: Some(viewer.id),
        action: "role.updated",
        subject_type: Some("Role"),
        subject_id: Some(expert),
        visibility: "units",
        units: vec![outside.id],
        ..Seed::default()
    })
    .await?;
    // Subject-less: the actor is the final owner.
    let login_in = insert_event(Seed {
        actor: Some(in_scope.id),
        action: "login",
        visibility: "units",
        units: vec![root.id],
        ..Seed::default()
    })
    .await?;
    let login_moved_away = insert_event(Seed {
        actor: Some(out_scope.id),
        action: "login",
        visibility: "units",
        units: vec![root.id],
        ..Seed::default()
    })
    .await?;
    // A failed login (system actor, no subject, hidden) and
    // unknown / Record subjects never appear.
    let login_failed = insert_event(Seed {
        actor: None,
        actor_type: "system",
        action: "identity.login_failed",
        outcome: "DENIED",
        visibility: "hidden",
        ..Seed::default()
    })
    .await?;
    let record_row = insert_event(Seed {
        actor: Some(viewer.id),
        action: "record.created",
        subject_type: Some("Record"),
        subject_id: Some(1),
        visibility: "units",
        units: vec![root.id],
        ..Seed::default()
    })
    .await?;
    // A DENIED row about an in-scope user appears like any
    // other entry.
    let denied = insert_event(Seed {
        actor: Some(viewer.id),
        action: "user.access_changed",
        subject_type: Some("User"),
        subject_id: Some(in_scope.id),
        outcome: "DENIED",
        visibility: "units",
        units: vec![root.id],
        request_id: Some("req-denied-1"),
        ..Seed::default()
    })
    .await?;

    let response = app
        .get("/api/v1/activity-log")
        .header("X-Request-Id", "req-legacy-read-1")
        .token(&token)
        .await;
    let ids = entry_ids(&response);
    assert_eq!(
        ids,
        vec![denied.id, login_in.id, permission_global.id, role_global.id, user_in.id],
        "visible set, newest first"
    );
    for hidden in [
        moved_away.id,
        moved_in.id,
        gone.id,
        unitless_row.id,
        hidden_row.id,
        global_user.id,
        role_hidden.id,
        role_units_out.id,
        login_moved_away.id,
        login_failed.id,
        record_row.id,
    ] {
        assert!(!ids.contains(&hidden), "entry {hidden} hidden");
    }
    // The DTO is unchanged: no outcome/request_id keys.
    let first = &response.json()["data"][0];
    assert!(first.get("outcome").is_none(), "DTO keys unchanged: {first}");
    assert!(first.get("request_id").is_none(), "DTO keys unchanged: {first}");

    // Exactly one audit.read, not in its own response, with
    // the legacy authority and the request id correlated.
    let reads = audit_read_rows().await?;
    assert_eq!(reads.len(), 1);
    assert!(!ids.contains(&reads[0].id), "own audit.read not in own response");
    let read = &reads[0];
    assert_eq!(read.user_id, Some(viewer.id));
    assert_eq!(read.outcome, "SUCCESS");
    assert_eq!(read.subject_type, None);
    assert_eq!(read.request_id.as_deref(), Some("req-legacy-read-1"));
    assert_eq!(
        read.authority_context,
        Some(json!({ "type": "permission", "reference": "manage_users" }))
    );
    assert_eq!(read.visibility, "units");
    assert_eq!(read.visibility_unit_ids.0, vec![root.id]);
    assert_eq!(
        read.new_values,
        Some(json!({ "surface": "api", "read_kind": "list", "result_count": 5 }))
    );

    // The next read sees the first audit.read (no recursion:
    // reading it writes exactly one more, never a cascade).
    let second = app.get("/api/v1/activity-log?type=audit.read").token(&token).await;
    assert_eq!(entry_ids(&second), vec![read.id]);
    assert_eq!(audit_read_rows().await?.len(), 2);

    // Empty unit scope sees the global entries only; an
    // admin with no memberships gets the same.
    let empty_viewer = make_user(None).await?;
    grant(&empty_viewer, &["manage_users"]).await?;
    let empty_token = token_for(&empty_viewer, &[USERS_READ]).await?;
    let ids = entry_ids(&app.get("/api/v1/activity-log").token(&empty_token).await);
    assert_eq!(ids, vec![permission_global.id, role_global.id]);
    let admin = make_user(None).await?;
    assign_role(&admin, "admin").await?;
    let admin_token = token_for(&admin, &[USERS_READ]).await?;
    let ids = entry_ids(&app.get("/api/v1/activity-log").token(&admin_token).await);
    assert_eq!(ids, vec![permission_global.id, role_global.id], "no admin shortcut");

    Ok(())
}

#[laravel::test]
async fn legacy_masking_refusals_and_write_failure(app: Application) -> laravel::Result<()> {
    let root = make_unit("compat-mask-root").await?;
    let viewer = make_user(Some(root.id)).await?;
    grant(&viewer, &["manage_users"]).await?;
    attach_to(&viewer, root.id).await?;
    let token = token_for(&viewer, &[USERS_READ]).await?;
    let in_scope = make_user(Some(root.id)).await?;

    // A directly-inserted row carrying secrets in old/new:
    // read masking must drop every sensitive key.
    let leaky = insert_event(Seed {
        actor: Some(viewer.id),
        subject_type: Some("User"),
        subject_id: Some(in_scope.id),
        visibility: "units",
        units: vec![root.id],
        old_values: json!({
            "role_id": 3,
            "password": "old-secret",
            "n_code": "0012345678",
            "email": "a@example.com",
        }),
        new_values: json!({
            "role_id": 4,
            "name": "after_name",
            "token": "tok-secret",
            "unit_memberships": [{ "unit_id": 1, "secret": "nested-secret" }],
            "title": "free text",
        }),
        ..Seed::default()
    })
    .await?;

    let response = app.get("/api/v1/activity-log").token(&token).await;
    assert_eq!(entry_ids(&response), vec![leaky.id]);
    let body = response.json();
    assert_eq!(body["data"][0]["old_values"], json!({ "role_id": 3 }));
    assert_eq!(
        body["data"][0]["new_values"],
        json!({
            "role_id": 4,
            "name": "after_name",
            "unit_memberships": [{ "unit_id": 1 }],
        })
    );
    let raw = body.to_string();
    for leaked in [
        "old-secret",
        "0012345678",
        "a@example.com",
        "tok-secret",
        "nested-secret",
        "free text",
    ] {
        assert!(!raw.contains(leaked), "leaked {leaked}: {raw}");
    }
    assert_eq!(audit_read_rows().await?.len(), 1);

    // Refused reads write no audit.read: guest 401,
    // acting_as 403, wrong ability 403, invalid filter 422.
    assert_envelope(&app.get("/api/v1/activity-log").await, 401, "AUTH_UNAUTHENTICATED");
    assert_envelope(
        &app.get("/api/v1/activity-log").acting_as(&viewer).await,
        403,
        "AUTH_FORBIDDEN",
    );
    let wrong_ability = token_for(&viewer, &[USERS_WRITE]).await?;
    assert_envelope(
        &app.get("/api/v1/activity-log").token(&wrong_ability).await,
        403,
        "AUTH_FORBIDDEN",
    );
    assert_envelope(
        &app.get("/api/v1/activity-log?per_page=0").token(&token).await,
        422,
        "VALIDATION_FAILED",
    );
    assert_eq!(audit_read_rows().await?.len(), 1, "refused reads write none");

    // Read-only: no write operation exists, and a 405 writes
    // no audit.read.
    for response in [
        app.post("/api/v1/activity-log").token(&token).await,
        app.put("/api/v1/activity-log").token(&token).await,
        app.patch("/api/v1/activity-log").token(&token).await,
        app.delete("/api/v1/activity-log").token(&token).await,
    ] {
        response.assert_status(405);
    }
    assert_eq!(audit_read_rows().await?.len(), 1);

    // A failed audit.read write fails the read closed: 500
    // SERVER_ERROR, no data.
    fail_audit_read_writes().await?;
    let response = app.get("/api/v1/activity-log").token(&token).await;
    assert_envelope(&response, 500, "SERVER_ERROR");
    assert!(response.json().get("data").is_none(), "no data on a failed audit.read");
    assert_eq!(audit_read_rows().await?.len(), 1);
    allow_audit_read_writes().await?;

    // And the read works again, exactly one more row.
    app.get("/api/v1/activity-log").token(&token).await.assert_ok();
    assert_eq!(audit_read_rows().await?.len(), 2);

    Ok(())
}

#[laravel::test]
async fn web_labels_outcome_request_id_and_audit_read(app: Application) -> laravel::Result<()> {
    let root = make_unit("compat-web-root").await?;
    let viewer = make_user(Some(root.id)).await?;
    grant(&viewer, &["manage_users"]).await?;
    attach_to(&viewer, root.id).await?;
    let in_scope = make_user(Some(root.id)).await?;

    // Rows exercising the new labels: a DENIED access change
    // (outcome + request id visible), a seeded audit.read,
    // and a login-failed row made visible by its snapshot so
    // its label renders (production rows are hidden).
    let denied = insert_event(Seed {
        actor: Some(viewer.id),
        action: "user.access_changed",
        subject_type: Some("User"),
        subject_id: Some(in_scope.id),
        outcome: "DENIED",
        visibility: "units",
        units: vec![root.id],
        request_id: Some("req-web-denied"),
        old_values: json!({ "role_id": 3, "password": "web-secret" }),
        new_values: json!({ "role_id": 4, "n_code": "0012345678" }),
        ..Seed::default()
    })
    .await?;
    let seeded_read = insert_event(Seed {
        actor: Some(in_scope.id),
        action: "audit.read",
        visibility: "units",
        units: vec![root.id],
        request_id: Some("req-web-read"),
        new_values: json!({ "surface": "web", "read_kind": "list", "result_count": 2 }),
        ..Seed::default()
    })
    .await?;
    let login_failed = insert_event(Seed {
        actor: Some(in_scope.id),
        action: "identity.login_failed",
        outcome: "DENIED",
        visibility: "units",
        units: vec![root.id],
        ..Seed::default()
    })
    .await?;

    // Guest 302 and no-permission 403 write no audit.read.
    app.get("/admin/activity-log").await.assert_redirect_to("/login");
    let nobody = make_user(None).await?;
    app.get("/admin/activity-log")
        .acting_as(&nobody)
        .await
        .assert_forbidden();
    // Only the seeded audit.read row exists so far.
    assert_eq!(audit_read_rows().await?.len(), 1);

    let response = app
        .get("/admin/activity-log")
        .header("X-Request-Id", "req-web-list-1")
        .acting_as(&viewer)
        .await;
    assert_eq!(
        web_row_ids(&response),
        vec![login_failed.id, seeded_read.id, denied.id],
        "visible set, newest first; own audit.read not included"
    );
    // Labels, outcome and request id ride on every row; the
    // old/new values are re-masked; no edit/delete affordance
    // is present in the props.
    response
        .assert_inertia()
        .satisfies("entries.data", |rows: Vec<serde_json::Value>| {
            let by_id = |id: i64| rows.iter().find(|row| row["id"] == id).expect("row present");
            let denied_row = by_id(denied.id);
            denied_row["type_label"] == "ویرایش دسترسی کاربر"
                && denied_row["outcome"] == "DENIED"
                && denied_row["outcome_label"] == "رد شده"
                && denied_row["request_id"] == "req-web-denied"
                && denied_row["old_values"] == json!({ "role_id": 3 })
                && denied_row["new_values"] == json!({ "role_id": 4 })
                && by_id(seeded_read.id)["type_label"] == "مشاهده سوابق حسابرسی"
                && by_id(seeded_read.id)["outcome_label"] == "موفق"
                && by_id(seeded_read.id)["request_id"] == "req-web-read"
                && by_id(login_failed.id)["type_label"] == "ورود ناموفق"
                && rows.iter().all(|row| {
                    let raw = row.to_string();
                    !raw.contains("web-secret") && !raw.contains("0012345678")
                })
        });
    // Every registered code is a filter option, including
    // the not-yet-emitted record.* codes, with its label.
    response
        .assert_inertia()
        .satisfies("type_options", |options: Vec<serde_json::Value>| {
            let values: Vec<&str> = options.iter().filter_map(|o| o["value"].as_str()).collect();
            AuditAction::ALL.iter().all(|action| values.contains(&action.as_str()))
                && options.iter().all(|o| {
                    o["label"]
                        .as_str()
                        .is_some_and(|label| !label.is_empty() && label != o["value"])
                })
        });
    response.assert_inertia().equals("entries.per_page", 20);

    // Exactly one new audit.read for the web list read
    // (beside the seeded one).
    let reads = audit_read_rows().await?;
    assert_eq!(reads.len(), 2);
    let read = &reads[1];
    assert_eq!(read.user_id, Some(viewer.id));
    assert_eq!(read.request_id.as_deref(), Some("req-web-list-1"));
    assert_eq!(
        read.authority_context,
        Some(json!({ "type": "permission", "reference": "manage_users" }))
    );
    assert_eq!(
        read.new_values,
        Some(json!({ "surface": "web", "read_kind": "list", "result_count": 3 }))
    );

    // Filters and pagination keep the admin-list shape
    // (10/20/50; an unlisted size falls back to 20, lenient
    // like the other admin lists).
    let filtered = app
        .get("/admin/activity-log?type=user.access_changed")
        .acting_as(&viewer)
        .await;
    assert_eq!(web_row_ids(&filtered), vec![denied.id]);
    app.get("/admin/activity-log?per_page=10")
        .acting_as(&viewer)
        .await
        .assert_ok()
        .assert_inertia()
        .equals("entries.per_page", 10);
    app.get("/admin/activity-log?per_page=7")
        .acting_as(&viewer)
        .await
        .assert_ok()
        .assert_inertia()
        .equals("entries.per_page", 20);

    // The web list is lenient like the other admin lists:
    // an over-long type is not a validation refusal — the
    // invalid field is dropped and the (scoped, audited)
    // list is served. There is no web 422 surface for this
    // page; the strict 422 contract is the API's. This is
    // the pre-existing behavior, unchanged in task 7.
    let reads_before = audit_read_rows().await?.len();
    let long_type = "x".repeat(101);
    let narrowed = app
        .get(format!("/admin/activity-log?type={long_type}"))
        .acting_as(&viewer)
        .await;
    let narrowed_ids = web_row_ids(&narrowed);
    assert!(
        narrowed_ids.contains(&denied.id),
        "invalid filter dropped: {narrowed_ids:?}"
    );
    assert_eq!(audit_read_rows().await?.len(), reads_before + 1);
    let reads_before = audit_read_rows().await?.len();

    // Read-only on the web too.
    for response in [
        app.post("/admin/activity-log").acting_as(&viewer).await,
        app.put("/admin/activity-log").acting_as(&viewer).await,
        app.patch("/admin/activity-log").acting_as(&viewer).await,
        app.delete("/admin/activity-log").acting_as(&viewer).await,
    ] {
        response.assert_status(405);
    }
    assert_eq!(audit_read_rows().await?.len(), reads_before);

    Ok(())
}

#[laravel::test]
async fn web_write_failure_fails_closed(app: Application) -> laravel::Result<()> {
    let root = make_unit("compat-web-fail-root").await?;
    let viewer = make_user(Some(root.id)).await?;
    grant(&viewer, &["manage_users"]).await?;
    attach_to(&viewer, root.id).await?;
    insert_event(Seed {
        actor: Some(viewer.id),
        action: "login",
        visibility: "units",
        units: vec![root.id],
        ..Seed::default()
    })
    .await?;

    fail_audit_read_writes().await?;
    let response = app.get("/admin/activity-log").acting_as(&viewer).await;
    response.assert_status(500);
    assert_eq!(audit_read_rows().await?.len(), 0);
    allow_audit_read_writes().await?;

    // The page works again and records exactly one read.
    app.get("/admin/activity-log").acting_as(&viewer).await.assert_ok();
    let reads = audit_read_rows().await?;
    assert_eq!(reads.len(), 1);
    assert_eq!(
        reads[0].new_values,
        Some(json!({ "surface": "web", "read_kind": "list", "result_count": 1 }))
    );

    Ok(())
}
