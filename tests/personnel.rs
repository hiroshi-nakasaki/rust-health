use app::models::{Estekhdam, Person, PersonPolicy, Radif, Semat, Tahsil, Unit, UnitType, User, UserUnit};
use app::seeders;
use app::support::national_code;
use laravel::db::{self, col, values};
use laravel::model::{create, joined};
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

/// Attach the user to a unit (role `staff`), so the unit — and its
/// active descendants — are inside the user's accessible set
/// (units section, step 8). The scope service reads memberships
/// only, so a test that needs a user to see or act on a unit must
/// attach them.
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

/// Attach the user to the unit of the given person, if the person
/// has one — the `Person` factory gives every factory person a
/// unit, while `create_person` leaves `u_id` NULL.
async fn attach_to_persons_unit(user: &User, person_id: i64) -> laravel::Result<()> {
    let person = Person::query().find_or_fail(person_id).await?;
    if let Some(unit_id) = person.u_id {
        attach_to(user, unit_id).await?;
    }
    Ok(())
}

/// Give an existing person a unit (direct row update — the tests
/// build persons with `create_person`, which leaves `u_id` NULL,
/// while the list only shows persons whose unit is in scope).
async fn set_person_unit(person_id: i64, unit_id: i64) -> laravel::Result<()> {
    db::table("persons")
        .filter(col("id").eq(person_id))
        .update(values! { u_id: unit_id })
        .await?;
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

    // The seeded test user's person — its id is not hardcoded, because
    // transaction rollbacks do not reset the sequence.
    let person = Person::query()
        .filter(Person::n_code.eq("0012345679"))
        .first()
        .await?
        .expect("the seeded test user has a person row");
    // Step 8: the edit form only loads for a person whose unit is
    // inside the caller's accessible set.
    attach_to_persons_unit(&user, person.id).await?;

    app.get("/kargozini/persons")
        .with_cookies_from(&response)
        .await
        .assert_ok();
    app.get("/kargozini/persons/create")
        .with_cookies_from(&response)
        .await
        .assert_ok();
    app.get(format!("/kargozini/persons/{}/edit", person.id))
        .with_cookies_from(&response)
        .await
        .assert_ok();
    app.post("/kargozini/persons")
        .with_cookies_from(&response)
        .await
        .assert_forbidden();
    app.put(format!("/kargozini/persons/{}", person.id))
        .with_cookies_from(&response)
        .await
        .assert_forbidden();
    app.delete(format!("/kargozini/persons/{}", person.id))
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

    // The handlers are real now (steps 5–6), so the write routes
    // redirect to the list on a valid form instead of returning the
    // old stub bodies.
    let (tahsil, estekhdam, semat, radif) = create_reference_rows().await?;
    let person = create_person(
        &national_code::with_check_digit(123_456_789),
        "سارا",
        "احمدی",
        Some(tahsil.id),
        Some(estekhdam.id),
        Some(semat.id),
        Some(radif.id),
    )
    .await?;

    app.get("/kargozini/persons")
        .with_cookies_from(&response)
        .await
        .assert_ok();
    app.get("/kargozini/persons/create")
        .with_cookies_from(&response)
        .await
        .assert_ok()
        .assert_inertia()
        .component("personnel/Create");
    app.get(format!("/kargozini/persons/{}/edit", person.id))
        .with_cookies_from(&response)
        .await
        .assert_ok()
        .assert_inertia()
        .component("personnel/Edit");
    app.post("/kargozini/persons")
        .with_cookies_from(&response)
        .form(person_form(
            &national_code::with_check_digit(234_567_890),
            tahsil.id,
            estekhdam.id,
            semat.id,
            radif.id,
        ))
        .await
        .assert_redirect_to("/kargozini/persons");
    app.put(format!("/kargozini/persons/{}", person.id))
        .with_cookies_from(&response)
        .form(person_form(&person.n_code, tahsil.id, estekhdam.id, semat.id, radif.id))
        .await
        .assert_redirect_to("/kargozini/persons");

    Ok(())
}

// Step 6 of 10: validation + create/edit form — rules equivalent to
// `PersonRules::webRules` in h-dashboard, handlers `store`/`update`,
// and the `personnel/Create` + `personnel/Edit` pages.

/// A signed-in user who can write personnel (`manage_personnel`).
async fn write_user() -> laravel::Result<User> {
    let user = seed_user().await?;
    grant(&user, "manage_personnel").await?;
    Ok(user)
}

/// A valid create/edit form body for the given national code and
/// reference rows. Field values are owned strings so numeric IDs can
/// be passed through the form helper.
fn person_form(n_code: &str, tahsil_id: i64, estekhdam_id: i64, semat_id: i64, radif_id: i64) -> Vec<(String, String)> {
    vec![
        ("n_code".to_string(), n_code.to_string()),
        ("f_name".to_string(), "سارا".to_string()),
        ("l_name".to_string(), "احمدی".to_string()),
        ("t_id".to_string(), tahsil_id.to_string()),
        ("e_id".to_string(), estekhdam_id.to_string()),
        ("s_id".to_string(), semat_id.to_string()),
        ("r_id".to_string(), radif_id.to_string()),
        ("phone".to_string(), "09123456789".to_string()),
        ("birth_date".to_string(), "1990-05-17".to_string()),
        ("hire_date".to_string(), "2020-01-15".to_string()),
        ("status".to_string(), "active".to_string()),
    ]
}

/// Replace one field of a form body, for the invalid-input cases.
fn set_field(form: &mut [(String, String)], field: &str, value: &str) {
    form.iter_mut()
        .find(|(key, _)| key == field)
        .expect("the form has the field")
        .1 = value.to_string();
}

#[laravel::test]
async fn create_page_renders_the_form(app: Application) -> laravel::Result<()> {
    let user = write_user().await?;
    create_reference_rows().await?;

    // The factory also creates a reference row for the seeded test
    // user's person, so the list is not in a fixed order — check the
    // created name is among the options instead of assuming it is first.
    app.get("/kargozini/persons/create")
        .acting_as(&user)
        .await
        .assert_ok()
        .assert_inertia()
        .component("personnel/Create")
        .has("tahsils")
        .has("estekhdams")
        .has("semats")
        .has("radifs")
        .satisfies("tahsils", |tahsils: Vec<serde_json::Value>| {
            tahsils
                .iter()
                .any(|row| row.get("name").and_then(serde_json::Value::as_str) == Some("کارشناسی"))
        });

    Ok(())
}

#[laravel::test]
async fn edit_page_renders_the_form_with_the_person(app: Application) -> laravel::Result<()> {
    let user = write_user().await?;
    let (tahsil, estekhdam, semat, radif) = create_reference_rows().await?;
    let code = national_code::with_check_digit(123_456_789);
    let person = create_person(
        &code,
        "سارا",
        "احمدی",
        Some(tahsil.id),
        Some(estekhdam.id),
        Some(semat.id),
        Some(radif.id),
    )
    .await?;

    app.get(format!("/kargozini/persons/{}/edit", person.id))
        .acting_as(&user)
        .await
        .assert_ok()
        .assert_inertia()
        .component("personnel/Edit")
        .equals("person.n_code", code.as_str())
        .equals("person.f_name", "سارا")
        .has("tahsils");

    Ok(())
}

#[laravel::test]
async fn store_creates_a_person_and_redirects_to_the_list(app: Application) -> laravel::Result<()> {
    let user = write_user().await?;
    let (tahsil, estekhdam, semat, radif) = create_reference_rows().await?;
    let code = national_code::with_check_digit(123_456_789);

    app.post("/kargozini/persons")
        .acting_as(&user)
        .form(person_form(&code, tahsil.id, estekhdam.id, semat.id, radif.id))
        .await
        .assert_redirect_to("/kargozini/persons");

    let person = Person::query()
        .filter(Person::n_code.eq(code))
        .first()
        .await?
        .expect("the person was stored");
    assert_eq!(person.f_name, "سارا");
    assert_eq!(person.l_name, "احمدی");
    assert_eq!(person.t_id, Some(tahsil.id));
    assert_eq!(person.e_id, Some(estekhdam.id));
    assert_eq!(person.s_id, Some(semat.id));
    assert_eq!(person.r_id, Some(radif.id));
    assert_eq!(person.phone.as_deref(), Some("09123456789"));
    assert_eq!(person.birth_date, Some("1990-05-17".parse::<Date>().unwrap()));
    assert_eq!(person.hire_date, Some("2020-01-15".parse::<Date>().unwrap()));
    assert_eq!(person.status, "active");

    Ok(())
}

#[laravel::test]
async fn store_rejects_an_invalid_national_code(app: Application) -> laravel::Result<()> {
    let user = write_user().await?;
    let (tahsil, estekhdam, semat, radif) = create_reference_rows().await?;
    let code = national_code::with_check_digit(123_456_789);
    create_person(
        &code,
        "سارا",
        "احمدی",
        Some(tahsil.id),
        Some(estekhdam.id),
        Some(semat.id),
        Some(radif.id),
    )
    .await?;

    // Too short, and a wrong check digit — both fail the national-code
    // rule (exactly 10 digits, valid check digit).
    for bad_code in ["123", "0012345678"] {
        app.post("/kargozini/persons")
            .acting_as(&user)
            .from("/kargozini/persons/create")
            .form(person_form(bad_code, tahsil.id, estekhdam.id, semat.id, radif.id))
            .await
            .assert_redirect_back_with_errors(&["n_code"]);
    }

    // A code that is already registered — including the same digits
    // typed in Persian, which normalize to the same ASCII code.
    for duplicate in [code.as_str(), "۱۲۳۴۵۶۷۸۹۱"] {
        app.post("/kargozini/persons")
            .acting_as(&user)
            .from("/kargozini/persons/create")
            .form(person_form(duplicate, tahsil.id, estekhdam.id, semat.id, radif.id))
            .await
            .assert_redirect_back_with_errors(&["n_code"]);
    }

    Ok(())
}

#[laravel::test]
async fn store_rejects_missing_fields_bad_references_and_bad_values(app: Application) -> laravel::Result<()> {
    let user = write_user().await?;
    let (tahsil, estekhdam, semat, radif) = create_reference_rows().await?;
    let code = national_code::with_check_digit(123_456_789);

    // A missing required name.
    let mut form = person_form(&code, tahsil.id, estekhdam.id, semat.id, radif.id);
    form.retain(|(key, _)| key != "f_name");
    app.post("/kargozini/persons")
        .acting_as(&user)
        .from("/kargozini/persons/create")
        .form(form)
        .await
        .assert_redirect_back_with_errors(&["f_name"]);

    // A reference ID that does not exist.
    let mut form = person_form(&code, tahsil.id, estekhdam.id, semat.id, radif.id);
    set_field(&mut form, "t_id", "999999");
    app.post("/kargozini/persons")
        .acting_as(&user)
        .from("/kargozini/persons/create")
        .form(form)
        .await
        .assert_redirect_back_with_errors(&["t_id"]);

    // A status outside active | inactive | retired.
    let mut form = person_form(&code, tahsil.id, estekhdam.id, semat.id, radif.id);
    set_field(&mut form, "status", "bogus");
    app.post("/kargozini/persons")
        .acting_as(&user)
        .from("/kargozini/persons/create")
        .form(form)
        .await
        .assert_redirect_back_with_errors(&["status"]);

    // A phone number longer than 20 characters.
    let mut form = person_form(&code, tahsil.id, estekhdam.id, semat.id, radif.id);
    set_field(&mut form, "phone", "091234567890123456789");
    app.post("/kargozini/persons")
        .acting_as(&user)
        .from("/kargozini/persons/create")
        .form(form)
        .await
        .assert_redirect_back_with_errors(&["phone"]);

    // Not a calendar date.
    let mut form = person_form(&code, tahsil.id, estekhdam.id, semat.id, radif.id);
    set_field(&mut form, "birth_date", "not-a-date");
    app.post("/kargozini/persons")
        .acting_as(&user)
        .from("/kargozini/persons/create")
        .form(form)
        .await
        .assert_redirect_back_with_errors(&["birth_date"]);

    Ok(())
}

#[laravel::test]
async fn update_changes_fields_but_never_the_national_code(app: Application) -> laravel::Result<()> {
    let user = write_user().await?;
    let (tahsil, estekhdam, semat, radif) = create_reference_rows().await?;
    let code = national_code::with_check_digit(123_456_789);
    let person = create_person(
        &code,
        "سارا",
        "احمدی",
        Some(tahsil.id),
        Some(estekhdam.id),
        Some(semat.id),
        Some(radif.id),
    )
    .await?;

    // A different, valid national code is submitted — it must be
    // ignored: the code never changes on edit.
    let other_code = national_code::with_check_digit(234_567_890);
    let mut form = person_form(&other_code, tahsil.id, estekhdam.id, semat.id, radif.id);
    set_field(&mut form, "f_name", "نگار");
    set_field(&mut form, "phone", "09111111111");
    set_field(&mut form, "status", "retired");

    app.put(format!("/kargozini/persons/{}", person.id))
        .acting_as(&user)
        .form(form)
        .await
        .assert_redirect_to("/kargozini/persons");

    let updated = Person::query().find_or_fail(person.id).await?;
    assert_eq!(updated.n_code, code);
    assert_eq!(updated.f_name, "نگار");
    assert_eq!(updated.phone.as_deref(), Some("09111111111"));
    assert_eq!(updated.status, "retired");

    Ok(())
}

#[laravel::test]
async fn update_rejects_invalid_values(app: Application) -> laravel::Result<()> {
    let user = write_user().await?;
    let (tahsil, estekhdam, semat, radif) = create_reference_rows().await?;
    let code = national_code::with_check_digit(123_456_789);
    let person = create_person(
        &code,
        "سارا",
        "احمدی",
        Some(tahsil.id),
        Some(estekhdam.id),
        Some(semat.id),
        Some(radif.id),
    )
    .await?;
    let edit_url = format!("/kargozini/persons/{}/edit", person.id);

    let mut form = person_form(&code, tahsil.id, estekhdam.id, semat.id, radif.id);
    set_field(&mut form, "status", "bogus");
    app.put(format!("/kargozini/persons/{}", person.id))
        .acting_as(&user)
        .from(edit_url.as_str())
        .form(form)
        .await
        .assert_redirect_back_with_errors(&["status"]);

    let mut form = person_form(&code, tahsil.id, estekhdam.id, semat.id, radif.id);
    set_field(&mut form, "s_id", "999999");
    app.put(format!("/kargozini/persons/{}", person.id))
        .acting_as(&user)
        .from(edit_url.as_str())
        .form(form)
        .await
        .assert_redirect_back_with_errors(&["s_id"]);

    Ok(())
}

// Step 7 of 10: delete personnel — the `destroy` handler (hard
// delete), the delete button on the list, and the FK-restrict guard
// for accounts.

#[laravel::test]
async fn destroy_deletes_a_person_without_an_account(app: Application) -> laravel::Result<()> {
    write_user().await?;
    let (tahsil, estekhdam, semat, radif) = create_reference_rows().await?;
    let code = national_code::with_check_digit(123_456_789);
    let person = create_person(
        &code,
        "سارا",
        "احمدی",
        Some(tahsil.id),
        Some(estekhdam.id),
        Some(semat.id),
        Some(radif.id),
    )
    .await?;

    let login_response = login(&app).await?;
    login_response.assert_redirect_to("/");

    // The redirect lands back on the list, carrying the success flash.
    app.delete(format!("/kargozini/persons/{}", person.id))
        .with_cookies_from(&login_response)
        .follow_redirects()
        .await
        .assert_ok()
        .assert_inertia()
        .component("personnel/Index")
        .flash("status", "سارا احمدی حذف شد.");

    let gone = Person::query().filter(Person::id.eq(person.id)).first().await?;
    assert!(gone.is_none());

    Ok(())
}

#[laravel::test]
async fn destroy_refuses_a_person_with_an_active_account(app: Application) -> laravel::Result<()> {
    write_user().await?;
    let (tahsil, estekhdam, semat, radif) = create_reference_rows().await?;
    let code = national_code::with_check_digit(123_456_789);
    let person = create_person(
        &code,
        "سارا",
        "احمدی",
        Some(tahsil.id),
        Some(estekhdam.id),
        Some(semat.id),
        Some(radif.id),
    )
    .await?;
    create!(User::factory() {
        n_code: person.n_code.clone(),
        password: "password",
    })
    .await?;

    let login_response = login(&app).await?;
    login_response.assert_redirect_to("/");

    // The FK `restrict` on `users.n_code` blocks the delete; the page
    // shows a friendly error instead of a 500, and the row stays.
    app.delete(format!("/kargozini/persons/{}", person.id))
        .with_cookies_from(&login_response)
        .follow_redirects()
        .await
        .assert_ok()
        .assert_inertia()
        .component("personnel/Index")
        .flash("error", "امکان حذف وجود ندارد زیرا این شخص حساب کاربری دارد.");

    let still_there = Person::query().filter(Person::id.eq(person.id)).first().await?;
    assert!(still_there.is_some());

    Ok(())
}

#[laravel::test]
async fn destroy_allows_deleting_a_person_whose_account_is_soft_deleted(app: Application) -> laravel::Result<()> {
    write_user().await?;
    let (tahsil, estekhdam, semat, radif) = create_reference_rows().await?;
    let code = national_code::with_check_digit(123_456_789);
    let person = create_person(
        &code,
        "سارا",
        "احمدی",
        Some(tahsil.id),
        Some(estekhdam.id),
        Some(semat.id),
        Some(radif.id),
    )
    .await?;
    let user = create!(User::factory() {
        n_code: person.n_code.clone(),
        password: "password",
    })
    .await?;

    // A soft-deleted account must not block the delete: `deleted_at`
    // is only a column in laravel-rust 0.1.4, so the handler checks
    // `deleted_at IS NULL` explicitly.
    db::table("users")
        .filter(col("id").eq(user.id))
        .update(values! { deleted_at: laravel::now() })
        .await?;

    let login_response = login(&app).await?;
    login_response.assert_redirect_to("/");

    app.delete(format!("/kargozini/persons/{}", person.id))
        .with_cookies_from(&login_response)
        .follow_redirects()
        .await
        .assert_ok()
        .assert_inertia()
        .component("personnel/Index")
        .flash("status", "سارا احمدی حذف شد.");

    let gone = Person::query().filter(Person::id.eq(person.id)).first().await?;
    assert!(gone.is_none());

    Ok(())
}

#[laravel::test]
async fn destroy_forbidden_for_kargozini_only_users(app: Application) -> laravel::Result<()> {
    let user = list_user().await?;
    let person = Person::factory().create().await?;

    app.delete(format!("/kargozini/persons/{}", person.id))
        .acting_as(&user)
        .await
        .assert_forbidden();

    // The row is untouched.
    let still_there = Person::query().filter(Person::id.eq(person.id)).first().await?;
    assert!(still_there.is_some());

    Ok(())
}

// Step 5 of 10: the personnel list — search, filters, sorting,
// pagination, and the `personnel/Index` page.

/// A signed-in user who can read the personnel list.
async fn list_user() -> laravel::Result<User> {
    let user = seed_user().await?;
    grant(&user, "kargozini").await?;
    Ok(user)
}

/// Percent-encode a query value: the test client's `http::Uri` needs
/// ASCII, so Persian text goes in encoded.
fn encode(value: &str) -> String {
    let mut encoded = String::new();
    for byte in value.as_bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => encoded.push(*byte as char),
            _ => encoded.push_str(&format!("%{byte:02X}")),
        }
    }
    encoded
}

async fn create_person(
    n_code: &str,
    f_name: &str,
    l_name: &str,
    t_id: Option<i64>,
    e_id: Option<i64>,
    s_id: Option<i64>,
    r_id: Option<i64>,
) -> laravel::Result<Person> {
    create!(Person {
        n_code: n_code.to_string(),
        f_name: f_name.to_string(),
        l_name: l_name.to_string(),
        t_id,
        e_id,
        s_id,
        r_id,
    })
    .await
}

async fn create_reference_rows() -> laravel::Result<(Tahsil, Estekhdam, Semat, Radif)> {
    let tahsil = create!(Tahsil {
        name: "کارشناسی".to_string()
    })
    .await?;
    let estekhdam = create!(Estekhdam {
        name: "رسمی".to_string()
    })
    .await?;
    let semat = create!(Semat {
        name: "کارشناس".to_string()
    })
    .await?;
    let radif = create!(Radif {
        name: "ردیف یک".to_string()
    })
    .await?;
    Ok((tahsil, estekhdam, semat, radif))
}

#[laravel::test]
async fn personnel_list_shows_reference_names(app: Application) -> laravel::Result<()> {
    let user = list_user().await?;
    let (tahsil, estekhdam, semat, radif) = create_reference_rows().await?;
    let unit = make_unit("مرکز بهداشت").await?;
    let person = create_person(
        &national_code::with_check_digit(123_456_789),
        "سارا",
        "احمدی",
        Some(tahsil.id),
        Some(estekhdam.id),
        Some(semat.id),
        Some(radif.id),
    )
    .await?;
    // Step 8: the person must sit in an accessible unit to be listed.
    set_person_unit(person.id, unit.id).await?;
    attach_to(&user, unit.id).await?;

    app.get(format!("/kargozini/persons?search={}", encode("سارا")))
        .acting_as(&user)
        .await
        .assert_ok()
        .assert_inertia()
        .component("personnel/Index")
        .satisfies("persons.total", |total: u64| total == 1)
        .first("persons.data", |row| {
            row.equals("f_name", "سارا")
                .equals("l_name", "احمدی")
                .equals("tahsil_name", "کارشناسی")
                .equals("estekhdam_name", "رسمی")
                .equals("semat_name", "کارشناس")
                .equals("radif_name", "ردیف یک")
                .etc()
        });

    Ok(())
}

#[laravel::test]
async fn persian_digits_search_the_national_code(app: Application) -> laravel::Result<()> {
    let user = list_user().await?;
    // Step 8: the seeded person's unit must be in scope to be found.
    let person = Person::query()
        .filter(Person::n_code.eq("0012345679"))
        .first()
        .await?
        .expect("the seeded test user has a person row");
    attach_to_persons_unit(&user, person.id).await?;

    // The seeded test user carries 0012345679; searching it in Persian
    // digits must find the same person.
    app.get(format!("/kargozini/persons?search={}", encode("۰۰۱۲۳۴۵۶۷۹")))
        .acting_as(&user)
        .await
        .assert_ok()
        .assert_inertia()
        .satisfies("persons.total", |total: u64| total == 1)
        .first("persons.data", |row| row.equals("n_code", "0012345679").etc());

    Ok(())
}

#[laravel::test]
async fn search_words_combine_with_and(app: Application) -> laravel::Result<()> {
    let user = list_user().await?;
    let unit = make_unit("مرکز بهداشت").await?;
    let first = create_person(
        &national_code::with_check_digit(123_456_789),
        "سارا",
        "احمدی",
        None,
        None,
        None,
        None,
    )
    .await?;
    let second = create_person(
        &national_code::with_check_digit(234_567_890),
        "سارا",
        "محمدی",
        None,
        None,
        None,
        None,
    )
    .await?;
    // Step 8: both rows must sit in an accessible unit to be listed.
    set_person_unit(first.id, unit.id).await?;
    set_person_unit(second.id, unit.id).await?;
    attach_to(&user, unit.id).await?;

    let search = |query: &str| {
        app.get(format!("/kargozini/persons?search={}", encode(query)))
            .acting_as(&user)
    };

    search("سارا")
        .await
        .assert_inertia()
        .satisfies("persons.total", |total: u64| total == 2);

    // Both words must match the same row, in either order.
    search("سارا احمدی")
        .await
        .assert_inertia()
        .satisfies("persons.total", |total: u64| total == 1)
        .first("persons.data", |row| row.equals("l_name", "احمدی").etc());

    search("احمدی سارا")
        .await
        .assert_inertia()
        .satisfies("persons.total", |total: u64| total == 1);

    Ok(())
}

#[laravel::test]
async fn reference_filters_narrow_the_list(app: Application) -> laravel::Result<()> {
    let user = list_user().await?;
    let (tahsil_a, estekhdam_a, semat_a, radif_a) = create_reference_rows().await?;
    let unit = make_unit("مرکز بهداشت").await?;
    let code_a = national_code::with_check_digit(123_456_789);
    let first = create_person(
        &code_a,
        "سارا",
        "احمدی",
        Some(tahsil_a.id),
        Some(estekhdam_a.id),
        Some(semat_a.id),
        Some(radif_a.id),
    )
    .await?;
    // A second person with its own reference rows, so each filter can
    // only match the first one.
    let second = create_person(
        &national_code::with_check_digit(234_567_890),
        "علی",
        "محمدی",
        None,
        None,
        None,
        None,
    )
    .await?;
    // Step 8: both rows must sit in an accessible unit to be listed.
    set_person_unit(first.id, unit.id).await?;
    set_person_unit(second.id, unit.id).await?;
    attach_to(&user, unit.id).await?;

    for (param, id) in [
        ("filter_t_id", tahsil_a.id),
        ("filter_e_id", estekhdam_a.id),
        ("filter_s_id", semat_a.id),
        ("filter_r_id", radif_a.id),
    ] {
        app.get(format!("/kargozini/persons?{param}={id}"))
            .acting_as(&user)
            .await
            .assert_ok()
            .assert_inertia()
            .satisfies("persons.total", |total: u64| total == 1)
            .first("persons.data", |row| row.equals("n_code", code_a.as_str()).etc());
    }

    Ok(())
}

#[laravel::test]
async fn sorting_uses_the_allowlist(app: Application) -> laravel::Result<()> {
    let user = list_user().await?;
    let tahsil_alef = create!(Tahsil {
        name: "الف".to_string()
    })
    .await?;
    let tahsil_beh = create!(Tahsil { name: "ب".to_string() }).await?;
    let code_a = national_code::with_check_digit(123_456_789);
    let code_b = national_code::with_check_digit(234_567_890);
    let unit = make_unit("مرکز بهداشت").await?;
    let first = create_person(&code_a, "مرتب", "اول", Some(tahsil_alef.id), None, None, None).await?;
    let second = create_person(&code_b, "مرتب", "دوم", Some(tahsil_beh.id), None, None, None).await?;
    // Step 8: both rows must sit in an accessible unit to be listed.
    set_person_unit(first.id, unit.id).await?;
    set_person_unit(second.id, unit.id).await?;
    attach_to(&user, unit.id).await?;

    // The shared first name narrows the list to these two rows.
    let list = |query: &str| {
        app.get(format!("/kargozini/persons?search={}&{query}", encode("مرتب")))
            .acting_as(&user)
    };

    list("sort=n_code&direction=desc")
        .await
        .assert_inertia()
        .first("persons.data", |row| row.equals("n_code", code_b.as_str()).etc());

    list("sort=n_code&direction=asc")
        .await
        .assert_inertia()
        .first("persons.data", |row| row.equals("n_code", code_a.as_str()).etc());

    list("sort=tahsil_name&direction=asc")
        .await
        .assert_inertia()
        .first("persons.data", |row| row.equals("n_code", code_a.as_str()).etc());

    list("sort=tahsil_name&direction=desc")
        .await
        .assert_inertia()
        .first("persons.data", |row| row.equals("n_code", code_b.as_str()).etc());

    // An unknown column falls back to `id` ascending — the first-created
    // row comes first — and an unknown direction falls back to `asc`.
    list("sort=bogus")
        .await
        .assert_inertia()
        .first("persons.data", |row| row.equals("n_code", code_a.as_str()).etc())
        .equals("filters.sort", "id");

    list("sort=n_code&direction=bogus")
        .await
        .assert_inertia()
        .first("persons.data", |row| row.equals("n_code", code_a.as_str()).etc())
        .equals("filters.direction", "asc");

    Ok(())
}

#[laravel::test]
async fn pagination_defaults_to_twenty_and_honors_per_page(app: Application) -> laravel::Result<()> {
    let user = list_user().await?;
    for _ in 0..25 {
        let person = Person::factory().create().await?;
        // Step 8: every row must sit in an accessible unit to be listed.
        attach_to_persons_unit(&user, person.id).await?;
    }
    // The seeded test user's person is the 26th row.
    let seeded = Person::query()
        .filter(Person::n_code.eq("0012345679"))
        .first()
        .await?
        .expect("the seeded test user has a person row");
    attach_to_persons_unit(&user, seeded.id).await?;
    // 25 factory persons + the seeded test user's person.
    let list = |query: &str| app.get(format!("/kargozini/persons{query}")).acting_as(&user);

    list("")
        .await
        .assert_ok()
        .assert_inertia()
        .satisfies("persons.total", |total: u64| total == 26)
        .has_count("persons.data", 20)
        .satisfies("persons.last_page", |page: u64| page == 2)
        .satisfies("persons.current_page", |page: u64| page == 1)
        .equals("filters.per_page", 20)
        .equals("filters.sort", "id")
        .equals("filters.direction", "asc");

    list("?per_page=10")
        .await
        .assert_inertia()
        .has_count("persons.data", 10)
        .satisfies("persons.last_page", |page: u64| page == 3);

    list("?per_page=50")
        .await
        .assert_inertia()
        .has_count("persons.data", 26)
        .satisfies("persons.last_page", |page: u64| page == 1);

    // Outside 10 / 20 / 50, or not a number at all, the page size falls
    // back to 20 instead of failing the page.
    list("?per_page=99")
        .await
        .assert_inertia()
        .has_count("persons.data", 20)
        .equals("filters.per_page", 20);

    list("?per_page=abc")
        .await
        .assert_inertia()
        .has_count("persons.data", 20)
        .equals("filters.per_page", 20);

    list("?page=2")
        .await
        .assert_inertia()
        .has_count("persons.data", 6)
        .satisfies("persons.current_page", |page: u64| page == 2);

    Ok(())
}

// Step 8 of 10: the account-link indicator in the list.
#[laravel::test]
async fn personnel_list_shows_whether_each_person_has_an_active_account(app: Application) -> laravel::Result<()> {
    let user = list_user().await?;
    // A shared distinctive first name narrows the search to these three.
    let unit = make_unit("مرکز بهداشت").await?;
    let code_active = national_code::with_check_digit(123_456_789);
    let code_soft_deleted = national_code::with_check_digit(234_567_890);
    let code_none = national_code::with_check_digit(345_678_901);
    let first = create_person(&code_active, "پیوند", "فعال", None, None, None, None).await?;
    let second = create_person(&code_soft_deleted, "پیوند", "حذف‌شده", None, None, None, None).await?;
    let third = create_person(&code_none, "پیوند", "بدون‌حساب", None, None, None, None).await?;
    // Step 8: all three rows must sit in an accessible unit to be listed.
    set_person_unit(first.id, unit.id).await?;
    set_person_unit(second.id, unit.id).await?;
    set_person_unit(third.id, unit.id).await?;
    attach_to(&user, unit.id).await?;

    create!(User::factory() {
        n_code: code_active.clone(),
        password: "password",
    })
    .await?;
    let soft_deleted = create!(User::factory() {
        n_code: code_soft_deleted.clone(),
        password: "password",
    })
    .await?;
    db::table("users")
        .filter(col("id").eq(soft_deleted.id))
        .update(values! { deleted_at: laravel::now() })
        .await?;

    app.get(format!("/kargozini/persons?search={}", encode("پیوند")))
        .acting_as(&user)
        .await
        .assert_ok()
        .assert_inertia()
        .satisfies("persons.total", |total: u64| total == 3)
        .satisfies("persons.data", |rows: Vec<serde_json::Value>| {
            let flag = |code: &str| {
                rows.iter()
                    .find(|row| row.get("n_code").and_then(serde_json::Value::as_str) == Some(code))
                    .and_then(|row| row.get("has_account"))
                    .and_then(serde_json::Value::as_bool)
            };
            // Active account: yes. Soft-deleted account: no — the
            // relation returns it, so only the explicit deleted_at
            // check keeps it from showing as "has account". No
            // account at all: no.
            flag(code_active.as_str()) == Some(true)
                && flag(code_soft_deleted.as_str()) == Some(false)
                && flag(code_none.as_str()) == Some(false)
        });

    Ok(())
}

// Step 8 of 10: the account status on the edit page, read-only.
#[laravel::test]
async fn edit_page_shows_account_status_read_only(app: Application) -> laravel::Result<()> {
    let user = write_user().await?;
    let code_with = national_code::with_check_digit(123_456_789);
    let person_with = create_person(&code_with, "سارا", "احمدی", None, None, None, None).await?;
    create!(User::factory() {
        n_code: code_with.clone(),
        password: "password",
    })
    .await?;
    let code_without = national_code::with_check_digit(234_567_890);
    let person_without = create_person(&code_without, "علی", "محمدی", None, None, None, None).await?;

    app.get(format!("/kargozini/persons/{}/edit", person_with.id))
        .acting_as(&user)
        .await
        .assert_ok()
        .assert_inertia()
        .component("personnel/Edit")
        .satisfies("has_account", |has_account: bool| has_account);

    app.get(format!("/kargozini/persons/{}/edit", person_without.id))
        .acting_as(&user)
        .await
        .assert_ok()
        .assert_inertia()
        .component("personnel/Edit")
        .satisfies("has_account", |has_account: bool| !has_account);

    Ok(())
}

// Step 9 of 10: the sample-persons seeder — six people with valid
// national codes and a spread of reference values, phones, dates and
// statuses, runnable with `laravel db:seed --seeder=sample_persons`.
#[laravel::test]
async fn sample_persons_seeder_creates_six_people_with_valid_codes(_app: Application) -> laravel::Result<()> {
    seeders::sample_persons().await?;

    // Exactly the six sample people, no more — the test database is
    // fresh, and the seeder is the only thing that wrote persons.
    let people = Person::query().get().await?;
    assert_eq!(people.len(), seeders::SAMPLE_PERSONS.len());

    for sample in seeders::SAMPLE_PERSONS {
        let code = national_code::with_check_digit(sample.code_prefix);
        assert!(national_code::is_valid_national_code(&code), "{code}");

        let person = Person::query()
            .with((Person::tahsil, Person::estekhdam, Person::semat, Person::radif))
            .filter(Person::n_code.eq(code))
            .first()
            .await?
            .expect("the sample person was seeded");
        assert_eq!(person.f_name, sample.f_name);
        assert_eq!(person.l_name, sample.l_name);
        assert_eq!(
            person.tahsil.as_ref().map(|tahsil| tahsil.name.as_str()),
            Some(sample.tahsil)
        );
        assert_eq!(
            person.estekhdam.as_ref().map(|estekhdam| estekhdam.name.as_str()),
            Some(sample.estekhdam)
        );
        assert_eq!(
            person.semat.as_ref().map(|semat| semat.name.as_str()),
            Some(sample.semat)
        );
        assert_eq!(
            person.radif.as_ref().map(|radif| radif.name.as_str()),
            Some(sample.radif)
        );
        assert_eq!(person.phone.as_deref(), sample.phone);
        assert_eq!(person.birth_date, Some(sample.birth_date.parse::<Date>().unwrap()));
        assert_eq!(person.hire_date, Some(sample.hire_date.parse::<Date>().unwrap()));
        assert_eq!(person.status, sample.status);
    }

    // All three statuses are represented in the sample data.
    let statuses: Vec<&str> = people.iter().map(|person| person.status.as_str()).collect();
    assert!(statuses.contains(&"active"));
    assert!(statuses.contains(&"inactive"));
    assert!(statuses.contains(&"retired"));

    Ok(())
}

#[laravel::test]
async fn sample_persons_seeder_is_idempotent(_app: Application) -> laravel::Result<()> {
    seeders::sample_persons().await?;
    seeders::sample_persons().await?;

    // Re-running finds each person by `n_code` instead of creating a
    // second row — still exactly six people.
    let people = Person::query().get().await?;
    assert_eq!(people.len(), seeders::SAMPLE_PERSONS.len());
    for sample in seeders::SAMPLE_PERSONS {
        let code = national_code::with_check_digit(sample.code_prefix);
        let matches = Person::query().filter(Person::n_code.eq(code)).get().await?;
        assert_eq!(matches.len(), 1);
    }

    Ok(())
}

#[laravel::test]
async fn sample_persons_appear_in_the_list(app: Application) -> laravel::Result<()> {
    let user = list_user().await?;
    seeders::sample_persons().await?;

    // Step 8: sample persons are seeded without a unit, so none of
    // them is listed until one sits in an accessible unit.
    let unit = make_unit("مرکز بهداشت").await?;
    let sample = Person::query()
        .filter(Person::n_code.eq(national_code::with_check_digit(123_456_789)))
        .first()
        .await?
        .expect("the sample person exists");
    set_person_unit(sample.id, unit.id).await?;
    attach_to(&user, unit.id).await?;

    // The seeded test user's person is the only other row; searching a
    // sample last name narrows the list to that one person, with its
    // reference names and no login account.
    app.get(format!("/kargozini/persons?search={}", encode("احمدی")))
        .acting_as(&user)
        .await
        .assert_ok()
        .assert_inertia()
        .component("personnel/Index")
        .satisfies("persons.total", |total: u64| total == 1)
        .first("persons.data", |row| {
            row.equals("f_name", "سارا")
                .equals("l_name", "احمدی")
                .equals("tahsil_name", "لیسانس")
                .equals("estekhdam_name", "رسمی")
                .equals("semat_name", "کارشناس آی تی")
                .equals("radif_name", "فناوری")
                .etc()
        })
        .satisfies("persons.data", |rows: Vec<serde_json::Value>| {
            // The sample person has no login account.
            rows.iter()
                .all(|row| row.get("has_account").and_then(serde_json::Value::as_bool) == Some(false))
        });

    // Searching the same national code in Persian digits finds her too.
    app.get(format!("/kargozini/persons?search={}", encode("۱۲۳۴۵۶۷۸۹۱")))
        .acting_as(&user)
        .await
        .assert_inertia()
        .satisfies("persons.total", |total: u64| total == 1)
        .first("persons.data", |row| row.equals("l_name", "احمدی").etc());

    Ok(())
}

// Units section, step 3 of 11: `persons.u_id` in the personnel list
// and form — the unit column, filter, search, sorting, and the tree
// picker.
async fn make_unit(name: &str) -> laravel::Result<Unit> {
    create!(Unit {
        name: name.to_string(),
        unit_type: UnitType::factory(),
    })
    .await
}

async fn create_person_in_unit(n_code: &str, f_name: &str, l_name: &str, unit_id: i64) -> laravel::Result<Person> {
    create!(Person {
        n_code: n_code.to_string(),
        f_name: f_name.to_string(),
        l_name: l_name.to_string(),
        u_id: Some(unit_id),
    })
    .await
}

#[laravel::test]
async fn factory_sets_a_unit_and_the_relation_loads(_app: Application) -> laravel::Result<()> {
    let person = Person::factory().create().await?;
    assert!(person.u_id.is_some());

    let loaded = Person::query().with(Person::unit).find_or_fail(person.id).await?;
    assert_eq!(loaded.unit.as_ref().map(|unit| unit.id), person.u_id);
    assert!(!loaded.unit.as_ref().unwrap().name.is_empty());

    Ok(())
}

#[laravel::test]
async fn person_without_a_unit_has_null_u_id(_app: Application) -> laravel::Result<()> {
    let person = create_person(
        &national_code::with_check_digit(123_456_789),
        "سارا",
        "احمدی",
        None,
        None,
        None,
        None,
    )
    .await?;
    assert_eq!(person.u_id, None);

    let loaded = Person::query().with(Person::unit).find_or_fail(person.id).await?;
    assert!(loaded.unit.is_none());

    Ok(())
}

#[laravel::test]
async fn personnel_list_shows_the_unit_name(app: Application) -> laravel::Result<()> {
    let user = list_user().await?;
    let unit = make_unit("مرکز بهداشت زنجان").await?;
    let code = national_code::with_check_digit(123_456_789);
    create_person_in_unit(&code, "واحدی", "الف", unit.id).await?;
    // A person with no unit, narrowed by the same search word —
    // step 8: they are not listed at all (PHP's `whereIn` never
    // matches a NULL `u_id`).
    let code_no_unit = national_code::with_check_digit(234_567_890);
    create_person(&code_no_unit, "واحدی", "بدون‌واحد", None, None, None, None).await?;
    attach_to(&user, unit.id).await?;

    app.get(format!("/kargozini/persons?search={}", encode("واحدی")))
        .acting_as(&user)
        .await
        .assert_ok()
        .assert_inertia()
        .component("personnel/Index")
        .satisfies("persons.total", |total: u64| total == 1)
        .satisfies("persons.data", |rows: Vec<serde_json::Value>| {
            let name = |code: &str| {
                rows.iter()
                    .find(|row| row.get("n_code").and_then(serde_json::Value::as_str) == Some(code))
                    .and_then(|row| row.get("unit_name"))
                    .cloned()
            };
            name(code.as_str()).and_then(|value| value.as_str().map(str::to_string))
                == Some("مرکز بهداشت زنجان".to_string())
                && !rows
                    .iter()
                    .any(|row| row.get("n_code").and_then(serde_json::Value::as_str) == Some(code_no_unit.as_str()))
        });

    Ok(())
}

#[laravel::test]
async fn unit_filter_narrows_the_list(app: Application) -> laravel::Result<()> {
    let user = list_user().await?;
    let unit_a = make_unit("مرکز بهداشت").await?;
    let unit_b = make_unit("بیمارستان").await?;
    let code_a = national_code::with_check_digit(123_456_789);
    create_person_in_unit(&code_a, "واحدی", "الف", unit_a.id).await?;
    create_person_in_unit(&national_code::with_check_digit(234_567_890), "واحدی", "ب", unit_b.id).await?;
    // Step 8: the filtered unit must be in scope to be listed.
    attach_to(&user, unit_a.id).await?;

    app.get(format!("/kargozini/persons?filter_u_id={}", unit_a.id))
        .acting_as(&user)
        .await
        .assert_ok()
        .assert_inertia()
        .satisfies("persons.total", |total: u64| total == 1)
        .first("persons.data", |row| {
            row.equals("n_code", code_a.as_str())
                .equals("unit_name", "مرکز بهداشت")
                .etc()
        })
        .equals("filters.filter_u_id", unit_a.id);

    Ok(())
}

#[laravel::test]
async fn search_matches_the_unit_name(app: Application) -> laravel::Result<()> {
    let user = list_user().await?;
    let unit = make_unit("مرکز بهداشت زنجان").await?;
    let code = national_code::with_check_digit(123_456_789);
    create_person_in_unit(&code, "سارا", "احمدی", unit.id).await?;
    // Step 8: the unit must be in scope for the person to be found.
    attach_to(&user, unit.id).await?;

    // The unit name is the only match: no person's own fields
    // contain this word.
    app.get(format!("/kargozini/persons?search={}", encode("بهداشت")))
        .acting_as(&user)
        .await
        .assert_ok()
        .assert_inertia()
        .satisfies("persons.total", |total: u64| total == 1)
        .first("persons.data", |row| {
            row.equals("n_code", code.as_str())
                .equals("unit_name", "مرکز بهداشت زنجان")
                .etc()
        });

    Ok(())
}

#[laravel::test]
async fn personnel_list_shows_only_accessible_persons(app: Application) -> laravel::Result<()> {
    // Step 8 scope, exclusion side: a person whose unit is outside
    // the caller's accessible set is not listed — and neither is a
    // person with no unit at all (NULL `u_id` never matches the
    // `whereIn`, like PHP).
    let user = list_user().await?;
    let unit_a = make_unit("مرکز بهداشت").await?;
    let unit_b = make_unit("بیمارستان").await?;
    let in_scope = create_person(
        &national_code::with_check_digit(123_456_789),
        "سارا",
        "احمدی",
        None,
        None,
        None,
        None,
    )
    .await?;
    set_person_unit(in_scope.id, unit_a.id).await?;
    let out_of_scope = create_person(
        &national_code::with_check_digit(123_456_788),
        "علی",
        "رضایی",
        None,
        None,
        None,
        None,
    )
    .await?;
    set_person_unit(out_of_scope.id, unit_b.id).await?;
    let _no_unit = create_person(
        &national_code::with_check_digit(123_456_787),
        "مریم",
        "کریمی",
        None,
        None,
        None,
        None,
    )
    .await?;
    attach_to(&user, unit_a.id).await?;

    // In scope: found.
    app.get(format!("/kargozini/persons?search={}", encode("احمدی")))
        .acting_as(&user)
        .await
        .assert_ok()
        .assert_inertia()
        .component("personnel/Index")
        .satisfies("persons.total", |total: u64| total == 1);
    // Out of scope: not found, even by name.
    app.get(format!("/kargozini/persons?search={}", encode("رضایی")))
        .acting_as(&user)
        .await
        .assert_ok()
        .assert_inertia()
        .satisfies("persons.total", |total: u64| total == 0);
    // No unit: not listed either.
    app.get(format!("/kargozini/persons?search={}", encode("کریمی")))
        .acting_as(&user)
        .await
        .assert_ok()
        .assert_inertia()
        .satisfies("persons.total", |total: u64| total == 0);

    Ok(())
}

#[laravel::test]
async fn sorting_by_unit_name_uses_the_allowlist(app: Application) -> laravel::Result<()> {
    let user = list_user().await?;
    let unit_alef = make_unit("الف").await?;
    let unit_beh = make_unit("ب").await?;
    let code_a = national_code::with_check_digit(123_456_789);
    let code_b = national_code::with_check_digit(234_567_890);
    create_person_in_unit(&code_a, "مرتب", "اول", unit_alef.id).await?;
    create_person_in_unit(&code_b, "مرتب", "دوم", unit_beh.id).await?;
    // Step 8: both units must be in scope to be listed.
    attach_to(&user, unit_alef.id).await?;
    attach_to(&user, unit_beh.id).await?;

    let list = |query: &str| {
        app.get(format!("/kargozini/persons?search={}&{query}", encode("مرتب")))
            .acting_as(&user)
    };

    list("sort=unit_name&direction=asc")
        .await
        .assert_inertia()
        .first("persons.data", |row| row.equals("n_code", code_a.as_str()).etc())
        .equals("filters.sort", "unit_name");

    list("sort=unit_name&direction=desc")
        .await
        .assert_inertia()
        .first("persons.data", |row| row.equals("n_code", code_b.as_str()).etc());

    Ok(())
}

#[laravel::test]
async fn store_saves_the_unit_and_rejects_an_unknown_unit(app: Application) -> laravel::Result<()> {
    let user = write_user().await?;
    let (tahsil, estekhdam, semat, radif) = create_reference_rows().await?;
    let unit = make_unit("مرکز بهداشت").await?;
    let code = national_code::with_check_digit(123_456_789);
    // Step 8: the submitted unit must be in scope to store the person.
    attach_to(&user, unit.id).await?;

    let mut form = person_form(&code, tahsil.id, estekhdam.id, semat.id, radif.id);
    form.push(("u_id".to_string(), unit.id.to_string()));
    app.post("/kargozini/persons")
        .acting_as(&user)
        .form(form)
        .await
        .assert_redirect_to("/kargozini/persons");

    let person = Person::query()
        .filter(Person::n_code.eq(code.clone()))
        .first()
        .await?
        .expect("the person was stored");
    assert_eq!(person.u_id, Some(unit.id));

    // An unknown unit id fails validation, like the other references.
    let other_code = national_code::with_check_digit(234_567_890);
    let mut form = person_form(&other_code, tahsil.id, estekhdam.id, semat.id, radif.id);
    form.push(("u_id".to_string(), "999999".to_string()));
    app.post("/kargozini/persons")
        .acting_as(&user)
        .from("/kargozini/persons/create")
        .form(form)
        .await
        .assert_redirect_back_with_errors(&["u_id"]);

    // Without a unit the person is still created, with NULL `u_id` —
    // the deliberate deviation from PHP (units plan, decision 3).
    let third_code = national_code::with_check_digit(345_678_901);
    let form = person_form(&third_code, tahsil.id, estekhdam.id, semat.id, radif.id);
    app.post("/kargozini/persons")
        .acting_as(&user)
        .form(form)
        .await
        .assert_redirect_to("/kargozini/persons");
    let third = Person::query()
        .filter(Person::n_code.eq(third_code))
        .first()
        .await?
        .expect("the person was stored");
    assert_eq!(third.u_id, None);

    Ok(())
}

#[laravel::test]
async fn update_changes_the_unit_and_can_clear_it(app: Application) -> laravel::Result<()> {
    let user = write_user().await?;
    let (tahsil, estekhdam, semat, radif) = create_reference_rows().await?;
    let unit_a = make_unit("مرکز بهداشت").await?;
    let unit_b = make_unit("بیمارستان").await?;
    let code = national_code::with_check_digit(123_456_789);
    let person = create_person(
        &code,
        "سارا",
        "احمدی",
        Some(tahsil.id),
        Some(estekhdam.id),
        Some(semat.id),
        Some(radif.id),
    )
    .await?;
    assert_eq!(person.u_id, None);
    // Step 8: both units must be in scope — the stored unit and
    // the submitted unit are both checked on update.
    attach_to(&user, unit_a.id).await?;
    attach_to(&user, unit_b.id).await?;

    let mut form = person_form(&code, tahsil.id, estekhdam.id, semat.id, radif.id);
    form.push(("u_id".to_string(), unit_a.id.to_string()));
    app.put(format!("/kargozini/persons/{}", person.id))
        .acting_as(&user)
        .form(form)
        .await
        .assert_redirect_to("/kargozini/persons");
    assert_eq!(Person::query().find_or_fail(person.id).await?.u_id, Some(unit_a.id));

    // Move to another unit, then clear it: an omitted `u_id` writes
    // NULL, so the edit form can unset the unit.
    let mut form = person_form(&code, tahsil.id, estekhdam.id, semat.id, radif.id);
    form.push(("u_id".to_string(), unit_b.id.to_string()));
    app.put(format!("/kargozini/persons/{}", person.id))
        .acting_as(&user)
        .form(form)
        .await
        .assert_redirect_to("/kargozini/persons");
    assert_eq!(Person::query().find_or_fail(person.id).await?.u_id, Some(unit_b.id));

    let form = person_form(&code, tahsil.id, estekhdam.id, semat.id, radif.id);
    app.put(format!("/kargozini/persons/{}", person.id))
        .acting_as(&user)
        .form(form)
        .await
        .assert_redirect_to("/kargozini/persons");
    assert_eq!(Person::query().find_or_fail(person.id).await?.u_id, None);

    Ok(())
}

#[laravel::test]
async fn create_page_includes_the_unit_tree(app: Application) -> laravel::Result<()> {
    let user = write_user().await?;
    let root = make_unit("وزارت بهداشت").await?;
    let child = create!(Unit {
        name: "دانشگاه".to_string(),
        parent_id: Some(root.id),
        unit_type: UnitType::factory(),
    })
    .await?;
    // Step 8: the tree only offers accessible units — attaching to
    // the root brings its active descendants along.
    attach_to(&user, root.id).await?;

    app.get("/kargozini/persons/create")
        .acting_as(&user)
        .await
        .assert_ok()
        .assert_inertia()
        .component("personnel/Create")
        .has("units")
        .satisfies("units", |units: Vec<serde_json::Value>| {
            let row = |id: i64| {
                units
                    .iter()
                    .find(|row| row.get("id").and_then(serde_json::Value::as_i64) == Some(id))
            };
            let depth = |id: i64| {
                row(id)
                    .and_then(|row| row.get("depth"))
                    .and_then(serde_json::Value::as_i64)
            };
            let path = |id: i64| {
                row(id)
                    .and_then(|row| row.get("path"))
                    .and_then(serde_json::Value::as_str)
                    .map(str::to_string)
            };
            depth(root.id) == Some(0)
                && path(root.id).as_deref() == Some("وزارت بهداشت")
                && depth(child.id) == Some(1)
                && path(child.id).as_deref() == Some("وزارت بهداشت / دانشگاه")
        });

    Ok(())
}

// Units section, step 7 of 11: after store/update, the person's unit
// becomes the primary unit of their login account
// (`sync_primary_unit` in the handlers).

#[laravel::test]
async fn update_sets_the_persons_users_primary_unit(app: Application) -> laravel::Result<()> {
    let user = write_user().await?;
    // The acting user is the seed user's account (n_code 0012345679);
    // its person row is the one being edited.
    let person = Person::query()
        .filter(Person::n_code.eq("0012345679"))
        .first()
        .await?
        .expect("the seed user's person exists");
    let (tahsil, estekhdam, semat, radif) = create_reference_rows().await?;
    let unit_a = make_unit("واحد الف").await?;
    let unit_b = make_unit("واحد ب").await?;
    // Step 8: the stored unit (the seed person's factory unit) and
    // both submitted units must be in scope for the updates.
    attach_to_persons_unit(&user, person.id).await?;
    attach_to(&user, unit_a.id).await?;
    attach_to(&user, unit_b.id).await?;

    assert!(user.primary_unit().await?.is_none());

    let mut form = person_form("0012345679", tahsil.id, estekhdam.id, semat.id, radif.id);
    form.push(("u_id".to_string(), unit_a.id.to_string()));
    app.put(format!("/kargozini/persons/{}", person.id))
        .acting_as(&user)
        .form(form)
        .await
        .assert_redirect_to("/kargozini/persons");
    assert_eq!(user.primary_unit().await?.expect("primary").id, unit_a.id);

    // Moving the person moves the primary unit; the old row stays
    // linked as a plain `staff` membership.
    let mut form = person_form("0012345679", tahsil.id, estekhdam.id, semat.id, radif.id);
    form.push(("u_id".to_string(), unit_b.id.to_string()));
    app.put(format!("/kargozini/persons/{}", person.id))
        .acting_as(&user)
        .form(form)
        .await
        .assert_redirect_to("/kargozini/persons");
    assert_eq!(user.primary_unit().await?.expect("primary").id, unit_b.id);
    let old = user
        .units()
        .joined()
        .find(unit_a.id)
        .await?
        .expect("the old row stays linked");
    assert!(!old.join.is_primary);
    assert_eq!(old.join.role, "staff");

    // Clearing the unit leaves the primary untouched: there is no
    // unit to promote, and the hook never clears one on its own.
    let form = person_form("0012345679", tahsil.id, estekhdam.id, semat.id, radif.id);
    app.put(format!("/kargozini/persons/{}", person.id))
        .acting_as(&user)
        .form(form)
        .await
        .assert_redirect_to("/kargozini/persons");
    assert_eq!(user.primary_unit().await?.expect("primary").id, unit_b.id);

    Ok(())
}

#[laravel::test]
async fn store_with_a_unit_but_no_account_creates_no_user_unit(app: Application) -> laravel::Result<()> {
    let user = write_user().await?;
    let (tahsil, estekhdam, semat, radif) = create_reference_rows().await?;
    let unit = make_unit("واحد تستی").await?;
    let code = national_code::with_check_digit(123_456_789);
    // Step 8: the submitted unit must be in scope to store the
    // person — the count below is taken after this attach, so it
    // only holds the actor's own membership.
    attach_to(&user, unit.id).await?;
    let units_before = db::table("user_units").count().await?;

    let mut form = person_form(&code, tahsil.id, estekhdam.id, semat.id, radif.id);
    form.push(("u_id".to_string(), unit.id.to_string()));
    app.post("/kargozini/persons")
        .acting_as(&user)
        .form(form)
        .await
        .assert_redirect_to("/kargozini/persons");

    // The person is stored with the unit, but nobody has an account
    // under this national code yet, so no pivot row is created and
    // the store still succeeds.
    let stored = Person::query()
        .filter(Person::n_code.eq(code))
        .first()
        .await?
        .expect("the person was stored");
    assert_eq!(stored.u_id, Some(unit.id));
    assert_eq!(db::table("user_units").count().await?, units_before);

    Ok(())
}

// Upstream-sync task 3 of 6 (h-dashboard #2400, web equivalent):
// store/update/destroy run in one locked transaction and re-judge
// scope on fresh rows. True concurrency is not testable in this
// harness (same limitation as task 2 of 6), so the tests below
// change the state after the form would have been rendered —
// membership removed, person moved out of scope, target unit's
// membership removed — and pin that every write path refuses and
// changes nothing. The permission re-check and the reference
// re-check inside the transaction cannot be isolated here: a
// permission revoked or a reference deleted before the request
// is already refused by the route middleware / form validation
// with the same status, so those paths stay covered by the
// existing gate and bad-reference tests.

#[laravel::test]
async fn locked_writes_recheck_scope_after_membership_removed(app: Application) -> laravel::Result<()> {
    let user = write_user().await?;
    let (tahsil, estekhdam, semat, radif) = create_reference_rows().await?;
    let unit = make_unit("مرکز بهداشت").await?;
    let code = national_code::with_check_digit(123_456_789);
    let person = create_person(
        &code,
        "سارا",
        "احمدی",
        Some(tahsil.id),
        Some(estekhdam.id),
        Some(semat.id),
        Some(radif.id),
    )
    .await?;
    set_person_unit(person.id, unit.id).await?;
    attach_to(&user, unit.id).await?;

    // The membership that put the unit (and the person in it) in
    // scope is gone by the time the writes arrive.
    db::table("user_units")
        .filter(col("user_id").eq(user.id))
        .delete()
        .await?;

    // store into the now out-of-scope unit.
    let new_code = national_code::with_check_digit(234_567_890);
    let mut form = person_form(&new_code, tahsil.id, estekhdam.id, semat.id, radif.id);
    form.push(("u_id".to_string(), unit.id.to_string()));
    app.post("/kargozini/persons")
        .acting_as(&user)
        .from("/kargozini/persons/create")
        .form(form)
        .await
        .assert_forbidden();
    assert!(
        Person::query()
            .filter(Person::n_code.eq(new_code))
            .first()
            .await?
            .is_none()
    );

    // update and destroy on the person in that unit.
    let mut form = person_form(&code, tahsil.id, estekhdam.id, semat.id, radif.id);
    set_field(&mut form, "f_name", "نگار");
    form.push(("u_id".to_string(), unit.id.to_string()));
    app.put(format!("/kargozini/persons/{}", person.id))
        .acting_as(&user)
        .from(&format!("/kargozini/persons/{}/edit", person.id))
        .form(form)
        .await
        .assert_forbidden();
    app.delete(format!("/kargozini/persons/{}", person.id))
        .acting_as(&user)
        .await
        .assert_forbidden();

    let reloaded = Person::query().find_or_fail(person.id).await?;
    assert_eq!(reloaded.f_name, "سارا");
    assert_eq!(reloaded.u_id, Some(unit.id));

    Ok(())
}

#[laravel::test]
async fn locked_update_and_destroy_refuse_person_moved_out_of_scope(app: Application) -> laravel::Result<()> {
    let user = write_user().await?;
    let (tahsil, estekhdam, semat, radif) = create_reference_rows().await?;
    let unit_a = make_unit("مرکز بهداشت").await?;
    let unit_b = make_unit("بیمارستان").await?;
    let code = national_code::with_check_digit(123_456_789);
    let person = create_person(
        &code,
        "سارا",
        "احمدی",
        Some(tahsil.id),
        Some(estekhdam.id),
        Some(semat.id),
        Some(radif.id),
    )
    .await?;
    set_person_unit(person.id, unit_a.id).await?;
    attach_to(&user, unit_a.id).await?;

    // Another actor moves the person out of this actor's scope
    // after the edit form was rendered.
    set_person_unit(person.id, unit_b.id).await?;

    // Even submitting an in-scope unit back is refused: the
    // stored unit is judged fresh, not as rendered.
    let mut form = person_form(&code, tahsil.id, estekhdam.id, semat.id, radif.id);
    set_field(&mut form, "f_name", "نگار");
    form.push(("u_id".to_string(), unit_a.id.to_string()));
    app.put(format!("/kargozini/persons/{}", person.id))
        .acting_as(&user)
        .from(&format!("/kargozini/persons/{}/edit", person.id))
        .form(form)
        .await
        .assert_forbidden();
    app.delete(format!("/kargozini/persons/{}", person.id))
        .acting_as(&user)
        .await
        .assert_forbidden();

    let reloaded = Person::query().find_or_fail(person.id).await?;
    assert_eq!(reloaded.f_name, "سارا");
    assert_eq!(reloaded.u_id, Some(unit_b.id));

    Ok(())
}

#[laravel::test]
async fn locked_store_and_update_refuse_target_unit_taken_out_of_scope(app: Application) -> laravel::Result<()> {
    let user = write_user().await?;
    let (tahsil, estekhdam, semat, radif) = create_reference_rows().await?;
    let unit_a = make_unit("مرکز بهداشت").await?;
    let unit_b = make_unit("بیمارستان").await?;
    let code = national_code::with_check_digit(123_456_789);
    let person = create_person(
        &code,
        "سارا",
        "احمدی",
        Some(tahsil.id),
        Some(estekhdam.id),
        Some(semat.id),
        Some(radif.id),
    )
    .await?;
    set_person_unit(person.id, unit_a.id).await?;
    attach_to(&user, unit_a.id).await?;
    attach_to(&user, unit_b.id).await?;

    // The target unit leaves the actor's scope (its membership is
    // removed) between form render and submit; the stored unit
    // stays in scope, so only the submitted-unit check can bite.
    db::table("user_units")
        .filter(col("user_id").eq(user.id))
        .filter(col("unit_id").eq(unit_b.id))
        .delete()
        .await?;

    let new_code = national_code::with_check_digit(234_567_890);
    let mut form = person_form(&new_code, tahsil.id, estekhdam.id, semat.id, radif.id);
    form.push(("u_id".to_string(), unit_b.id.to_string()));
    app.post("/kargozini/persons")
        .acting_as(&user)
        .from("/kargozini/persons/create")
        .form(form)
        .await
        .assert_forbidden();
    assert!(
        Person::query()
            .filter(Person::n_code.eq(new_code))
            .first()
            .await?
            .is_none()
    );

    // The transfer is refused whole: no partial rename either.
    let mut form = person_form(&code, tahsil.id, estekhdam.id, semat.id, radif.id);
    set_field(&mut form, "f_name", "نگار");
    form.push(("u_id".to_string(), unit_b.id.to_string()));
    app.put(format!("/kargozini/persons/{}", person.id))
        .acting_as(&user)
        .from(&format!("/kargozini/persons/{}/edit", person.id))
        .form(form)
        .await
        .assert_forbidden();

    let reloaded = Person::query().find_or_fail(person.id).await?;
    assert_eq!(reloaded.f_name, "سارا");
    assert_eq!(reloaded.u_id, Some(unit_a.id));

    Ok(())
}

#[laravel::test]
async fn locked_writes_happy_paths_unchanged(app: Application) -> laravel::Result<()> {
    let user = write_user().await?;
    let (tahsil, estekhdam, semat, radif) = create_reference_rows().await?;
    let unit_a = make_unit("مرکز بهداشت").await?;
    let unit_b = make_unit("بیمارستان").await?;
    attach_to(&user, unit_a.id).await?;
    attach_to(&user, unit_b.id).await?;

    // store into an in-scope unit.
    let code = national_code::with_check_digit(123_456_789);
    let mut form = person_form(&code, tahsil.id, estekhdam.id, semat.id, radif.id);
    form.push(("u_id".to_string(), unit_a.id.to_string()));
    app.post("/kargozini/persons")
        .acting_as(&user)
        .form(form)
        .await
        .assert_redirect_to("/kargozini/persons");
    let person = Person::query()
        .filter(Person::n_code.eq(code.clone()))
        .first()
        .await?
        .expect("the person was stored");
    assert_eq!(person.u_id, Some(unit_a.id));

    // A duplicate national code is still the field validation
    // error, now judged inside the locked transaction.
    let form = person_form(&code, tahsil.id, estekhdam.id, semat.id, radif.id);
    app.post("/kargozini/persons")
        .acting_as(&user)
        .from("/kargozini/persons/create")
        .form(form)
        .await
        .assert_redirect_back_with_errors(&["n_code"]);

    // update moving the person between two in-scope units.
    let mut form = person_form(&code, tahsil.id, estekhdam.id, semat.id, radif.id);
    form.push(("u_id".to_string(), unit_b.id.to_string()));
    app.put(format!("/kargozini/persons/{}", person.id))
        .acting_as(&user)
        .form(form)
        .await
        .assert_redirect_to("/kargozini/persons");
    assert_eq!(Person::query().find_or_fail(person.id).await?.u_id, Some(unit_b.id));

    // destroy of an in-scope person, and of a unit-less person
    // (the `None` rule shared with edit/update).
    app.delete(format!("/kargozini/persons/{}", person.id))
        .acting_as(&user)
        .await
        .assert_redirect_to("/kargozini/persons");
    assert!(Person::query().find(person.id).await?.is_none());

    let unitless = create_person(
        &national_code::with_check_digit(234_567_890),
        "علی",
        "رضایی",
        Some(tahsil.id),
        Some(estekhdam.id),
        Some(semat.id),
        Some(radif.id),
    )
    .await?;
    assert_eq!(unitless.u_id, None);
    app.delete(format!("/kargozini/persons/{}", unitless.id))
        .acting_as(&user)
        .await
        .assert_redirect_to("/kargozini/persons");
    assert!(Person::query().find(unitless.id).await?.is_none());

    Ok(())
}
