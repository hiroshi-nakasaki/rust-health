use app::models::{Person, User};
use app::support::api_tokens;
use app::support::audit_writer::{AuditAction, AuditActor, AuditEvent, AuditOutcome, write};
use app::support::request_id::{self, HEADER_NAME};
use laravel::http::Method;
use laravel::model::create;
use laravel::testing::TestResponse;
use laravel::testing::prelude::*;

// Records + Audit, task 4 of 12: the `X-Request-Id`
// correlation middleware (audit contract v1.3 AUD-07). One
// global middleware covers web and `/api/v1` alike; a valid
// client-supplied id is preserved exactly, anything else is
// replaced with a generated UUID v4 and never reflected, and
// the audit writer records the request context's id. The
// format rule itself (including duplicated headers, which
// the test client cannot send — its `header` replaces) is
// unit-tested in `src/support/request_id.rs`.

fn header_id(response: &TestResponse) -> String {
    let id = response
        .header(HEADER_NAME)
        .expect("every covered response carries X-Request-Id")
        .to_string();
    assert!(request_id::is_valid(&id), "header id is valid: {id}");
    id
}

fn assert_generated(response: &TestResponse, not: &str) -> String {
    let id = header_id(response);
    assert_ne!(id, not, "the supplied value is never reflected");
    assert_eq!(id.len(), 36, "generated ids are UUIDs: {id}");
    assert_eq!(&id[14..15], "4", "generated ids are UUID v4: {id}");
    id
}

async fn make_user() -> laravel::Result<User> {
    let person = Person::factory().create().await?;
    create!(User::factory() {
        n_code: person.n_code,
        password: "password",
    })
    .await
}

#[laravel::test]
async fn a_missing_header_gets_a_fresh_generated_id(app: Application) {
    let first = app.get("/api/v1/health").await;
    first.assert_ok().assert_json(json!({ "status": "ok" }));
    let first_id = assert_generated(&first, "");
    assert!(
        first.json().get("request_id").is_none(),
        "the id is header-only, never in the body"
    );

    let second = app.get("/api/v1/health").await;
    let second_id = assert_generated(&second, "");
    assert_ne!(first_id, second_id, "two requests differ");

    // Readiness, the framework health route, the route
    // outside v1, a static file and a CORS preflight
    // (answered by an inner global middleware) carry it too:
    // the mechanism is the outermost layer, not per-route
    // wiring.
    let ready = app.get("/api/v1/health/ready").await;
    ready.assert_ok();
    assert_generated(&ready, "");
    header_id(&app.get("/up").await);
    header_id(&app.get("/api/version").await);
    header_id(&app.get("/favicon.ico").await);
    let preflight = app
        .request(Method::OPTIONS, "/api/v1/health")
        .header("origin", "https://allowed.example.com")
        .header("access-control-request-method", "GET")
        .await;
    preflight.assert_ok();
    assert_generated(&preflight, "");
}

#[laravel::test]
async fn a_valid_supplied_id_is_preserved_on_web_and_api(app: Application) -> laravel::Result<()> {
    let supplied = "client-req_01HXYZ.abc";

    let api = app.get("/api/v1/health").header(HEADER_NAME, supplied).await;
    api.assert_ok();
    assert_eq!(header_id(&api), supplied);

    let web = app.get("/login").header(HEADER_NAME, supplied).await;
    web.assert_ok();
    assert_eq!(header_id(&web), supplied);

    // An authenticated API endpoint, with a real token.
    let user = make_user().await?;
    let issued = api_tokens::issue(&user, "test", vec![]).await?;
    let me = app
        .get("/api/v1/me")
        .token(&issued.plain_text_token)
        .header(HEADER_NAME, supplied)
        .await;
    me.assert_ok();
    assert_eq!(header_id(&me), supplied);

    Ok(())
}

#[laravel::test]
async fn an_invalid_supplied_id_is_replaced_never_reflected(app: Application) {
    // Empty, oversized and whitespace values can travel in a
    // header; non-ASCII and control characters cannot even
    // be constructed by the test client (on the wire they
    // arrive as non-text bytes, which the middleware reads
    // as `None`) and are pinned by the unit tests of the
    // shared rule and `resolve`.
    for supplied in ["", "has space", "slash/id", "colon:id"] {
        let response = app.get("/api/v1/health").header(HEADER_NAME, supplied).await;
        response.assert_ok();
        assert_generated(&response, supplied);
    }
    let oversized = "x".repeat(request_id::MAX_LENGTH + 1);
    let response = app.get("/api/v1/health").header(HEADER_NAME, &oversized).await;
    assert_generated(&response, &oversized);

    // The longest valid value is still preserved exactly.
    let longest = "x".repeat(request_id::MAX_LENGTH);
    let response = app.get("/api/v1/health").header(HEADER_NAME, &longest).await;
    assert_eq!(header_id(&response), longest);
}

#[laravel::test]
async fn api_error_responses_carry_the_header(app: Application) -> laravel::Result<()> {
    // 401: no token on a guarded route. The envelope body is
    // unchanged and carries no request_id key.
    let unauthenticated = app.get("/api/v1/me").header(HEADER_NAME, "err-401").await;
    unauthenticated.assert_status(401);
    assert_eq!(header_id(&unauthenticated), "err-401");
    assert_eq!(unauthenticated.json()["code"], "AUTH_UNAUTHENTICATED");
    assert!(unauthenticated.json().get("request_id").is_none());

    // 403: a real token without the ability/permission pair.
    let user = make_user().await?;
    let issued = api_tokens::issue(&user, "test", vec![]).await?;
    let forbidden = app
        .get("/api/v1/units")
        .token(&issued.plain_text_token)
        .header(HEADER_NAME, "err-403")
        .await;
    forbidden.assert_status(403);
    assert_eq!(header_id(&forbidden), "err-403");

    // 404: unknown v1 route.
    let missing = app.get("/api/v1/no-such-route").await;
    missing.assert_status(404);
    assert_generated(&missing, "");

    // 422: validation on the public login.
    let invalid = app.post("/api/v1/login").json(json!({})).await;
    invalid.assert_status(422);
    assert_generated(&invalid, "");
    assert_eq!(invalid.json()["code"], "VALIDATION_FAILED");

    Ok(())
}

#[laravel::test]
async fn a_rate_limited_response_carries_the_header(app: Application) -> laravel::Result<()> {
    // The login throttle: five failures from one address,
    // then the sixth attempt is 429 with Retry-After — and
    // the correlation header, supplied value preserved.
    let user = make_user().await?;
    for _ in 0..5 {
        app.post("/api/v1/login")
            .json(json!({ "n_code": user.n_code, "password": "wrong-password" }))
            .await
            .assert_status(401);
    }
    let limited = app
        .post("/api/v1/login")
        .header(HEADER_NAME, "err-429")
        .json(json!({ "n_code": user.n_code, "password": "password" }))
        .await;
    limited.assert_status(429).assert_header_present("retry-after");
    assert_eq!(header_id(&limited), "err-429");

    Ok(())
}

#[laravel::test]
async fn web_error_responses_carry_the_header(app: Application) -> laravel::Result<()> {
    // Guest at an authenticated page: 302 to /login.
    let guest = app.get("/").header(HEADER_NAME, "web-302").await;
    guest.assert_redirect_to("/login");
    assert_eq!(header_id(&guest), "web-302");

    // Signed in without the grant: 403.
    let user = make_user().await?;
    let forbidden = app.get("/admin/users").acting_as(&user).await;
    forbidden.assert_status(403);
    assert_generated(&forbidden, "");

    // Unknown web page: 404, still not an API envelope.
    let missing = app.get("/no-such-page").await;
    missing.assert_status(404);
    assert_generated(&missing, "");

    // CSRF failure: a cross-site state-changing web request
    // without proof is refused (403 on the web surface; the
    // API logout maps the same failure to 419) before the
    // handler.
    let csrf = app
        .post("/login")
        .header("sec-fetch-site", "cross-site")
        .header(HEADER_NAME, "web-csrf")
        .form([("n_code", "0012345679"), ("password", "password")])
        .await;
    csrf.assert_status(403);
    assert_eq!(header_id(&csrf), "web-csrf");

    Ok(())
}

#[laravel::test]
async fn audit_events_share_the_request_context_id(app: Application) -> laravel::Result<()> {
    // AUD-07. No production handler calls the new writer yet
    // (migrating the current writers is task 5), so the
    // request context the middleware sets is reproduced with
    // the same accessor it uses, fed from real responses.
    let actor = make_user().await?;
    let event = || {
        AuditEvent::new(
            AuditActor::authenticated(&actor),
            AuditAction::UserUpdated,
            AuditOutcome::Success,
        )
    };

    // Outside a request context the stored id is null.
    request_id::forget_current();
    let outside = write(event()).await?;
    assert_eq!(outside.request_id, None);

    // A supplied valid id, preserved by a real response, is
    // what the context holds and the writer stores; two
    // events in that context share it.
    let supplied = "audit-req-1";
    let response = app.get("/api/v1/health").header(HEADER_NAME, supplied).await;
    assert_eq!(header_id(&response), supplied);
    request_id::set_current(&request_id::resolve([Some(supplied)]));
    assert_eq!(
        request_id::current().map(|id| id.into_string()).as_deref(),
        Some(supplied)
    );
    let first = write(event()).await?;
    let second = write(event()).await?;
    assert_eq!(first.request_id.as_deref(), Some(supplied));
    assert_eq!(second.request_id, first.request_id);

    // An explicit internal id wins over the context.
    let explicit = write(event().request_id(Some("explicit-1".to_string()))).await?;
    assert_eq!(explicit.request_id.as_deref(), Some("explicit-1"));

    // A second request (fresh generated id from a real
    // response) records a different id.
    let next_response = app.get("/api/v1/health").await;
    let next_id = header_id(&next_response);
    assert_ne!(next_id, supplied);
    request_id::set_current(&request_id::resolve([Some(next_id.as_str())]));
    let next = write(event()).await?;
    assert_eq!(next.request_id.as_deref(), Some(next_id.as_str()));

    request_id::forget_current();
    Ok(())
}
