use app::models::{Person, PersonPolicy, User};
use app::support::national_code;
use laravel::db::{self, col, values};
use laravel::model::create;
use laravel::testing::TestResponse;
use laravel::testing::prelude::*;
use laravel::time::civil::Date;
use spatie_permission::PermissionRegistrar;

// Personnel section, step 3 of 10: the expanded `Person` model — new
// fields, the four reference relationships, the `user` has-one, and
// the factory. Feature tests for the personnel pages live here too
// (step 9 of the plan).

#[laravel::test]
async fn factory_sets_new_fields_and_valid_national_code(_app: Application) -> laravel::Result<()> {
    let person = Person::factory().create().await?;

    assert!(national_code::is_valid_national_code(&person.n_code));
    assert_eq!(person.n_code.len(), 10);
    assert!(person.t_id.is_some());
    assert!(person.e_id.is_some());
    assert!(person.s_id.is_some());
    assert!(person.r_id.is_some());
    assert!(
        person
            .phone
            .as_deref()
            .is_some_and(|phone| phone.starts_with("09") && phone.len() == 11)
    );
    assert!(person.birth_date.is_some());
    assert!(person.hire_date.is_some());
    assert_eq!(person.status, "active");

    Ok(())
}

#[laravel::test]
async fn reference_relationships_load(_app: Application) -> laravel::Result<()> {
    let person = Person::factory().create().await?;

    let loaded = Person::query()
        .with((Person::tahsil, Person::estekhdam, Person::semat, Person::radif))
        .find_or_fail(person.id)
        .await?;

    assert_eq!(loaded.tahsil.as_ref().map(|tahsil| tahsil.id), person.t_id);
    assert_eq!(loaded.estekhdam.as_ref().map(|estekhdam| estekhdam.id), person.e_id);
    assert_eq!(loaded.semat.as_ref().map(|semat| semat.id), person.s_id);
    assert_eq!(loaded.radif.as_ref().map(|radif| radif.id), person.r_id);
    assert!(!loaded.tahsil.as_ref().unwrap().name.is_empty());
    assert!(!loaded.estekhdam.as_ref().unwrap().name.is_empty());
    assert!(!loaded.semat.as_ref().unwrap().name.is_empty());
    assert!(!loaded.radif.as_ref().unwrap().name.is_empty());

    Ok(())
}

#[laravel::test]
async fn user_relation_is_empty_without_account_and_loads_with_one(_app: Application) -> laravel::Result<()> {
    let person = Person::factory().create().await?;

    let without_user = Person::query().with(Person::user).find_or_fail(person.id).await?;
    assert!(without_user.user.is_none());

    create!(User::factory() {
        n_code: person.n_code.clone(),
        password: "password",
    })
    .await?;

    let with_user = Person::query().with(Person::user).find_or_fail(person.id).await?;
    assert_eq!(
        with_user.user.as_ref().map(|user| user.n_code.as_str()),
        Some(person.n_code.as_str())
    );

    Ok(())
}

#[laravel::test]
async fn status_defaults_to_active_and_references_may_be_null(_app: Application) -> laravel::Result<()> {
    let birth: Date = "1990-05-17".parse().unwrap();
    let hire: Date = "2020-01-15".parse().unwrap();

    // Nullable columns and the `#[default]` status may be omitted in
    // `create!`; the database supplies NULLs and `active`.
    let person = create!(Person {
        n_code: "0012345679",
        f_name: "کاربر",
        l_name: "تستی",
        birth_date: birth,
        hire_date: hire,
    })
    .await?;

    assert_eq!(person.status, "active");
    assert_eq!(person.t_id, None);
    assert_eq!(person.e_id, None);
    assert_eq!(person.s_id, None);
    assert_eq!(person.r_id, None);
    assert_eq!(person.phone, None);
    assert_eq!(person.birth_date, Some(birth));
    assert_eq!(person.hire_date, Some(hire));

    Ok(())
}

#[laravel::test]
async fn soft_deleted_user_needs_an_explicit_deleted_at_check(_app: Application) -> laravel::Result<()> {
    let person = Person::factory().create().await?;
    let user = create!(User::factory() {
        n_code: person.n_code.clone(),
        password: "password",
    })
    .await?;

    db::table("users")
        .filter(col("id").eq(user.id))
        .update(values! { deleted_at: laravel::now() })
        .await?;

    // laravel-rust 0.1.4 has no automatic soft-delete filtering, so the
    // plain relation still returns the deleted account — callers asking
    // "does this person have an account" must filter explicitly.
    let loaded = Person::query().with(Person::user).find_or_fail(person.id).await?;
    assert!(loaded.user.is_some());

    let active = User::query()
        .filter(User::n_code.eq(person.n_code.clone()))
        .filter(User::deleted_at.is_null())
        .first()
        .await?;
    assert!(active.is_none());

    Ok(())
}

// Step 4 of 10: `PersonPolicy` + personnel routes. The seeded test user,
// mirroring database/seeders/mod.rs: the person row must exist first
// because users.n_code references persons.n_code.
async fn seed_user() -> laravel::Result<User> {
    let person = create!(Person::factory() {
        n_code: "0012345679",
        f_name: "کاربر",
        l_name: "تستی",
    })
    .await?;

    create!(User::factory() {
        n_code: person.n_code,
        password: "password"
    })
    .await
}

async fn login(app: &Application) -> laravel::Result<TestResponse> {
    Ok(app
        .post("/login")
        .form([("n_code", "0012345679"), ("password", "password")])
        .await)
}

async fn grant(user: &User, permission: &str) -> laravel::Result<()> {
    let registrar = laravel::resolve::<PermissionRegistrar>().await?;
    registrar.for_model(user)?.give_permission_to(permission).await?;
    Ok(())
}

async fn assign_role(user: &User, role: &str) -> laravel::Result<()> {
    let registrar = laravel::resolve::<PermissionRegistrar>().await?;
    let role = registrar.find_role(role, "web", None).await?;
    registrar.for_model(user)?.assign_role(&role).await?;
    Ok(())
}

#[laravel::test]
async fn person_policy_read_needs_kargozini_or_manage_personnel(_app: Application) -> laravel::Result<()> {
    let user = seed_user().await?;

    assert!(!user.can(PersonPolicy::view_personnel, ()).await?);
    assert!(!user.can(PersonPolicy::manage_personnel, ()).await?);

    grant(&user, "kargozini").await?;
    assert!(user.can(PersonPolicy::view_personnel, ()).await?);
    assert!(!user.can(PersonPolicy::manage_personnel, ()).await?);

    Ok(())
}

#[laravel::test]
async fn person_policy_write_needs_manage_personnel(_app: Application) -> laravel::Result<()> {
    let user = seed_user().await?;

    grant(&user, "manage_personnel").await?;
    assert!(user.can(PersonPolicy::view_personnel, ()).await?);
    assert!(user.can(PersonPolicy::manage_personnel, ()).await?);

    Ok(())
}

#[laravel::test]
async fn person_policy_unit_manager_can_read_and_write(_app: Application) -> laravel::Result<()> {
    // `unit_manager` holds `manage_personnel` but not `kargozini`
    // (see the permissions seeder), so both abilities come from the
    // one grant.
    let user = seed_user().await?;
    assign_role(&user, "unit_manager").await?;

    assert!(user.can(PersonPolicy::view_personnel, ()).await?);
    assert!(user.can(PersonPolicy::manage_personnel, ()).await?);

    Ok(())
}

// Like h-dashboard, where the personnel routes live inside the `auth`
// group, a guest hitting any of them is sent to the login page.
#[laravel::test]
async fn guests_are_redirected_from_personnel_routes(app: Application) {
    app.get("/kargozini/persons").await.assert_redirect_to("/login");
    app.get("/kargozini/persons/create").await.assert_redirect_to("/login");
    app.get("/kargozini/persons/1/edit").await.assert_redirect_to("/login");
    app.post("/kargozini/persons").await.assert_redirect_to("/login");
    app.put("/kargozini/persons/1").await.assert_redirect_to("/login");
    app.delete("/kargozini/persons/1").await.assert_redirect_to("/login");
}

#[laravel::test]
async fn users_without_personnel_permissions_get_403(app: Application) -> laravel::Result<()> {
    seed_user().await?;
    let response = login(&app).await?;
    response.assert_redirect_to("/");

    app.get("/kargozini/persons")
        .with_cookies_from(&response)
        .await
        .assert_forbidden();
    app.post("/kargozini/persons")
        .with_cookies_from(&response)
        .await
        .assert_forbidden();

    Ok(())
}

#[laravel::test]
async fn kargozini_users_can_read_but_not_write(app: Application) -> laravel::Result<()> {
    let user = seed_user().await?;
    grant(&user, "kargozini").await?;
    let response = login(&app).await?;
    response.assert_redirect_to("/");

    app.get("/kargozini/persons")
        .with_cookies_from(&response)
        .await
        .assert_ok();
    app.get("/kargozini/persons/create")
        .with_cookies_from(&response)
        .await
        .assert_ok();
    app.get("/kargozini/persons/1/edit")
        .with_cookies_from(&response)
        .await
        .assert_ok();
    app.post("/kargozini/persons")
        .with_cookies_from(&response)
        .await
        .assert_forbidden();
    app.put("/kargozini/persons/1")
        .with_cookies_from(&response)
        .await
        .assert_forbidden();
    app.delete("/kargozini/persons/1")
        .with_cookies_from(&response)
        .await
        .assert_forbidden();

    Ok(())
}

#[laravel::test]
async fn unit_managers_reach_all_personnel_routes(app: Application) -> laravel::Result<()> {
    let user = seed_user().await?;
    assign_role(&user, "unit_manager").await?;
    let response = login(&app).await?;
    response.assert_redirect_to("/");

    // The handlers are stubs in this step, so reaching them is a 200
    // with the placeholder body — the real pages land in steps 5–7.
    app.get("/kargozini/persons")
        .with_cookies_from(&response)
        .await
        .assert_ok();
    app.get("/kargozini/persons/create")
        .with_cookies_from(&response)
        .await
        .assert_ok();
    app.get("/kargozini/persons/1/edit")
        .with_cookies_from(&response)
        .await
        .assert_ok();
    app.post("/kargozini/persons")
        .with_cookies_from(&response)
        .await
        .assert_ok();
    app.put("/kargozini/persons/1")
        .with_cookies_from(&response)
        .await
        .assert_ok();
    app.delete("/kargozini/persons/1")
        .with_cookies_from(&response)
        .await
        .assert_ok();

    Ok(())
}
