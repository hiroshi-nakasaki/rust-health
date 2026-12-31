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

// User/role management task 12 of 12 (closing): end-to-end
// parity/security scenarios that the per-task suites did not
// already pin, judged against plan section 6 (exit criteria)
// and section 11 of the access-control contract v1.0 (the 15
// acceptance criteria). Everything already covered stays in
// its own suite (service guards in `user_role_management`,
// HTTP contracts in `api_users` / `api_roles` / `admin_users` /
// `admin_roles`, must-change in `api_must_change_password`,
// scoped audit reads in `api_activity_log`); this file adds
// only the missing cross-cutting decisions:
//
// - contract 3 + 11: primary/responsible membership alone
//   grants no permission, on either surface;
// - contract 2 + 8: a direct grant and a role permission are
//   additive and end independently, effective on the next
//   request;
// - contract 7: a role permission change reaches every holder
//   on the next request (and revokes their tokens);
// - plan step-up: creating a direct permission grant without
//   the manager's password is refused (the one privilege
//   mutation the API suites had not pinned for step-up);
// - contract 15 (scenario level): the same ALLOW/DENY inputs
//   decide identically on web and API. A live PHP-vs-Rust run
//   is out of scope here; the matrix is recorded in the task
//   summary and the README as an explicit gap.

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

async fn make_unit(name: &str) -> laravel::Result<Unit> {
    create!(Unit {
        name: name.to_string(),
        unit_type: UnitType::factory(),
    })
    .await
}

async fn attach_to(user: &User, unit_id: i64, role: &str) -> laravel::Result<()> {
    user.units()
        .attach((
            unit_id,
            joined!(UserUnit {
                role,
                is_primary: false
            }),
        ))
        .await?;
    Ok(())
}

/// A dual-gate manager attached to `root`, holding the
/// privileges the happy paths grant so the ceiling passes,
/// with a real API token. Password is "password".
async fn dual_manager(root: &Unit) -> laravel::Result<(User, String)> {
    let person = make_person(Some(root.id)).await?;
    let user = make_account(&person).await?;
    grant(
        &user,
        &[
            "manage_users",
            "manage_roles",
            "create_ticket",
            "view_assigned_tickets",
            "calendar",
        ],
    )
    .await?;
    attach_to(&user, root.id, "staff").await?;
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

/// A target whose person sits inside `root` (in the manager's
/// scope), attached to `root` as staff.
async fn scoped_target(root: &Unit) -> laravel::Result<User> {
    let person = make_person(Some(root.id)).await?;
    let user = make_account(&person).await?;
    attach_to(&user, root.id, "staff").await?;
    Ok(user)
}

async fn role_id(name: &str) -> laravel::Result<i64> {
    let id: Option<i64> = db::table("roles").filter(col("name").eq(name)).value("id").await?;
    Ok(id.expect("role exists"))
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

fn assert_envelope(response: &TestResponse, status: u16, code: &str) {
    response.assert_status(status);
    assert_eq!(response.json()["code"], code, "envelope code for {status}");
}

/// Effective-access rows for `target` as sorted
/// `code:source` strings, read through the manager's token.
async fn effective(app: &Application, token: &str, target: &User) -> Vec<String> {
    let response = app
        .get(format!("/api/v1/users/{}/effective-access", target.id))
        .token(token)
        .await;
    response.assert_ok();
    let mut rows: Vec<String> = response.json()["data"]["permissions"]
        .as_array()
        .expect("permissions array")
        .iter()
        .map(|row| format!("{}:{}", row["code"].as_str().unwrap(), row["source"].as_str().unwrap()))
        .collect();
    rows.sort();
    rows
}

#[laravel::test]
async fn membership_alone_grants_no_permission_on_either_surface(app: Application) -> laravel::Result<()> {
    let root = make_unit("root-unit").await?;
    let (_manager, token) = dual_manager(&root).await?;

    // Responsible + primary membership, no role, no direct
    // permission: membership is scope/context, never privilege
    // (contract principles 3-4, acceptance 3 and 11).
    let person = make_person(Some(root.id)).await?;
    let member = make_account(&person).await?;
    attach_to(&member, root.id, "responsible").await?;
    member.set_primary_unit(root.id).await?;

    assert_eq!(
        effective(&app, &token, &member).await,
        Vec::<String>::new(),
        "responsible/primary membership adds no effective permission"
    );

    // The member's own token (even carrying the admin
    // abilities, which only attenuate) opens nothing, and the
    // web gates refuse identically.
    let issued = api_tokens::issue(
        &member,
        "flutter",
        vec![
            USERS_READ.to_string(),
            USERS_WRITE.to_string(),
            ROLES_READ.to_string(),
            ROLES_WRITE.to_string(),
        ],
    )
    .await?;
    for path in ["/api/v1/users", "/api/v1/roles", "/api/v1/activity-log"] {
        assert_envelope(
            &app.get(path).token(&issued.plain_text_token).await,
            403,
            "AUTH_FORBIDDEN",
        );
    }
    for path in [
        "/admin/users",
        "/admin/roles",
        "/admin/permissions",
        "/admin/activity-log",
    ] {
        app.get(path).acting_as(&member).await.assert_forbidden();
    }

    Ok(())
}

#[laravel::test]
async fn direct_grant_and_role_permission_end_independently(app: Application) -> laravel::Result<()> {
    let root = make_unit("root-unit").await?;
    let (_manager, token) = dual_manager(&root).await?;
    let target = scoped_target(&root).await?;
    let expert = role_id("expert").await?;
    let create_ticket = permission_id("create_ticket").await?;
    let calendar = permission_id("calendar").await?;

    // Role assignment + two direct grants, one overlapping the
    // role: additive, shown once per source (contract 2).
    let response = app
        .post(format!("/api/v1/users/{}/role-assignments", target.id))
        .token(&token)
        .json(json!({
            "role_id": expert,
            "scope": { "type": "membership" },
            "current_password": "password",
        }))
        .await;
    response.assert_status(201);
    let assignment_id = response.json()["data"]["id"].as_i64().unwrap();

    let mut grant_ids = Vec::new();
    for permission in [create_ticket, calendar] {
        let response = app
            .post(format!("/api/v1/users/{}/permission-grants", target.id))
            .token(&token)
            .json(json!({
                "permission_id": permission,
                "scope": { "type": "membership" },
                "current_password": "password",
            }))
            .await;
        response.assert_status(201);
        grant_ids.push(response.json()["data"]["id"].as_i64().unwrap());
    }
    assert_eq!(
        effective(&app, &token, &target).await,
        [
            "calendar:direct_grant",
            "create_ticket:direct_grant",
            "create_ticket:role",
            "view_assigned_tickets:role",
        ]
    );

    // Ending the overlapping direct grant removes only that
    // source; the role permission survives on the next request
    // and the target's tokens are revoked (contract 8).
    api_tokens::issue(&target, "flutter", vec![]).await?;
    app.post(format!("/api/v1/permission-grants/{}/end", grant_ids[0]))
        .token(&token)
        .await
        .assert_ok();
    assert_eq!(token_count(target.id).await?, 0, "ending a grant revokes");
    assert_eq!(
        effective(&app, &token, &target).await,
        [
            "calendar:direct_grant",
            "create_ticket:role",
            "view_assigned_tickets:role",
        ]
    );

    // Ending the role assignment removes only the role source;
    // the remaining direct grant survives.
    api_tokens::issue(&target, "flutter", vec![]).await?;
    app.post(format!("/api/v1/role-assignments/{assignment_id}/end"))
        .token(&token)
        .await
        .assert_ok();
    assert_eq!(token_count(target.id).await?, 0, "ending an assignment revokes");
    assert_eq!(effective(&app, &token, &target).await, ["calendar:direct_grant"]);
    assert_eq!(audit_count("user.permission_grant_ended").await?, 1);
    assert_eq!(audit_count("user.role_assignment_ended").await?, 1);

    Ok(())
}

#[laravel::test]
async fn role_permission_change_reaches_every_holder_on_the_next_request(app: Application) -> laravel::Result<()> {
    let root = make_unit("root-unit").await?;
    let (_manager, token) = dual_manager(&root).await?;
    let create_ticket = permission_id("create_ticket").await?;
    let calendar = permission_id("calendar").await?;

    // A custom role held by two users; no re-assignment will
    // happen after the permission change (contract 2.1 / 7).
    let response = app
        .post("/api/v1/roles")
        .token(&token)
        .json(json!({
            "name": "parity_role",
            "label": "نقش برابری",
            "permission_ids": [create_ticket],
            "current_password": "password",
        }))
        .await;
    response.assert_status(201);
    let role = response.json()["data"]["id"].as_i64().unwrap();

    let mut holders = Vec::new();
    for _ in 0..2 {
        let holder = scoped_target(&root).await?;
        assign_role(&holder, "parity_role").await?;
        api_tokens::issue(&holder, "flutter", vec![]).await?;
        assert_eq!(effective(&app, &token, &holder).await, ["create_ticket:role"]);
        holders.push(holder);
    }

    // One permission-set change: both holders see it on the
    // next request, both token sets are revoked, and exactly
    // one audit row records it with ip/user_agent and no
    // password or full national code.
    let response = app
        .put(format!("/api/v1/roles/{role}/permissions"))
        .token(&token)
        .header("user-agent", "parity-test")
        .json(json!({
            "permission_ids": [create_ticket, calendar],
            "current_password": "password",
        }))
        .await;
    response.assert_ok();
    for holder in &holders {
        assert_eq!(
            effective(&app, &token, holder).await,
            ["calendar:role", "create_ticket:role"],
            "every holder, next request, no re-assignment"
        );
        assert_eq!(token_count(holder.id).await?, 0, "holder tokens revoked");
    }
    let rows: Vec<ActivityLog> = ActivityLog::query()
        .get()
        .await?
        .into_iter()
        .filter(|row| row.activity_type == "role.updated")
        .collect();
    assert_eq!(rows.len(), 1, "exactly one audit row for the mutation");
    assert!(rows[0].ip_address.is_some(), "audit row carries ip");
    assert_eq!(rows[0].user_agent.as_deref(), Some("parity-test"));
    let recorded = format!(
        "{} {} {}",
        rows[0].description,
        rows[0].old_values.as_ref().map(ToString::to_string).unwrap_or_default(),
        rows[0].new_values.as_ref().map(ToString::to_string).unwrap_or_default()
    );
    assert!(!recorded.contains("password"), "no password in audit: {recorded}");
    for holder in &holders {
        assert!(
            !recorded.contains(&holder.n_code),
            "no full n_code in audit: {recorded}"
        );
    }

    Ok(())
}

#[laravel::test]
async fn grant_creation_without_step_up_is_refused(app: Application) -> laravel::Result<()> {
    let root = make_unit("root-unit").await?;
    let (_manager, token) = dual_manager(&root).await?;
    let target = scoped_target(&root).await?;
    let calendar = permission_id("calendar").await?;

    // A stolen manager token alone cannot mint a direct grant:
    // missing or wrong manager password is 403
    // STEP_UP_REQUIRED and writes nothing (plan decision 6).
    for current in [None, Some("wrong-password")] {
        let mut body = json!({
            "permission_id": calendar,
            "scope": { "type": "membership" },
        });
        if let Some(current) = current {
            body["current_password"] = json!(current);
        }
        assert_envelope(
            &app.post(format!("/api/v1/users/{}/permission-grants", target.id))
                .token(&token)
                .json(body)
                .await,
            403,
            "STEP_UP_REQUIRED",
        );
    }
    assert_eq!(audit_count("user.permission_grant_created").await?, 0);
    assert_eq!(effective(&app, &token, &target).await, Vec::<String>::new());

    Ok(())
}

#[laravel::test]
async fn web_and_api_decide_the_same_allow_deny_inputs(app: Application) -> laravel::Result<()> {
    let root = make_unit("root-unit").await?;
    let outside_unit = make_unit("outside-unit").await?;
    let (manager, token) = dual_manager(&root).await?;
    let target = scoped_target(&root).await?;
    assign_role(&target, "expert").await?;
    let expert = role_id("expert").await?;
    let admin_role = role_id("admin").await?;
    let above_ceiling = permission_id("manage_personnel").await?;

    // DENY, both surfaces: a non-admin manager granting the
    // reserved admin role, or a permission above their own
    // ceiling. API: 403 AUTH_FORBIDDEN. Web edit: 403. State
    // unchanged either way; since Records + Audit task 5 of
    // 12 each refusal writes exactly one DENIED audit row.
    let audits_before = ActivityLog::query().get().await?.len();
    assert_envelope(
        &app.post(format!("/api/v1/users/{}/role-assignments", target.id))
            .token(&token)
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
        &app.post(format!("/api/v1/users/{}/permission-grants", target.id))
            .token(&token)
            .json(json!({
                "permission_id": above_ceiling,
                "scope": { "type": "membership" },
                "current_password": "password",
            }))
            .await,
        403,
        "AUTH_FORBIDDEN",
    );
    let mut web_form = vec![
        ("role_ids[]".to_string(), admin_role.to_string()),
        ("unit_ids[]".to_string(), root.id.to_string()),
        ("unit_roles[]".to_string(), "staff".to_string()),
        ("current_password".to_string(), "password".to_string()),
    ];
    app.put(format!("/admin/users/{}", target.id))
        .acting_as(&manager)
        .form(web_form.clone())
        .await
        .assert_forbidden();
    web_form[0].1 = expert.to_string();
    web_form.insert(1, ("direct_permission_ids[]".to_string(), above_ceiling.to_string()));
    app.put(format!("/admin/users/{}", target.id))
        .acting_as(&manager)
        .form(web_form)
        .await
        .assert_forbidden();
    assert_eq!(
        effective(&app, &token, &target).await,
        ["create_ticket:role", "view_assigned_tickets:role"],
        "denied on both surfaces, nothing granted"
    );
    assert_eq!(
        ActivityLog::query().get().await?.len(),
        audits_before + 4,
        "four denied mutations, one DENIED audit row each"
    );

    // DENY, both surfaces: out-of-scope, missing and
    // non-numeric targets are indistinguishable (uniform 404,
    // fail-closed, no existence leak).
    let outside_person = make_person(Some(outside_unit.id)).await?;
    let outside = make_account(&outside_person).await?;
    for id in [outside.id.to_string(), "999999999".to_string(), "abc".to_string()] {
        assert_envelope(
            &app.get(format!("/api/v1/users/{id}")).token(&token).await,
            404,
            "RESOURCE_NOT_FOUND",
        );
        app.get(format!("/admin/users/{id}/edit"))
            .acting_as(&manager)
            .await
            .assert_not_found();
    }

    // ALLOW, both surfaces: a neutral edit (identical sets, no
    // step-up) succeeds and revokes nothing; the same edit
    // through the other surface is equally neutral.
    target.set_primary_unit(root.id).await?;
    api_tokens::issue(&target, "flutter", vec![]).await?;
    let response = app
        .put(format!("/api/v1/users/{}", target.id))
        .token(&token)
        .json(json!({
            "role_ids": [expert],
            "direct_permission_ids": [],
            "units": [{ "unit_id": root.id, "role": "staff", "is_primary": true }],
        }))
        .await;
    response.assert_ok();
    assert_eq!(token_count(target.id).await?, 1, "neutral API edit revokes nothing");
    app.put(format!("/admin/users/{}", target.id))
        .acting_as(&manager)
        .form([
            ("role_ids[]", expert.to_string()),
            ("unit_ids[]", root.id.to_string()),
            ("unit_roles[]", "staff".to_string()),
            ("primary_unit_id", root.id.to_string()),
        ])
        .await
        .assert_redirect_to("/admin/users");
    assert_eq!(token_count(target.id).await?, 1, "neutral web edit revokes nothing");

    Ok(())
}
