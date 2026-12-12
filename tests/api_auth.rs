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

// API-first phase, task 5 of 12: the first real v1 endpoints —
// `POST /api/v1/login`, `POST /api/v1/logout`, `GET /api/v1/me`.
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
        ["abilities", "expires_at", "expires_in", "token", "token_type"],
        "exact login response keys"
    );
    assert_eq!(body["token_type"], "Bearer");
    // Exactly the permission projection, read abilities only.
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
async fn logout_revokes_only_the_current_token(app: Application) -> laravel::Result<()> {
    seed_user().await?;
    let first = token_of(&login(&app, "0012345679", "password").await);
    let second = token_of(&login(&app, "0012345679", "password").await);

    let response = app.post("/api/v1/logout").token(&first).await;
    response.assert_status(200);
    assert_eq!(response.json(), json!({ "message": "با موفقیت خارج شدید." }));

    // The revoked token is dead; the other session is untouched.
    let me = app.get("/api/v1/me").token(&first).await;
    assert_envelope(&me, 401, "AUTH_UNAUTHENTICATED");
    app.get("/api/v1/me").token(&second).await.assert_ok();

    // No token at all: the guard's 401 envelope.
    let response = app.post("/api/v1/logout").await;
    assert_envelope(&response, 401, "AUTH_UNAUTHENTICATED");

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
    assert_eq!(keys, ["abilities", "id", "n_code", "name", "units"], "exact me keys");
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
