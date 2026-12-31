use std::sync::atomic::{AtomicU32, Ordering};

use app::models::{ActivityLog, Person, Unit, UnitType, User, UserUnit};
use app::support::api_tokens::{self, ROLES_READ, ROLES_WRITE, USERS_READ, USERS_WRITE};
use app::support::national_code;
use laravel::db::{self, col};
use laravel::model::{create, joined};
use laravel::testing::TestResponse;
use laravel::testing::prelude::*;
use serde_json::json;
use spatie_permission::PermissionRegistrar;

// User/role management task 7 of 12: roles/permissions CRUD,
// event-sourced role assignments and direct permission grants,
// and effective access — the 16 operations that left the
// contract test's PLANNED list (18 -> 2). Every request carries
// a real token (`.token(...)`); `acting_as` appears only to pin
// fail-closed. Mutations go through the task-3 service layer:
// ceiling delta, admin reservation, reserved names, self-edit,
// last-admin survival, audit rows and token revocation are
// judged there; these tests pin the HTTP contract around it.

const ROLE_KEYS: [&str; 7] = [
    "created_at",
    "id",
    "label",
    "name",
    "permissions",
    "updated_at",
    "users_count",
];

const PERMISSION_KEYS: [&str; 7] = [
    "created_at",
    "id",
    "label",
    "name",
    "roles_count",
    "updated_at",
    "users_count",
];

const ASSIGNMENT_KEYS: [&str; 8] = [
    "created_at",
    "ended_at",
    "ended_by_user_id",
    "granted_by_user_id",
    "id",
    "reason",
    "role",
    "user_id",
];

const GRANT_KEYS: [&str; 8] = [
    "created_at",
    "ended_at",
    "ended_by_user_id",
    "granted_by_user_id",
    "id",
    "permission",
    "reason",
    "user_id",
];

async fn make_person(u_id: Option<i64>) -> laravel::Result<Person> {
    static NEXT: AtomicU32 = AtomicU32::new(400_000_000);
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

async fn make_account(person: &Person) -> laravel::Result<User> {
    create!(User::factory() {
        n_code: person.n_code.clone(),
        password: laravel::hash::make("password").await?,
    })
    .await
}

async fn make_user() -> laravel::Result<User> {
    let person = make_person(None).await?;
    make_account(&person).await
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

async fn user_with_token(permissions: &[&str], abilities: &[&str]) -> laravel::Result<(User, String)> {
    let user = make_user().await?;
    grant(&user, permissions).await?;
    let issued = api_tokens::issue(
        &user,
        "flutter",
        abilities.iter().map(|ability| (*ability).to_string()).collect(),
    )
    .await?;
    Ok((user, issued.plain_text_token))
}

/// A role manager: `manage_roles` + the privileges the happy
/// paths grant, so the ceiling passes.
async fn manager() -> laravel::Result<(User, String)> {
    user_with_token(
        &["manage_roles", "create_ticket", "view_assigned_tickets", "calendar"],
        &[ROLES_READ, ROLES_WRITE],
    )
    .await
}

/// A dual-gate manager for assignment/grant writes.
async fn dual_manager() -> laravel::Result<(User, String)> {
    user_with_token(
        &[
            "manage_users",
            "manage_roles",
            "create_ticket",
            "view_assigned_tickets",
            "calendar",
        ],
        &[USERS_READ, USERS_WRITE, ROLES_READ, ROLES_WRITE],
    )
    .await
}

/// An admin-role holder with every gate ability.
async fn admin() -> laravel::Result<(User, String)> {
    let user = make_user().await?;
    assign_role(&user, "admin").await?;
    let issued = api_tokens::issue(
        &user,
        "flutter",
        vec![
            USERS_READ.to_string(),
            USERS_WRITE.to_string(),
            ROLES_READ.to_string(),
            ROLES_WRITE.to_string(),
        ],
    )
    .await?;
    Ok((user, issued.plain_text_token))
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

/// Caller attached to a root unit, target person inside it:
/// the target is in the caller's scope.
async fn scoped_target(caller: &User) -> laravel::Result<User> {
    let root = make_unit("root-unit").await?;
    attach_to(caller, root.id).await?;
    let person = make_person(Some(root.id)).await?;
    make_account(&person).await
}

async fn role_id(name: &str) -> laravel::Result<i64> {
    let id: Option<i64> = db::table("roles").filter(col("name").eq(name)).value("id").await?;
    Ok(id.expect("role is seeded"))
}

async fn permission_id(name: &str) -> laravel::Result<i64> {
    let id: Option<i64> = db::table("permissions")
        .filter(col("name").eq(name))
        .value("id")
        .await?;
    Ok(id.expect("permission is seeded"))
}

/// SUCCESS rows only: since Records + Audit task 5 of 12 a
/// refused sensitive mutation also writes a DENIED row
/// (pinned in `tests/audit_migration.rs`); this helper counts
/// the successful-mutation trail it always counted.
async fn audit_count(activity_type: &str) -> laravel::Result<usize> {
    Ok(ActivityLog::query()
        .get()
        .await?
        .into_iter()
        .filter(|row| row.activity_type == activity_type && row.outcome == "SUCCESS")
        .count())
}

async fn token_count(user_id: i64) -> laravel::Result<u64> {
    db::table("api_tokens").filter(col("user_id").eq(user_id)).count().await
}

async fn make_token(user: &User) -> laravel::Result<()> {
    api_tokens::issue(user, "flutter", vec![]).await?;
    Ok(())
}

fn assert_envelope(response: &TestResponse, status: u16, code: &str) {
    response.assert_status(status);
    let body = response.json();
    let object = body.as_object().expect("error body is a JSON object");
    let mut keys: Vec<&str> = object.keys().map(String::as_str).collect();
    keys.sort_unstable();
    assert_eq!(keys, ["code", "message"], "exact envelope keys for {code}");
    assert_eq!(body["code"], code);
}

fn assert_validation(response: &TestResponse, field: &str) {
    response.assert_status(422);
    let body = response.json();
    assert_eq!(body["code"], "VALIDATION_FAILED", "422 code for {field}");
    assert!(
        body["errors"][field]
            .as_array()
            .is_some_and(|messages| !messages.is_empty()),
        "errors.{field} names the field: {body}"
    );
}

fn assert_keys(row: &serde_json::Value, expected: &[&str]) {
    let object = row.as_object().expect("row is a JSON object");
    let mut keys: Vec<&str> = object.keys().map(String::as_str).collect();
    keys.sort_unstable();
    assert_eq!(keys, expected, "exact DTO keys, nothing extra");
}

#[laravel::test]
async fn roles_list_show_and_create_with_exact_dtos(app: Application) -> laravel::Result<()> {
    let (_caller, token) = manager().await?;

    let response = app.get("/api/v1/roles").token(&token).await;
    response.assert_ok();
    let body = response.json();
    assert_eq!(body["meta"]["total"], 4, "the four seeded roles");
    assert_eq!(body["meta"]["per_page"], 20);
    assert_keys(&body["data"][0], &ROLE_KEYS);

    let response = app.get("/api/v1/roles?search=expert").token(&token).await;
    response.assert_ok();
    assert_eq!(response.json()["meta"]["total"], 1);
    assert_eq!(response.json()["data"][0]["name"], "expert");
    assert_eq!(response.json()["data"][0]["permissions"].as_array().unwrap().len(), 2);

    for (query, field) in [
        ("sort=users_count", "sort"),
        ("direction=sideways", "direction"),
        ("per_page=101", "per_page"),
        ("page=0", "page"),
    ] {
        assert_validation(&app.get(format!("/api/v1/roles?{query}")).token(&token).await, field);
    }

    let expert = role_id("expert").await?;
    let response = app.get(format!("/api/v1/roles/{expert}")).token(&token).await;
    response.assert_ok();
    assert!(response.header("etag").is_some(), "show carries an ETag");
    assert_keys(&response.json()["data"], &ROLE_KEYS);
    assert_envelope(
        &app.get("/api/v1/roles/999999").token(&token).await,
        404,
        "ROLE_NOT_FOUND",
    );
    assert_envelope(&app.get("/api/v1/roles/abc").token(&token).await, 404, "ROLE_NOT_FOUND");

    // Create without permissions: no step-up needed.
    let response = app
        .post("/api/v1/roles")
        .token(&token)
        .json(json!({ "name": "auditor", "label": "حسابرس" }))
        .await;
    response.assert_status(201);
    assert!(response.header("etag").is_some());
    assert_keys(&response.json()["data"], &ROLE_KEYS);
    assert_eq!(audit_count("role.created").await?, 1);

    // Duplicate name is a conflict; a bad machine name a 422.
    assert_envelope(
        &app.post("/api/v1/roles")
            .token(&token)
            .json(json!({ "name": "auditor", "label": "تکراری" }))
            .await,
        409,
        "CONFLICT",
    );
    assert_validation(
        &app.post("/api/v1/roles")
            .token(&token)
            .json(json!({ "name": "Bad Name", "label": "بد" }))
            .await,
        "name",
    );

    // With permissions: step-up first, then the ceiling.
    let calendar = permission_id("calendar").await?;
    assert_envelope(
        &app.post("/api/v1/roles")
            .token(&token)
            .json(json!({ "name": "planner", "label": "برنامه‌ریز", "permission_ids": [calendar] }))
            .await,
        403,
        "STEP_UP_REQUIRED",
    );
    let response = app
        .post("/api/v1/roles")
        .token(&token)
        .json(json!({
            "name": "planner",
            "label": "برنامه‌ریز",
            "permission_ids": [calendar],
            "current_password": "password",
        }))
        .await;
    response.assert_status(201);
    assert_eq!(response.json()["data"]["permissions"][0]["name"], "calendar");

    // Above the ceiling (manage_personnel is not held): 403.
    let above = permission_id("manage_personnel").await?;
    assert_envelope(
        &app.post("/api/v1/roles")
            .token(&token)
            .json(json!({
                "name": "overreach",
                "label": "فراتر",
                "permission_ids": [above],
                "current_password": "password",
            }))
            .await,
        403,
        "AUTH_FORBIDDEN",
    );
    // Unknown permission id: its contract code.
    assert_envelope(
        &app.post("/api/v1/roles")
            .token(&token)
            .json(json!({
                "name": "ghost",
                "label": "شبح",
                "permission_ids": [999999],
                "current_password": "password",
            }))
            .await,
        404,
        "PERMISSION_NOT_FOUND",
    );
    // A non-admin cannot create the admin role name (it exists,
    // so this is the reservation or the conflict — never 201).
    let response = app
        .post("/api/v1/roles")
        .token(&token)
        .json(json!({ "name": "admin", "label": "مدیر" }))
        .await;
    assert!(matches!(response.status().as_u16(), 403 | 409), "admin name refused");

    Ok(())
}

#[laravel::test]
async fn role_edit_permissions_delete_and_if_match(app: Application) -> laravel::Result<()> {
    let (_caller, token) = manager().await?;
    let holder = make_user().await?;
    assign_role(&holder, "expert").await?;
    make_token(&holder).await?;
    let expert = role_id("expert").await?;
    let create_ticket = permission_id("create_ticket").await?;
    let calendar = permission_id("calendar").await?;

    // Neutral relabel: no step-up, no revocation, audit written.
    let response = app
        .patch(format!("/api/v1/roles/{expert}"))
        .token(&token)
        .json(json!({ "label": "کارشناس ارشد" }))
        .await;
    response.assert_ok();
    assert_eq!(response.json()["data"]["label"], "کارشناس ارشد");
    assert_eq!(token_count(holder.id).await?, 1, "neutral edit revokes nothing");
    assert_eq!(audit_count("role.updated").await?, 1);

    // Neither name nor label: 422. Stale If-Match: 412, no change.
    assert_validation(
        &app.patch(format!("/api/v1/roles/{expert}"))
            .token(&token)
            .json(json!({}))
            .await,
        "name",
    );
    assert_envelope(
        &app.patch(format!("/api/v1/roles/{expert}"))
            .token(&token)
            .header("if-match", "\"role-1-1\"")
            .json(json!({ "label": "نباید اعمال شود" }))
            .await,
        412,
        "PRECONDITION_FAILED",
    );
    let response = app.get(format!("/api/v1/roles/{expert}")).token(&token).await;
    assert_eq!(response.json()["data"]["label"], "کارشناس ارشد");
    let etag = response.header("etag").expect("ETag").to_string();
    let response = app
        .patch(format!("/api/v1/roles/{expert}"))
        .token(&token)
        .header("if-match", &etag)
        .json(json!({ "label": "کارشناس واحد" }))
        .await;
    response.assert_ok();

    // Permission replace: adding needs step-up; effective change
    // revokes holders; neutral re-sync revokes nothing.
    assert_envelope(
        &app.put(format!("/api/v1/roles/{expert}/permissions"))
            .token(&token)
            .json(json!({ "permission_ids": [create_ticket, calendar] }))
            .await,
        403,
        "STEP_UP_REQUIRED",
    );
    let response = app
        .put(format!("/api/v1/roles/{expert}/permissions"))
        .token(&token)
        .json(json!({
            "permission_ids": [create_ticket, calendar],
            "current_password": "password",
        }))
        .await;
    response.assert_ok();
    assert_eq!(token_count(holder.id).await?, 0, "effective change revokes holders");

    make_token(&holder).await?;
    let audits_before = audit_count("role.updated").await?;
    let response = app
        .put(format!("/api/v1/roles/{expert}/permissions"))
        .token(&token)
        .json(json!({ "permission_ids": [calendar, create_ticket] }))
        .await;
    response.assert_ok();
    assert_eq!(token_count(holder.id).await?, 1, "neutral re-sync revokes nothing");
    assert_eq!(
        audit_count("role.updated").await?,
        audits_before,
        "neutral re-sync writes no audit row"
    );

    // Removal-only needs no step-up and revokes.
    let response = app
        .put(format!("/api/v1/roles/{expert}/permissions"))
        .token(&token)
        .json(json!({ "permission_ids": [create_ticket] }))
        .await;
    response.assert_ok();
    assert_eq!(token_count(holder.id).await?, 0);

    // Stale If-Match on the replace: 412, set unchanged.
    assert_envelope(
        &app.put(format!("/api/v1/roles/{expert}/permissions"))
            .token(&token)
            .header("if-match", "\"role-1-1\"")
            .json(json!({ "permission_ids": [] }))
            .await,
        412,
        "PRECONDITION_FAILED",
    );

    // The admin role: a non-admin cannot edit/delete it at all.
    let admin_role = role_id("admin").await?;
    assert_envelope(
        &app.patch(format!("/api/v1/roles/{admin_role}"))
            .token(&token)
            .json(json!({ "label": "تازه" }))
            .await,
        403,
        "AUTH_FORBIDDEN",
    );
    assert_envelope(
        &app.delete(format!("/api/v1/roles/{admin_role}")).token(&token).await,
        403,
        "AUTH_FORBIDDEN",
    );

    // Delete: ends assignments, revokes holders, one audit row.
    make_token(&holder).await?;
    let response = app.delete(format!("/api/v1/roles/{expert}")).token(&token).await;
    response.assert_ok();
    assert!(response.json()["message"].is_string());
    assert_eq!(token_count(holder.id).await?, 0);
    assert_eq!(audit_count("role.deleted").await?, 1);
    assert_envelope(
        &app.get(format!("/api/v1/roles/{expert}")).token(&token).await,
        404,
        "ROLE_NOT_FOUND",
    );

    Ok(())
}

#[laravel::test]
async fn admin_role_is_immutable_and_permissions_are_admin_gated(app: Application) -> laravel::Result<()> {
    let (_admin, admin_token) = admin().await?;
    let (_manager, manager_token) = manager().await?;
    let admin_role = role_id("admin").await?;

    // Even an admin cannot relabel, rename, re-permission or
    // delete the admin role.
    for response in [
        app.patch(format!("/api/v1/roles/{admin_role}"))
            .token(&admin_token)
            .json(json!({ "label": "برچسب تازه" }))
            .await,
        app.patch(format!("/api/v1/roles/{admin_role}"))
            .token(&admin_token)
            .json(json!({ "name": "super_admin" }))
            .await,
        app.put(format!("/api/v1/roles/{admin_role}/permissions"))
            .token(&admin_token)
            .json(json!({ "permission_ids": [], "current_password": "password" }))
            .await,
        app.delete(format!("/api/v1/roles/{admin_role}"))
            .token(&admin_token)
            .await,
    ] {
        assert_envelope(&response, 403, "AUTH_FORBIDDEN");
    }

    // Permissions list + exact DTO.
    let response = app.get("/api/v1/permissions").token(&manager_token).await;
    response.assert_ok();
    assert_eq!(response.json()["meta"]["total"], 21);
    assert_keys(&response.json()["data"][0], &PERMISSION_KEYS);

    // Create/delete/rename are admin-only; label edit is not.
    assert_envelope(
        &app.post("/api/v1/permissions")
            .token(&manager_token)
            .json(json!({ "name": "export_reports", "label": "خروجی گزارش" }))
            .await,
        403,
        "AUTH_FORBIDDEN",
    );
    let response = app
        .post("/api/v1/permissions")
        .token(&admin_token)
        .json(json!({ "name": "export_reports", "label": "خروجی گزارش" }))
        .await;
    response.assert_status(201);
    assert_keys(&response.json()["data"], &PERMISSION_KEYS);
    let created = response.json()["data"]["id"].as_i64().unwrap();
    assert_eq!(audit_count("permission.created").await?, 1);
    assert_envelope(
        &app.post("/api/v1/permissions")
            .token(&admin_token)
            .json(json!({ "name": "export_reports", "label": "تکراری" }))
            .await,
        409,
        "CONFLICT",
    );

    let holder = make_user().await?;
    grant(&holder, &["export_reports"]).await?;
    make_token(&holder).await?;

    // Label edit by manager: neutral, token survives.
    let response = app
        .patch(format!("/api/v1/permissions/{created}"))
        .token(&manager_token)
        .json(json!({ "label": "خروجی گزارش‌ها" }))
        .await;
    response.assert_ok();
    assert_eq!(token_count(holder.id).await?, 1);
    // Rename by manager: refused. By admin: revokes holders.
    assert_envelope(
        &app.patch(format!("/api/v1/permissions/{created}"))
            .token(&manager_token)
            .json(json!({ "name": "export_reports_v2" }))
            .await,
        403,
        "AUTH_FORBIDDEN",
    );
    let response = app
        .patch(format!("/api/v1/permissions/{created}"))
        .token(&admin_token)
        .json(json!({ "name": "export_reports_v2" }))
        .await;
    response.assert_ok();
    assert_eq!(token_count(holder.id).await?, 0, "rename revokes holders");

    // Reserved permissions: relabel yes, rename/delete no.
    let manage_roles = permission_id("manage_roles").await?;
    assert_envelope(
        &app.patch(format!("/api/v1/permissions/{manage_roles}"))
            .token(&admin_token)
            .json(json!({ "name": "manage_roles_v2" }))
            .await,
        403,
        "AUTH_FORBIDDEN",
    );
    assert_envelope(
        &app.delete(format!("/api/v1/permissions/{manage_roles}"))
            .token(&admin_token)
            .await,
        403,
        "AUTH_FORBIDDEN",
    );

    // Delete by admin ends grants and revokes.
    make_token(&holder).await?;
    assert_envelope(
        &app.delete(format!("/api/v1/permissions/{created}"))
            .token(&manager_token)
            .await,
        403,
        "AUTH_FORBIDDEN",
    );
    let response = app
        .delete(format!("/api/v1/permissions/{created}"))
        .token(&admin_token)
        .await;
    response.assert_ok();
    assert_eq!(token_count(holder.id).await?, 0);
    assert_eq!(audit_count("permission.deleted").await?, 1);
    assert_envelope(
        &app.patch(format!("/api/v1/permissions/{created}"))
            .token(&admin_token)
            .json(json!({ "label": "رفته" }))
            .await,
        404,
        "PERMISSION_NOT_FOUND",
    );

    Ok(())
}

#[laravel::test]
async fn gates_fail_closed_on_every_group(app: Application) -> laravel::Result<()> {
    let (caller, _token) = dual_manager().await?;
    let target = scoped_target(&caller).await?;
    let expert = role_id("expert").await?;

    // Ability without permission, permission without ability,
    // acting_as with no token, and no token at all.
    let (_u, ability_only) = user_with_token(&[], &[ROLES_READ, ROLES_WRITE]).await?;
    let (_u, permission_only) = user_with_token(&["manage_roles"], &[]).await?;
    for path in ["/api/v1/roles", "/api/v1/permissions"] {
        assert_envelope(&app.get(path).token(&ability_only).await, 403, "AUTH_FORBIDDEN");
        assert_envelope(&app.get(path).token(&permission_only).await, 403, "AUTH_FORBIDDEN");
        assert_envelope(&app.get(path).acting_as(&caller).await, 403, "AUTH_FORBIDDEN");
        assert_envelope(&app.get(path).await, 401, "AUTH_UNAUTHENTICATED");
    }

    // The dual gate: either half alone refuses assignment.
    let (_u, users_only) = user_with_token(
        &["manage_users", "create_ticket", "view_assigned_tickets"],
        &[USERS_WRITE],
    )
    .await?;
    let (_u, roles_only) = user_with_token(
        &["manage_roles", "create_ticket", "view_assigned_tickets"],
        &[ROLES_WRITE],
    )
    .await?;
    let body = json!({
        "role_id": expert,
        "scope": { "type": "membership" },
        "current_password": "password",
    });
    for token in [&users_only, &roles_only] {
        assert_envelope(
            &app.post(format!("/api/v1/users/{}/role-assignments", target.id))
                .token(token)
                .json(body.clone())
                .await,
            403,
            "AUTH_FORBIDDEN",
        );
    }
    assert_envelope(
        &app.post(format!("/api/v1/users/{}/role-assignments", target.id))
            .acting_as(&caller)
            .json(body)
            .await,
        403,
        "AUTH_FORBIDDEN",
    );

    Ok(())
}

#[laravel::test]
async fn assignment_lifecycle_scope_and_conflicts(app: Application) -> laravel::Result<()> {
    let (caller, token) = dual_manager().await?;
    let target = scoped_target(&caller).await?;
    make_token(&target).await?;
    let expert = role_id("expert").await?;

    // Scope codes: missing -> SCOPE_REQUIRED, other type ->
    // SCOPE_INVALID (both 422 with errors.scope).
    let response = app
        .post(format!("/api/v1/users/{}/role-assignments", target.id))
        .token(&token)
        .json(json!({ "role_id": expert, "current_password": "password" }))
        .await;
    response.assert_status(422);
    assert_eq!(response.json()["code"], "SCOPE_REQUIRED");
    let response = app
        .post(format!("/api/v1/users/{}/role-assignments", target.id))
        .token(&token)
        .json(json!({
            "role_id": expert,
            "scope": { "type": "explicit" },
            "current_password": "password",
        }))
        .await;
    response.assert_status(422);
    assert_eq!(response.json()["code"], "SCOPE_INVALID");

    // Step-up is always required for assignment.
    assert_envelope(
        &app.post(format!("/api/v1/users/{}/role-assignments", target.id))
            .token(&token)
            .json(json!({ "role_id": expert, "scope": { "type": "membership" } }))
            .await,
        403,
        "STEP_UP_REQUIRED",
    );

    // Happy path: event record, audit, token revocation.
    let response = app
        .post(format!("/api/v1/users/{}/role-assignments", target.id))
        .token(&token)
        .json(json!({
            "role_id": expert,
            "scope": { "type": "membership" },
            "reason": "ارتقای سازمانی",
            "current_password": "password",
        }))
        .await;
    response.assert_status(201);
    assert_keys(&response.json()["data"], &ASSIGNMENT_KEYS);
    assert_eq!(response.json()["data"]["role"]["name"], "expert");
    assert_eq!(response.json()["data"]["granted_by_user_id"], caller.id);
    assert_eq!(response.json()["data"]["reason"], "ارتقای سازمانی");
    assert_eq!(response.json()["data"]["ended_at"], serde_json::Value::Null);
    let assignment_id = response.json()["data"]["id"].as_i64().unwrap();
    assert_eq!(token_count(target.id).await?, 0, "assignment revokes tokens");
    assert_eq!(audit_count("user.role_assignment_created").await?, 1);

    // Duplicate active assignment conflicts; unknown role 404s.
    assert_envelope(
        &app.post(format!("/api/v1/users/{}/role-assignments", target.id))
            .token(&token)
            .json(json!({
                "role_id": expert,
                "scope": { "type": "membership" },
                "current_password": "password",
            }))
            .await,
        409,
        "ROLE_ASSIGNMENT_CONFLICT",
    );
    assert_envelope(
        &app.post(format!("/api/v1/users/{}/role-assignments", target.id))
            .token(&token)
            .json(json!({
                "role_id": 999999,
                "scope": { "type": "membership" },
                "current_password": "password",
            }))
            .await,
        404,
        "ROLE_NOT_FOUND",
    );
    // Above the ceiling (unit_manager carries manage_personnel).
    let unit_manager = role_id("unit_manager").await?;
    assert_envelope(
        &app.post(format!("/api/v1/users/{}/role-assignments", target.id))
            .token(&token)
            .json(json!({
                "role_id": unit_manager,
                "scope": { "type": "membership" },
                "current_password": "password",
            }))
            .await,
        403,
        "AUTH_FORBIDDEN",
    );
    // Nobody assigns a role to themselves.
    assert_envelope(
        &app.post(format!("/api/v1/users/{}/role-assignments", caller.id))
            .token(&token)
            .json(json!({
                "role_id": expert,
                "scope": { "type": "membership" },
                "current_password": "password",
            }))
            .await,
        403,
        "AUTH_FORBIDDEN",
    );

    // List: active by default, history under status=all.
    let response = app
        .get(format!("/api/v1/users/{}/role-assignments", target.id))
        .token(&token)
        .await;
    response.assert_ok();
    assert_eq!(response.json()["meta"]["total"], 1);
    assert_keys(&response.json()["data"][0], &ASSIGNMENT_KEYS);
    assert_validation(
        &app.get(format!("/api/v1/users/{}/role-assignments?status=pending", target.id))
            .token(&token)
            .await,
        "status",
    );

    // End: no step-up, record stays, tokens revoked, audit.
    make_token(&target).await?;
    let response = app
        .post(format!("/api/v1/role-assignments/{assignment_id}/end"))
        .token(&token)
        .json(json!({ "reason": "پایان مأموریت" }))
        .await;
    response.assert_ok();
    assert!(response.json()["data"]["ended_at"].is_string());
    assert_eq!(response.json()["data"]["ended_by_user_id"], caller.id);
    assert_eq!(token_count(target.id).await?, 0);
    assert_eq!(audit_count("user.role_assignment_ended").await?, 1);

    // Ending again conflicts; the history is still listable.
    assert_envelope(
        &app.post(format!("/api/v1/role-assignments/{assignment_id}/end"))
            .token(&token)
            .await,
        409,
        "ROLE_ASSIGNMENT_CONFLICT",
    );
    let response = app
        .get(format!("/api/v1/users/{}/role-assignments?status=all", target.id))
        .token(&token)
        .await;
    assert_eq!(response.json()["meta"]["total"], 1);
    let response = app
        .get(format!("/api/v1/users/{}/role-assignments", target.id))
        .token(&token)
        .await;
    assert_eq!(response.json()["meta"]["total"], 0, "ended is not active");

    // Out-of-scope / missing / non-numeric targets: identical 404.
    let outside = make_user().await?;
    for path in [
        format!("/api/v1/users/{}/role-assignments", outside.id),
        "/api/v1/users/999999/role-assignments".to_string(),
        "/api/v1/users/abc/role-assignments".to_string(),
        format!("/api/v1/users/{}/effective-access", outside.id),
    ] {
        assert_envelope(&app.get(&path).token(&token).await, 404, "RESOURCE_NOT_FOUND");
    }
    assert_envelope(
        &app.post("/api/v1/role-assignments/999999/end").token(&token).await,
        404,
        "RESOURCE_NOT_FOUND",
    );

    Ok(())
}

#[laravel::test]
async fn grant_lifecycle_and_effective_access(app: Application) -> laravel::Result<()> {
    let (caller, token) = dual_manager().await?;
    let target = scoped_target(&caller).await?;
    assign_role(&target, "expert").await?;
    let calendar = permission_id("calendar").await?;
    let create_ticket = permission_id("create_ticket").await?;

    // Direct grant of a permission also held via role: allowed,
    // and effective access shows it once per source.
    let response = app
        .post(format!("/api/v1/users/{}/permission-grants", target.id))
        .token(&token)
        .json(json!({
            "permission_id": create_ticket,
            "scope": { "type": "membership" },
            "current_password": "password",
        }))
        .await;
    response.assert_status(201);
    assert_keys(&response.json()["data"], &GRANT_KEYS);
    assert_eq!(audit_count("user.permission_grant_created").await?, 1);

    let response = app
        .post(format!("/api/v1/users/{}/permission-grants", target.id))
        .token(&token)
        .json(json!({
            "permission_id": calendar,
            "scope": { "type": "membership" },
            "reason": "دسترسی تقویم",
            "current_password": "password",
        }))
        .await;
    response.assert_status(201);
    let grant_id = response.json()["data"]["id"].as_i64().unwrap();

    // Duplicate grant conflicts (generic CONFLICT); unknown
    // permission and above-ceiling keep their codes.
    assert_envelope(
        &app.post(format!("/api/v1/users/{}/permission-grants", target.id))
            .token(&token)
            .json(json!({
                "permission_id": calendar,
                "scope": { "type": "membership" },
                "current_password": "password",
            }))
            .await,
        409,
        "CONFLICT",
    );
    assert_envelope(
        &app.post(format!("/api/v1/users/{}/permission-grants", target.id))
            .token(&token)
            .json(json!({
                "permission_id": 999999,
                "scope": { "type": "membership" },
                "current_password": "password",
            }))
            .await,
        404,
        "PERMISSION_NOT_FOUND",
    );
    let above = permission_id("manage_personnel").await?;
    assert_envelope(
        &app.post(format!("/api/v1/users/{}/permission-grants", target.id))
            .token(&token)
            .json(json!({
                "permission_id": above,
                "scope": { "type": "membership" },
                "current_password": "password",
            }))
            .await,
        403,
        "AUTH_FORBIDDEN",
    );

    // Effective access: role + direct sources, membership scope.
    let response = app
        .get(format!("/api/v1/users/{}/effective-access", target.id))
        .token(&token)
        .await;
    response.assert_ok();
    let data = &response.json()["data"];
    assert_eq!(data["user_id"], target.id);
    assert!(data["evaluated_at"].is_string());
    let permissions = data["permissions"].as_array().unwrap();
    let sources = |code: &str| {
        permissions
            .iter()
            .filter(|row| row["code"] == code)
            .map(|row| row["source"].as_str().unwrap().to_string())
            .collect::<Vec<_>>()
    };
    assert_eq!(sources("create_ticket"), ["direct_grant", "role"]);
    assert_eq!(sources("calendar"), ["direct_grant"]);
    assert_eq!(sources("view_assigned_tickets"), ["role"]);
    for row in permissions {
        assert_keys(row, &["code", "role_id", "role_name", "scope", "source"]);
        assert_eq!(row["scope"]["type"], "membership");
        if row["source"] == "role" {
            assert_eq!(row["role_name"], "expert");
        } else {
            assert_eq!(row["role_id"], serde_json::Value::Null);
        }
    }

    // End the grant: revokes, audits, second end conflicts.
    make_token(&target).await?;
    let response = app
        .post(format!("/api/v1/permission-grants/{grant_id}/end"))
        .token(&token)
        .await;
    response.assert_ok();
    assert!(response.json()["data"]["ended_at"].is_string());
    assert_eq!(token_count(target.id).await?, 0);
    assert_eq!(audit_count("user.permission_grant_ended").await?, 1);
    assert_envelope(
        &app.post(format!("/api/v1/permission-grants/{grant_id}/end"))
            .token(&token)
            .await,
        409,
        "CONFLICT",
    );
    assert_envelope(
        &app.post("/api/v1/permission-grants/abc/end").token(&token).await,
        404,
        "RESOURCE_NOT_FOUND",
    );

    Ok(())
}

#[laravel::test]
async fn last_admin_and_admin_assignment_reservation(app: Application) -> laravel::Result<()> {
    let (admin_user, admin_token) = admin().await?;
    let root = make_unit("root-unit").await?;
    attach_to(&admin_user, root.id).await?;

    // The only admin's assignment cannot be ended — here the
    // caller is that admin, so self-edit refuses first; with a
    // second admin in scope the end succeeds for one of them.
    let person = make_person(Some(root.id)).await?;
    let second = make_account(&person).await?;
    let admin_role = role_id("admin").await?;
    let response = app
        .post(format!("/api/v1/users/{}/role-assignments", second.id))
        .token(&admin_token)
        .json(json!({
            "role_id": admin_role,
            "scope": { "type": "membership" },
            "current_password": "password",
        }))
        .await;
    response.assert_status(201);
    let assignment_id = response.json()["data"]["id"].as_i64().unwrap();

    // A non-admin manager cannot assign admin or end this
    // assignment (admin target reservation).
    let (manager_user, manager_token) = dual_manager().await?;
    attach_to(&manager_user, root.id).await?;
    let third_person = make_person(Some(root.id)).await?;
    let third = make_account(&third_person).await?;
    assert_envelope(
        &app.post(format!("/api/v1/users/{}/role-assignments", third.id))
            .token(&manager_token)
            .json(json!({
                "role_id": admin_role,
                "scope": { "type": "membership" },
                "current_password": "password",
            }))
            .await,
        403,
        "AUTH_FORBIDDEN",
    );
    assert_envelope(
        &app.post(format!("/api/v1/role-assignments/{assignment_id}/end"))
            .token(&manager_token)
            .await,
        403,
        "AUTH_FORBIDDEN",
    );

    // The first admin ends the second's assignment: allowed
    // while two active admins exist.
    let response = app
        .post(format!("/api/v1/role-assignments/{assignment_id}/end"))
        .token(&admin_token)
        .await;
    response.assert_ok();

    Ok(())
}

#[laravel::test]
async fn role_creation_idempotency_replays_and_conflicts(app: Application) -> laravel::Result<()> {
    let (_caller, token) = manager().await?;
    let body = json!({ "name": "auditor", "label": "حسابرس" });

    let first = app
        .post("/api/v1/roles")
        .token(&token)
        .header("idempotency-key", "create-auditor-01")
        .json(body.clone())
        .await;
    first.assert_status(201);
    let first_id = first.json()["data"]["id"].clone();
    let first_etag = first.header("etag").expect("ETag").to_string();

    let replay = app
        .post("/api/v1/roles")
        .token(&token)
        .header("idempotency-key", "create-auditor-01")
        .json(body)
        .await;
    replay.assert_status(201);
    assert_eq!(replay.json()["data"]["id"], first_id);
    assert_eq!(replay.header("etag"), Some(first_etag.as_str()));
    assert_eq!(audit_count("role.created").await?, 1, "replay creates nothing");

    assert_envelope(
        &app.post("/api/v1/roles")
            .token(&token)
            .header("idempotency-key", "create-auditor-01")
            .json(json!({ "name": "other_role", "label": "دیگر" }))
            .await,
        409,
        "CONFLICT",
    );
    assert_validation(
        &app.post("/api/v1/roles")
            .token(&token)
            .header("idempotency-key", "short")
            .json(json!({ "name": "x_role", "label": "ایکس" }))
            .await,
        "idempotency_key",
    );

    Ok(())
}

#[laravel::test]
async fn permission_names_are_reserved_as_role_names_on_the_api(app: Application) -> laravel::Result<()> {
    // Upstream-sync task 4 of 6 (#2318), API surface: the
    // shared service refusal is the 422 VALIDATION_FAILED
    // envelope naming the conflicting permission.
    let (_caller, token) = manager().await?;
    let (_admin, admin_token) = admin().await?;

    for name in ["organization", "manage_personnel", "manage_users", "manage_roles"] {
        let response = app
            .post("/api/v1/roles")
            .token(&token)
            .json(json!({ "name": name, "label": "نام مجوز" }))
            .await;
        assert_validation(&response, "body");
        assert!(
            response.json()["message"]
                .as_str()
                .is_some_and(|message| message.contains(name)),
            "message names the conflict: {}",
            response.json()
        );
    }
    assert_eq!(audit_count("role.created").await?, 0);

    // Similar-not-equal creates; renaming it into a permission
    // name is 422 and changes nothing.
    let response = app
        .post("/api/v1/roles")
        .token(&token)
        .json(json!({ "name": "organization_team", "label": "تیم ساختار" }))
        .await;
    response.assert_status(201);
    let team = response.json()["data"]["id"].as_i64().expect("created role id");
    assert_validation(
        &app.patch(format!("/api/v1/roles/{team}"))
            .token(&token)
            .json(json!({ "name": "organization" }))
            .await,
        "body",
    );
    let response = app.get(format!("/api/v1/roles/{team}")).token(&token).await;
    assert_eq!(response.json()["data"]["name"], "organization_team");

    // Reverse direction: a permission named like an existing
    // role is 422 on create and on rename (admin actor).
    assert_validation(
        &app.post("/api/v1/permissions")
            .token(&admin_token)
            .json(json!({ "name": "expert", "label": "کارشناس" }))
            .await,
        "body",
    );
    let response = app
        .post("/api/v1/permissions")
        .token(&admin_token)
        .json(json!({ "name": "expert_reports", "label": "گزارش کارشناس" }))
        .await;
    response.assert_status(201);
    let created = response.json()["data"]["id"].as_i64().expect("created permission id");
    assert_validation(
        &app.patch(format!("/api/v1/permissions/{created}"))
            .token(&admin_token)
            .json(json!({ "name": "unit_manager" }))
            .await,
        "body",
    );

    Ok(())
}
