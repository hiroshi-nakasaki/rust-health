use std::sync::atomic::{AtomicU32, Ordering};

use app::models::{ActivityLog, Person, Unit, UnitType, User, UserUnit};
use app::support::{api_tokens, national_code};
use laravel::db::{self, col, values};
use laravel::model::{create, joined};
use laravel::testing::TestResponse;
use laravel::testing::prelude::*;
use spatie_permission::PermissionRegistrar;

// User/role management task 10 of 12: the web user pages
// (`/admin/users`) on the task-3 service layer. Gates mirror
// the API (fresh `manage_users`; create and the full edit are
// the dual `manage_users` + `manage_roles` gate), scope is
// fail-closed with the identical web 404 for out-of-scope and
// missing targets, step-up (`current_password`) guards account
// creation, privilege addition, reset and deactivation, and
// every mutation audits and revokes tokens exactly like the
// API. The full national code never reaches the props.

async fn make_person(f_name: &str, l_name: &str, u_id: Option<i64>) -> laravel::Result<Person> {
    static NEXT: AtomicU32 = AtomicU32::new(400_000_000);
    let prefix = NEXT.fetch_add(1, Ordering::SeqCst);
    create!(Person {
        n_code: national_code::with_check_digit(prefix),
        f_name: f_name.to_string(),
        l_name: l_name.to_string(),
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

async fn attach_to(user: &User, unit_id: i64, role: &str) -> laravel::Result<()> {
    user.units()
        .attach((
            unit_id,
            joined!(UserUnit {
                role: role,
                is_primary: false
            }),
        ))
        .await?;
    Ok(())
}

async fn make_unit(name: &str) -> laravel::Result<Unit> {
    create!(Unit {
        name: name.to_string(),
        unit_type: UnitType::factory(),
    })
    .await
}

async fn make_unit_under(name: &str, parent_id: i64) -> laravel::Result<Unit> {
    create!(Unit {
        name: name.to_string(),
        parent_id: Some(parent_id),
        unit_type: UnitType::factory(),
    })
    .await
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

async fn soft_delete(user: &User) -> laravel::Result<()> {
    db::table("users")
        .filter(col("id").eq(user.id))
        .update(values! { deleted_at: laravel::now() })
        .await?;
    Ok(())
}

/// A manager holding `permissions`, attached to `root` (so the
/// root and its active descendants are in scope), whose own
/// password is "password".
async fn manager(root: &Unit, permissions: &[&str]) -> laravel::Result<User> {
    let person = make_person("manager", "boss", Some(root.id)).await?;
    let user = make_account(&person).await?;
    grant(&user, permissions).await?;
    attach_to(&user, root.id, "staff").await?;
    Ok(user)
}

/// The dual-gate manager who also holds the privileges the
/// create/edit tests grant, so the delegation ceiling passes.
async fn dual_manager(root: &Unit) -> laravel::Result<User> {
    manager(
        root,
        &[
            "manage_users",
            "manage_roles",
            "create_ticket",
            "view_assigned_tickets",
            "organization",
        ],
    )
    .await
}

fn ids(response: &TestResponse) -> Vec<i64> {
    response.assert_ok();
    response
        .assert_inertia()
        .satisfies("users.data", |rows: Vec<serde_json::Value>| {
            rows.iter().all(|row| row["id"].is_number())
        });
    // The props travel in the page; read the ids back through a
    // second satisfies that captures them.
    let mut captured = Vec::new();
    response
        .assert_inertia()
        .satisfies("users.data", |rows: Vec<serde_json::Value>| {
            captured = rows.iter().map(|row| row["id"].as_i64().unwrap()).collect();
            true
        });
    captured
}

/// SUCCESS rows only: since Records + Audit task 5 of 12 a
/// refused sensitive mutation also writes a DENIED row
/// (pinned in `tests/audit_migration.rs`); this helper counts
/// the successful-mutation trail it always counted.
async fn audits_of_type(activity_type: &str) -> laravel::Result<Vec<ActivityLog>> {
    Ok(ActivityLog::query()
        .get()
        .await?
        .into_iter()
        .filter(|row| row.activity_type == activity_type && row.outcome == "SUCCESS")
        .collect())
}

async fn token_count(user_id: i64) -> laravel::Result<u64> {
    db::table("api_tokens").filter(col("user_id").eq(user_id)).count().await
}

fn persian_digits(code: &str) -> String {
    let persian: String = code
        .chars()
        .map(|digit| char::from_u32('۰' as u32 + digit.to_digit(10).unwrap()).unwrap())
        .collect();
    persian.bytes().map(|byte| format!("%{byte:02X}")).collect()
}

fn create_form(person_id: i64, role_ids: &[i64]) -> Vec<(String, String)> {
    let mut form = vec![
        ("person_id".to_string(), person_id.to_string()),
        ("password".to_string(), "initial-password".to_string()),
        ("current_password".to_string(), "password".to_string()),
    ];
    for role_id in role_ids {
        form.push(("role_ids[]".to_string(), role_id.to_string()));
    }
    form
}

fn set_field(form: &mut [(String, String)], field: &str, value: &str) {
    form.iter_mut()
        .find(|(key, _)| key == field)
        .expect("the form has the field")
        .1 = value.to_string();
}

#[laravel::test]
async fn gates_mirror_the_api_and_admin_redirects_to_the_list(app: Application) -> laravel::Result<()> {
    let root = make_unit("root-unit").await?;
    let person = make_person("ali", "zarei", Some(root.id)).await?;
    let target = make_account(&person).await?;

    // Guests go to login on every route.
    for path in [
        "/admin".to_string(),
        "/admin/users".to_string(),
        "/admin/users/create".to_string(),
        format!("/admin/users/{}/edit", target.id),
    ] {
        app.get(&path).await.assert_redirect_to("/login");
    }
    app.post("/admin/users").await.assert_redirect_to("/login");
    app.put(format!("/admin/users/{}", target.id))
        .await
        .assert_redirect_to("/login");
    app.post(format!("/admin/users/{}/reset-password", target.id))
        .await
        .assert_redirect_to("/login");
    app.post(format!("/admin/users/{}/deactivate", target.id))
        .await
        .assert_redirect_to("/login");
    app.post(format!("/admin/users/{}/restore", target.id))
        .await
        .assert_redirect_to("/login");

    // No permission: 403 everywhere, including the redirect.
    let nobody = manager(&root, &[]).await?;
    app.get("/admin").acting_as(&nobody).await.assert_forbidden();
    app.get("/admin/users").acting_as(&nobody).await.assert_forbidden();
    app.get("/admin/users/create")
        .acting_as(&nobody)
        .await
        .assert_forbidden();

    // `manage_roles` alone does not open the users section.
    let roles_only = manager(&root, &["manage_roles"]).await?;
    app.get("/admin/users").acting_as(&roles_only).await.assert_forbidden();

    // Only `manage_users`: the list (and lifecycle) open, create
    // and the full edit stay 403 — the dual gate.
    let users_only = manager(&root, &["manage_users"]).await?;
    app.get("/admin")
        .acting_as(&users_only)
        .await
        .assert_redirect_to("/admin/users");
    app.get("/admin/users")
        .acting_as(&users_only)
        .await
        .assert_ok()
        .assert_inertia()
        .component("admin/users/Index")
        .equals("can_manage_roles", false);
    app.get("/admin/users/create")
        .acting_as(&users_only)
        .await
        .assert_forbidden();
    app.post("/admin/users").acting_as(&users_only).await.assert_forbidden();
    app.get(format!("/admin/users/{}/edit", target.id))
        .acting_as(&users_only)
        .await
        .assert_forbidden();
    app.put(format!("/admin/users/{}", target.id))
        .acting_as(&users_only)
        .await
        .assert_forbidden();

    // Both grants: create and edit open.
    let dual = dual_manager(&root).await?;
    app.get("/admin/users/create")
        .acting_as(&dual)
        .await
        .assert_ok()
        .assert_inertia()
        .component("admin/users/Create")
        .has("candidates")
        .has("roles")
        .has("permissions")
        .has("units");
    app.get(format!("/admin/users/{}/edit", target.id))
        .acting_as(&dual)
        .await
        .assert_ok()
        .assert_inertia()
        .component("admin/users/Edit")
        .equals("user.id", target.id);

    // The gate is fresh: revoking `manage_users` in the database
    // closes the list for the already signed-in manager.
    db::table("model_has_permissions")
        .filter(col("model_id").eq(users_only.id))
        .delete()
        .await?;
    app.get("/admin/users").acting_as(&users_only).await.assert_forbidden();

    Ok(())
}

#[laravel::test]
async fn the_list_is_scoped_searchable_filterable_and_masked(app: Application) -> laravel::Result<()> {
    let root = make_unit("root-unit").await?;
    let child = make_unit_under("child-unit", root.id).await?;
    let outside_unit = make_unit("outside-unit").await?;
    let caller = manager(&root, &["manage_users"]).await?;

    let person_ali = make_person("ali", "zarei", Some(root.id)).await?;
    let ali = make_account(&person_ali).await?;
    assign_role(&ali, "expert").await?;
    attach_to(&ali, root.id, "responsible").await?;
    ali.set_primary_unit(root.id).await?;
    db::table("users")
        .filter(col("id").eq(ali.id))
        .update(values! { must_change_password: true })
        .await?;

    let person_sara = make_person("sara", "amini", Some(child.id)).await?;
    let sara = make_account(&person_sara).await?;
    attach_to(&sara, child.id, "staff").await?;

    // In scope through a membership, person outside.
    let person_member = make_person("reza", "member", Some(outside_unit.id)).await?;
    let member = make_account(&person_member).await?;
    attach_to(&member, child.id, "staff").await?;

    // Outside both ways, and soft-deleted but in scope.
    let person_out = make_person("mina", "outside", Some(outside_unit.id)).await?;
    let _outside = make_account(&person_out).await?;
    let person_omar = make_person("omar", "deleted", Some(root.id)).await?;
    let omar = make_account(&person_omar).await?;
    soft_delete(&omar).await?;

    let list = |query: String| {
        let app = &app;
        let caller = &caller;
        async move { ids(&app.get(format!("/admin/users?{query}")).acting_as(caller).await) }
    };

    // Default: everyone in scope, inactive included, id order;
    // the outside account never appears.
    assert_eq!(
        list(String::new()).await,
        [caller.id, ali.id, sara.id, member.id, omar.id]
    );

    // Search: multi-word name (every word must match) and the
    // national code with Persian digits normalized.
    assert_eq!(list("search=sara%20amini".to_string()).await, [sara.id]);
    assert_eq!(list("search=ali%20amini".to_string()).await, Vec::<i64>::new());
    assert_eq!(
        list(format!("search={}", persian_digits(&person_ali.n_code))).await,
        [ali.id]
    );

    // Status, role and unit (membership) filters; a unit
    // outside the scope is an empty page, not a leak.
    assert_eq!(
        list("status=active".to_string()).await,
        [caller.id, ali.id, sara.id, member.id]
    );
    assert_eq!(list("status=inactive".to_string()).await, [omar.id]);
    let expert_id = role_id("expert").await?;
    assert_eq!(list(format!("role_id={expert_id}")).await, [ali.id]);
    assert_eq!(list(format!("unit_id={}", child.id)).await, [sara.id, member.id]);
    assert_eq!(list(format!("unit_id={}", outside_unit.id)).await, Vec::<i64>::new());

    // Allowlisted sorts.
    assert_eq!(
        list("status=active&sort=name&direction=desc".to_string()).await[0],
        sara.id
    );
    assert_eq!(list("sort=id&direction=desc".to_string()).await[0], omar.id);
    for sort in ["name", "created_at", "updated_at"] {
        assert_eq!(list(format!("sort={sort}")).await.len(), 5, "sort={sort}");
    }

    // The row carries roles, memberships with responsible/primary,
    // the inactive flag and the must-change badge data — and the
    // full national code is nowhere in the page.
    let response = app.get("/admin/users").acting_as(&caller).await;
    response.assert_ok();
    assert!(
        !response.text().contains(&person_ali.n_code),
        "full n_code leaked in the list props"
    );
    response
        .assert_inertia()
        .equals("filters.status", "all")
        .equals("filters.per_page", 20)
        .satisfies("users.data", |rows: Vec<serde_json::Value>| {
            let ali_row = rows.iter().find(|row| row["id"] == ali.id).expect("ali is listed");
            ali_row["n_code"] == national_code::mask_national_code(&person_ali.n_code)
                && ali_row["must_change_password"] == true
                && ali_row["roles"][0]["name"] == "expert"
                && ali_row["units"][0]["role"] == "responsible"
                && ali_row["units"][0]["is_primary"] == true
        });

    // Pagination: 10/20/50 like personnel/units.
    for index in 0..12 {
        let person = make_person(&format!("bulk{index}"), "user", Some(root.id)).await?;
        make_account(&person).await?;
    }
    let page_one = app.get("/admin/users?per_page=10").acting_as(&caller).await;
    assert_eq!(ids(&page_one).len(), 10);
    page_one
        .assert_inertia()
        .equals("users.total", 17)
        .equals("users.last_page", 2)
        .equals("filters.per_page", 10);
    let page_two = app.get("/admin/users?per_page=10&page=2").acting_as(&caller).await;
    assert_eq!(ids(&page_two).len(), 7);

    Ok(())
}

#[laravel::test]
async fn the_create_picker_only_offers_candidates_in_scope(app: Application) -> laravel::Result<()> {
    let root = make_unit("root-unit").await?;
    let outside_unit = make_unit("outside-unit").await?;
    let dual = dual_manager(&root).await?;

    let candidate = make_person("ali", "zarei", Some(root.id)).await?;
    let with_account = make_person("sara", "account", Some(root.id)).await?;
    make_account(&with_account).await?;
    // A soft-deleted account also blocks candidacy.
    let deleted_account = make_person("omar", "deleted", Some(root.id)).await?;
    let deleted = make_account(&deleted_account).await?;
    soft_delete(&deleted).await?;
    let _outside = make_person("mina", "outside", Some(outside_unit.id)).await?;
    let _no_unit = make_person("reza", "nounit", None).await?;

    let response = app.get("/admin/users/create").acting_as(&dual).await;
    response.assert_ok();
    assert!(
        !response.text().contains(&candidate.n_code),
        "full n_code leaked in the picker props"
    );
    response
        .assert_inertia()
        .satisfies("candidates.data", |rows: Vec<serde_json::Value>| {
            rows.len() == 1
                && rows[0]["person_id"] == candidate.id
                && rows[0]["n_code"] == national_code::mask_national_code(&candidate.n_code)
        });

    // Picker search narrows by name and by national code.
    let response = app
        .get("/admin/users/create?candidate_search=sara")
        .acting_as(&dual)
        .await;
    response
        .assert_inertia()
        .satisfies("candidates.data", |rows: Vec<serde_json::Value>| rows.is_empty());

    Ok(())
}

#[laravel::test]
async fn create_from_the_picker_audits_and_sets_must_change(app: Application) -> laravel::Result<()> {
    let root = make_unit("root-unit").await?;
    let child = make_unit_under("child-unit", root.id).await?;
    let dual = dual_manager(&root).await?;
    let person = make_person("ali", "zarei", Some(child.id)).await?;
    let expert = role_id("expert").await?;
    let organization = permission_id("organization").await?;

    let mut form = create_form(person.id, &[expert]);
    form.push(("direct_permission_ids[]".to_string(), organization.to_string()));
    form.push(("unit_ids[]".to_string(), root.id.to_string()));
    form.push(("unit_roles[]".to_string(), "staff".to_string()));
    form.push(("unit_ids[]".to_string(), child.id.to_string()));
    form.push(("unit_roles[]".to_string(), "responsible".to_string()));
    form.push(("primary_unit_id".to_string(), child.id.to_string()));

    app.post("/admin/users")
        .acting_as(&dual)
        .from("/admin/users/create")
        .form(form)
        .await
        .assert_redirect_to("/admin/users");

    let created = User::query()
        .filter(User::n_code.eq(person.n_code.clone()))
        .first()
        .await?
        .expect("the account was created");
    assert!(created.must_change_password);
    assert!(created.deleted_at.is_none());
    assert!(
        laravel::hash::check("initial-password", &created.password).await,
        "the hand-set initial password verifies"
    );
    assert_eq!(created.primary_unit().await?.map(|unit| unit.id), Some(child.id));

    let audits = audits_of_type("user.created").await?;
    assert_eq!(audits.len(), 1);
    assert_eq!(audits[0].user_id, Some(dual.id));
    assert_eq!(audits[0].subject_id, Some(created.id));
    let payload = format!("{:?}{:?}", audits[0].old_values, audits[0].new_values);
    assert!(!payload.contains("initial-password"), "password in audit: {payload}");
    assert!(!payload.contains(&person.n_code), "full n_code in audit: {payload}");
    assert!(audits[0].ip_address.is_some());

    Ok(())
}

#[laravel::test]
async fn create_refusals_mutate_nothing(app: Application) -> laravel::Result<()> {
    let root = make_unit("root-unit").await?;
    let outside_unit = make_unit("outside-unit").await?;
    let dual = dual_manager(&root).await?;
    let person = make_person("ali", "zarei", Some(root.id)).await?;
    let user_role = role_id("user").await?;

    // Wrong step-up: a form error on current_password, no account.
    let mut form = create_form(person.id, &[user_role]);
    set_field(&mut form, "current_password", "wrong-password");
    app.post("/admin/users")
        .acting_as(&dual)
        .from("/admin/users/create")
        .form(form)
        .await
        .assert_redirect_back_with_errors(&["current_password"]);

    // Empty step-up is the same refusal.
    let mut form = create_form(person.id, &[user_role]);
    set_field(&mut form, "current_password", "");
    app.post("/admin/users")
        .acting_as(&dual)
        .from("/admin/users/create")
        .form(form)
        .await
        .assert_redirect_back_with_errors(&["current_password"]);

    // Validation equivalent to the API: short password, no role.
    let mut form = create_form(person.id, &[user_role]);
    set_field(&mut form, "password", "short");
    app.post("/admin/users")
        .acting_as(&dual)
        .from("/admin/users/create")
        .form(form)
        .await
        .assert_redirect_back_with_errors(&["password"]);
    app.post("/admin/users")
        .acting_as(&dual)
        .from("/admin/users/create")
        .form(create_form(person.id, &[]))
        .await
        .assert_redirect_back_with_errors(&["role_ids"]);

    // A person outside the scope and a missing person are the
    // identical 404.
    let outside_person = make_person("mina", "outside", Some(outside_unit.id)).await?;
    app.post("/admin/users")
        .acting_as(&dual)
        .from("/admin/users/create")
        .form(create_form(outside_person.id, &[user_role]))
        .await
        .assert_not_found();
    app.post("/admin/users")
        .acting_as(&dual)
        .from("/admin/users/create")
        .form(create_form(999_999_999, &[user_role]))
        .await
        .assert_not_found();

    // The delegation ceiling: a dual-gate manager who does not
    // hold `create_ticket` cannot grant the `user` role, and a
    // non-admin can never grant `admin`.
    let limited = manager(&root, &["manage_users", "manage_roles"]).await?;
    app.post("/admin/users")
        .acting_as(&limited)
        .from("/admin/users/create")
        .form(create_form(person.id, &[user_role]))
        .await
        .assert_forbidden();
    let admin_role = role_id("admin").await?;
    app.post("/admin/users")
        .acting_as(&dual)
        .from("/admin/users/create")
        .form(create_form(person.id, &[admin_role]))
        .await
        .assert_forbidden();

    // An unknown role is a form error; an out-of-scope unit is
    // 403; an unknown unit is a form error.
    app.post("/admin/users")
        .acting_as(&dual)
        .from("/admin/users/create")
        .form(create_form(person.id, &[999_999_999]))
        .await
        .assert_redirect_back_with_errors(&["role_ids"]);
    let mut form = create_form(person.id, &[user_role]);
    form.push(("unit_ids[]".to_string(), outside_unit.id.to_string()));
    form.push(("unit_roles[]".to_string(), "staff".to_string()));
    app.post("/admin/users")
        .acting_as(&dual)
        .from("/admin/users/create")
        .form(form)
        .await
        .assert_forbidden();
    let mut form = create_form(person.id, &[user_role]);
    form.push(("unit_ids[]".to_string(), "999999999".to_string()));
    form.push(("unit_roles[]".to_string(), "staff".to_string()));
    app.post("/admin/users")
        .acting_as(&dual)
        .from("/admin/users/create")
        .form(form)
        .await
        .assert_redirect_back_with_errors(&["unit_ids"]);

    // Nothing above created an account or a SUCCESS audit row
    // (403 refusals write DENIED rows since Records + Audit
    // task 5 of 12; pinned in tests/audit_migration.rs).
    assert!(
        User::query()
            .filter(User::n_code.eq(person.n_code.clone()))
            .first()
            .await?
            .is_none()
    );
    assert!(audits_of_type("user.created").await?.is_empty());

    Ok(())
}

fn edit_form(role_ids: &[i64], permission_ids: &[i64], units: &[(i64, &str)]) -> Vec<(String, String)> {
    let mut form = Vec::new();
    for role_id in role_ids {
        form.push(("role_ids[]".to_string(), role_id.to_string()));
    }
    for permission_id in permission_ids {
        form.push(("direct_permission_ids[]".to_string(), permission_id.to_string()));
    }
    for (unit_id, role) in units {
        form.push(("unit_ids[]".to_string(), unit_id.to_string()));
        form.push(("unit_roles[]".to_string(), role.to_string()));
    }
    form
}

#[laravel::test]
async fn edit_diff_neutral_and_removal_step_up_rules(app: Application) -> laravel::Result<()> {
    let root = make_unit("root-unit").await?;
    let dual = dual_manager(&root).await?;
    let person = make_person("ali", "zarei", Some(root.id)).await?;
    let target = make_account(&person).await?;
    assign_role(&target, "expert").await?;
    grant(&target, &["organization"]).await?;
    attach_to(&target, root.id, "staff").await?;
    target.set_primary_unit(root.id).await?;
    api_tokens::issue(&target, "flutter", vec![]).await?;
    assert_eq!(token_count(target.id).await?, 1);

    let expert = role_id("expert").await?;
    let user_role = role_id("user").await?;
    let organization = permission_id("organization").await?;
    let edit_url = format!("/admin/users/{}/edit", target.id);
    let update_url = format!("/admin/users/{}", target.id);

    // The edit page carries the masked code only.
    let response = app.get(&edit_url).acting_as(&dual).await;
    response.assert_ok();
    assert!(
        !response.text().contains(&person.n_code),
        "full n_code leaked in the edit props"
    );
    response.assert_inertia().equals(
        "user.n_code",
        national_code::mask_national_code(&person.n_code).as_str(),
    );

    // Neutral edit (same sets, no step-up password): succeeds,
    // revokes nothing, writes no audit row.
    app.put(&update_url)
        .acting_as(&dual)
        .from(&edit_url)
        .form(edit_form(&[expert], &[organization], &[(root.id, "staff")]))
        .await
        .assert_redirect_to("/admin/users");
    assert_eq!(token_count(target.id).await?, 1, "neutral edit must not revoke");
    assert!(audits_of_type("user.roles_changed").await?.is_empty());

    // Removal only (drop the direct permission, no step-up):
    // an effective change, so tokens are revoked and audited.
    app.put(&update_url)
        .acting_as(&dual)
        .from(&edit_url)
        .form(edit_form(&[expert], &[], &[(root.id, "staff")]))
        .await
        .assert_redirect_to("/admin/users");
    assert_eq!(token_count(target.id).await?, 0, "effective edit revokes");
    assert_eq!(audits_of_type("user.permissions_changed").await?.len(), 1);

    // Adding privilege (a new role) with a wrong step-up
    // password: a form error and no mutation.
    api_tokens::issue(&target, "flutter", vec![]).await?;
    let mut form = edit_form(&[expert, user_role], &[], &[(root.id, "staff")]);
    form.push(("current_password".to_string(), "wrong-password".to_string()));
    app.put(&update_url)
        .acting_as(&dual)
        .from(&edit_url)
        .form(form)
        .await
        .assert_redirect_back_with_errors(&["current_password"]);
    assert_eq!(token_count(target.id).await?, 1);
    assert!(audits_of_type("user.roles_changed").await?.is_empty());

    // The same addition with the right step-up password works
    // and revokes.
    let mut form = edit_form(&[expert, user_role], &[], &[(root.id, "responsible")]);
    form.push(("current_password".to_string(), "password".to_string()));
    form.push(("primary_unit_id".to_string(), root.id.to_string()));
    app.put(&update_url)
        .acting_as(&dual)
        .from(&edit_url)
        .form(form)
        .await
        .assert_redirect_to("/admin/users");
    assert_eq!(token_count(target.id).await?, 0);
    assert_eq!(audits_of_type("user.roles_changed").await?.len(), 1);
    assert_eq!(audits_of_type("user.units_changed").await?.len(), 1);

    // At least one role, like the API.
    app.put(&update_url)
        .acting_as(&dual)
        .from(&edit_url)
        .form(edit_form(&[], &[], &[]))
        .await
        .assert_redirect_back_with_errors(&["role_ids"]);

    Ok(())
}

#[laravel::test]
async fn edit_scope_self_and_admin_reservation(app: Application) -> laravel::Result<()> {
    let root = make_unit("root-unit").await?;
    let outside_unit = make_unit("outside-unit").await?;
    let dual = dual_manager(&root).await?;

    // Out-of-scope, missing and non-numeric are the identical 404.
    let outside_person = make_person("mina", "outside", Some(outside_unit.id)).await?;
    let outside = make_account(&outside_person).await?;
    let expert = role_id("expert").await?;
    for path in [
        format!("/admin/users/{}/edit", outside.id),
        "/admin/users/999999999/edit".to_string(),
        "/admin/users/abc/edit".to_string(),
    ] {
        app.get(&path).acting_as(&dual).await.assert_not_found();
    }
    app.put(format!("/admin/users/{}", outside.id))
        .acting_as(&dual)
        .form(edit_form(&[expert], &[], &[]))
        .await
        .assert_not_found();

    // Self access-edit is forbidden, even for an admin.
    app.get(format!("/admin/users/{}/edit", dual.id))
        .acting_as(&dual)
        .await
        .assert_forbidden();
    // Step-up passes (the diff adds a role), then the service's
    // self-edit guard refuses 403 — the API order.
    let mut self_form = edit_form(&[expert], &[], &[(root.id, "staff")]);
    self_form.push(("current_password".to_string(), "password".to_string()));
    app.put(format!("/admin/users/{}", dual.id))
        .acting_as(&dual)
        .form(self_form)
        .await
        .assert_forbidden();

    // The sole active admin cannot be edited or deactivated by
    // a non-admin (admin reservation; a sequential last-admin
    // removal by a distinct admin actor is unreachable by
    // design — the actor is the surviving admin — and the
    // concurrent case is covered by the service tests).
    let admin_person = make_person("root", "admin", Some(root.id)).await?;
    let admin = make_account(&admin_person).await?;
    assign_role(&admin, "admin").await?;
    attach_to(&admin, root.id, "staff").await?;
    app.get(format!("/admin/users/{}/edit", admin.id))
        .acting_as(&dual)
        .await
        .assert_ok();
    let mut admin_form = edit_form(&[expert], &[], &[(root.id, "staff")]);
    admin_form.push(("current_password".to_string(), "password".to_string()));
    app.put(format!("/admin/users/{}", admin.id))
        .acting_as(&dual)
        .form(admin_form)
        .await
        .assert_forbidden();
    app.post(format!("/admin/users/{}/deactivate", admin.id))
        .acting_as(&dual)
        .form([("current_password", "password")])
        .await
        .assert_forbidden();
    let admin_after = User::query().find_or_fail(admin.id).await?;
    assert!(admin_after.deleted_at.is_none(), "the last admin survives");

    // Keeping a membership that fell outside the caller's scope
    // is refused 403, like the API; removing it is the way
    // through.
    let person = make_person("ali", "zarei", Some(root.id)).await?;
    let target = make_account(&person).await?;
    assign_role(&target, "expert").await?;
    attach_to(&target, outside_unit.id, "staff").await?;
    app.put(format!("/admin/users/{}", target.id))
        .acting_as(&dual)
        .form(edit_form(&[expert], &[], &[(outside_unit.id, "staff")]))
        .await
        .assert_forbidden();
    app.put(format!("/admin/users/{}", target.id))
        .acting_as(&dual)
        .form(edit_form(&[expert], &[], &[]))
        .await
        .assert_redirect_to("/admin/users");

    Ok(())
}

#[laravel::test]
async fn reset_deactivate_restore_lifecycle(app: Application) -> laravel::Result<()> {
    let root = make_unit("root-unit").await?;
    let outside_unit = make_unit("outside-unit").await?;
    // Lifecycle needs only `manage_users`, not the dual gate.
    let caller = manager(&root, &["manage_users"]).await?;
    let person = make_person("ali", "zarei", Some(root.id)).await?;
    let target = make_account(&person).await?;
    assign_role(&target, "expert").await?;
    attach_to(&target, root.id, "staff").await?;
    api_tokens::issue(&target, "flutter", vec![]).await?;

    // Reset with a wrong step-up password: form error, nothing
    // changes, the token survives.
    app.post(format!("/admin/users/{}/reset-password", target.id))
        .acting_as(&caller)
        .from("/admin/users")
        .form([("password", "brand-new-password"), ("current_password", "wrong")])
        .await
        .assert_redirect_back_with_errors(&["current_password"]);
    assert_eq!(token_count(target.id).await?, 1);

    // Reset with the right step-up: must-change set, tokens
    // revoked, one audit row without password material.
    app.post(format!("/admin/users/{}/reset-password", target.id))
        .acting_as(&caller)
        .from("/admin/users")
        .form([("password", "brand-new-password"), ("current_password", "password")])
        .await
        .assert_redirect_to("/admin/users");
    let after_reset = User::query().find_or_fail(target.id).await?;
    assert!(after_reset.must_change_password);
    assert!(laravel::hash::check("brand-new-password", &after_reset.password).await);
    assert_eq!(token_count(target.id).await?, 0);
    let audits = audits_of_type("user.password_reset").await?;
    assert_eq!(audits.len(), 1);
    assert_eq!(audits[0].user_id, Some(caller.id));
    assert_eq!(audits[0].subject_id, Some(target.id));

    // A short new password is a form error.
    app.post(format!("/admin/users/{}/reset-password", target.id))
        .acting_as(&caller)
        .from("/admin/users")
        .form([("password", "short"), ("current_password", "password")])
        .await
        .assert_redirect_back_with_errors(&["password"]);

    // Deactivate: wrong step-up refuses; the right one
    // soft-deletes and revokes.
    api_tokens::issue(&target, "flutter", vec![]).await?;
    app.post(format!("/admin/users/{}/deactivate", target.id))
        .acting_as(&caller)
        .from("/admin/users")
        .form([("current_password", "wrong")])
        .await
        .assert_redirect_back_with_errors(&["current_password"]);
    app.post(format!("/admin/users/{}/deactivate", target.id))
        .acting_as(&caller)
        .from("/admin/users")
        .form([("current_password", "password")])
        .await
        .assert_redirect_to("/admin/users");
    let after_deactivate = User::query().find_or_fail(target.id).await?;
    assert!(after_deactivate.deleted_at.is_some());
    assert_eq!(token_count(target.id).await?, 0);
    assert_eq!(audits_of_type("user.deactivated").await?.len(), 1);

    // An already deactivated target is the identical 404 for
    // reset and deactivate.
    app.post(format!("/admin/users/{}/deactivate", target.id))
        .acting_as(&caller)
        .form([("current_password", "password")])
        .await
        .assert_not_found();
    app.post(format!("/admin/users/{}/reset-password", target.id))
        .acting_as(&caller)
        .form([("password", "brand-new-password"), ("current_password", "password")])
        .await
        .assert_not_found();

    // Restore needs no step-up and never revives old tokens.
    app.post(format!("/admin/users/{}/restore", target.id))
        .acting_as(&caller)
        .await
        .assert_redirect_to("/admin/users");
    let after_restore = User::query().find_or_fail(target.id).await?;
    assert!(after_restore.deleted_at.is_none());
    assert_eq!(token_count(target.id).await?, 0, "restore revives no token");
    assert_eq!(audits_of_type("user.restored").await?.len(), 1);

    // Restoring an already active user is a no-op success with
    // no second audit row.
    app.post(format!("/admin/users/{}/restore", target.id))
        .acting_as(&caller)
        .await
        .assert_redirect_to("/admin/users");
    assert_eq!(audits_of_type("user.restored").await?.len(), 1);

    // Out-of-scope and missing targets are the identical 404 on
    // every lifecycle route (step-up verified first, like the
    // API).
    let outside_person = make_person("mina", "outside", Some(outside_unit.id)).await?;
    let outside = make_account(&outside_person).await?;
    soft_delete(&outside).await?;
    for id in [outside.id, 999_999_999] {
        app.post(format!("/admin/users/{id}/reset-password"))
            .acting_as(&caller)
            .form([("password", "brand-new-password"), ("current_password", "password")])
            .await
            .assert_not_found();
        app.post(format!("/admin/users/{id}/deactivate"))
            .acting_as(&caller)
            .form([("current_password", "password")])
            .await
            .assert_not_found();
        app.post(format!("/admin/users/{id}/restore"))
            .acting_as(&caller)
            .await
            .assert_not_found();
    }

    // Self-deactivation is refused.
    app.post(format!("/admin/users/{}/deactivate", caller.id))
        .acting_as(&caller)
        .form([("current_password", "password")])
        .await
        .assert_forbidden();

    Ok(())
}
