use laravel::testing::TestResponse;
use laravel::testing::prelude::*;

// API-first phase, task 1 of 12: the `/api/v1` skeleton and the
// ADR-2 error envelope `{message, code, errors?}`. No real endpoint
// exists yet, so the envelope is pinned through the testing-only
// error probe (`src/http/handlers/api.rs`) plus the unknown-route
// 404; the probe goes away when login/me land (task 5).

#[laravel::test]
async fn the_api_reports_laravels_version(app: Application) {
    app.get("/api/version")
        .await
        .assert_ok()
        .assert_json(json!({ "laravel": laravel::VERSION }));
}

#[laravel::test]
async fn the_v1_health_route_answers_without_auth(app: Application) {
    app.get("/api/v1/health")
        .await
        .assert_ok()
        .assert_json(json!({ "status": "ok" }));
}

/// Assert the exact envelope: status, `code`, a non-empty Persian
/// `message`, and no keys beyond `{message, code}` (plus `errors`
/// on a 422, checked by its own test).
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
async fn v1_errors_render_the_adr2_envelope(app: Application) {
    // (probe kind, status, code) — every ADR-2 code reachable
    // before the real endpoints exist.
    let cases = [
        ("invalid-credentials", 401, "AUTH_INVALID_CREDENTIALS"),
        ("unauthenticated", 401, "AUTH_UNAUTHENTICATED"),
        ("forbidden", 403, "AUTH_FORBIDDEN"),
        ("not-found", 404, "RESOURCE_NOT_FOUND"),
        ("rate-limited", 429, "RATE_LIMITED"),
        ("refresh-too-early", 400, "TOKEN_REFRESH_TOO_EARLY"),
        ("conflict", 409, "CONFLICT"),
        ("precondition-failed", 412, "PRECONDITION_FAILED"),
        ("server-error", 500, "SERVER_ERROR"),
    ];
    for (kind, status, code) in cases {
        let response = app.get(format!("/api/v1/_probe/error/{kind}")).await;
        assert_envelope(&response, status, code);
    }
}

#[laravel::test]
async fn a_v1_validation_error_carries_field_errors(app: Application) {
    let response = app.get("/api/v1/_probe/error/validation").await;
    response.assert_status(422);
    let body = response.json();
    let object = body.as_object().expect("error body is a JSON object");
    let mut keys: Vec<&str> = object.keys().map(String::as_str).collect();
    keys.sort_unstable();
    assert_eq!(keys, ["code", "errors", "message"]);
    assert_eq!(body["code"], "VALIDATION_FAILED");
    assert_eq!(body["errors"]["n_code"], json!(["کد ملی باید ۱۰ رقم و معتبر باشد."]));
}

#[laravel::test]
async fn a_v1_rate_limit_error_carries_retry_after(app: Application) {
    app.get("/api/v1/_probe/error/rate-limited")
        .await
        .assert_status(429)
        .assert_header("retry-after", "60")
        .assert_json_path("code", "RATE_LIMITED");
}

#[laravel::test]
async fn a_v1_server_error_leaks_no_internal_detail(app: Application) {
    // Tests run with APP_DEBUG on; the envelope must still hide the
    // failure's own message.
    let response = app.get("/api/v1/_probe/error/server-error").await;
    assert_envelope(&response, 500, "SERVER_ERROR");
    assert!(
        !response.text().contains("internal detail"),
        "the 500 body must not carry the failure message"
    );
}

#[laravel::test]
async fn an_unknown_v1_route_is_a_resource_not_found(app: Application) {
    let response = app.get("/api/v1/no-such-route").await;
    assert_envelope(&response, 404, "RESOURCE_NOT_FOUND");
}

#[laravel::test]
async fn errors_outside_v1_keep_their_rendering(app: Application) {
    // `/api/*` outside v1: the framework's plain `{message}` 404,
    // with no ADR-2 `code`.
    let response = app.get("/api/no-such-route").await;
    response.assert_status(404).assert_json_missing_path("code");

    // Web errors are untouched: a guest is still redirected to the
    // login page, and an unknown web page is not an API envelope.
    app.get("/").await.assert_redirect_to("/login");
    let response = app.get("/no-such-page").await;
    response.assert_status(404);
    assert!(
        !response.text().contains("RESOURCE_NOT_FOUND"),
        "web 404 must not render the API envelope"
    );
}
