use std::sync::atomic::{AtomicU32, Ordering};

use app::models::{ActivityLog, Person, Unit, UnitType, User, UserUnit};
use app::support::{api_tokens, national_code};
use laravel::db::{self, Json, col};
use laravel::model::{create, joined};
use laravel::testing::TestResponse;
use laravel::testing::prelude::*;
use serde_json::json;
use spatie_permission::PermissionRegistrar;

// User/role management task 11 of 12: the web role/permission
// pages (`/admin/roles`, `/admin/permissions`) and the
// read-only activity log (`/admin/activity-log`) on the task-3
// service layer. Fresh `manage_roles` gates the first two,
// fresh `manage_users` the log; step-up guards privilege
// addition only; the ceiling delta, the `admin` reservation,
// reserved `manage_users`/`manage_roles`, permission
// create/delete/rename admin-only and the effective self-edit
// ban are judged in the service; every mutation writes exactly
// one audit row and revokes tokens exactly on an effective
// change. The log is scoped fail-closed like the API.

async fn make_person(f_name: &str, u_id: Option<i64>) -> laravel::Result<Person> {
    static NEXT: AtomicU32 = AtomicU32::new(500_000_000);
    let prefix = NEXT.fetch_add(1, Ordering::SeqCst);
    create!(Person {
        n_code: national_code::with_check_digit(prefix),
        f_name: f_name.to_string(),
        l_name: "test".to_string(),
        u_id,
        status: "active".to_string(),
    })
    .await
}

async fn make_account(person: &Person) -> laravel::Result<User> {
    create!(User::factory() {
        n_code: person.n_code.clone(),
        password: "password",
    })
    .await
}

async fn make_user(u_id: Option<i64>) -> laravel::Result<User> {
    let person = make_person("user", u_id).await?;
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

/// A role manager holding the privileges the happy paths grant,
/// so the delegation ceiling passes; password is "password".
async fn role_manager() -> laravel::Result<User> {
    let user = make_user(None).await?;
    grant(
        &user,
        &["manage_roles", "create_ticket", "view_assigned_tickets", "calendar"],
    )
    .await?;
    Ok(user)
}

async fn admin_user() -> laravel::Result<User> {
    let user = make_user(None).await?;
    assign_role(&user, "admin").await?;
    Ok(user)
}

async fn role_id(name: &str) -> laravel::Result<Option<i64>> {
    db::table("roles").filter(col("name").eq(name)).value("id").await
}

async fn permission_id(name: &str) -> laravel::Result<i64> {
    let id: Option<i64> = db::table("permissions")
        .filter(col("name").eq(name))
        .value("id")
        .await?;
    Ok(id.expect("permission is seeded"))
}

async fn role_permission_names(role_id: i64) -> laravel::Result<Vec<String>> {
    let ids: Vec<i64> = db::table("role_has_permissions")
        .filter(col("role_id").eq(role_id))
        .pluck("permission_id")
        .await?;
    let mut names: Vec<String> = db::table("permissions")
        .filter(col("id").is_in(ids))
        .pluck("name")
        .await?;
    names.sort();
    Ok(names)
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

fn role_form(name: &str, label: &str, permission_ids: &[i64]) -> Vec<(String, String)> {
    let mut form = vec![
        ("name".to_string(), name.to_string()),
        ("label".to_string(), label.to_string()),
    ];
    for permission_id in permission_ids {
        form.push(("permission_ids[]".to_string(), permission_id.to_string()));
    }
    form
}

fn with_step_up(mut form: Vec<(String, String)>, password: &str) -> Vec<(String, String)> {
    form.push(("current_password".to_string(), password.to_string()));
    form
}

fn row_ids(response: &TestResponse, key: &str) -> Vec<i64> {
    response.assert_ok();
    let mut captured = Vec::new();
    response
        .assert_inertia()
        .satisfies(key, |rows: Vec<serde_json::Value>| {
            captured = rows.iter().map(|row| row["id"].as_i64().unwrap()).collect();
            true
        });
    captured
}

#[laravel::test]
async fn gates_are_fresh_and_sections_stay_separate(app: Application) -> laravel::Result<()> {
    let expert = role_id("expert").await?.expect("expert is seeded");
    let manage_users = permission_id("manage_users").await?;

    // Guests go to login on every route.
    for path in [
        "/admin/roles".to_string(),
        "/admin/roles/create".to_string(),
        format!("/admin/roles/{expert}/edit"),
        "/admin/permissions".to_string(),
        "/admin/permissions/create".to_string(),
        format!("/admin/permissions/{manage_users}/edit"),
        "/admin/activity-log".to_string(),
    ] {
        app.get(&path).await.assert_redirect_to("/login");
    }
    app.post("/admin/roles").await.assert_redirect_to("/login");
    app.put(format!("/admin/roles/{expert}"))
        .await
        .assert_redirect_to("/login");
    app.delete(format!("/admin/roles/{expert}"))
        .await
        .assert_redirect_to("/login");
    app.post("/admin/permissions").await.assert_redirect_to("/login");
    app.delete(format!("/admin/permissions/{manage_users}"))
        .await
        .assert_redirect_to("/login");

    // No grant: 403 everywhere.
    let nobody = make_user(None).await?;
    for path in ["/admin/roles", "/admin/permissions", "/admin/activity-log"] {
        app.get(path).acting_as(&nobody).await.assert_forbidden();
    }

    // `manage_roles` alone opens roles/permissions, not the log
    // or the users section; `manage_users` alone opens the log,
    // not roles/permissions.
    let manager = role_manager().await?;
    app.get("/admin/roles")
        .acting_as(&manager)
        .await
        .assert_ok()
        .assert_inertia()
        .component("admin/roles/Index");
    app.get("/admin/permissions")
        .acting_as(&manager)
        .await
        .assert_ok()
        .assert_inertia()
        .component("admin/permissions/Index");
    app.get("/admin/activity-log")
        .acting_as(&manager)
        .await
        .assert_forbidden();

    let users_only = make_user(None).await?;
    grant(&users_only, &["manage_users"]).await?;
    app.get("/admin/activity-log")
        .acting_as(&users_only)
        .await
        .assert_ok()
        .assert_inertia()
        .component("admin/activity-log/Index");
    app.get("/admin/roles").acting_as(&users_only).await.assert_forbidden();
    app.get("/admin/permissions")
        .acting_as(&users_only)
        .await
        .assert_forbidden();
    app.post("/admin/roles").acting_as(&users_only).await.assert_forbidden();

    // Permission creation is admin-only even at the form.
    app.get("/admin/permissions/create")
        .acting_as(&manager)
        .await
        .assert_forbidden();
    let admin = admin_user().await?;
    app.get("/admin/permissions/create")
        .acting_as(&admin)
        .await
        .assert_ok()
        .assert_inertia()
        .component("admin/permissions/Create");

    // The gate is fresh: revoking `manage_roles` in the database
    // closes the pages for the already signed-in manager.
    db::table("model_has_permissions")
        .filter(col("model_id").eq(manager.id))
        .delete()
        .await?;
    app.get("/admin/roles").acting_as(&manager).await.assert_forbidden();
    app.get("/admin/permissions")
        .acting_as(&manager)
        .await
        .assert_forbidden();

    Ok(())
}

#[laravel::test]
async fn lists_search_paginate_and_count_holders(app: Application) -> laravel::Result<()> {
    let manager = role_manager().await?;
    let holder = make_user(None).await?;
    assign_role(&holder, "expert").await?;
    grant(&holder, &["calendar"]).await?;

    // Roles: seeded four, Persian labels, counts, search.
    let response = app.get("/admin/roles").acting_as(&manager).await;
    response
        .assert_ok()
        .assert_inertia()
        .equals("roles.total", 4)
        .satisfies("roles.data", |rows: Vec<serde_json::Value>| {
            let expert = rows.iter().find(|row| row["name"] == "expert").expect("expert row");
            expert["label"] == "کارشناس واحد"
                && expert["permissions_count"] == 2
                && expert["users_count"] == 1
                && expert["is_reserved"] == false
        })
        .satisfies("roles.data", |rows: Vec<serde_json::Value>| {
            let admin = rows.iter().find(|row| row["name"] == "admin").expect("admin row");
            admin["is_reserved"] == true && admin["permissions_count"] == 21
        });
    let searched = app.get("/admin/roles?search=expert").acting_as(&manager).await;
    assert_eq!(row_ids(&searched, "roles.data").len(), 1);
    let searched = app
        .get("/admin/roles?search=%D9%85%D8%AF%DB%8C%D8%B1")
        .acting_as(&manager)
        .await;
    assert!(!row_ids(&searched, "roles.data").is_empty(), "Persian label search");

    // Permissions: seeded twenty-one (18 PHP + 3 Records + Audit), holder roles + direct count.
    let response = app.get("/admin/permissions?per_page=50").acting_as(&manager).await;
    response
        .assert_ok()
        .assert_inertia()
        .equals("permissions.total", 21)
        .equals("permissions.per_page", 50)
        .satisfies("permissions.data", |rows: Vec<serde_json::Value>| {
            let calendar = rows.iter().find(|row| row["name"] == "calendar").expect("calendar row");
            calendar["label"] == "تقویم کارها" && calendar["users_count"] == 2
        })
        .satisfies("permissions.data", |rows: Vec<serde_json::Value>| {
            let manage = rows
                .iter()
                .find(|row| row["name"] == "manage_users")
                .expect("manage_users row");
            manage["is_reserved"] == true && manage["roles_count"] == 1
        });
    let page_one = app.get("/admin/permissions?per_page=10").acting_as(&manager).await;
    assert_eq!(row_ids(&page_one, "permissions.data").len(), 10);
    let page_two = app
        .get("/admin/permissions?per_page=10&page=2")
        .acting_as(&manager)
        .await;
    assert_eq!(row_ids(&page_two, "permissions.data").len(), 10); // 21 seeded, 10 + 10 + 1
    // An unlisted page size falls back to 20, like the other
    // admin lists.
    app.get("/admin/permissions?per_page=7")
        .acting_as(&manager)
        .await
        .assert_ok()
        .assert_inertia()
        .equals("permissions.per_page", 20);

    Ok(())
}

#[laravel::test]
async fn role_crud_step_up_ceiling_reserved_and_self_edit(app: Application) -> laravel::Result<()> {
    let manager = role_manager().await?;
    let holder = make_user(None).await?;
    assign_role(&holder, "expert").await?;
    make_token(&holder).await?;
    let expert = role_id("expert").await?.expect("expert");
    let create_ticket = permission_id("create_ticket").await?;
    let view_assigned = permission_id("view_assigned_tickets").await?;
    let calendar = permission_id("calendar").await?;
    let manage_users = permission_id("manage_users").await?;

    // Create without permissions: no step-up, one audit row.
    app.post("/admin/roles")
        .acting_as(&manager)
        .from("/admin/roles/create")
        .form(role_form("reporter", "گزارشگر", &[]))
        .await
        .assert_redirect_to("/admin/roles");
    let reporter = role_id("reporter").await?.expect("reporter created");
    assert_eq!(audit_count("role.created").await?, 1);

    // Create with permissions: step-up demanded, wrong refused
    // with nothing created; correct creates.
    app.post("/admin/roles")
        .acting_as(&manager)
        .from("/admin/roles/create")
        .form(role_form("auditor", "حسابرس", &[calendar]))
        .await
        .assert_redirect_back_with_errors(&["current_password"]);
    app.post("/admin/roles")
        .acting_as(&manager)
        .from("/admin/roles/create")
        .form(with_step_up(role_form("auditor", "حسابرس", &[calendar]), "wrong"))
        .await
        .assert_redirect_back_with_errors(&["current_password"]);
    assert!(role_id("auditor").await?.is_none());
    app.post("/admin/roles")
        .acting_as(&manager)
        .from("/admin/roles/create")
        .form(with_step_up(role_form("auditor", "حسابرس", &[calendar]), "password"))
        .await
        .assert_redirect_to("/admin/roles");
    assert_eq!(audit_count("role.created").await?, 2);

    // Duplicate and invalid names are clear field errors; the
    // ceiling and the admin reservation are 403. Nothing partial.
    app.post("/admin/roles")
        .acting_as(&manager)
        .from("/admin/roles/create")
        .form(role_form("reporter", "تکراری", &[]))
        .await
        .assert_redirect_back_with_errors(&["name"]);
    app.post("/admin/roles")
        .acting_as(&manager)
        .from("/admin/roles/create")
        .form(role_form("Bad Name", "نامعتبر", &[]))
        .await
        .assert_redirect_back_with_errors(&["name"]);
    app.post("/admin/roles")
        .acting_as(&manager)
        .from("/admin/roles/create")
        .form(with_step_up(
            role_form("superuser", "ابرکاربر", &[manage_users]),
            "password",
        ))
        .await
        .assert_forbidden();
    app.post("/admin/roles")
        .acting_as(&manager)
        .from("/admin/roles/create")
        .form(role_form("admin", "مدیر کل دوم", &[]))
        .await
        .assert_forbidden();
    assert!(role_id("superuser").await?.is_none());
    assert_eq!(
        audit_count("role.created").await?,
        2,
        "refusals write no SUCCESS audit (DENIED rows: tests/audit_migration.rs)"
    );

    // Neutral relabel of expert: no step-up, holder token
    // survives, exactly one audit row.
    app.put(format!("/admin/roles/{expert}"))
        .acting_as(&manager)
        .from(&format!("/admin/roles/{expert}/edit"))
        .form(role_form("expert", "کارشناس ارشد", &[create_ticket, view_assigned]))
        .await
        .assert_redirect_to("/admin/roles");
    assert_eq!(token_count(holder.id).await?, 1, "neutral edit revokes nothing");
    assert_eq!(audit_count("role.updated").await?, 1);

    // Adding a permission: step-up, then holders' tokens revoked.
    app.put(format!("/admin/roles/{expert}"))
        .acting_as(&manager)
        .from(&format!("/admin/roles/{expert}/edit"))
        .form(role_form(
            "expert",
            "کارشناس ارشد",
            &[create_ticket, view_assigned, calendar],
        ))
        .await
        .assert_redirect_back_with_errors(&["current_password"]);
    app.put(format!("/admin/roles/{expert}"))
        .acting_as(&manager)
        .from(&format!("/admin/roles/{expert}/edit"))
        .form(with_step_up(
            role_form("expert", "کارشناس ارشد", &[create_ticket, view_assigned, calendar]),
            "password",
        ))
        .await
        .assert_redirect_to("/admin/roles");
    assert_eq!(token_count(holder.id).await?, 0, "effective change revokes holders");
    assert_eq!(audit_count("role.updated").await?, 2);

    // Removal-only: no step-up, still revokes.
    make_token(&holder).await?;
    app.put(format!("/admin/roles/{expert}"))
        .acting_as(&manager)
        .from(&format!("/admin/roles/{expert}/edit"))
        .form(role_form("expert", "کارشناس ارشد", &[create_ticket, view_assigned]))
        .await
        .assert_redirect_to("/admin/roles");
    assert_eq!(token_count(holder.id).await?, 0);

    // Above-ceiling neutral/removing edit is allowed; adding
    // back above the ceiling is refused.
    let unit_manager = role_id("unit_manager").await?.expect("unit_manager");
    let before = role_permission_names(unit_manager).await?;
    assert!(before.contains(&"manage_personnel".to_string()));
    let kept: Vec<i64> = {
        let mut ids = Vec::new();
        for name in before.iter().filter(|name| *name != "manage_personnel") {
            ids.push(permission_id(name).await?);
        }
        ids
    };
    app.put(format!("/admin/roles/{unit_manager}"))
        .acting_as(&manager)
        .from(&format!("/admin/roles/{unit_manager}/edit"))
        .form(role_form("unit_manager", "مدیر واحد", &kept))
        .await
        .assert_redirect_to("/admin/roles");
    let manage_personnel = permission_id("manage_personnel").await?;
    let mut readded = kept.clone();
    readded.push(manage_personnel);
    app.put(format!("/admin/roles/{unit_manager}"))
        .acting_as(&manager)
        .from(&format!("/admin/roles/{unit_manager}/edit"))
        .form(with_step_up(
            role_form("unit_manager", "مدیر واحد", &readded),
            "password",
        ))
        .await
        .assert_forbidden();
    assert!(
        !role_permission_names(unit_manager)
            .await?
            .contains(&"manage_personnel".to_string()),
        "ceiling refusal rolled back"
    );

    // Effective self-edit: the manager holds `reporter` (with
    // calendar added by an admin first is unnecessary — grant
    // the role, then removing/adding through it is refused,
    // while a neutral relabel stays allowed).
    let auditor = role_id("auditor").await?.expect("auditor");
    assign_role(&manager, "auditor").await?;
    app.put(format!("/admin/roles/{auditor}"))
        .acting_as(&manager)
        .from(&format!("/admin/roles/{auditor}/edit"))
        .form(role_form("auditor", "حسابرس", &[]))
        .await
        .assert_forbidden();
    assert_eq!(
        role_permission_names(auditor).await?,
        vec!["calendar".to_string()],
        "self-edit refusal rolled back"
    );
    app.put(format!("/admin/roles/{auditor}"))
        .acting_as(&manager)
        .from(&format!("/admin/roles/{auditor}/edit"))
        .form(role_form("auditor", "حسابرس ارشد", &[calendar]))
        .await
        .assert_redirect_to("/admin/roles");
    app.delete(format!("/admin/roles/{auditor}"))
        .acting_as(&manager)
        .await
        .assert_forbidden();

    // The admin role is reserved for the manager and
    // undeletable/unrenamable for an admin too.
    let admin_role = role_id("admin").await?.expect("admin role");
    app.get(format!("/admin/roles/{admin_role}/edit"))
        .acting_as(&manager)
        .await
        .assert_forbidden();
    app.put(format!("/admin/roles/{admin_role}"))
        .acting_as(&manager)
        .form(role_form("admin", "مدیر کل", &[]))
        .await
        .assert_forbidden();
    app.delete(format!("/admin/roles/{admin_role}"))
        .acting_as(&manager)
        .await
        .assert_forbidden();
    let admin = admin_user().await?;
    app.delete(format!("/admin/roles/{admin_role}"))
        .acting_as(&admin)
        .await
        .assert_forbidden();
    app.put(format!("/admin/roles/{admin_role}"))
        .acting_as(&admin)
        .form(role_form("super_admin", "مدیر کل", &[]))
        .await
        .assert_forbidden();
    assert!(role_id("admin").await?.is_some());

    // Delete a held role: holders' tokens revoked, one audit
    // row; a missing role is 404.
    make_token(&holder).await?;
    let audits_before = audit_count("role.deleted").await?;
    app.delete(format!("/admin/roles/{expert}"))
        .acting_as(&manager)
        .await
        .assert_redirect_to("/admin/roles");
    assert_eq!(token_count(holder.id).await?, 0, "deleting a held role revokes");
    assert_eq!(audit_count("role.deleted").await?, audits_before + 1);
    assert!(role_id("expert").await?.is_none());
    app.delete("/admin/roles/999999999")
        .acting_as(&manager)
        .await
        .assert_not_found();
    app.get("/admin/roles/999999999/edit")
        .acting_as(&manager)
        .await
        .assert_not_found();
    let _ = reporter;

    Ok(())
}

#[laravel::test]
async fn permission_crud_is_admin_gated_with_reserved_names(app: Application) -> laravel::Result<()> {
    let manager = role_manager().await?;
    let admin = admin_user().await?;

    // Create: step-up first, then admin-only. The manager with
    // the correct password is still refused; the admin with a
    // wrong one gets the step-up error; correct creates.
    let form = |password: &str| {
        vec![
            ("name".to_string(), "export_reports".to_string()),
            ("label".to_string(), "خروجی گزارش".to_string()),
            ("current_password".to_string(), password.to_string()),
        ]
    };
    app.post("/admin/permissions")
        .acting_as(&manager)
        .from("/admin/permissions/create")
        .form(form("password"))
        .await
        .assert_forbidden();
    app.post("/admin/permissions")
        .acting_as(&admin)
        .from("/admin/permissions/create")
        .form(form("wrong"))
        .await
        .assert_redirect_back_with_errors(&["current_password"]);
    app.post("/admin/permissions")
        .acting_as(&admin)
        .from("/admin/permissions/create")
        .form(form("password"))
        .await
        .assert_redirect_to("/admin/permissions");
    let created = permission_id("export_reports").await?;
    assert_eq!(audit_count("permission.created").await?, 1);

    // Duplicate name is a field error, nothing partial.
    app.post("/admin/permissions")
        .acting_as(&admin)
        .from("/admin/permissions/create")
        .form(form("password"))
        .await
        .assert_redirect_back_with_errors(&["name"]);
    assert_eq!(audit_count("permission.created").await?, 1);

    let holder = make_user(None).await?;
    grant(&holder, &["export_reports"]).await?;
    make_token(&holder).await?;

    // Label edit under manage_roles: neutral, token survives.
    app.put(format!("/admin/permissions/{created}"))
        .acting_as(&manager)
        .from(&format!("/admin/permissions/{created}/edit"))
        .form(vec![
            ("name".to_string(), "export_reports".to_string()),
            ("label".to_string(), "خروجی گزارش‌ها".to_string()),
        ])
        .await
        .assert_redirect_to("/admin/permissions");
    assert_eq!(token_count(holder.id).await?, 1, "neutral label edit revokes nothing");
    assert_eq!(audit_count("permission.updated").await?, 1);

    // Rename is admin-only and revokes holders.
    app.put(format!("/admin/permissions/{created}"))
        .acting_as(&manager)
        .form(vec![
            ("name".to_string(), "export_reports_v2".to_string()),
            ("label".to_string(), "خروجی گزارش‌ها".to_string()),
        ])
        .await
        .assert_forbidden();
    app.put(format!("/admin/permissions/{created}"))
        .acting_as(&admin)
        .form(vec![
            ("name".to_string(), "export_reports_v2".to_string()),
            ("label".to_string(), "خروجی گزارش‌ها".to_string()),
        ])
        .await
        .assert_redirect_to("/admin/permissions");
    assert_eq!(token_count(holder.id).await?, 0, "rename revokes holders");

    // Reserved permissions: relabel yes, rename/delete no —
    // for the admin too.
    let manage_roles = permission_id("manage_roles").await?;
    app.put(format!("/admin/permissions/{manage_roles}"))
        .acting_as(&admin)
        .form(vec![
            ("name".to_string(), "manage_roles_v2".to_string()),
            ("label".to_string(), "مدیریت نقش‌ها و دسترسی‌ها".to_string()),
        ])
        .await
        .assert_forbidden();
    app.delete(format!("/admin/permissions/{manage_roles}"))
        .acting_as(&admin)
        .await
        .assert_forbidden();
    let manage_users = permission_id("manage_users").await?;
    app.delete(format!("/admin/permissions/{manage_users}"))
        .acting_as(&admin)
        .await
        .assert_forbidden();

    // Delete is admin-only; deleting a held permission revokes
    // affected users in the same transaction.
    make_token(&holder).await?;
    app.delete(format!("/admin/permissions/{created}"))
        .acting_as(&manager)
        .await
        .assert_forbidden();
    assert_eq!(token_count(holder.id).await?, 1, "refused delete revokes nothing");
    app.delete(format!("/admin/permissions/{created}"))
        .acting_as(&admin)
        .await
        .assert_redirect_to("/admin/permissions");
    assert_eq!(token_count(holder.id).await?, 0, "deleting a held permission revokes");
    assert_eq!(audit_count("permission.deleted").await?, 1);
    app.delete("/admin/permissions/999999999")
        .acting_as(&admin)
        .await
        .assert_not_found();
    app.get("/admin/permissions/999999999/edit")
        .acting_as(&manager)
        .await
        .assert_not_found();

    Ok(())
}

/// Seed one row with the visibility snapshot the Audit
/// writer would have taken (Records + Audit task 7: the
/// legacy/web query judges the snapshot ceiling + final
/// owner, so a row without a snapshot stays invisible).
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
        old_values: Some(json!({ "name": "before_name" })),
        new_values: Some(json!({ "name": "after_name" })),
        ip_address: Some("127.0.0.1".to_string()),
        user_agent: Some("test".to_string()),
        visibility: visibility.to_string(),
        visibility_unit_ids: Json(units),
    })
    .await
}

#[laravel::test]
async fn activity_log_web_is_scoped_filtered_and_read_only(app: Application) -> laravel::Result<()> {
    let root = make_unit("root-unit").await?;
    let outside = make_unit("outside-unit").await?;
    let viewer = make_user(Some(root.id)).await?;
    grant(&viewer, &["manage_users"]).await?;
    attach_to(&viewer, root.id).await?;
    let in_scope = make_user(Some(root.id)).await?;
    let out_scope = make_user(Some(outside.id)).await?;
    let expert = role_id("expert").await?.expect("expert");
    let calendar = permission_id("calendar").await?;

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

    let response = app.get("/admin/activity-log").acting_as(&viewer).await;
    let ids = row_ids(&response, "entries.data");
    for visible in [user_in.id, role_row.id, permission_row.id, login_in.id] {
        assert!(ids.contains(&visible), "entry {visible} visible in {ids:?}");
    }
    for hidden in [user_out.id, login_out.id, unit_row.id] {
        assert!(!ids.contains(&hidden), "entry {hidden} hidden from {ids:?}");
    }
    // Newest first, Persian labels, ids/names only.
    assert_eq!(ids.first(), Some(&login_in.id), "descending order");
    response
        .assert_inertia()
        .satisfies("entries.data", |rows: Vec<serde_json::Value>| {
            rows.iter().all(|row| {
                row["type_label"].is_string() && row.get("password").is_none() && row.get("n_code").is_none()
            })
        });

    // Filters narrow the scoped set. (Each successful read
    // also writes one `audit.read` row, task 7; the exact
    // assertions below use filters that exclude it, and the
    // empty-scope/admin reads cannot see it — its snapshot
    // is the viewer's root unit.)
    let filtered = app
        .get("/admin/activity-log?type=role.created")
        .acting_as(&viewer)
        .await;
    assert_eq!(row_ids(&filtered, "entries.data"), vec![role_row.id]);
    let filtered = app
        .get("/admin/activity-log?subject_type=User")
        .acting_as(&viewer)
        .await;
    assert_eq!(row_ids(&filtered, "entries.data"), vec![user_in.id]);
    let filtered = app
        .get(format!("/admin/activity-log?actor_user_id={}", in_scope.id))
        .acting_as(&viewer)
        .await;
    assert_eq!(row_ids(&filtered, "entries.data"), vec![login_in.id]);
    let filtered = app
        .get("/admin/activity-log?from=2999-01-01T00:00")
        .acting_as(&viewer)
        .await;
    assert!(row_ids(&filtered, "entries.data").is_empty());
    app.get("/admin/activity-log?per_page=10")
        .acting_as(&viewer)
        .await
        .assert_ok()
        .assert_inertia()
        .equals("entries.per_page", 10);

    // Empty scope: only role/permission-subject rows. An admin
    // with no memberships gets the same — no shortcut.
    let empty_viewer = make_user(None).await?;
    grant(&empty_viewer, &["manage_users"]).await?;
    let ids = row_ids(
        &app.get("/admin/activity-log").acting_as(&empty_viewer).await,
        "entries.data",
    );
    assert_eq!(ids, vec![permission_row.id, role_row.id]);
    let admin = admin_user().await?;
    let ids = row_ids(&app.get("/admin/activity-log").acting_as(&admin).await, "entries.data");
    assert_eq!(ids, vec![permission_row.id, role_row.id], "no admin shortcut");

    // Read-only: no write route exists.
    app.post("/admin/activity-log")
        .acting_as(&viewer)
        .await
        .assert_status(405);
    app.delete("/admin/activity-log")
        .acting_as(&viewer)
        .await
        .assert_status(405);

    Ok(())
}

#[laravel::test]
async fn permission_names_are_reserved_as_role_names_on_the_web(app: Application) -> laravel::Result<()> {
    // Upstream-sync task 4 of 6 (#2318), web surface: the
    // shared service refusal is a form error on `name`.
    let manager = role_manager().await?;
    let admin = admin_user().await?;

    // Create a role named like a permission (plain, `manage_*`
    // and whitespace-trimmed variant): field error, nothing
    // created, no audit row.
    for name in ["organization", "manage_personnel", "  organization  "] {
        app.post("/admin/roles")
            .acting_as(&manager)
            .from("/admin/roles/create")
            .form(role_form(name, "نام مجوز", &[]))
            .await
            .assert_redirect_back_with_errors(&["name"]);
    }
    assert!(role_id("organization").await?.is_none());
    assert!(role_id("manage_personnel").await?.is_none());
    assert_eq!(audit_count("role.created").await?, 0);

    // Similar-not-equal creates; renaming it into a permission
    // name is a field error and changes nothing; a neutral
    // relabel still works.
    app.post("/admin/roles")
        .acting_as(&manager)
        .from("/admin/roles/create")
        .form(role_form("organization_team", "تیم ساختار", &[]))
        .await
        .assert_redirect_to("/admin/roles");
    let team = role_id("organization_team").await?.expect("team created");
    app.put(format!("/admin/roles/{team}"))
        .acting_as(&manager)
        .from(&format!("/admin/roles/{team}/edit"))
        .form(role_form("organization", "تیم ساختار", &[]))
        .await
        .assert_redirect_back_with_errors(&["name"]);
    assert_eq!(role_id("organization_team").await?, Some(team));
    app.put(format!("/admin/roles/{team}"))
        .acting_as(&manager)
        .from(&format!("/admin/roles/{team}/edit"))
        .form(role_form("organization_team", "تیم ساختار سازمانی", &[]))
        .await
        .assert_redirect_to("/admin/roles");

    // Reverse direction on the web: a permission named like an
    // existing role is a field error for the admin too.
    app.post("/admin/permissions")
        .acting_as(&admin)
        .from("/admin/permissions/create")
        .form(vec![
            ("name".to_string(), "expert".to_string()),
            ("label".to_string(), "کارشناس".to_string()),
            ("current_password".to_string(), "password".to_string()),
        ])
        .await
        .assert_redirect_back_with_errors(&["name"]);
    assert_eq!(audit_count("permission.created").await?, 0);

    Ok(())
}
