use app::models::{Estekhdam, Person, PersonPolicy, Radif, Semat, Tahsil, User};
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
    create_person(
        &national_code::with_check_digit(123_456_789),
        "سارا",
        "احمدی",
        Some(tahsil.id),
        Some(estekhdam.id),
        Some(semat.id),
        Some(radif.id),
    )
    .await?;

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
    create_person(
        &national_code::with_check_digit(123_456_789),
        "سارا",
        "احمدی",
        None,
        None,
        None,
        None,
    )
    .await?;
    create_person(
        &national_code::with_check_digit(234_567_890),
        "سارا",
        "محمدی",
        None,
        None,
        None,
        None,
    )
    .await?;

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
    let code_a = national_code::with_check_digit(123_456_789);
    create_person(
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
    create_person(
        &national_code::with_check_digit(234_567_890),
        "علی",
        "محمدی",
        None,
        None,
        None,
        None,
    )
    .await?;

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
    create_person(&code_a, "مرتب", "اول", Some(tahsil_alef.id), None, None, None).await?;
    create_person(&code_b, "مرتب", "دوم", Some(tahsil_beh.id), None, None, None).await?;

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
        Person::factory().create().await?;
    }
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
