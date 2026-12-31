use std::sync::atomic::{AtomicU32, Ordering};

use app::models::{ActivityLog, Person, Unit, UnitType, User, UserUnit};
use app::support::api_tokens::{self, USERS_WRITE};
use app::support::national_code;
use app::support::request_id;
use app::support::user_role_management::{
    self as service, AuditContext, CreateUser, PermissionInput, RoleInput, UnitMembership, UnitMembershipRole,
};
use laravel::db::{self, col, values};
use laravel::model::{create, joined};
use laravel::testing::prelude::*;
use serde_json::json;
use spatie_permission::PermissionRegistrar;

// Records + Audit, task 5 of 12: every current writer migrated
// onto the single Audit writer (auth listeners, user/role
// service), the DENIED `identity.login_failed` events for
// failed login and lockout (plan gap 2), and DENIED events
// for 403s on sensitive user/role management mutations.
// Exactly-one-row, no-op-writes-none and transaction rollback
// for successful mutations stay pinned by the existing suites
// (`tests/user_role_management.rs`, `tests/api_users.rs`);
// these tests pin the normalized fields and the new DENIED
// behavior. The grep proof that no production code inserts
// into `activity_logs` outside `support::audit_writer` is
// recorded in the task summary (a test cannot grep itself
// meaningfully).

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
        password: laravel::hash::make("password").await?,
    })
    .await
}

/// A user whose password is `password`, for real login
/// requests.
async fn make_login_user(n_code: &str, u_id: Option<i64>) -> laravel::Result<User> {
    let person = create!(Person {
        n_code: n_code.to_string(),
        f_name: "test".to_string(),
        l_name: "user".to_string(),
        u_id,
        status: "active".to_string(),
    })
    .await?;
    create!(User::factory() {
        n_code: person.n_code.clone(),
        password: laravel::hash::make("password").await?,
    })
    .await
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

async fn role_id(name: &str) -> laravel::Result<i64> {
    let registrar = laravel::resolve::<PermissionRegistrar>().await?;
    Ok(registrar.find_role(name, "web", None).await?.id)
}

async fn permission_id(name: &str) -> laravel::Result<i64> {
    let registrar = laravel::resolve::<PermissionRegistrar>().await?;
    Ok(registrar.find_permission(name, "web").await?.id)
}

async fn rows_of_type(activity_type: &str) -> laravel::Result<Vec<ActivityLog>> {
    ActivityLog::query()
        .filter(ActivityLog::activity_type.eq(activity_type))
        .get()
        .await
}

async fn denied_rows() -> laravel::Result<Vec<ActivityLog>> {
    ActivityLog::query()
        .filter(ActivityLog::outcome.eq("DENIED"))
        .get()
        .await
}

fn context() -> AuditContext {
    AuditContext {
        ip_address: Some("127.0.0.1".to_string()),
        user_agent: Some("migration-test".to_string()),
    }
}

/// The stored row as one JSON string, for secret scans.
fn row_text(row: &ActivityLog) -> String {
    json!({
        "type": row.activity_type,
        "description": row.description,
        "old": row.old_values,
        "new": row.new_values,
        "changes": row.changes,
        "authority": row.authority_context,
    })
    .to_string()
}

#[laravel::test]
async fn web_login_and_logout_rows_are_normalized(app: Application) -> laravel::Result<()> {
    let unit = make_unit("auth-unit").await?;
    let user = make_login_user("0012345679", Some(unit.id)).await?;

    let login = app
        .post("/login")
        .header("X-Request-Id", "req-login-1")
        .header("user-agent", "migration-test")
        .form([("n_code", "0012345679"), ("password", "password")])
        .await;
    login.assert_redirect_to("/");

    let rows = rows_of_type("login").await?;
    assert_eq!(rows.len(), 1, "exactly one login row");
    let row = &rows[0];
    assert_eq!(row.user_id, Some(user.id));
    assert_eq!(row.actor_type, "user");
    assert_eq!(row.outcome, "SUCCESS");
    assert_eq!(row.subject_type, None);
    assert_eq!(row.subject_id, None);
    assert_eq!(row.description, "ورود به سیستم");
    assert_eq!(row.request_id.as_deref(), Some("req-login-1"));
    assert_eq!(
        row.authority_context,
        Some(json!({ "type": "system", "reference": "identity.session" }))
    );
    assert_eq!(row.changes, json!([]));
    assert_eq!(row.user_agent.as_deref(), Some("migration-test"));
    assert!(row.ip_address.is_some());
    // Real snapshot from the actor's units, not the old
    // database-default `hidden`.
    assert_eq!(row.visibility, "units");
    assert_eq!(row.visibility_unit_ids.0, vec![unit.id]);

    let logout = app
        .post("/logout")
        .with_cookies_from(&login)
        .header("X-Request-Id", "req-logout-1")
        .await;
    logout.assert_redirect_to("/");

    let rows = rows_of_type("logout").await?;
    assert_eq!(rows.len(), 1, "exactly one logout row");
    let row = &rows[0];
    assert_eq!(row.user_id, Some(user.id));
    assert_eq!(row.actor_type, "user");
    assert_eq!(row.outcome, "SUCCESS");
    assert_eq!(row.subject_type, None);
    assert_eq!(row.request_id.as_deref(), Some("req-logout-1"));
    assert_eq!(row.visibility, "units");
    assert_eq!(row.visibility_unit_ids.0, vec![unit.id]);
    assert_eq!(denied_rows().await?.len(), 0);
    Ok(())
}

#[laravel::test]
async fn web_password_change_row_is_normalized(app: Application) -> laravel::Result<()> {
    let unit = make_unit("pw-unit").await?;
    let user = make_login_user("0012345679", Some(unit.id)).await?;

    let login = app
        .post("/login")
        .form([("n_code", "0012345679"), ("password", "password")])
        .await;
    login.assert_redirect_to("/");

    app.post("/change-password")
        .with_cookies_from(&login)
        .from("/change-password")
        .header("X-Request-Id", "req-pw-1")
        .form([
            ("current_password", "password"),
            ("password", "new-password-1"),
            ("password_confirmation", "new-password-1"),
        ])
        .await
        .assert_redirect_back();

    let rows = rows_of_type("password_change").await?;
    assert_eq!(rows.len(), 1, "exactly one password_change row");
    let row = &rows[0];
    assert_eq!(row.user_id, Some(user.id));
    assert_eq!(row.actor_type, "user");
    assert_eq!(row.outcome, "SUCCESS");
    assert_eq!(row.subject_type.as_deref(), Some("User"));
    assert_eq!(row.subject_id, Some(user.id));
    assert_eq!(row.request_id.as_deref(), Some("req-pw-1"));
    assert_eq!(
        row.authority_context,
        Some(json!({ "type": "system", "reference": "identity.self_service" }))
    );
    assert_eq!(row.visibility, "units");
    assert_eq!(row.visibility_unit_ids.0, vec![unit.id]);
    let text = row_text(row);
    assert!(!text.contains("new-password-1"), "no password in row: {text}");
    assert!(!text.contains("0012345679"), "no national code in row: {text}");
    Ok(())
}

#[laravel::test]
async fn service_mutations_write_one_normalized_row_each(_app: Application) -> laravel::Result<()> {
    let unit = make_unit("service-unit").await?;
    let admin = make_user(Some(unit.id)).await?;
    assign_role(&admin, "admin").await?;
    let person = make_person(Some(unit.id)).await?;
    let expert = role_id("expert").await?;
    let create_ticket = permission_id("create_ticket").await?;

    // The task-4 request context, as the middleware sets it.
    request_id::set_current(&request_id::resolve([Some("req-service-1")]));

    let created = service::create_user(
        &admin,
        &context(),
        CreateUser {
            person_id: person.id,
            password: "initial-password".to_string(),
            role_ids: vec![expert],
            permission_ids: vec![],
            unit_memberships: vec![UnitMembership {
                unit_id: unit.id,
                role: UnitMembershipRole::Staff,
                is_primary: true,
            }],
        },
    )
    .await?
    .value;

    let role = service::create_role(
        &admin,
        &context(),
        RoleInput {
            name: "audit_probe_role".to_string(),
            label: None,
            permission_ids: vec![create_ticket],
        },
    )
    .await?
    .value;

    service::create_permission(
        &admin,
        &context(),
        PermissionInput {
            name: "audit_probe_permission".to_string(),
            label: None,
        },
    )
    .await?;

    service::create_role_assignment(&admin, &context(), created.id, role.id, None).await?;
    let probe_permission = permission_id("audit_probe_permission").await?;
    service::create_permission_grant(&admin, &context(), created.id, probe_permission, None).await?;
    service::change_own_password(&created, &context(), "initial-password", "changed-password-1").await?;

    request_id::forget_current();

    // (type, authority, visibility) — exactly one row each,
    // normalized fields populated, snapshot per rule.
    for (activity_type, authority, visibility) in [
        (
            "user.created",
            json!({ "type": "permission", "reference": "manage_users" }),
            "units",
        ),
        (
            "role.created",
            json!({ "type": "permission", "reference": "manage_roles" }),
            "global",
        ),
        (
            "permission.created",
            json!({ "type": "permission", "reference": "manage_roles" }),
            "global",
        ),
        (
            "user.role_assignment_created",
            json!({ "type": "permission", "reference": "manage_users" }),
            "units",
        ),
        (
            "user.permission_grant_created",
            json!({ "type": "permission", "reference": "manage_users" }),
            "units",
        ),
        (
            "password_change",
            json!({ "type": "system", "reference": "identity.self_service" }),
            "units",
        ),
    ] {
        let rows = rows_of_type(activity_type).await?;
        assert_eq!(rows.len(), 1, "exactly one {activity_type} row");
        let row = &rows[0];
        assert_eq!(row.actor_type, "user", "{activity_type}");
        assert_eq!(row.outcome, "SUCCESS", "{activity_type}");
        assert_eq!(row.request_id.as_deref(), Some("req-service-1"), "{activity_type}");
        assert_eq!(row.authority_context, Some(authority), "{activity_type}");
        assert_eq!(row.visibility, visibility, "{activity_type}");
        if visibility == "units" {
            assert_eq!(row.visibility_unit_ids.0, vec![unit.id], "{activity_type}");
        } else {
            assert!(row.visibility_unit_ids.0.is_empty(), "{activity_type}");
        }
        assert!(
            row.changes.as_array().is_some_and(|changes| !changes.is_empty()),
            "{activity_type} changes normalized: {}",
            row.changes
        );
        assert_eq!(row.ip_address.as_deref(), Some("127.0.0.1"), "{activity_type}");
        assert_eq!(row.user_agent.as_deref(), Some("migration-test"), "{activity_type}");
        let text = row_text(row);
        for secret in ["initial-password", "changed-password-1", person.n_code.as_str()] {
            assert!(!text.contains(secret), "{activity_type} leaks {secret}: {text}");
        }
    }
    assert_eq!(denied_rows().await?.len(), 0);
    Ok(())
}

#[laravel::test]
async fn failed_login_web_and_api_write_denied_without_disclosure(app: Application) -> laravel::Result<()> {
    make_login_user("0012345679", None).await?;

    // Web: wrong password and unknown account, same generic
    // error, one DENIED row each, indistinguishable rows.
    for n_code in ["0012345679", "0499370899"] {
        app.post("/login")
            .from("/login")
            .header("X-Request-Id", "req-failed-web")
            .form([("n_code", n_code), ("password", "wrong-password")])
            .await
            .assert_redirect_back_with_errors(&["n_code"])
            .assert_guest();
    }
    // API: identical 401 bodies for both causes.
    let mut bodies = Vec::new();
    for n_code in ["0012345679", "0499370899"] {
        let response = app
            .post("/api/v1/login")
            .header("X-Request-Id", "req-failed-api")
            .json(json!({ "n_code": n_code, "password": "wrong-password" }))
            .await;
        response.assert_status(401);
        bodies.push(response.json());
    }
    assert_eq!(bodies[0], bodies[1], "identical API failure body");
    assert_eq!(bodies[0]["code"], "AUTH_INVALID_CREDENTIALS");

    // Ordinary validation failures write no event (422).
    app.post("/login")
        .from("/login")
        .form([("n_code", "0012345678"), ("password", "wrong-password")])
        .await
        .assert_redirect_back_with_errors(&["n_code"]);
    app.post("/api/v1/login")
        .json(json!({ "n_code": "0012345678", "password": "wrong-password" }))
        .await
        .assert_status(422);

    let rows = rows_of_type("identity.login_failed").await?;
    assert_eq!(rows.len(), 4, "one DENIED row per failed attempt, none for 422");
    for row in &rows {
        assert_eq!(row.outcome, "DENIED");
        assert_eq!(row.actor_type, "system");
        assert_eq!(row.user_id, None, "no account attribution");
        assert_eq!(row.subject_type, None);
        assert_eq!(row.subject_id, None);
        assert_eq!(row.visibility, "hidden", "fail-closed snapshot");
        assert!(row.visibility_unit_ids.0.is_empty());
        assert_eq!(
            row.authority_context,
            Some(json!({ "type": "system", "reference": "identity.login" }))
        );
        assert_eq!(
            row.new_values,
            Some(json!({
                "reason_category": "invalid_credentials",
                "surface": if row.request_id.as_deref() == Some("req-failed-web") { "web" } else { "api" },
            }))
        );
        let text = row_text(row);
        for secret in ["0012345679", "0499370899", "wrong-password"] {
            assert!(!text.contains(secret), "login_failed row leaks {secret}: {text}");
        }
    }
    Ok(())
}

#[laravel::test]
async fn web_login_lockout_writes_one_denied_row(app: Application) -> laravel::Result<()> {
    make_login_user("0012345679", None).await?;

    for _ in 0..5 {
        app.post("/login")
            .from("/login")
            .form([("n_code", "0012345679"), ("password", "wrong-password")])
            .await
            .assert_redirect_back_with_errors(&["n_code"]);
    }
    // The budget is exhausted: even the correct password is a
    // 429, and the lockout writes exactly one more DENIED row.
    app.post("/login")
        .from("/login")
        .form([("n_code", "0012345679"), ("password", "password")])
        .await
        .assert_status(429);

    let rows = rows_of_type("identity.login_failed").await?;
    assert_eq!(rows.len(), 6, "5 credential failures + 1 lockout");
    let locked: Vec<&ActivityLog> = rows
        .iter()
        .filter(|row| {
            row.new_values
                .as_ref()
                .is_some_and(|v| v["reason_category"] == "locked_out")
        })
        .collect();
    assert_eq!(locked.len(), 1, "exactly one locked_out row");
    assert_eq!(locked[0].outcome, "DENIED");
    assert_eq!(locked[0].user_id, None);
    assert_eq!(locked[0].visibility, "hidden");
    assert_eq!(locked[0].new_values.as_ref().unwrap()["surface"], "web");
    Ok(())
}

#[laravel::test]
async fn api_login_lockout_writes_one_denied_row(app: Application) -> laravel::Result<()> {
    make_login_user("0012345679", None).await?;

    for _ in 0..5 {
        app.post("/api/v1/login")
            .json(json!({ "n_code": "0012345679", "password": "wrong-password" }))
            .await
            .assert_status(401);
    }
    let response = app
        .post("/api/v1/login")
        .json(json!({ "n_code": "0012345679", "password": "password" }))
        .await;
    response.assert_status(429);
    assert_eq!(response.json()["code"], "RATE_LIMITED");

    let rows = rows_of_type("identity.login_failed").await?;
    assert_eq!(rows.len(), 6, "5 credential failures + 1 lockout");
    let locked: Vec<&ActivityLog> = rows
        .iter()
        .filter(|row| {
            row.new_values
                .as_ref()
                .is_some_and(|v| v["reason_category"] == "locked_out")
        })
        .collect();
    assert_eq!(locked.len(), 1, "exactly one locked_out row");
    assert_eq!(locked[0].new_values.as_ref().unwrap()["surface"], "api");
    Ok(())
}

/// A caller with a real token carrying `users:write` but no
/// `manage_users` permission: the gate refuses with 403.
async fn gated_caller() -> laravel::Result<(User, String)> {
    let caller = make_user(None).await?;
    let issued = api_tokens::issue(&caller, "test", vec![USERS_WRITE.to_string()]).await?;
    Ok((caller, issued.plain_text_token))
}

#[laravel::test]
async fn sensitive_admin_403_api_and_web_write_one_denied_row_each(app: Application) -> laravel::Result<()> {
    let unit = make_unit("denied-unit").await?;
    let target = make_user(Some(unit.id)).await?;
    let (caller, token) = gated_caller().await?;

    // API gate denial.
    let response = app
        .post(format!("/api/v1/users/{}/deactivate", target.id))
        .token(&token)
        .header("X-Request-Id", "req-denied-api")
        .json(json!({ "current_password": "password" }))
        .await;
    response.assert_status(403);
    assert_eq!(response.json()["code"], "AUTH_FORBIDDEN");

    // Web permission-gate denial (signed in, no grant).
    app.post(format!("/admin/users/{}/deactivate", target.id))
        .acting_as(&caller)
        .header("X-Request-Id", "req-denied-web")
        .form([("current_password", "password")])
        .await
        .assert_status(403);

    let rows = denied_rows().await?;
    assert_eq!(rows.len(), 2, "exactly one DENIED row per surface");
    for row in &rows {
        assert_eq!(row.activity_type, "user.deactivated");
        assert_eq!(row.actor_type, "user");
        assert_eq!(row.user_id, Some(caller.id));
        assert_eq!(row.subject_type.as_deref(), Some("User"));
        assert_eq!(row.subject_id, Some(target.id));
        assert_eq!(
            row.authority_context,
            Some(json!({ "type": "permission", "reference": "manage_users" }))
        );
        assert_eq!(row.visibility, "units");
        assert_eq!(row.visibility_unit_ids.0, vec![unit.id]);
        let surface = if row.request_id.as_deref() == Some("req-denied-api") {
            "api"
        } else {
            "web"
        };
        assert_eq!(
            row.new_values,
            Some(json!({ "reason_category": "forbidden", "surface": surface }))
        );
    }
    // The target was not deactivated by either attempt.
    let reloaded = User::query().find_or_fail(target.id).await?;
    assert!(reloaded.deleted_at.is_none());
    Ok(())
}

#[laravel::test]
async fn service_guard_403_writes_one_denied_row(app: Application) -> laravel::Result<()> {
    // A non-admin manager with the full gate, in scope, with
    // step-up satisfied — refused by the service's admin
    // reservation when deactivating an admin holder.
    let unit = make_unit("guard-unit").await?;
    let caller = make_login_user("0012345679", Some(unit.id)).await?;
    grant(&caller, &["manage_users"]).await?;
    attach_to(&caller, unit.id).await?;
    let issued = api_tokens::issue(&caller, "test", vec![USERS_WRITE.to_string()]).await?;

    let target = make_user(Some(unit.id)).await?;
    assign_role(&target, "admin").await?;
    attach_to(&target, unit.id).await?;

    let response = app
        .post(format!("/api/v1/users/{}/deactivate", target.id))
        .token(&issued.plain_text_token)
        .json(json!({ "current_password": "password" }))
        .await;
    response.assert_status(403);
    assert_eq!(response.json()["code"], "AUTH_FORBIDDEN");

    let rows = denied_rows().await?;
    assert_eq!(rows.len(), 1, "exactly one DENIED row for the guard refusal");
    assert_eq!(rows[0].activity_type, "user.deactivated");
    assert_eq!(rows[0].user_id, Some(caller.id));
    assert_eq!(rows[0].subject_id, Some(target.id));
    Ok(())
}

#[laravel::test]
async fn validation_and_out_of_scope_404_write_no_denied_row(app: Application) -> laravel::Result<()> {
    let unit = make_unit("scope-unit").await?;
    let other_unit = make_unit("other-unit").await?;
    let caller = make_login_user("0012345679", Some(unit.id)).await?;
    grant(&caller, &["manage_users"]).await?;
    attach_to(&caller, unit.id).await?;
    let issued = api_tokens::issue(&caller, "test", vec![USERS_WRITE.to_string()]).await?;
    let token = issued.plain_text_token;

    // Out-of-scope target: the identical 404, no DENIED row
    // (recording it would leak that the target exists).
    let target = make_user(Some(other_unit.id)).await?;
    attach_to(&target, other_unit.id).await?;
    app.post(format!("/api/v1/users/{}/deactivate", target.id))
        .token(&token)
        .json(json!({ "current_password": "password" }))
        .await
        .assert_status(404);

    // Ordinary validation error on a mutation: 422, no row.
    app.post(format!("/api/v1/users/{}/deactivate", target.id))
        .token(&token)
        .json(json!({ "unknown_field": true }))
        .await
        .assert_status(422);

    assert_eq!(denied_rows().await?.len(), 0);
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
async fn denied_write_failure_keeps_the_403(app: Application) -> laravel::Result<()> {
    let unit = make_unit("fail-unit").await?;
    let target = make_user(Some(unit.id)).await?;
    let (_caller, token) = gated_caller().await?;

    // Every DENIED insert fails: the refusal must stay the
    // same 403 envelope, never a 500 (recorded decision).
    raw_sql(
        "CREATE FUNCTION fail_denied_audit() RETURNS trigger AS $$ \
         BEGIN RAISE EXCEPTION 'audit unavailable'; END; $$ LANGUAGE plpgsql",
    )
    .await?;
    raw_sql(
        "CREATE TRIGGER fail_denied_audit BEFORE INSERT ON activity_logs \
         FOR EACH ROW WHEN (NEW.outcome = 'DENIED') \
         EXECUTE FUNCTION fail_denied_audit()",
    )
    .await?;

    let response = app
        .post(format!("/api/v1/users/{}/deactivate", target.id))
        .token(&token)
        .json(json!({ "current_password": "password" }))
        .await;
    response.assert_status(403);
    assert_eq!(response.json()["code"], "AUTH_FORBIDDEN");
    assert_eq!(denied_rows().await?.len(), 0);

    raw_sql("DROP TRIGGER fail_denied_audit ON activity_logs").await?;
    raw_sql("DROP FUNCTION fail_denied_audit()").await?;
    Ok(())
}

#[laravel::test]
async fn login_failed_write_failure_keeps_the_generic_error(app: Application) -> laravel::Result<()> {
    make_login_user("0012345679", None).await?;

    raw_sql(
        "CREATE FUNCTION fail_login_failed_audit() RETURNS trigger AS $$ \
         BEGIN RAISE EXCEPTION 'audit unavailable'; END; $$ LANGUAGE plpgsql",
    )
    .await?;
    raw_sql(
        "CREATE TRIGGER fail_login_failed_audit BEFORE INSERT ON activity_logs \
         FOR EACH ROW WHEN (NEW.type = 'identity.login_failed') \
         EXECUTE FUNCTION fail_login_failed_audit()",
    )
    .await?;

    // API and web answers are unchanged when the DENIED write
    // fails: no 500, no disclosure.
    let response = app
        .post("/api/v1/login")
        .json(json!({ "n_code": "0012345679", "password": "wrong-password" }))
        .await;
    response.assert_status(401);
    assert_eq!(response.json()["code"], "AUTH_INVALID_CREDENTIALS");

    app.post("/login")
        .from("/login")
        .form([("n_code", "0012345679"), ("password", "wrong-password")])
        .await
        .assert_redirect_back_with_errors(&["n_code"])
        .assert_guest();

    assert_eq!(rows_of_type("identity.login_failed").await?.len(), 0);

    raw_sql("DROP TRIGGER fail_login_failed_audit ON activity_logs").await?;
    raw_sql("DROP FUNCTION fail_login_failed_audit()").await?;
    Ok(())
}

#[laravel::test]
async fn soft_deleted_login_is_the_same_denied_row(app: Application) -> laravel::Result<()> {
    let user = make_login_user("0012345679", None).await?;
    db::table("users")
        .filter(col("id").eq(user.id))
        .update(values! { deleted_at: laravel::now() })
        .await?;

    // Correct password, deleted account: the identical 401 and
    // the identical coarse DENIED row as a wrong password.
    let response = app
        .post("/api/v1/login")
        .json(json!({ "n_code": "0012345679", "password": "password" }))
        .await;
    response.assert_status(401);
    assert_eq!(response.json()["code"], "AUTH_INVALID_CREDENTIALS");

    let rows = rows_of_type("identity.login_failed").await?;
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].user_id, None);
    assert_eq!(
        rows[0].new_values,
        Some(json!({ "reason_category": "invalid_credentials", "surface": "api" }))
    );
    Ok(())
}
