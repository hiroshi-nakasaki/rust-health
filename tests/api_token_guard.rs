use app::models::{ApiToken, Person, User};
use app::support::api_tokens::{self, hash_token};
use laravel::db::{self, Json, col, values};
use laravel::model::create;
use laravel::str;
use laravel::testing::TestResponse;
use laravel::testing::prelude::*;
use laravel::time::{Timestamp, ToSpan};

// API-first phase, task 3 of 12: the token service (issue +
// resolve) and the bearer request guard, on the `api_tokens`
// table from task 2. No ability middleware (task 4) and no
// login/logout/me endpoint (task 5) exists yet, so the guard is
// feature-tested through the testing-only
// `GET /api/v1/_probe/authenticated` route with real tokens
// (`.token(...)`, never `acting_as`).

async fn make_user() -> laravel::Result<User> {
    let person = Person::factory().create().await?;
    create!(User::factory() {
        n_code: person.n_code,
        password: "password",
    })
    .await
}

/// Store a token row for a known plaintext, so a test can present
/// that plaintext to `resolve` or the guard. `expires_at` and
/// `revoked_at` are the caller's to set for the failure cases.
async fn store_token(
    user: &User,
    plain_text_token: &str,
    expires_at: Timestamp,
    revoked_at: Option<Timestamp>,
) -> laravel::Result<ApiToken> {
    create!(ApiToken {
        user_id: user.id,
        name: "flutter".to_string(),
        token_hash: hash_token(plain_text_token),
        abilities: Json(vec!["units:read".to_string()]),
        family_id: str::uuid(),
        expires_at,
        revoked_at,
    })
    .await
}

fn in_24_hours() -> Timestamp {
    (laravel::now() + 24.hours()).into()
}

#[laravel::test]
async fn issuing_stores_only_the_hash_with_24h_expiry_and_a_fresh_family(_app: Application) -> laravel::Result<()> {
    let user = make_user().await?;

    let issued = api_tokens::issue(
        &user,
        "flutter",
        vec!["units:read".to_string(), "persons:read".to_string()],
    )
    .await?;
    let second = api_tokens::issue(&user, "flutter", vec!["units:read".to_string()]).await?;

    // 64 alphanumeric characters from the OS CSPRNG: ≈381 bits,
    // above the 256-bit floor. Two issues never repeat.
    assert_eq!(issued.plain_text_token.len(), 64);
    assert!(issued.plain_text_token.chars().all(|c| c.is_ascii_alphanumeric()));
    assert_ne!(issued.plain_text_token, second.plain_text_token);

    // The row holds exactly the SHA-256 of the plaintext, never
    // the plaintext itself, in any column.
    let stored = ApiToken::query().find_or_fail(issued.token.id).await?;
    assert_eq!(stored.token_hash, hash_token(&issued.plain_text_token));
    assert_eq!(stored.token_hash.len(), 64);
    assert_ne!(stored.token_hash, issued.plain_text_token);
    assert!(!stored.name.contains(&issued.plain_text_token));
    assert_eq!(stored.user_id, user.id);
    assert_eq!(stored.name, "flutter");
    assert_eq!(
        stored.abilities.0,
        vec!["units:read".to_string(), "persons:read".to_string()]
    );
    assert_eq!(stored.last_used_at, None);
    assert_eq!(stored.revoked_at, None);

    // Default expiry is 24 hours from issue (a wide window, so
    // the test cannot flake on a slow machine), and each
    // independent issue starts a fresh refresh family.
    let now: Timestamp = laravel::now().into();
    let in_23_hours: Timestamp = (laravel::now() + 23.hours()).into();
    let in_25_hours: Timestamp = (laravel::now() + 25.hours()).into();
    assert!(stored.expires_at > in_23_hours && stored.expires_at < in_25_hours);
    assert!(stored.expires_at > now);
    assert_ne!(issued.token.family_id, second.token.family_id);

    Ok(())
}

#[laravel::test]
async fn resolving_a_valid_token_returns_the_user_and_current_token(_app: Application) -> laravel::Result<()> {
    let user = make_user().await?;
    let issued = api_tokens::issue(&user, "flutter", vec!["units:read".to_string()]).await?;
    assert_eq!(issued.token.last_used_at, None);

    let resolved = api_tokens::resolve(&issued.plain_text_token)
        .await?
        .expect("a valid token resolves");

    assert_eq!(resolved.user.id, user.id);
    assert_eq!(resolved.current.id, issued.token.id);
    assert_eq!(resolved.current.abilities, vec!["units:read".to_string()]);

    // Sanctum behavior: a successful resolve stamps last_used_at.
    let stored = ApiToken::query().find_or_fail(issued.token.id).await?;
    assert!(stored.last_used_at.is_some());

    Ok(())
}

#[laravel::test]
async fn resolving_rejects_expired_revoked_soft_deleted_and_unknown_tokens(_app: Application) -> laravel::Result<()> {
    let user = make_user().await?;
    let now: Timestamp = laravel::now().into();
    let past: Timestamp = (laravel::now() - 1.hours()).into();

    let expired = store_token(&user, "expired-plain", past, None).await?;
    let revoked = store_token(&user, "revoked-plain", in_24_hours(), Some(now)).await?;

    // A token that was valid until its user was soft-deleted.
    let deleted_user = make_user().await?;
    let issued = api_tokens::issue(&deleted_user, "flutter", vec!["units:read".to_string()]).await?;
    db::table("users")
        .filter(col("id").eq(deleted_user.id))
        .update(values! { deleted_at: laravel::now() })
        .await?;

    for plain in [
        "expired-plain",
        "revoked-plain",
        issued.plain_text_token.as_str(),
        "no-such-token",
        "",
        "not a token!!",
    ] {
        assert!(
            api_tokens::resolve(plain).await?.is_none(),
            "resolve must reject {plain:?}"
        );
    }

    // A rejected token is not stamped as used.
    for token in [expired, revoked] {
        let stored = ApiToken::query().find_or_fail(token.id).await?;
        assert_eq!(stored.last_used_at, None);
    }

    Ok(())
}

#[laravel::test]
async fn the_guard_admits_a_real_token_and_exposes_the_current_token(app: Application) -> laravel::Result<()> {
    let user = make_user().await?;
    let issued = api_tokens::issue(
        &user,
        "flutter",
        vec!["units:read".to_string(), "persons:read".to_string()],
    )
    .await?;

    // The probe echoes what the handler read: the guard's user
    // and the current token (id + abilities) from the hidden
    // request context — the channel task 4's middleware will use.
    app.get("/api/v1/_probe/authenticated")
        .token(&issued.plain_text_token)
        .await
        .assert_ok()
        .assert_json(json!({
            "user_id": user.id,
            "token_id": issued.token.id,
            "abilities": ["units:read", "persons:read"],
        }));

    // The public health route stays public beside the guard.
    app.get("/api/v1/health")
        .await
        .assert_ok()
        .assert_json(json!({ "status": "ok" }));

    Ok(())
}

/// Assert the exact 401 envelope and return the body, so the
/// caller can prove every failure cause renders identically.
fn assert_unauthenticated(response: &TestResponse) -> serde_json::Value {
    response.assert_status(401);
    let body = response.json();
    let object = body.as_object().expect("error body is a JSON object");
    let mut keys: Vec<&str> = object.keys().map(String::as_str).collect();
    keys.sort_unstable();
    assert_eq!(keys, ["code", "message"], "exact envelope keys");
    assert_eq!(body["code"], "AUTH_UNAUTHENTICATED");
    assert!(
        body["message"].as_str().is_some_and(|message| !message.is_empty()),
        "message is present"
    );
    body
}

#[laravel::test]
async fn the_guard_rejects_every_failure_with_the_same_401(app: Application) -> laravel::Result<()> {
    let user = make_user().await?;
    let now: Timestamp = laravel::now().into();
    let past: Timestamp = (laravel::now() - 1.hours()).into();
    store_token(&user, "expired-plain", past, None).await?;
    store_token(&user, "revoked-plain", in_24_hours(), Some(now)).await?;

    let deleted_user = make_user().await?;
    let issued = api_tokens::issue(&deleted_user, "flutter", vec!["units:read".to_string()]).await?;
    db::table("users")
        .filter(col("id").eq(deleted_user.id))
        .update(values! { deleted_at: laravel::now() })
        .await?;

    let mut bodies = Vec::new();

    // No Authorization header at all.
    bodies.push(assert_unauthenticated(&app.get("/api/v1/_probe/authenticated").await));
    // Malformed headers: wrong scheme, and Bearer with no token.
    bodies.push(assert_unauthenticated(
        &app.get("/api/v1/_probe/authenticated")
            .header("authorization", "Token abc")
            .await,
    ));
    bodies.push(assert_unauthenticated(
        &app.get("/api/v1/_probe/authenticated")
            .header("authorization", "Bearer")
            .await,
    ));
    // Well-formed Bearer headers whose tokens all fail, each for
    // a different reason the client must not be able to tell apart.
    for plain in [
        "no-such-token",
        "expired-plain",
        "revoked-plain",
        issued.plain_text_token.as_str(),
    ] {
        bodies.push(assert_unauthenticated(
            &app.get("/api/v1/_probe/authenticated").token(plain).await,
        ));
    }

    // Indistinguishable: byte-for-byte the same envelope body.
    for body in &bodies[1..] {
        assert_eq!(body, &bodies[0]);
    }

    Ok(())
}
