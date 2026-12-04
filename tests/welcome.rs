use app::models::{Person, User};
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

// Like h-dashboard, where `/` lives inside the `auth` group, a guest
// hitting `/` is sent to the login page.
#[laravel::test]
async fn guests_are_redirected_from_the_root_to_the_login_page(app: Application) {
    app.get("/").await.assert_redirect_to("/login");
}

// A signed-in user lands on `/` after login (see tests/auth.rs), so the
// Welcome page still renders for them — until a dashboard exists and
// `/` redirects on to it, as in h-dashboard.
#[laravel::test]
async fn signed_in_users_see_the_welcome_page_on_the_root(app: Application) -> laravel::Result<()> {
    let user = seed_user().await?;

    app.get("/").acting_as(&user).await.assert_ok();

    Ok(())
}
