use app::models::{Person, User};
use laravel::db::{self, col, values};
use laravel::model::create;
use laravel::testing::prelude::*;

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

#[laravel::test]
async fn guests_see_the_login_page(app: Application) {
    app.get("/login")
        .await
        .assert_ok()
        .assert_inertia()
        .component("auth/Login");
}

#[laravel::test]
async fn users_can_log_in_with_national_code_and_password(app: Application) -> laravel::Result<()> {
    let user = seed_user().await?;

    let response = app
        .post("/login")
        .form([("n_code", "0012345679"), ("password", "password")])
        .await;

    response.assert_redirect_to("/").assert_authenticated_as(&user);

    // The session cookie from the login carries over to the next request.
    app.get("/").with_cookies_from(&response).await.assert_ok();

    Ok(())
}

#[laravel::test]
async fn persian_digits_log_in_like_ascii_digits(app: Application) -> laravel::Result<()> {
    let user = seed_user().await?;

    app.post("/login")
        .form([("n_code", "۰۰۱۲۳۴۵۶۷۹"), ("password", "password")])
        .await
        .assert_redirect_to("/")
        .assert_authenticated_as(&user);

    Ok(())
}

#[laravel::test]
async fn remember_me_sets_the_remember_cookie(app: Application) -> laravel::Result<()> {
    let user = seed_user().await?;

    app.post("/login")
        .form([("n_code", "0012345679"), ("password", "password"), ("remember", "true")])
        .await
        .assert_redirect_to("/")
        .assert_authenticated_as(&user)
        .assert_cookie_present("remember_web");

    Ok(())
}

#[laravel::test]
async fn wrong_password_is_rejected_with_a_generic_error(app: Application) -> laravel::Result<()> {
    seed_user().await?;

    app.post("/login")
        .from("/login")
        .form([("n_code", "0012345679"), ("password", "wrong-password")])
        .await
        .assert_redirect_back_with_errors(&["n_code"])
        .assert_guest();

    Ok(())
}

#[laravel::test]
async fn unknown_national_code_is_rejected_with_the_same_error(app: Application) -> laravel::Result<()> {
    seed_user().await?;

    // 0499370899 is a valid code that belongs to nobody.
    app.post("/login")
        .from("/login")
        .form([("n_code", "0499370899"), ("password", "password")])
        .await
        .assert_redirect_back_with_errors(&["n_code"])
        .assert_guest();

    Ok(())
}

#[laravel::test]
async fn a_code_with_a_wrong_check_digit_fails_validation(app: Application) -> laravel::Result<()> {
    seed_user().await?;

    // 0012345678 has the wrong check digit (9 is correct).
    app.post("/login")
        .from("/login")
        .form([("n_code", "0012345678"), ("password", "password")])
        .await
        .assert_redirect_back_with_errors(&["n_code"])
        .assert_guest();

    Ok(())
}

#[laravel::test]
async fn soft_deleted_users_cannot_log_in(app: Application) -> laravel::Result<()> {
    let user = seed_user().await?;

    db::table("users")
        .filter(col("id").eq(user.id))
        .update(values! { deleted_at: laravel::now() })
        .await?;

    // The credentials are correct, but the account is deleted: same
    // generic error as a wrong password, never a hint that it exists.
    app.post("/login")
        .from("/login")
        .form([("n_code", "0012345679"), ("password", "password")])
        .await
        .assert_redirect_back_with_errors(&["n_code"])
        .assert_guest();

    Ok(())
}

#[laravel::test]
async fn signed_in_users_are_redirected_away_from_the_login_page(app: Application) -> laravel::Result<()> {
    let user = seed_user().await?;

    app.get("/login").acting_as(&user).await.assert_redirect_to("/");

    Ok(())
}

#[laravel::test]
async fn there_is_no_public_registration_route(app: Application) {
    app.get("/register").await.assert_not_found();
    app.post("/register")
        .form([("n_code", "0012345679"), ("password", "password")])
        .await
        .assert_not_found();
}
