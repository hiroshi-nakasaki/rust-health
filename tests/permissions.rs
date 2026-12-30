//! Roles and permissions (spatie/laravel-permission-rust), mapped from
//! h-dashboard's PHP seeders: the 18 PHP permissions plus the three
//! Records + Audit permissions (21 total, admin only), the 4 roles,
//! fail-closed
//! checks, and the `/admin` route guarded by `manage_users` (it redirects
//! to the user list since user/role management task 10 of 12; the pages
//! themselves are covered in `tests/admin_users.rs`).

use app::models::{Person, User, UserPolicy};
use app::seeders;
use app::support::authorization;
use laravel::db::col;
use laravel::model::create;
use laravel::testing::TestResponse;
use laravel::testing::prelude::*;
use spatie_permission::PermissionRegistrar;

// The seeded test user, mirroring database/seeders/mod.rs: the person row
// must exist first because users.n_code references persons.n_code.
async fn seed_user() -> laravel::Result<User> {
    let person = create!(Person::factory() {
        n_code: "0012345679",
        f_name: "کاربر",
        l_name: "تستی",
    })
    .await?;

    create!(User::factory() {
        n_code: person.n_code,
        password: "password",
    })
    .await
}

async fn login(app: &Application) -> laravel::Result<TestResponse> {
    Ok(app
        .post("/login")
        .form([("n_code", "0012345679"), ("password", "password")])
        .await)
}

async fn permission_names(role: &str) -> laravel::Result<Vec<String>> {
    let registrar = laravel::resolve::<PermissionRegistrar>().await?;
    let role = registrar.find_role(role, "web", None).await?;
    let mut names: Vec<String> = registrar
        .role(&role)
        .await?
        .permissions()
        .await?
        .into_iter()
        .map(|permission| permission.name)
        .collect();
    names.sort();
    Ok(names)
}

#[laravel::test]
async fn seeder_maps_all_php_permissions_and_roles(_app: Application) -> laravel::Result<()> {
    // seed_once in testing.rs already ran the seeder; this call proves a
    // second run converges instead of duplicating.
    seeders::permissions().await?;

    let permissions = spatie_permission::Permission::query().get().await?;
    assert_eq!(permissions.len(), 21);
    assert!(permissions.iter().all(|p| p.guard_name == "web"));

    let roles = spatie_permission::Role::query().get().await?;
    assert_eq!(roles.len(), 4);
    assert!(roles.iter().all(|r| r.guard_name == "web"));

    // Labels are PHP display metadata, stored in the nullable `label`
    // column the migration adds for a shared database.
    let label: Option<String> = laravel::db::table("permissions")
        .filter(col("name").eq("manage_users"))
        .value("label")
        .await?;
    assert_eq!(label.as_deref(), Some("مدیریت کاربران"));
    let label: Option<String> = laravel::db::table("roles")
        .filter(col("name").eq("admin"))
        .value("label")
        .await?;
    assert_eq!(label.as_deref(), Some("مدیر کل"));

    // The exact PHP role -> permission mapping (RoleSeeder).
    let mut expected_admin: Vec<String> = seeders::PERMISSIONS.iter().map(|(name, _)| name.to_string()).collect();
    expected_admin.sort();
    assert_eq!(permission_names("admin").await?, expected_admin);
    // Records + Audit (task 1 of 12): the three new permissions
    // are seeded to admin only — no other role carries them.
    for role in ["unit_manager", "expert", "user"] {
        let names = permission_names(role).await?;
        for permission in ["view_audit", "manage_records", "transfer_record_ownership"] {
            assert!(
                !names.iter().any(|name| name == permission),
                "{role} has no {permission}"
            );
        }
    }
    assert_eq!(
        permission_names("unit_manager").await?,
        [
            "create_ticket",
            "manage_personnel",
            "manage_unit_tickets",
            "organization",
            "view_assigned_tickets"
        ]
    );
    assert_eq!(
        permission_names("expert").await?,
        ["create_ticket", "view_assigned_tickets"]
    );
    assert_eq!(permission_names("user").await?, ["create_ticket"]);

    Ok(())
}

#[laravel::test]
async fn seeder_is_idempotent(_app: Application) -> laravel::Result<()> {
    seeders::permissions().await?;
    seeders::permissions().await?;

    let permissions = spatie_permission::Permission::query().get().await?;
    let roles = spatie_permission::Role::query().get().await?;
    assert_eq!(permissions.len(), 21);
    assert_eq!(roles.len(), 4);
    assert_eq!(permission_names("admin").await?.len(), 21);

    Ok(())
}

#[laravel::test]
async fn role_assignment_grants_permissions_with_php_morph(_app: Application) -> laravel::Result<()> {
    let user = seed_user().await?;
    let registrar = laravel::resolve::<PermissionRegistrar>().await?;

    let subject = registrar.for_model(&user)?;
    assert!(!subject.has_permission_to("manage_users").await?);
    assert!(!subject.has_role("admin").await?);

    let admin = registrar.find_role("admin", "web", None).await?;
    subject.assign_role(&admin).await?;

    assert!(subject.has_role("admin").await?);
    assert!(subject.has_permission_to("manage_users").await?);
    assert!(subject.has_permission_to("manage_roles").await?);
    assert_eq!(subject.get_role_names().await?, ["admin"]);

    // The pivot row stores PHP's model class name, so the PHP app reads
    // this grant as its own.
    let rows = laravel::db::table("model_has_roles")
        .filter(col("model_type").eq("App\\Models\\User") & col("model_id").eq(user.id))
        .count()
        .await?;
    assert_eq!(rows, 1);

    subject.remove_role(&admin).await?;
    assert!(!subject.has_permission_to("manage_users").await?);

    Ok(())
}

#[laravel::test]
async fn unknown_permissions_deny_instead_of_erroring(_app: Application) -> laravel::Result<()> {
    let user = seed_user().await?;
    let registrar = laravel::resolve::<PermissionRegistrar>().await?;
    let subject = registrar.for_model(&user)?;

    // Fail-closed: an unknown name is a denial, not an error, so a typo
    // or a removed permission can never open a route.
    assert!(!subject.check_permission_to("does_not_exist").await?);
    assert!(!authorization::has_permission(&user, "does_not_exist").await?);
    assert!(!authorization::has_role(&user, "does_not_exist").await?);

    // The strict check still surfaces the missing-permission error for
    // callers that need to distinguish it from a plain denial.
    assert!(subject.has_permission_to("does_not_exist").await.is_err());

    // The subject is built from the logged-in user model, never from a
    // caller-supplied id.
    let built = authorization::subject_for(&user);
    assert_eq!(built.model_type, authorization::USER_MORPH);
    assert_eq!(built.id, user.id.to_string());
    assert_eq!(built.guard, authorization::GUARD);

    Ok(())
}

#[laravel::test]
async fn users_without_roles_have_no_permissions(_app: Application) -> laravel::Result<()> {
    let user = seed_user().await?;
    let registrar = laravel::resolve::<PermissionRegistrar>().await?;
    let subject = registrar.for_model(&user)?;

    assert!(!subject.has_permission_to("manage_users").await?);
    assert!(!subject.has_permission_to("create_ticket").await?);
    assert!(subject.get_role_names().await?.is_empty());
    assert!(subject.get_all_permissions().await?.is_empty());

    Ok(())
}

#[laravel::test]
async fn user_policy_checks_manage_users_and_manage_roles(_app: Application) -> laravel::Result<()> {
    let user = seed_user().await?;
    let registrar = laravel::resolve::<PermissionRegistrar>().await?;

    assert!(!user.can(UserPolicy::manage_users, ()).await?);
    assert!(!user.can(UserPolicy::manage_roles, ()).await?);

    let admin = registrar.find_role("admin", "web", None).await?;
    registrar.for_model(&user)?.assign_role(&admin).await?;

    assert!(user.can(UserPolicy::manage_users, ()).await?);
    assert!(user.can(UserPolicy::manage_roles, ()).await?);

    Ok(())
}

#[laravel::test]
async fn guests_are_redirected_from_admin(app: Application) {
    app.get("/admin").await.assert_redirect_to("/login");
}

#[laravel::test]
async fn users_without_manage_users_get_403_on_admin(app: Application) -> laravel::Result<()> {
    seed_user().await?;
    let response = login(&app).await?;
    response.assert_redirect_to("/");

    app.get("/admin").with_cookies_from(&response).await.assert_forbidden();

    Ok(())
}

#[laravel::test]
async fn admins_reach_admin(app: Application) -> laravel::Result<()> {
    let user = seed_user().await?;
    let registrar = laravel::resolve::<PermissionRegistrar>().await?;
    let admin = registrar.find_role("admin", "web", None).await?;
    registrar.for_model(&user)?.assign_role(&admin).await?;

    let response = login(&app).await?;
    response.assert_redirect_to("/");

    app.get("/admin")
        .with_cookies_from(&response)
        .await
        .assert_redirect_to("/admin/users");

    Ok(())
}

#[laravel::test]
async fn direct_permission_grants_work_without_a_role(_app: Application) -> laravel::Result<()> {
    let user = seed_user().await?;
    let registrar = laravel::resolve::<PermissionRegistrar>().await?;
    let subject = registrar.for_model(&user)?;

    subject.give_permission_to("create_ticket").await?;
    assert!(subject.has_permission_to("create_ticket").await?);
    assert!(subject.has_direct_permission("create_ticket").await?);
    assert!(!subject.has_permission_to("manage_users").await?);

    // Direct grants are stored with the same PHP morph name.
    let rows = laravel::db::table("model_has_permissions")
        .filter(col("model_type").eq("App\\Models\\User") & col("model_id").eq(user.id))
        .count()
        .await?;
    assert_eq!(rows, 1);

    Ok(())
}
