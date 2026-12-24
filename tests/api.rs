use laravel::testing::TestResponse;
use laravel::testing::prelude::*;

// API-first phase, task 1 of 12: the `/api/v1` skeleton and the
// ADR-2 error envelope `{message, code, errors?}`. The
// testing-only error probe that pinned the envelope before any
// real endpoint existed was removed in task 5; the envelope
// shapes are now pinned through the real login/logout/me paths
// (`tests/api_auth.rs`), the ability gate
// (`tests/api_ability_gate.rs`) and the unknown-route 404 here.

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

#[laravel::test]
async fn the_v1_readiness_route_checks_the_database_without_auth(app: Application) {
    // Readiness (upstream sync task 6 of 6, #2279): separate from
    // liveness, public like it, and `200 {status: ok}` while the
    // database answers. The `503 {status: unavailable}` failure
    // shape is unit-tested beside the handler
    // (`readiness_response`), since this suite runs against a
    // live database it must not take down.
    app.get("/api/v1/health/ready")
        .await
        .assert_ok()
        .assert_json(json!({ "status": "ok" }));
}

/// Assert the exact envelope: status, `code`, a non-empty Persian
/// `message`, and no keys beyond `{message, code}`.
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
async fn an_unknown_v1_route_is_a_resource_not_found(app: Application) {
    let response = app.get("/api/v1/no-such-route").await;
    assert_envelope(&response, 404, "RESOURCE_NOT_FOUND");
}

#[laravel::test]
async fn the_removed_probes_are_gone(app: Application) {
    // Task 5 removed the error and authenticated probes when
    // login/me landed, task 8 removed the gated units probe when
    // the real units endpoints landed, and task 11 removed the
    // gated persons probe the same way; all four paths are plain
    // unknown routes now, in every environment.
    for path in [
        "/api/v1/_probe/error/validation",
        "/api/v1/_probe/authenticated",
        "/api/v1/_probe/gated/units-read",
        "/api/v1/_probe/gated/persons-read",
    ] {
        let response = app.get(path).await;
        assert_envelope(&response, 404, "RESOURCE_NOT_FOUND");
    }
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
