use app::models::{Person, User};
use app::support::api_tokens;
use laravel::db::{self, col};
use laravel::model::create;
use laravel::testing::TestResponse;
use laravel::testing::prelude::*;
use laravel::time::ToSpan;

// API-first phase, task 7 of 12: token lifecycle revocations
// and the general v1 rate limit. A successful web password
// change hard-deletes every API token of the user (h-dashboard's
// Sanctum `tokens()->delete()`), a failed one deletes nothing;
// `revoke_all_for_access_change` is the same hard delete, ready
// for the future user/role management UI and idempotent; and
// authenticated `/api/v1/*` routes share a 60-a-minute per-user
// budget (auth -> rate limit -> ability gate), with login and
// health exempt. Real tokens (`.token(...)`) throughout.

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

async fn make_user() -> laravel::Result<User> {
    let person = Person::factory().create().await?;
    create!(User::factory() {
        n_code: person.n_code,
        password: "password",
    })
    .await
}

async fn issue(user: &User, name: &str) -> laravel::Result<String> {
    Ok(api_tokens::issue(user, name, Vec::new()).await?.plain_text_token)
}

async fn token_count(user_id: i64) -> laravel::Result<u64> {
    db::table("api_tokens").filter(col("user_id").eq(user_id)).count().await
}

/// Assert the exact ADR-2 envelope `{message, code}`.
fn assert_envelope(response: &TestResponse, status: u16, code: &str) {
    response.assert_status(status);
    let body = response.json();
    let object = body.as_object().expect("error body is a JSON object");
    let mut keys: Vec<&str> = object.keys().map(String::as_str).collect();
    keys.sort_unstable();
    assert_eq!(keys, ["code", "message"], "exact envelope keys for {code}");
    assert_eq!(body["code"], code);
    assert!(
        body["message"].as_str().is_some_and(|message| !message.is_empty()),
        "message is present for {code}"
    );
}

#[laravel::test]
async fn password_change_deletes_all_api_tokens(app: Application) -> laravel::Result<()> {
    let user = seed_user().await?;
    let other = make_user().await?;

    // Three tokens, three families (each issue starts one), plus
    // another user's token that must survive.
    let mut tokens = Vec::new();
    for name in ["flutter", "tablet", "second-phone"] {
        tokens.push(issue(&user, name).await?);
    }
    let other_token = issue(&other, "flutter").await?;
    for token in &tokens {
        app.get("/api/v1/me").token(token).await.assert_ok();
    }

    // Sign in on the web and change the password there.
    let login = app
        .post("/login")
        .form([("n_code", "0012345679"), ("password", "password")])
        .await;
    login.assert_redirect_to("/");
    let changed = app
        .post("/change-password")
        .with_cookies_from(&login)
        .from("/change-password")
        .form([
            ("current_password", "password"),
            ("password", "new-password-123"),
            ("password_confirmation", "new-password-123"),
        ])
        .await;
    changed.assert_redirect_to("/change-password");

    // The web session itself stays signed in.
    app.get("/change-password")
        .with_cookies_from(&changed)
        .await
        .assert_ok()
        .assert_inertia()
        .component("auth/ChangePassword");

    // Every pre-change token is gone — hard-deleted, not just
    // revoked — and answers the generic 401 on /me.
    assert_eq!(token_count(user.id).await?, 0);
    for token in &tokens {
        let response = app.get("/api/v1/me").token(token).await;
        assert_envelope(&response, 401, "AUTH_UNAUTHENTICATED");
    }

    // The other user's token is untouched.
    app.get("/api/v1/me").token(&other_token).await.assert_ok();
    assert_eq!(token_count(other.id).await?, 1);

    // A fresh API login with the new password issues a working
    // token; the old password no longer logs in.
    let response = app
        .post("/api/v1/login")
        .json(json!({ "n_code": "0012345679", "password": "new-password-123" }))
        .await;
    response.assert_status(200);
    let fresh = response.json()["token"]
        .as_str()
        .expect("login returns a token")
        .to_string();
    app.get("/api/v1/me").token(&fresh).await.assert_ok();

    let response = app
        .post("/api/v1/login")
        .json(json!({ "n_code": "0012345679", "password": "password" }))
        .await;
    assert_envelope(&response, 401, "AUTH_INVALID_CREDENTIALS");

    Ok(())
}

#[laravel::test]
async fn failed_password_change_keeps_api_tokens(app: Application) -> laravel::Result<()> {
    let user = seed_user().await?;
    let token = issue(&user, "flutter").await?;

    let login = app
        .post("/login")
        .form([("n_code", "0012345679"), ("password", "password")])
        .await;
    login.assert_redirect_to("/");

    // Wrong current password: nothing is revoked.
    app.post("/change-password")
        .with_cookies_from(&login)
        .from("/change-password")
        .form([
            ("current_password", "wrong-password"),
            ("password", "new-password-123"),
            ("password_confirmation", "new-password-123"),
        ])
        .await
        .assert_redirect_back_with_errors(&["current_password"]);
    app.get("/api/v1/me").token(&token).await.assert_ok();
    assert_eq!(token_count(user.id).await?, 1);

    // A validation failure (new password too short) likewise.
    app.post("/change-password")
        .with_cookies_from(&login)
        .from("/change-password")
        .form([
            ("current_password", "password"),
            ("password", "short"),
            ("password_confirmation", "short"),
        ])
        .await
        .assert_redirect_back_with_errors(&["password"]);
    app.get("/api/v1/me").token(&token).await.assert_ok();
    assert_eq!(token_count(user.id).await?, 1);

    Ok(())
}

#[laravel::test]
async fn revoke_all_for_access_change_is_idempotent(app: Application) -> laravel::Result<()> {
    let user = make_user().await?;
    let other = make_user().await?;
    let first = issue(&user, "flutter").await?;
    let second = issue(&user, "tablet").await?;
    let other_token = issue(&other, "flutter").await?;

    let deleted = api_tokens::revoke_all_for_access_change(&user).await?;
    assert_eq!(deleted, 2);
    assert_eq!(token_count(user.id).await?, 0);
    for token in [&first, &second] {
        let response = app.get("/api/v1/me").token(token).await;
        assert_envelope(&response, 401, "AUTH_UNAUTHENTICATED");
    }

    // The other user is untouched, and a second call is a no-op.
    app.get("/api/v1/me").token(&other_token).await.assert_ok();
    assert_eq!(api_tokens::revoke_all_for_access_change(&user).await?, 0);
    assert_eq!(token_count(other.id).await?, 1);

    Ok(())
}

#[laravel::test]
async fn general_rate_limit_is_60_a_minute_per_user(app: Application) -> laravel::Result<()> {
    let user = seed_user().await?;
    let other = make_user().await?;
    // Two tokens of the same user share one budget (per-user,
    // not per-token or per-IP).
    let first = issue(&user, "flutter").await?;
    let second = issue(&user, "tablet").await?;
    let other_token = issue(&other, "flutter").await?;

    // Freeze the clock so the token bucket does not refill
    // during the loop; time travel below proves recovery
    // without sleeping.
    app.freeze_time();

    // Ten gated requests the ability gate refuses (403) still
    // count: the order is auth -> rate limit -> ability.
    for _ in 0..10 {
        let response = app.get("/api/v1/_probe/gated/units-read").token(&first).await;
        assert_envelope(&response, 403, "AUTH_FORBIDDEN");
    }

    // Fifty more authenticated requests, alternating tokens,
    // fill the budget of 60.
    for index in 0..50 {
        let token = if index % 2 == 0 { &first } else { &second };
        let response = app.get("/api/v1/me").token(token).await;
        response.assert_ok();
        if index == 0 {
            response
                .assert_header("x-ratelimit-limit", "60")
                .assert_header("x-ratelimit-remaining", "49");
        }
    }

    // The 61st authenticated request is refused, whichever
    // token presents it.
    let response = app.get("/api/v1/me").token(&second).await;
    assert_envelope(&response, 429, "RATE_LIMITED");
    response.assert_header("x-ratelimit-limit", "60");
    response.assert_header("x-ratelimit-remaining", "0");
    response.assert_header_present("retry-after");

    // A second user has their own budget.
    app.get("/api/v1/me").token(&other_token).await.assert_ok();

    // No token at all stays the generic 401, never a 429.
    let response = app.get("/api/v1/me").await;
    assert_envelope(&response, 401, "AUTH_UNAUTHENTICATED");

    // Health and login are exempt from the general limit.
    app.get("/api/v1/health").await.assert_ok();
    let response = app
        .post("/api/v1/login")
        .json(json!({ "n_code": "0012345679", "password": "password" }))
        .await;
    response.assert_status(200);

    // After the window passes the budget is back — time travel,
    // no real sleep.
    app.travel(2.minutes());
    app.get("/api/v1/me").token(&first).await.assert_ok();

    Ok(())
}
