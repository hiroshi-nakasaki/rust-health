use std::net::IpAddr;

use app::events::LoginLockout;
use app::models::{Person, User};
use laravel::db::{self, col, values};
use laravel::event;
use laravel::hash::PasswordHash;
use laravel::model::create;
use laravel::rate_limit::TooManyAttempts;
use laravel::testing::TestResponse;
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
async fn a_malformed_national_code_fails_validation(app: Application) -> laravel::Result<()> {
    seed_user().await?;

    // 9 digits (no zero-padding) and a non-numeric code both fail
    // validation with the same field error, without touching the
    // rate limiter or revealing anything about the account.
    for code in ["123456789", "001234567a"] {
        app.post("/login")
            .from("/login")
            .form([("n_code", code), ("password", "password")])
            .await
            .assert_redirect_back_with_errors(&["n_code"])
            .assert_guest();
    }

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

/// Log in and return the response, so its session cookie can be
/// carried into later requests as a second device would carry it.
async fn login_as(app: &Application, n_code: &str, password: &str) -> TestResponse {
    app.post("/login")
        .form([("n_code", n_code), ("password", password)])
        .await
}

/// How many activity rows of one type exist for a user.
async fn activity_count(user_id: i64, activity_type: &str) -> laravel::Result<u64> {
    db::table("activity_logs")
        .filter(col("user_id").eq(user_id))
        .filter(col("type").eq(activity_type))
        .count()
        .await
}

/// Submit the change-password form as a signed-in user.
async fn change_password_as(
    app: &Application,
    session: &TestResponse,
    current_password: &str,
    new_password: &str,
) -> TestResponse {
    app.post("/change-password")
        .with_cookies_from(session)
        .from("/change-password")
        .form([
            ("current_password", current_password),
            ("password", new_password),
            ("password_confirmation", new_password),
        ])
        .await
}

#[laravel::test]
async fn login_records_an_activity_log_entry(app: Application) -> laravel::Result<()> {
    let user = seed_user().await?;

    login_as(&app, "0012345679", "password").await.assert_redirect_to("/");

    assert_eq!(activity_count(user.id, "login").await?, 1);

    Ok(())
}

#[laravel::test]
async fn users_can_log_out(app: Application) -> laravel::Result<()> {
    let user = seed_user().await?;
    let login = login_as(&app, "0012345679", "password").await;
    login.assert_redirect_to("/");

    let logout = app.post("/logout").with_cookies_from(&login).await;
    logout.assert_redirect_to("/");

    // The old session cookie no longer signs the user in: the login
    // page renders instead of redirecting away from it.
    app.get("/login")
        .with_cookies_from(&logout)
        .await
        .assert_ok()
        .assert_inertia()
        .component("auth/Login");

    assert_eq!(activity_count(user.id, "logout").await?, 1);

    Ok(())
}

#[laravel::test]
async fn guests_cannot_log_out(app: Application) {
    app.post("/logout").await.assert_redirect_to("/login");
}

#[laravel::test]
async fn web_logout_sends_clear_site_data_cache_only(app: Application) -> laravel::Result<()> {
    seed_user().await?;

    // Ordinary responses carry no Clear-Site-Data: the login page
    // and an authenticated page must not wipe the browser cache.
    app.get("/login")
        .await
        .assert_ok()
        .assert_header_missing("clear-site-data");
    let login = login_as(&app, "0012345679", "password").await;
    login.assert_redirect_to("/").assert_header_missing("clear-site-data");
    app.get("/")
        .with_cookies_from(&login)
        .await
        .assert_ok()
        .assert_header_missing("clear-site-data");

    // The web logout response mirrors h-dashboard (#2074): exactly
    // `"cache"`, not `"cookies"`/`"storage"`, redirect unchanged.
    let logout = app.post("/logout").with_cookies_from(&login).await;
    logout
        .assert_redirect_to("/")
        .assert_header("clear-site-data", "\"cache\"");

    Ok(())
}

#[laravel::test]
async fn signed_in_users_see_the_change_password_page(app: Application) -> laravel::Result<()> {
    let user = seed_user().await?;

    app.get("/change-password")
        .acting_as(&user)
        .await
        .assert_ok()
        .assert_inertia()
        .component("auth/ChangePassword");

    Ok(())
}

#[laravel::test]
async fn guests_cannot_change_password(app: Application) {
    app.get("/change-password").await.assert_redirect_to("/login");
    app.post("/change-password")
        .form([
            ("current_password", "password"),
            ("password", "new-password-123"),
            ("password_confirmation", "new-password-123"),
        ])
        .await
        .assert_redirect_to("/login");
}

#[laravel::test]
async fn password_change_with_wrong_current_password_is_rejected(app: Application) -> laravel::Result<()> {
    let user = seed_user().await?;
    let login = login_as(&app, "0012345679", "password").await;

    change_password_as(&app, &login, "wrong-password", "new-password-123")
        .await
        .assert_redirect_back_with_errors(&["current_password"]);

    // The old password still works: nothing changed.
    login_as(&app, "0012345679", "password")
        .await
        .assert_redirect_to("/")
        .assert_authenticated_as(&user);

    assert_eq!(activity_count(user.id, "password_change").await?, 0);

    Ok(())
}

#[laravel::test]
async fn users_can_change_their_password(app: Application) -> laravel::Result<()> {
    let user = seed_user().await?;
    let login = login_as(&app, "0012345679", "password").await;

    change_password_as(&app, &login, "password", "new-password-123")
        .await
        .assert_redirect_to("/change-password");

    // The new password signs in; the old one no longer does.
    login_as(&app, "0012345679", "new-password-123")
        .await
        .assert_redirect_to("/")
        .assert_authenticated_as(&user);
    app.post("/login")
        .from("/login")
        .form([("n_code", "0012345679"), ("password", "password")])
        .await
        .assert_redirect_back_with_errors(&["n_code"])
        .assert_guest();

    assert_eq!(activity_count(user.id, "password_change").await?, 1);

    Ok(())
}

#[laravel::test]
async fn password_change_invalidates_other_sessions(app: Application) -> laravel::Result<()> {
    let user = seed_user().await?;

    // Two devices sign in.
    let first_device = login_as(&app, "0012345679", "password").await;
    let second_device = login_as(&app, "0012345679", "password").await;

    // The second device changes the password.
    let changed = change_password_as(&app, &second_device, "password", "new-password-123").await;
    changed.assert_redirect_to("/change-password");

    // The first device's session no longer works.
    app.get("/change-password")
        .with_cookies_from(&first_device)
        .await
        .assert_redirect_to("/login");

    // The device that changed the password stays signed in.
    app.get("/change-password")
        .with_cookies_from(&changed)
        .await
        .assert_ok()
        .assert_inertia()
        .component("auth/ChangePassword");

    // The new password signs in; the old one does not.
    login_as(&app, "0012345679", "new-password-123")
        .await
        .assert_redirect_to("/")
        .assert_authenticated_as(&user);
    app.post("/login")
        .from("/login")
        .form([("n_code", "0012345679"), ("password", "password")])
        .await
        .assert_redirect_back_with_errors(&["n_code"])
        .assert_guest();

    assert_eq!(activity_count(user.id, "login").await?, 3);
    assert_eq!(activity_count(user.id, "password_change").await?, 1);

    Ok(())
}

#[laravel::test]
async fn five_wrong_current_passwords_lock_the_action(app: Application) -> laravel::Result<()> {
    let user = seed_user().await?;
    let login = login_as(&app, "0012345679", "password").await;

    for _ in 0..5 {
        change_password_as(&app, &login, "wrong-password", "new-password-123")
            .await
            .assert_redirect_back_with_errors(&["current_password"]);
    }

    // Even the correct current password is refused while locked out.
    change_password_as(&app, &login, "password", "new-password-123")
        .await
        .assert_redirect_back_with_errors(&["current_password"]);

    // The password never changed.
    login_as(&app, "0012345679", "password")
        .await
        .assert_redirect_to("/")
        .assert_authenticated_as(&user);

    Ok(())
}

/// One failed login attempt from the default test IP (127.0.0.1).
async fn failed_login(app: &Application, n_code: &str) {
    app.post("/login")
        .from("/login")
        .form([("n_code", n_code), ("password", "wrong-password")])
        .await
        .assert_redirect_back_with_errors(&["n_code"])
        .assert_guest();
}

#[laravel::test]
async fn five_failed_logins_from_one_ip_lock_it_out(app: Application) -> laravel::Result<()> {
    seed_user().await?;

    for _ in 0..5 {
        failed_login(&app, "0012345679").await;
    }

    app.post("/login")
        .from("/login")
        .form([("n_code", "0012345679"), ("password", "wrong-password")])
        .await
        .assert_status(429)
        .assert_error::<TooManyAttempts>();

    Ok(())
}

#[laravel::test]
async fn the_account_limit_follows_the_account_across_ips(app: Application) -> laravel::Result<()> {
    seed_user().await?;

    // Five failures for the same account, each from a different IP:
    // rotating addresses must not reset the account's budget.
    for i in 1..=5 {
        app.post("/login")
            .with_ip([203, 0, 113, i])
            .from("/login")
            .form([("n_code", "0012345679"), ("password", "wrong-password")])
            .await
            .assert_redirect_back_with_errors(&["n_code"])
            .assert_guest();
    }

    // A sixth attempt from yet another IP is still locked out.
    app.post("/login")
        .with_ip([203, 0, 113, 6])
        .from("/login")
        .form([("n_code", "0012345679"), ("password", "wrong-password")])
        .await
        .assert_status(429)
        .assert_error::<TooManyAttempts>();

    Ok(())
}

#[laravel::test]
async fn the_ip_limit_covers_every_account_behind_it(app: Application) -> laravel::Result<()> {
    seed_user().await?;

    // Five failures from one IP, spread over two accounts.
    for n_code in ["0012345679", "0499370899", "0012345679", "0499370899", "0012345679"] {
        failed_login(&app, n_code).await;
    }

    // The next attempt from the same IP is locked out, whichever
    // account it tries.
    app.post("/login")
        .from("/login")
        .form([("n_code", "0499370899"), ("password", "password")])
        .await
        .assert_status(429)
        .assert_error::<TooManyAttempts>();

    Ok(())
}

#[laravel::test]
async fn a_lockout_dispatches_the_lockout_event(app: Application) -> laravel::Result<()> {
    seed_user().await?;

    let events = event::fake();

    for _ in 0..5 {
        failed_login(&app, "0012345679").await;
    }

    app.post("/login")
        .from("/login")
        .form([("n_code", "0012345679"), ("password", "wrong-password")])
        .await
        .assert_status(429);

    events.assert_dispatched_times::<LoginLockout>(1);
    events.assert_dispatched_where::<LoginLockout>(|event| {
        event.ip == IpAddr::from([127, 0, 0, 1]) && !event.account_limited && event.retry_after_secs > 0
    });

    Ok(())
}

#[laravel::test]
async fn a_successful_login_clears_the_account_budget(app: Application) -> laravel::Result<()> {
    let user = seed_user().await?;

    for _ in 0..4 {
        failed_login(&app, "0012345679").await;
    }

    // The successful login clears the account's budget...
    app.post("/login")
        .form([("n_code", "0012345679"), ("password", "password")])
        .await
        .assert_redirect_to("/")
        .assert_authenticated_as(&user);

    // ...but the per-IP budget is shared, so it only refills with time.
    app.travel(2.minutes());

    // Five more failures are allowed before the account locks again —
    // without the clear, the second one would already be a 429.
    for _ in 0..5 {
        failed_login(&app, "0012345679").await;
    }

    app.post("/login")
        .from("/login")
        .form([("n_code", "0012345679"), ("password", "wrong-password")])
        .await
        .assert_status(429)
        .assert_error::<TooManyAttempts>();

    Ok(())
}

// ── PHP hash compatibility (h-dashboard migration) ──────────────────────
// h-dashboard hashes with Laravel PHP's `Hash::make()` — bcrypt `$2y$`,
// cost 12 (the Laravel 13 default; the repo sets no `HASH_DRIVER` or
// `BCRYPT_ROUNDS`). The checks below prove a user migrated with their
// existing hash can log in here without a password reset.

// A `$2y$` cost-12 bcrypt hash of `12345678`, the shared password of
// h-dashboard's `UsersTableSeeder` demo accounts. Produced with an
// independent bcrypt implementation (Python `bcrypt`, whose generator only
// emits `$2b$`; the salt and body are identical for ASCII passwords, so
// only the version marker was re-marked `$2y$`) and verified there before
// it was pasted here.
const PHP_BCRYPT_HASH_OF_12345678: &str = "$2y$12$WTzIrXg4OTFeT/y7ZwW34OZEqecA2g9FDDdXMWrol1RPTvaVBd.LO";

// Laravel's own PHP-generated factory hash for `password`
// (`database/factories/UserFactory.php` in the Laravel skeleton).
const LARAVEL_FACTORY_PHP_HASH_OF_PASSWORD: &str = "$2y$10$92IXUNpkjO0rOQ5byMi.Ye4oKoEa3Ro9llC/.og/at2.uheWG/igi";

/// Seed one of h-dashboard's `UsersTableSeeder` demo accounts — same
/// national code, same password, same `$2y$` hash format — with the hash
/// stored verbatim, exactly as a migrated row would arrive.
async fn seed_php_hashed_user(n_code: &str, hash: &str) -> laravel::Result<User> {
    let person = create!(Person::factory() {
        n_code: n_code,
        f_name: "کاربر",
        l_name: "تستی",
    })
    .await?;

    create!(User::factory() {
        n_code: person.n_code,
        password: PasswordHash::from(hash),
    })
    .await
}

#[laravel::test]
async fn php_bcrypt_hash_allows_login(app: Application) -> laravel::Result<()> {
    // First `UsersTableSeeder` account: n_code 4411015056, password 12345678.
    let user = seed_php_hashed_user("4411015056", PHP_BCRYPT_HASH_OF_12345678).await?;

    app.post("/login")
        .form([("n_code", "4411015056"), ("password", "12345678")])
        .await
        .assert_redirect_to("/")
        .assert_authenticated_as(&user);

    Ok(())
}

#[laravel::test]
async fn corrected_third_seeder_code_allows_login(app: Application) -> laravel::Result<()> {
    // Third `UsersTableSeeder` account, with the corrected code: the seeder
    // used to carry 4400176143, whose check digit is wrong (weighted sum
    // 152, 152 % 11 = 9, so the check digit must be 2, not 3) — the login
    // form rejected it before ever checking the password. The corrected
    // code 4400176142 must pass validation and log in like the other two.
    let user = seed_php_hashed_user("4400176142", PHP_BCRYPT_HASH_OF_12345678).await?;

    app.post("/login")
        .form([("n_code", "4400176142"), ("password", "12345678")])
        .await
        .assert_redirect_to("/")
        .assert_authenticated_as(&user);

    Ok(())
}

#[laravel::test]
async fn laravel_factory_php_hash_allows_login(app: Application) -> laravel::Result<()> {
    // Second `UsersTableSeeder` account with Laravel's PHP-made `$2y$10$`
    // factory hash for `password` — a lower cost than the app's 12, which
    // must still verify (cost only matters when hashing, not checking).
    let user = seed_php_hashed_user("4400176134", LARAVEL_FACTORY_PHP_HASH_OF_PASSWORD).await?;

    app.post("/login")
        .form([("n_code", "4400176134"), ("password", "password")])
        .await
        .assert_redirect_to("/")
        .assert_authenticated_as(&user);

    Ok(())
}

#[laravel::test]
async fn wrong_password_is_rejected_for_a_php_hashed_user(app: Application) -> laravel::Result<()> {
    seed_php_hashed_user("4411015056", PHP_BCRYPT_HASH_OF_12345678).await?;

    app.post("/login")
        .from("/login")
        .form([("n_code", "4411015056"), ("password", "87654321")])
        .await
        .assert_redirect_back_with_errors(&["n_code"])
        .assert_guest();

    Ok(())
}

#[laravel::test]
async fn argon2_hash_never_verifies(app: Application) -> laravel::Result<()> {
    // h-dashboard uses bcrypt, but if a row ever carried an Argon2 hash
    // (e.g. after `HASH_DRIVER=argon` was set in its `.env`), the Rust
    // checker only accepts bcrypt — login must fail closed, not error.
    seed_php_hashed_user(
        "4411015056",
        "$argon2id$v=19$m=65536,t=3,p=4$c29tZXNhbHQ$RdescudvJCsgt3ub+b+dWRWJTmaaJObG",
    )
    .await?;

    app.post("/login")
        .from("/login")
        .form([("n_code", "4411015056"), ("password", "12345678")])
        .await
        .assert_redirect_back_with_errors(&["n_code"])
        .assert_guest();

    Ok(())
}
