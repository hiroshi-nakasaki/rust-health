use app::models::{ApiToken, Person, User};
use app::support::api_tokens::{self, hash_token};
use laravel::db::{self, Json, col};
use laravel::http::Method;
use laravel::model::create;
use laravel::str;
use laravel::testing::prelude::*;
use laravel::time::{Timestamp, ToSpan};

// API-first phase, task 12 of 12: hardening and phase close.
// CORS is an explicit per-environment origin list
// (`CORS_ALLOWED_ORIGINS`, empty = no browser origin, never a
// wildcard; the testing app allows https://allowed.example.com)
// with methods/headers limited to what v1 uses and credentials
// off. Expired token rows are pruned daily with a 24-hour grace
// (`api_tokens::prune_expired`, scheduled as
// `api-tokens:prune-expired`).

const ALLOWED_ORIGIN: &str = "https://allowed.example.com";

#[laravel::test]
async fn preflight_from_an_allowed_origin_gets_the_limited_headers(app: Application) {
    let response = app
        .request(Method::OPTIONS, "/api/v1/health")
        .header("origin", ALLOWED_ORIGIN)
        .header("access-control-request-method", "GET")
        .header("access-control-request-headers", "authorization")
        .await;

    response.assert_ok();
    response.assert_header("access-control-allow-origin", ALLOWED_ORIGIN);
    let methods = response
        .header("access-control-allow-methods")
        .expect("allow-methods header");
    for method in ["GET", "POST", "OPTIONS"] {
        assert!(methods.contains(method), "{method} in {methods}");
    }
    assert!(!methods.contains("DELETE"), "no write methods: {methods}");
    let headers = response
        .header("access-control-allow-headers")
        .expect("allow-headers header")
        .to_ascii_lowercase();
    for header in ["authorization", "content-type", "accept"] {
        assert!(headers.contains(header), "{header} in {headers}");
    }
    // Bearer without cookies: no credentials header.
    response.assert_header_missing("access-control-allow-credentials");
}

#[laravel::test]
async fn preflight_from_a_disallowed_origin_gets_no_cors_headers(app: Application) {
    let response = app
        .request(Method::OPTIONS, "/api/v1/health")
        .header("origin", "https://evil.example.com")
        .header("access-control-request-method", "GET")
        .await;

    response.assert_header_missing("access-control-allow-origin");

    // The actual request from a disallowed origin is answered
    // (CORS is a browser gate, not server auth) but carries no
    // allow-origin header for the browser to accept.
    let response = app
        .get("/api/v1/health")
        .header("origin", "https://evil.example.com")
        .await;
    response.assert_ok();
    response.assert_header_missing("access-control-allow-origin");
}

#[laravel::test]
async fn requests_without_an_origin_still_work(app: Application) {
    // The native Flutter client: no Origin, no CORS involved.
    app.get("/api/v1/health")
        .await
        .assert_ok()
        .assert_json(json!({ "status": "ok" }));

    // And an allowed origin on the actual request is echoed.
    let response = app.get("/api/v1/health").header("origin", ALLOWED_ORIGIN).await;
    response.assert_ok();
    response.assert_header("access-control-allow-origin", ALLOWED_ORIGIN);
}

async fn make_user() -> laravel::Result<User> {
    let person = Person::factory().create().await?;
    create!(User::factory() {
        n_code: person.n_code,
        password: "secret-password".to_string(),
    })
    .await
}

async fn store_token(
    user: &User,
    label: &str,
    expires_at: Timestamp,
    revoked_at: Option<Timestamp>,
) -> laravel::Result<ApiToken> {
    create!(ApiToken {
        user_id: user.id,
        name: label.to_string(),
        token_hash: hash_token(label),
        abilities: Json(Vec::<String>::new()),
        family_id: str::uuid(),
        expires_at,
        revoked_at,
    })
    .await
}

#[laravel::test]
async fn prune_deletes_only_tokens_expired_past_the_24h_grace(_app: Application) -> laravel::Result<()> {
    let user = make_user().await?;
    let now = laravel::now();

    // Expired 25 hours ago: past the grace, deleted.
    let stale = store_token(&user, "stale", (now.clone() - 25.hours()).into(), None).await?;
    // Expired 23 hours ago: inside the grace, kept so reuse
    // detection and the audit trail survive the whole window.
    let in_grace = store_token(&user, "in-grace", (now.clone() - 23.hours()).into(), None).await?;
    // Live token: kept.
    let live = store_token(&user, "live", (now.clone() + 1.hours()).into(), None).await?;
    // Revoked but not expired: kept (revocation is not expiry).
    let revoked = store_token(
        &user,
        "revoked-live",
        (now.clone() + 1.hours()).into(),
        Some(now.into()),
    )
    .await?;

    assert_eq!(api_tokens::prune_expired().await?, 1);

    let remaining: Vec<i64> = db::table("api_tokens")
        .filter(col("user_id").eq(user.id))
        .pluck("id")
        .await?;
    assert!(!remaining.contains(&stale.id), "stale row pruned");
    for kept in [&in_grace, &live, &revoked] {
        assert!(remaining.contains(&kept.id), "row {} kept", kept.id);
    }

    // Idempotent: the second run deletes nothing, no error.
    assert_eq!(api_tokens::prune_expired().await?, 0);
    Ok(())
}

#[laravel::test]
async fn the_prune_command_is_scheduled_daily(app: Application) {
    let output = app.command("schedule:list --json").await;
    output.assert_successful();
    let text = output.output();
    assert!(
        text.contains("api-tokens:prune-expired"),
        "prune command in schedule:list: {text}"
    );
    assert!(text.contains("0 0 * * *"), "daily expression in schedule:list: {text}");
}
