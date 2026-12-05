use app::models::{Person, User};
use app::support::national_code;
use laravel::db::{self, col, values};
use laravel::model::create;
use laravel::testing::prelude::*;
use laravel::time::civil::Date;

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
