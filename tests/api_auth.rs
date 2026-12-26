use app::models::{ApiToken, Person, Unit, UnitType, User, UserUnit};
use app::support::api_tokens::{self, hash_token};
use app::support::national_code;
use laravel::db::{self, Json, col, values};
use laravel::model::{create, joined};
use laravel::str;
use laravel::testing::TestResponse;
use laravel::testing::prelude::*;
use laravel::time::{Timestamp, ToSpan};
use spatie_permission::PermissionRegistrar;

// API-first phase, tasks 5-6 of 12: the first real v1 endpoints —
// `POST /api/v1/login`, `POST /api/v1/logout`, `GET /api/v1/me`,
// and `POST /api/v1/token/refresh` with reuse detection.
// Feature tests with real tokens (`.token(...)`) throughout;
// `acting_as` appears only to pin the fail-closed behavior when
// no current token exists. The error-envelope shapes that the
// removed task-1 probe used to pin (401/422/429) are asserted
// here on the real paths.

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

async fn grant(user: &User, permissions: &[&str]) -> laravel::Result<()> {
    let registrar = laravel::resolve::<PermissionRegistrar>().await?;
    for permission in permissions {
        registrar.for_model(user)?.give_permission_to(*permission).await?;
    }
    Ok(())
}

async fn login(app: &Application, n_code: &str, password: &str) -> TestResponse {
    app.post("/api/v1/login")
        .json(json!({ "n_code": n_code, "password": password }))
        .await
}

/// A real web login, for the cookie branch of the API logout
/// (#2448): the response carries the session (and XSRF) cookies
/// a browser would send back.
async fn web_login(app: &Application, n_code: &str) -> TestResponse {
    let response = app
        .post("/login")
        .form([("n_code", n_code), ("password", "password")])
        .await;
    response.assert_redirect_to("/");
    response
}

/// How many activity rows of one type exist for a user.
async fn activity_count(user_id: i64, activity_type: &str) -> laravel::Result<u64> {
    db::table("activity_logs")
        .filter(col("user_id").eq(user_id))
        .filter(col("type").eq(activity_type))
        .count()
        .await
}

fn token_of(response: &TestResponse) -> String {
    response.assert_status(200);
    response.json()["token"]
        .as_str()
        .expect("login returns a token")
        .to_string()
}

/// Assert the exact ADR-2 envelope `{message, code}` and return
/// the body, so callers can prove failure causes render
/// identically.
fn assert_envelope(response: &TestResponse, status: u16, code: &str) -> serde_json::Value {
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
    body
}

#[laravel::test]
async fn login_issues_a_token_with_the_projected_read_abilities(app: Application) -> laravel::Result<()> {
    let user = seed_user().await?;
    grant(&user, &["organization", "kargozini"]).await?;

    let response = app
        .post("/api/v1/login")
        .json(json!({
            "n_code": "0012345679",
            "password": "password",
            "device_name": "Pixel 9",
        }))
        .await;
    response.assert_status(200);
    let body = response.json();
    let object = body.as_object().expect("login body is a JSON object");
    let mut keys: Vec<&str> = object.keys().map(String::as_str).collect();
    keys.sort_unstable();
    assert_eq!(
        keys,
        [
            "abilities",
            "expires_at",
            "expires_in",
            "must_change_password",
            "token",
            "token_type",
        ],
        "exact login response keys"
    );
    assert_eq!(body["token_type"], "Bearer");
    // Unflagged account (task 9 of 12): the flag rides the login
    // answer and is false.
    assert_eq!(body["must_change_password"], false);
    // Exactly the permission projection for this user's grants.
    assert_eq!(body["abilities"], json!(["units:read", "persons:read"]));
    let expires_in = body["expires_in"].as_i64().expect("expires_in is seconds");
    assert!((86_390..=86_400).contains(&expires_in), "expires_in {expires_in}");
    let expires_at = body["expires_at"].as_str().expect("expires_at is text");
    assert!(expires_at.ends_with('Z'), "expires_at is UTC ISO-8601: {expires_at}");
    assert!(
        expires_at.parse::<Timestamp>().is_ok(),
        "expires_at parses: {expires_at}"
    );

    // The returned token really works, and only its hash is stored.
    let token = token_of(&response);
    app.get("/api/v1/me").token(&token).await.assert_ok();
    let stored = ApiToken::query()
        .filter(ApiToken::token_hash.eq(hash_token(&token)))
        .first()
        .await?
        .expect("the issued token row exists");
    assert_ne!(stored.token_hash, token);
    assert_eq!(stored.name, "Pixel 9");
    assert_eq!(stored.abilities.0, vec!["units:read", "persons:read"]);

    // A user with no mapped permission still logs in, with no
    // abilities — the self-scoped routes need none.
    let plain = make_user().await?;
    let response = login(&app, &plain.n_code, "password").await;
    assert_eq!(response.json()["abilities"], json!([]));
    let plain_token = token_of(&response);
    let me = app.get("/api/v1/me").token(&plain_token).await;
    me.assert_ok();
    assert_eq!(me.json()["abilities"], json!([]));

    Ok(())
}

#[laravel::test]
async fn persian_digits_log_in_and_the_default_token_name_is_api(app: Application) -> laravel::Result<()> {
    seed_user().await?;

    let response = login(&app, "۰۰۱۲۳۴۵۶۷۹", "password").await;
    let token = token_of(&response);
    app.get("/api/v1/me").token(&token).await.assert_ok();

    // No device_name sent: the recorded default name is `api`.
    let stored = ApiToken::query()
        .filter(ApiToken::token_hash.eq(hash_token(&token)))
        .first()
        .await?
        .expect("the issued token row exists");
    assert_eq!(stored.name, "api");

    Ok(())
}

#[laravel::test]
async fn every_credential_failure_is_the_same_401(app: Application) -> laravel::Result<()> {
    seed_user().await?;
    let deleted = make_user().await?;
    db::table("users")
        .filter(col("id").eq(deleted.id))
        .update(values! { deleted_at: laravel::now() })
        .await?;

    // Wrong password, unknown account (0499370899 is valid and
    // belongs to nobody), soft-deleted account with the correct
    // password: one identical body, no cause distinguished.
    let wrong = login(&app, "0012345679", "wrong-password").await;
    let unknown = login(&app, "0499370899", "password").await;
    let soft_deleted = login(&app, &deleted.n_code, "password").await;

    let body = assert_envelope(&wrong, 401, "AUTH_INVALID_CREDENTIALS");
    assert_eq!(assert_envelope(&unknown, 401, "AUTH_INVALID_CREDENTIALS"), body);
    assert_eq!(assert_envelope(&soft_deleted, 401, "AUTH_INVALID_CREDENTIALS"), body);

    Ok(())
}

#[laravel::test]
async fn invalid_login_input_is_a_422_with_field_errors(app: Application) -> laravel::Result<()> {
    seed_user().await?;

    // Wrong check digit (9 is correct), missing password, missing
    // national code, over-long device name.
    let cases: Vec<(serde_json::Value, &str)> = vec![
        (json!({ "n_code": "0012345678", "password": "password" }), "n_code"),
        (json!({ "n_code": "0012345679" }), "password"),
        (json!({ "password": "password" }), "n_code"),
        (
            json!({
                "n_code": "0012345679",
                "password": "password",
                "device_name": "x".repeat(101),
            }),
            "device_name",
        ),
    ];
    for (payload, field) in cases {
        let response = app.post("/api/v1/login").json(payload).await;
        response.assert_status(422);
        let body = response.json();
        let object = body.as_object().expect("error body is a JSON object");
        let mut keys: Vec<&str> = object.keys().map(String::as_str).collect();
        keys.sort_unstable();
        assert_eq!(keys, ["code", "errors", "message"], "exact 422 envelope keys");
        assert_eq!(body["code"], "VALIDATION_FAILED");
        assert!(
            body["errors"][field]
                .as_array()
                .is_some_and(|errors| !errors.is_empty()),
            "errors.{field} names the field: {body}"
        );
    }

    Ok(())
}

#[laravel::test]
async fn five_failures_throttle_the_account_from_any_ip(app: Application) -> laravel::Result<()> {
    seed_user().await?;

    // Five wrong passwords, each from a different address, so
    // only the per-account budget can trip.
    for last in 1..=5u8 {
        let response = app
            .post("/api/v1/login")
            .with_ip([10, 0, 0, last])
            .json(json!({ "n_code": "0012345679", "password": "wrong-password" }))
            .await;
        assert_envelope(&response, 401, "AUTH_INVALID_CREDENTIALS");
    }

    // The sixth attempt is refused before the password is even
    // checked — the correct password gets the same 429.
    let response = app
        .post("/api/v1/login")
        .with_ip([10, 0, 0, 99])
        .json(json!({ "n_code": "0012345679", "password": "password" }))
        .await;
    assert_envelope(&response, 429, "RATE_LIMITED");
    response.assert_header_present("retry-after");

    Ok(())
}

#[laravel::test]
async fn five_failures_throttle_the_ip_across_accounts(app: Application) -> laravel::Result<()> {
    let user = seed_user().await?;

    // Five wrong passwords for five different accounts from one
    // address (the test client's), so only the per-IP budget can
    // trip.
    for _ in 0..5 {
        let other = make_user().await?;
        let response = login(&app, &other.n_code, "wrong-password").await;
        assert_envelope(&response, 401, "AUTH_INVALID_CREDENTIALS");
    }

    // A sixth attempt from that address — even a correct login
    // for an account with a clean budget — is a 429.
    let response = login(&app, &user.n_code, "password").await;
    assert_envelope(&response, 429, "RATE_LIMITED");
    response.assert_header_present("retry-after");

    Ok(())
}

#[laravel::test]
async fn the_eleventh_login_prunes_the_oldest_live_token(app: Application) -> laravel::Result<()> {
    let user = seed_user().await?;

    // Revoked and expired rows do not consume the live budget.
    let revoked = api_tokens::issue(&user, "old", vec![]).await?;
    api_tokens::revoke(revoked.token.id).await?;
    let past: Timestamp = (laravel::now() - 1.hours()).into();
    create!(ApiToken {
        user_id: user.id,
        name: "expired".to_string(),
        token_hash: hash_token("expired-plain"),
        abilities: Json(vec![]),
        family_id: str::uuid(),
        expires_at: past,
    })
    .await?;

    let mut tokens = Vec::new();
    for _ in 0..10 {
        tokens.push(token_of(&login(&app, "0012345679", "password").await));
    }
    // Ten live tokens: the oldest still works.
    app.get("/api/v1/me").token(&tokens[0]).await.assert_ok();

    // The eleventh login prunes the oldest live token; the fresh
    // one is never the one removed.
    let eleventh = token_of(&login(&app, "0012345679", "password").await);
    let pruned = app.get("/api/v1/me").token(&tokens[0]).await;
    assert_envelope(&pruned, 401, "AUTH_UNAUTHENTICATED");
    app.get("/api/v1/me").token(&tokens[1]).await.assert_ok();
    app.get("/api/v1/me").token(&eleventh).await.assert_ok();

    let now: Timestamp = laravel::now().into();
    let live = ApiToken::query()
        .filter(ApiToken::user_id.eq(user.id) & ApiToken::revoked_at.is_null() & ApiToken::expires_at.gt(now))
        .count()
        .await?;
    assert_eq!(live, 10, "exactly ten live tokens remain");

    Ok(())
}

#[laravel::test]
async fn logout_revokes_the_current_family_but_not_other_families(app: Application) -> laravel::Result<()> {
    seed_user().await?;
    let first = token_of(&login(&app, "0012345679", "password").await);
    let second = token_of(&login(&app, "0012345679", "password").await);

    let response = app.post("/api/v1/logout").token(&first).await;
    response.assert_status(200);
    // Clear-Site-Data is for the web logout and the API cookie
    // branch (#2448) only; a Bearer-only logout sends none,
    // because the native API client has no browser site data to
    // clear.
    response.assert_header_missing("clear-site-data");
    assert_eq!(response.json(), json!({ "message": "با موفقیت خارج شدید." }));

    // The revoked token is dead; the other login (a different
    // family) is untouched.
    let me = app.get("/api/v1/me").token(&first).await;
    assert_envelope(&me, 401, "AUTH_UNAUTHENTICATED");
    app.get("/api/v1/me").token(&second).await.assert_ok();

    // No token at all: the guard's 401 envelope.
    let response = app.post("/api/v1/logout").await;
    assert_envelope(&response, 401, "AUTH_UNAUTHENTICATED");

    Ok(())
}

#[laravel::test]
async fn logout_kills_a_live_refresh_successor_in_the_same_family(app: Application) -> laravel::Result<()> {
    // Upstream-sync 1/6 (h-dashboard #2399): a successor minted
    // by a concurrent refresh in the same family must not
    // survive logout. The live same-family sibling below stands
    // in for that successor — both rows are live when logout
    // runs, which is exactly the state the old
    // revoke-current-only logout left behind.
    let user = seed_user().await?;
    let current = token_of(&login(&app, "0012345679", "password").await);
    let other_family = token_of(&login(&app, "0012345679", "password").await);
    let family_id = stored_token(&current).await?.family_id;

    let future: Timestamp = (laravel::now() + 24.hours()).into();
    create!(ApiToken {
        user_id: user.id,
        name: "refresh-successor".to_string(),
        token_hash: hash_token("refresh-successor-plain-token"),
        abilities: Json(vec![]),
        family_id,
        expires_at: future,
    })
    .await?;
    app.get("/api/v1/me")
        .token("refresh-successor-plain-token")
        .await
        .assert_ok();

    app.post("/api/v1/logout").token(&current).await.assert_ok();

    // Current and successor are both dead, revoked only (never
    // rotated, so a later replay is not reuse).
    for plain in [&current, &"refresh-successor-plain-token".to_string()] {
        let me = app.get("/api/v1/me").token(plain).await;
        assert_envelope(&me, 401, "AUTH_UNAUTHENTICATED");
        let row = stored_token(plain).await?;
        assert!(row.revoked_at.is_some() && row.rotated_at.is_none());
    }

    // The other family of the same user still works.
    app.get("/api/v1/me").token(&other_family).await.assert_ok();
    assert!(stored_token(&other_family).await?.revoked_at.is_none());

    Ok(())
}

#[laravel::test]
async fn cookie_logout_closes_the_web_session(app: Application) -> laravel::Result<()> {
    // Upstream-sync follow-up (#2448): with only the web session
    // cookie, POST /api/v1/logout runs the web logout sequence
    // and answers our usual 200 {message} plus
    // Clear-Site-Data: "cache" (upstream answers 204; the shape
    // is kept deliberately). The test client marks requests
    // same-origin, so CSRF passes.
    let user = seed_user().await?;
    let session = web_login(&app, "0012345679").await;
    app.get("/").with_cookies_from(&session).await.assert_ok();

    let response = app.post("/api/v1/logout").with_cookies_from(&session).await;
    response.assert_status(200);
    response.assert_header("clear-site-data", "\"cache\"");
    // The cookie branch counts in the same 60-a-minute per-user
    // budget as the Bearer branch.
    response.assert_header("x-ratelimit-limit", "60");
    assert_eq!(response.json(), json!({ "message": "با موفقیت خارج شدید." }));

    // The session is really closed server-side: the cookies the
    // logout response set no longer sign anyone in, and neither
    // does replaying the pre-logout session cookie.
    app.get("/")
        .with_cookies_from(&response)
        .await
        .assert_redirect_to("/login");
    app.get("/")
        .with_cookies_from(&session)
        .await
        .assert_redirect_to("/login");
    app.get("/login")
        .with_cookies_from(&response)
        .await
        .assert_ok()
        .assert_inertia()
        .component("auth/Login");

    // Exactly one logout activity row for the account.
    assert_eq!(activity_count(user.id, "logout").await?, 1);

    // The cookie does not authenticate any other v1 route: the
    // session stack is mounted on logout only.
    let session = web_login(&app, "0012345679").await;
    let me = app.get("/api/v1/me").with_cookies_from(&session).await;
    assert_envelope(&me, 401, "AUTH_UNAUTHENTICATED");

    Ok(())
}

#[laravel::test]
async fn cookie_logout_requires_csrf_proof(app: Application) -> laravel::Result<()> {
    // A cross-site cookie logout with no CSRF token is a 419 in
    // the ADR-2 envelope and the session stays alive; the same
    // cross-site request carrying the session's CSRF token (the
    // decrypted XSRF-TOKEN cookie value, sent as X-CSRF-TOKEN)
    // succeeds.
    let user = seed_user().await?;
    let session = web_login(&app, "0012345679").await;

    let refused = app
        .post("/api/v1/logout")
        .with_cookies_from(&session)
        .header("sec-fetch-site", "cross-site")
        .await;
    assert_envelope(&refused, 419, "CSRF_TOKEN_MISMATCH");
    refused.assert_header_missing("clear-site-data");

    // Still signed in, and no logout was logged.
    app.get("/").with_cookies_from(&session).await.assert_ok();
    assert_eq!(activity_count(user.id, "logout").await?, 0);

    let csrf_token = session
        .cookie("XSRF-TOKEN")
        .expect("the web login sets the XSRF-TOKEN cookie");
    let response = app
        .post("/api/v1/logout")
        .with_cookies_from(&session)
        .header("sec-fetch-site", "cross-site")
        .header("x-csrf-token", csrf_token)
        .await;
    response.assert_status(200);
    response.assert_header("clear-site-data", "\"cache\"");
    app.get("/")
        .with_cookies_from(&response)
        .await
        .assert_redirect_to("/login");
    assert_eq!(activity_count(user.id, "logout").await?, 1);

    Ok(())
}

#[laravel::test]
async fn bearer_and_cookie_logout_closes_both(app: Application) -> laravel::Result<()> {
    // Combined: a valid Bearer takes precedence for the token
    // family and the web session is closed too, header included,
    // with one activity row for the (single) account. Because a
    // session will be closed, CSRF proof is required even with a
    // valid Bearer: a cross-site attempt is a 419 that revokes
    // nothing and leaves the session alive.
    let user = seed_user().await?;
    let token = token_of(&login(&app, "0012345679", "password").await);
    let other_family = token_of(&login(&app, "0012345679", "password").await);
    let session = web_login(&app, "0012345679").await;

    let refused = app
        .post("/api/v1/logout")
        .token(&token)
        .with_cookies_from(&session)
        .header("sec-fetch-site", "cross-site")
        .await;
    assert_envelope(&refused, 419, "CSRF_TOKEN_MISMATCH");
    app.get("/api/v1/me").token(&token).await.assert_ok();
    app.get("/").with_cookies_from(&session).await.assert_ok();

    let response = app
        .post("/api/v1/logout")
        .token(&token)
        .with_cookies_from(&session)
        .await;
    response.assert_status(200);
    response.assert_header("clear-site-data", "\"cache\"");
    assert_eq!(response.json(), json!({ "message": "با موفقیت خارج شدید." }));

    // Family revoked, other family untouched, session closed.
    let me = app.get("/api/v1/me").token(&token).await;
    assert_envelope(&me, 401, "AUTH_UNAUTHENTICATED");
    app.get("/api/v1/me").token(&other_family).await.assert_ok();
    app.get("/")
        .with_cookies_from(&response)
        .await
        .assert_redirect_to("/login");
    assert_eq!(activity_count(user.id, "logout").await?, 1);

    Ok(())
}

#[laravel::test]
async fn bearer_and_cookie_of_different_accounts_both_close(app: Application) -> laravel::Result<()> {
    // The Bearer and the session may belong to different
    // accounts: both credentials are terminated and each
    // account gets its own logout activity row, so neither
    // termination is unattributed.
    let token_user = seed_user().await?;
    let session_user = make_user().await?;
    let token = token_of(&login(&app, "0012345679", "password").await);
    let session = web_login(&app, &session_user.n_code).await;

    let response = app
        .post("/api/v1/logout")
        .token(&token)
        .with_cookies_from(&session)
        .await;
    response.assert_status(200);
    response.assert_header("clear-site-data", "\"cache\"");

    let me = app.get("/api/v1/me").token(&token).await;
    assert_envelope(&me, 401, "AUTH_UNAUTHENTICATED");
    app.get("/")
        .with_cookies_from(&response)
        .await
        .assert_redirect_to("/login");
    assert_eq!(activity_count(token_user.id, "logout").await?, 1);
    assert_eq!(activity_count(session_user.id, "logout").await?, 1);

    Ok(())
}

#[laravel::test]
async fn logout_without_a_valid_credential_is_the_generic_401(app: Application) -> laravel::Result<()> {
    // No credential, an invalid session cookie, and a
    // soft-deleted session user are the same generic 401 with
    // no Clear-Site-Data; an invalid Bearer beside a valid
    // session is also a 401 and does NOT close the session
    // (credential confusion fails closed).
    let user = seed_user().await?;

    let response = app.post("/api/v1/logout").await;
    assert_envelope(&response, 401, "AUTH_UNAUTHENTICATED");
    response.assert_header_missing("clear-site-data");

    let response = app
        .post("/api/v1/logout")
        .cookie("laravel_session", "not-a-real-session")
        .await;
    assert_envelope(&response, 401, "AUTH_UNAUTHENTICATED");
    response.assert_header_missing("clear-site-data");

    let session = web_login(&app, "0012345679").await;
    let response = app
        .post("/api/v1/logout")
        .token("no-such-token")
        .with_cookies_from(&session)
        .await;
    assert_envelope(&response, 401, "AUTH_UNAUTHENTICATED");
    response.assert_header_missing("clear-site-data");
    // The session was not closed by the failed Bearer.
    app.get("/").with_cookies_from(&session).await.assert_ok();
    assert_eq!(activity_count(user.id, "logout").await?, 0);

    // Soft-deleted after login: the session no longer
    // authenticates the cookie branch.
    db::table("users")
        .filter(col("id").eq(user.id))
        .update(values! { deleted_at: laravel::now() })
        .await?;
    let response = app.post("/api/v1/logout").with_cookies_from(&session).await;
    assert_envelope(&response, 401, "AUTH_UNAUTHENTICATED");
    response.assert_header_missing("clear-site-data");
    assert_eq!(activity_count(user.id, "logout").await?, 0);

    Ok(())
}

#[laravel::test]
async fn me_returns_the_exact_self_scoped_shape(app: Application) -> laravel::Result<()> {
    let user = seed_user().await?;
    // The token carries units:read although the user holds no
    // permission: /me must echo the token's abilities, not a
    // rebuild from permissions.
    let issued = api_tokens::issue(&user, "flutter", vec!["units:read".to_string()]).await?;

    let first_unit = create!(Unit {
        name: "واحد اول".to_string(),
        unit_type: UnitType::factory(),
    })
    .await?;
    let second_unit = create!(Unit {
        name: "واحد دوم".to_string(),
        unit_type: UnitType::factory(),
    })
    .await?;
    user.units()
        .attach((
            first_unit.id,
            joined!(UserUnit {
                role: "responsible",
                is_primary: false
            }),
        ))
        .await?;
    user.units()
        .attach((
            second_unit.id,
            joined!(UserUnit {
                role: "staff",
                is_primary: false
            }),
        ))
        .await?;
    user.set_primary_unit(second_unit.id).await?;

    let response = app.get("/api/v1/me").token(&issued.plain_text_token).await;
    response.assert_status(200);
    let body = response.json();
    let object = body.as_object().expect("me body is a JSON object");
    let mut keys: Vec<&str> = object.keys().map(String::as_str).collect();
    keys.sort_unstable();
    assert_eq!(
        keys,
        ["abilities", "id", "must_change_password", "n_code", "name", "units"],
        "exact me keys"
    );
    assert_eq!(body["must_change_password"], false);
    assert_eq!(body["id"], user.id);
    assert_eq!(body["name"], "کاربر تستی");
    assert_eq!(body["n_code"], "001*****79");
    assert_eq!(body["abilities"], json!(["units:read"]));
    assert_eq!(
        body["units"],
        json!([
            { "id": first_unit.id, "name": "واحد اول", "role": "responsible", "is_primary": false },
            { "id": second_unit.id, "name": "واحد دوم", "role": "staff", "is_primary": true },
        ])
    );

    // The full national code and raw role/permission names never
    // appear anywhere in the body.
    let text = response.text();
    assert!(!text.contains("0012345679"), "full n_code leaked: {text}");
    for forbidden in ["organization", "kargozini", "manage_personnel", "permissions", "roles"] {
        assert!(!text.contains(forbidden), "{forbidden} leaked: {text}");
    }

    Ok(())
}

#[laravel::test]
async fn me_and_logout_fail_closed_without_a_current_token(app: Application) -> laravel::Result<()> {
    let user = seed_user().await?;

    // No token: the guard's 401.
    let response = app.get("/api/v1/me").await;
    assert_envelope(&response, 401, "AUTH_UNAUTHENTICATED");

    // `acting_as` skips the guard, so there is no current token:
    // both self-scoped routes fail closed with the same 401
    // rather than answering with empty abilities or revoking
    // nothing.
    let response = app.get("/api/v1/me").acting_as(&user).await;
    assert_envelope(&response, 401, "AUTH_UNAUTHENTICATED");
    let response = app.post("/api/v1/logout").acting_as(&user).await;
    assert_envelope(&response, 401, "AUTH_UNAUTHENTICATED");

    Ok(())
}

#[laravel::test]
async fn no_v1_auth_route_carries_a_national_code_in_its_path(app: Application) -> laravel::Result<()> {
    // ADR-3: the national code travels in the login body and
    // masked in /me, never as a URL parameter. A code-shaped
    // path segment is just an unknown route.
    seed_user().await?;
    for path in ["/api/v1/me/0012345679", "/api/v1/login/0012345679"] {
        let response = app.get(path).await;
        assert_envelope(&response, 404, "RESOURCE_NOT_FOUND");
    }
    // The code the path test used is a real, valid one.
    assert!(national_code::is_valid_national_code("0012345679"));

    Ok(())
}

// ---- Task 6 of 12: refresh + reuse ----

async fn stored_token(plain: &str) -> laravel::Result<ApiToken> {
    Ok(ApiToken::query()
        .filter(ApiToken::token_hash.eq(hash_token(plain)))
        .first()
        .await?
        .expect("the token row exists"))
}

/// Move a token's expiry to `minutes` from now (negative = past),
/// so refresh-window tests do not wait a day.
async fn set_expiry_minutes(plain: &str, minutes: i64) -> laravel::Result<()> {
    let expires_at: Timestamp = if minutes >= 0 {
        (laravel::now() + minutes.minutes()).into()
    } else {
        (laravel::now() - (-minutes).minutes()).into()
    };
    db::table("api_tokens")
        .filter(col("token_hash").eq(hash_token(plain)))
        .update(values! { expires_at: expires_at })
        .await?;
    Ok(())
}

async fn refresh(app: &Application, plain: &str) -> TestResponse {
    app.post("/api/v1/token/refresh").token(plain).await
}

async fn live_token_count(user: &User) -> laravel::Result<u64> {
    let now: Timestamp = laravel::now().into();
    ApiToken::query()
        .filter(ApiToken::user_id.eq(user.id) & ApiToken::revoked_at.is_null() & ApiToken::expires_at.gt(now))
        .count()
        .await
}

#[laravel::test]
async fn refresh_in_the_last_hour_rotates_and_rebuilds_abilities(app: Application) -> laravel::Result<()> {
    let user = seed_user().await?;
    grant(&user, &["organization"]).await?;
    let response = app
        .post("/api/v1/login")
        .json(json!({
            "n_code": "0012345679",
            "password": "password",
            "device_name": "Pixel 9",
        }))
        .await;
    let old_plain = token_of(&response);
    assert_eq!(response.json()["abilities"], json!(["units:read"]));
    let old_row = stored_token(&old_plain).await?;

    // A permission granted after login must appear in the rotated
    // token: abilities are rebuilt, never copied from the old row.
    grant(&user, &["kargozini"]).await?;
    set_expiry_minutes(&old_plain, 30).await?;

    let response = refresh(&app, &old_plain).await;
    response.assert_status(200);
    let body = response.json();
    let object = body.as_object().expect("refresh body is a JSON object");
    let mut keys: Vec<&str> = object.keys().map(String::as_str).collect();
    keys.sort_unstable();
    assert_eq!(
        keys,
        [
            "abilities",
            "expires_at",
            "expires_in",
            "must_change_password",
            "token",
            "token_type",
        ],
        "refresh answers exactly like login"
    );
    assert_eq!(body["token_type"], "Bearer");
    assert_eq!(body["abilities"], json!(["units:read", "persons:read"]));
    let expires_in = body["expires_in"].as_i64().expect("expires_in is seconds");
    assert!((86_390..=86_400).contains(&expires_in), "expires_in {expires_in}");
    assert!(
        body["expires_at"].as_str().is_some_and(|at| at.ends_with('Z')),
        "expires_at is UTC ISO-8601"
    );

    let new_plain = token_of(&response);
    assert_ne!(new_plain, old_plain);
    let new_row = stored_token(&new_plain).await?;
    assert_eq!(new_row.family_id, old_row.family_id, "same refresh family");
    assert_eq!(new_row.name, "Pixel 9", "same token name");
    assert_eq!(new_row.abilities.0, vec!["units:read", "persons:read"]);
    assert!(new_row.rotated_at.is_none() && new_row.revoked_at.is_none());

    // The old row is kept, stamped rotated + revoked.
    let old_row = stored_token(&old_plain).await?;
    assert!(old_row.rotated_at.is_some(), "old row rotated_at stamped");
    assert!(old_row.revoked_at.is_some(), "old row revoked_at stamped");

    // The new token works; the old one is a generic 401 (and that
    // presentation is reuse, so it also revokes the family).
    app.get("/api/v1/me").token(&new_plain).await.assert_ok();
    let replay = app.get("/api/v1/me").token(&old_plain).await;
    assert_envelope(&replay, 401, "AUTH_UNAUTHENTICATED");

    Ok(())
}

#[laravel::test]
async fn refresh_before_the_last_hour_is_too_early_and_keeps_the_token(app: Application) -> laravel::Result<()> {
    seed_user().await?;
    let plain = token_of(&login(&app, "0012345679", "password").await);

    // Fresh token (24h left) and 61 minutes left: both too early,
    // the token stays valid and nothing is minted or revoked.
    for minutes in [None, Some(61)] {
        if let Some(minutes) = minutes {
            set_expiry_minutes(&plain, minutes).await?;
        }
        let response = refresh(&app, &plain).await;
        assert_envelope(&response, 400, "TOKEN_REFRESH_TOO_EARLY");
        app.get("/api/v1/me").token(&plain).await.assert_ok();
        let row = stored_token(&plain).await?;
        assert!(row.rotated_at.is_none() && row.revoked_at.is_none());
    }
    assert_eq!(ApiToken::query().count().await?, 1, "no token was minted");

    // At the 60-minute boundary the window is open.
    set_expiry_minutes(&plain, 60).await?;
    let response = refresh(&app, &plain).await;
    response.assert_status(200);

    Ok(())
}

#[laravel::test]
async fn refresh_with_an_expired_invalid_or_missing_token_is_the_same_401(app: Application) -> laravel::Result<()> {
    let user = seed_user().await?;
    let plain = token_of(&login(&app, "0012345679", "password").await);
    set_expiry_minutes(&plain, -10).await?;

    // Expired token, unknown token, no token, and `acting_as`
    // (authenticated with no current token): one identical 401.
    let expired = refresh(&app, &plain).await;
    let body = assert_envelope(&expired, 401, "AUTH_UNAUTHENTICATED");
    let unknown = refresh(&app, "not-a-real-token").await;
    assert_eq!(assert_envelope(&unknown, 401, "AUTH_UNAUTHENTICATED"), body);
    let missing = app.post("/api/v1/token/refresh").await;
    assert_eq!(assert_envelope(&missing, 401, "AUTH_UNAUTHENTICATED"), body);
    let acting_as = app.post("/api/v1/token/refresh").acting_as(&user).await;
    assert_eq!(assert_envelope(&acting_as, 401, "AUTH_UNAUTHENTICATED"), body);

    // A soft-deleted user cannot refresh, even inside the window.
    let deleted = make_user().await?;
    let deleted_plain = token_of(&login(&app, &deleted.n_code, "password").await);
    set_expiry_minutes(&deleted_plain, 30).await?;
    db::table("users")
        .filter(col("id").eq(deleted.id))
        .update(values! { deleted_at: laravel::now() })
        .await?;
    let response = refresh(&app, &deleted_plain).await;
    assert_eq!(assert_envelope(&response, 401, "AUTH_UNAUTHENTICATED"), body);
    let me = app.get("/api/v1/me").token(&deleted_plain).await;
    assert_envelope(&me, 401, "AUTH_UNAUTHENTICATED");

    Ok(())
}

#[laravel::test]
async fn replaying_a_rotated_token_to_refresh_revokes_only_its_family(app: Application) -> laravel::Result<()> {
    seed_user().await?;
    let first = token_of(&login(&app, "0012345679", "password").await);
    let other_family = token_of(&login(&app, "0012345679", "password").await);

    set_expiry_minutes(&first, 30).await?;
    let rotated = token_of(&refresh(&app, &first).await);
    app.get("/api/v1/me").token(&rotated).await.assert_ok();

    // Reuse: the consumed token presented again is a generic 401
    // with no hint, and the family's live replacement dies too.
    let replay = refresh(&app, &first).await;
    assert_envelope(&replay, 401, "AUTH_UNAUTHENTICATED");
    let me = app.get("/api/v1/me").token(&rotated).await;
    assert_envelope(&me, 401, "AUTH_UNAUTHENTICATED");
    assert!(stored_token(&rotated).await?.revoked_at.is_some());

    // The other login family of the same user is untouched.
    app.get("/api/v1/me").token(&other_family).await.assert_ok();
    assert!(stored_token(&other_family).await?.revoked_at.is_none());

    Ok(())
}

#[laravel::test]
async fn replaying_a_rotated_token_to_any_route_revokes_its_family(app: Application) -> laravel::Result<()> {
    seed_user().await?;
    let first = token_of(&login(&app, "0012345679", "password").await);
    set_expiry_minutes(&first, 30).await?;
    let rotated = token_of(&refresh(&app, &first).await);
    app.get("/api/v1/me").token(&rotated).await.assert_ok();

    // Reuse detection is in the guard, not only the refresh
    // handler: a replay against /me revokes the family too.
    let replay = app.get("/api/v1/me").token(&first).await;
    assert_envelope(&replay, 401, "AUTH_UNAUTHENTICATED");
    let me = app.get("/api/v1/me").token(&rotated).await;
    assert_envelope(&me, 401, "AUTH_UNAUTHENTICATED");

    Ok(())
}

#[laravel::test]
async fn an_expired_rotated_token_is_not_reuse(app: Application) -> laravel::Result<()> {
    seed_user().await?;
    let first = token_of(&login(&app, "0012345679", "password").await);
    set_expiry_minutes(&first, 30).await?;
    let rotated = token_of(&refresh(&app, &first).await);

    // Once the rotated row itself has expired, presenting it is
    // plain expiration: 401, and the replacement stays valid.
    set_expiry_minutes(&first, -10).await?;
    let replay = app.get("/api/v1/me").token(&first).await;
    assert_envelope(&replay, 401, "AUTH_UNAUTHENTICATED");
    app.get("/api/v1/me").token(&rotated).await.assert_ok();

    Ok(())
}

#[laravel::test]
async fn a_logged_out_token_is_not_reuse(app: Application) -> laravel::Result<()> {
    let user = seed_user().await?;
    let first = token_of(&login(&app, "0012345679", "password").await);
    set_expiry_minutes(&first, 30).await?;
    let rotated = token_of(&refresh(&app, &first).await);
    let family_id = stored_token(&rotated).await?.family_id;

    // A live sibling in the same family: logout itself revokes
    // the whole family (upstream-sync 1/6, #2399), sibling
    // included.
    let future: Timestamp = (laravel::now() + 24.hours()).into();
    create!(ApiToken {
        user_id: user.id,
        name: "sibling".to_string(),
        token_hash: hash_token("sibling-plain-token"),
        abilities: Json(vec![]),
        family_id,
        expires_at: future,
    })
    .await?;

    app.post("/api/v1/logout").token(&rotated).await.assert_ok();
    let row = stored_token(&rotated).await?;
    assert!(
        row.revoked_at.is_some() && row.rotated_at.is_none(),
        "logout stamps revoked only"
    );
    let me = app.get("/api/v1/me").token("sibling-plain-token").await;
    assert_envelope(&me, 401, "AUTH_UNAUTHENTICATED");

    // Reuse handling is unchanged: presenting the logged-out
    // token again is a generic 401 and revokes nothing further —
    // a sibling created after the logout survives the replay,
    // because the logged-out row carries no `rotated_at`.
    create!(ApiToken {
        user_id: user.id,
        name: "after-logout".to_string(),
        token_hash: hash_token("after-logout-plain-token"),
        abilities: Json(vec![]),
        family_id,
        expires_at: future,
    })
    .await?;
    let replay = refresh(&app, &rotated).await;
    assert_envelope(&replay, 401, "AUTH_UNAUTHENTICATED");
    app.get("/api/v1/me")
        .token("after-logout-plain-token")
        .await
        .assert_ok();

    Ok(())
}

#[laravel::test]
async fn concurrent_refreshes_have_one_winner_and_the_loser_is_not_reuse(app: Application) -> laravel::Result<()> {
    let user = seed_user().await?;
    let issued = api_tokens::issue(&user, "race", vec![]).await?;
    set_expiry_minutes(&issued.plain_text_token, 30).await?;

    // Service/transaction-level race: both refreshes start from
    // the same live row; the row lock serialises them.
    let (one, two) = tokio::join!(
        api_tokens::refresh(&user, issued.token.id),
        api_tokens::refresh(&user, issued.token.id),
    );
    let mut winners = Vec::new();
    let mut losers = 0;
    for outcome in [one?, two?] {
        match outcome {
            api_tokens::RefreshOutcome::Rotated(issued) => winners.push(issued.plain_text_token),
            api_tokens::RefreshOutcome::Unauthenticated => losers += 1,
            api_tokens::RefreshOutcome::TooEarly => panic!("inside the window, never too early"),
        }
    }
    assert_eq!(winners.len(), 1, "exactly one refresh wins");
    assert_eq!(losers, 1, "the other is a clean 401 outcome");

    // The loser was not treated as reuse: the winner's token and
    // its family are still valid.
    app.get("/api/v1/me").token(&winners[0]).await.assert_ok();
    assert_eq!(live_token_count(&user).await?, 1);

    Ok(())
}

#[laravel::test]
async fn refresh_at_the_live_cap_keeps_the_count_and_other_tokens(app: Application) -> laravel::Result<()> {
    let user = seed_user().await?;
    let mut tokens = Vec::new();
    for _ in 0..10 {
        tokens.push(token_of(&login(&app, "0012345679", "password").await));
    }
    assert_eq!(live_token_count(&user).await?, 10);

    // Rotation replaces, it does not add: the count stays at the
    // cap and no other live token is pruned to make room.
    set_expiry_minutes(&tokens[0], 30).await?;
    let rotated = token_of(&refresh(&app, &tokens[0]).await);
    assert_eq!(live_token_count(&user).await?, 10);
    app.get("/api/v1/me").token(&rotated).await.assert_ok();
    app.get("/api/v1/me").token(&tokens[1]).await.assert_ok();
    app.get("/api/v1/me").token(&tokens[9]).await.assert_ok();

    Ok(())
}
