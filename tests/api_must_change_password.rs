use app::models::{ActivityLog, Person, User};
use app::support::api_tokens;
use laravel::db::{self, col, values};
use laravel::model::create;
use laravel::testing::TestResponse;
use laravel::testing::prelude::*;
use spatie_permission::PermissionRegistrar;

// User/role management task 9 of 12: `must_change_password`
// enforcement. A flagged account (admin-created or
// admin-reset, task 3) is restricted to the password change
// itself on both surfaces until it changes the handed-over
// password: the API token reaches only `GET /me`,
// `POST /auth/password/change` and `POST /logout` (refresh
// and every gated route answer 403 `PASSWORD_CHANGE_REQUIRED`,
// the flag read fresh from the database per request), and the
// web session is redirected to `/change-password` from every
// other authenticated page. The change itself follows the
// shared contract (identity v0.8 sections 8 and 13): current
// password verified, new password under policy, every token
// revoked, one `password_change` audit row, no raw password
// anywhere. Real tokens (`.token(...)`) throughout;
// `acting_as` appears only to pin the unchanged fail-closed
// behavior when no current token exists.

const CURRENT: &str = "handed-over-password";
const NEW: &str = "my-own-new-password";

async fn make_user(flagged: bool) -> laravel::Result<User> {
    let person = Person::factory().create().await?;
    let user = create!(User::factory() {
        n_code: person.n_code,
        password: CURRENT,
    })
    .await?;
    if flagged {
        set_flag(&user, true).await?;
    }
    Ok(user)
}

async fn set_flag(user: &User, flagged: bool) -> laravel::Result<()> {
    db::table("users")
        .filter(col("id").eq(user.id))
        .update(values! { must_change_password: flagged })
        .await?;
    Ok(())
}

async fn flag_of(user: &User) -> laravel::Result<bool> {
    let flag: Option<bool> = db::table("users")
        .filter(col("id").eq(user.id))
        .value("must_change_password")
        .await?;
    Ok(flag.expect("the user row exists"))
}

async fn grant(user: &User, permissions: &[&str]) -> laravel::Result<()> {
    let registrar = laravel::resolve::<PermissionRegistrar>().await?;
    for permission in permissions {
        registrar.for_model(user)?.give_permission_to(*permission).await?;
    }
    Ok(())
}

async fn login(app: &Application, user: &User, password: &str) -> TestResponse {
    app.post("/api/v1/login")
        .json(json!({ "n_code": user.n_code, "password": password }))
        .await
}

fn token_of(response: &TestResponse) -> String {
    response.assert_status(200);
    response.json()["token"]
        .as_str()
        .expect("login returns a token")
        .to_string()
}

fn assert_envelope(response: &TestResponse, status: u16, code: &str) -> serde_json::Value {
    response.assert_status(status);
    let body = response.json();
    let object = body.as_object().expect("error body is a JSON object");
    let mut keys: Vec<&str> = object.keys().map(String::as_str).collect();
    keys.sort_unstable();
    assert_eq!(keys, ["code", "message"], "exact envelope keys for {code}");
    assert_eq!(body["code"], code);
    body
}

fn assert_field_error(response: &TestResponse, code: &str, field: &str) {
    response.assert_status(422);
    let body = response.json();
    assert_eq!(body["code"], code, "422 code for {field}");
    assert!(
        body["errors"][field]
            .as_array()
            .is_some_and(|messages| !messages.is_empty()),
        "errors.{field} names the field: {body}"
    );
}

async fn change(app: &Application, token: &str, current: &str, new: &str) -> TestResponse {
    app.post("/api/v1/auth/password/change")
        .token(token)
        .json(json!({ "current_password": current, "new_password": new }))
        .await
}

#[laravel::test]
async fn a_flagged_token_reaches_only_me_change_and_logout(app: Application) -> laravel::Result<()> {
    let user = make_user(true).await?;
    grant(&user, &["manage_users", "manage_roles"]).await?;

    // Login still mints a token, and both it and /me carry the
    // flag; n_code stays masked.
    let response = login(&app, &user, CURRENT).await;
    assert_eq!(response.json()["must_change_password"], true);
    let token = token_of(&response);
    let me = app.get("/api/v1/me").token(&token).await;
    me.assert_ok();
    assert_eq!(me.json()["must_change_password"], true);
    assert_ne!(me.json()["n_code"], user.n_code, "n_code stays masked");

    // A gated read and a gated write are both refused with the
    // must-change code, whatever the token's abilities — the
    // middleware sits before the ability gate.
    assert_envelope(
        &app.get("/api/v1/users").token(&token).await,
        403,
        "PASSWORD_CHANGE_REQUIRED",
    );
    assert_envelope(
        &app.post("/api/v1/roles")
            .token(&token)
            .json(json!({ "name": "auditor" }))
            .await,
        403,
        "PASSWORD_CHANGE_REQUIRED",
    );

    // Refresh is blocked too: a restricted token cannot be
    // rotated into a fresh one.
    assert_envelope(
        &app.post("/api/v1/token/refresh").token(&token).await,
        403,
        "PASSWORD_CHANGE_REQUIRED",
    );

    // Health stays public, and logout works while flagged.
    app.get("/api/v1/health").await.assert_ok();
    app.post("/api/v1/logout").token(&token).await.assert_ok();
    assert_envelope(&app.get("/api/v1/me").token(&token).await, 401, "AUTH_UNAUTHENTICATED");

    Ok(())
}

#[laravel::test]
async fn the_flag_is_read_fresh_from_the_database_per_request(app: Application) -> laravel::Result<()> {
    let user = make_user(false).await?;
    grant(&user, &["manage_users"]).await?;
    let token = token_of(&login(&app, &user, CURRENT).await);

    app.get("/api/v1/users").token(&token).await.assert_ok();

    // An admin reset sets the flag after the token was issued:
    // the very next request is restricted, no re-login needed.
    set_flag(&user, true).await?;
    assert_envelope(
        &app.get("/api/v1/users").token(&token).await,
        403,
        "PASSWORD_CHANGE_REQUIRED",
    );
    let me = app.get("/api/v1/me").token(&token).await;
    assert_eq!(me.json()["must_change_password"], true);

    // Clearing it lifts the restriction just as immediately.
    set_flag(&user, false).await?;
    app.get("/api/v1/users").token(&token).await.assert_ok();

    Ok(())
}

#[laravel::test]
async fn wrong_current_and_policy_failures_keep_the_flag_and_the_token(app: Application) -> laravel::Result<()> {
    let user = make_user(true).await?;
    grant(&user, &["manage_users"]).await?;
    let token = token_of(&login(&app, &user, CURRENT).await);

    // Wrong current password: the identity code, naming the field.
    assert_field_error(
        &change(&app, &token, "not-the-password", NEW).await,
        "CURRENT_PASSWORD_INVALID",
        "current_password",
    );

    // Policy failures: too short, over the 1024 cap, and the
    // handed-over password "changed" into itself.
    assert_field_error(
        &change(&app, &token, CURRENT, "short").await,
        "PASSWORD_POLICY_FAILED",
        "new_password",
    );
    assert_field_error(
        &change(&app, &token, CURRENT, &"x".repeat(1025)).await,
        "PASSWORD_POLICY_FAILED",
        "new_password",
    );
    assert_field_error(
        &change(&app, &token, CURRENT, CURRENT).await,
        "PASSWORD_POLICY_FAILED",
        "new_password",
    );

    // Structural problems keep the plain validation code:
    // unknown fields are named, missing fields are named, a
    // non-object body names `body`.
    assert_field_error(
        &app.post("/api/v1/auth/password/change")
            .token(&token)
            .json(json!({
                "current_password": CURRENT,
                "new_password": NEW,
                "password_confirmation": NEW,
            }))
            .await,
        "VALIDATION_FAILED",
        "password_confirmation",
    );
    assert_field_error(
        &app.post("/api/v1/auth/password/change")
            .token(&token)
            .json(json!({ "current_password": CURRENT }))
            .await,
        "VALIDATION_FAILED",
        "new_password",
    );
    assert_field_error(
        &app.post("/api/v1/auth/password/change")
            .token(&token)
            .json(json!(["not", "an", "object"]))
            .await,
        "VALIDATION_FAILED",
        "body",
    );

    // Nothing changed: the flag is still set, the token still
    // works on the exempt routes, and gated routes still refuse.
    assert!(flag_of(&user).await?);
    app.get("/api/v1/me").token(&token).await.assert_ok();
    assert_envelope(
        &app.get("/api/v1/users").token(&token).await,
        403,
        "PASSWORD_CHANGE_REQUIRED",
    );
    assert_eq!(
        ActivityLog::query()
            .filter(ActivityLog::user_id.eq(user.id))
            .filter(ActivityLog::activity_type.eq("password_change"))
            .count()
            .await?,
        0,
        "a refused change writes no audit row"
    );

    Ok(())
}

#[laravel::test]
async fn a_successful_change_clears_the_flag_revokes_every_token_and_audits(app: Application) -> laravel::Result<()> {
    let user = make_user(true).await?;
    grant(&user, &["manage_users"]).await?;
    let token = token_of(&login(&app, &user, CURRENT).await);
    // A second live token (another device) must die too.
    let other = api_tokens::issue(&user, "second-device", vec!["users:read".to_string()])
        .await?
        .plain_text_token;

    let response = app
        .post("/api/v1/auth/password/change")
        .token(&token)
        .header("user-agent", "must-change-test-agent")
        .json(json!({ "current_password": CURRENT, "new_password": NEW }))
        .await;
    response.assert_ok();
    let body = response.json();
    let object = body.as_object().expect("change body is a JSON object");
    assert_eq!(object.keys().collect::<Vec<_>>(), ["message"], "200 {{message}} only");

    assert!(!flag_of(&user).await?, "the flag is cleared");

    // Every token is revoked, the current one included.
    assert_envelope(&app.get("/api/v1/me").token(&token).await, 401, "AUTH_UNAUTHENTICATED");
    assert_envelope(&app.get("/api/v1/me").token(&other).await, 401, "AUTH_UNAUTHENTICATED");

    // Exactly one audit row, the web flow's type, with ip and
    // user-agent, the flag transition as booleans, and no
    // password material anywhere in it.
    let rows = ActivityLog::query()
        .filter(ActivityLog::user_id.eq(user.id))
        .filter(ActivityLog::activity_type.eq("password_change"))
        .get()
        .await?;
    assert_eq!(rows.len(), 1);
    let row = &rows[0];
    assert_eq!(row.subject_type.as_deref(), Some("User"));
    assert_eq!(row.subject_id, Some(user.id));
    assert!(row.ip_address.is_some(), "the audit row carries the ip");
    assert_eq!(row.user_agent.as_deref(), Some("must-change-test-agent"));
    assert_eq!(
        row.old_values,
        Some(json!({ "user_id": user.id, "must_change_password": true }))
    );
    assert_eq!(
        row.new_values,
        Some(json!({ "user_id": user.id, "must_change_password": false }))
    );
    let serialized = format!("{:?}", row);
    assert!(!serialized.contains(CURRENT), "no current password in the audit row");
    assert!(!serialized.contains(NEW), "no new password in the audit row");

    // The old password no longer logs in; the new one gives
    // full access with the flag down.
    assert_envelope(&login(&app, &user, CURRENT).await, 401, "AUTH_INVALID_CREDENTIALS");
    let response = login(&app, &user, NEW).await;
    assert_eq!(response.json()["must_change_password"], false);
    let fresh = token_of(&response);
    let me = app.get("/api/v1/me").token(&fresh).await;
    assert_eq!(me.json()["must_change_password"], false);
    app.get("/api/v1/users").token(&fresh).await.assert_ok();

    Ok(())
}

#[laravel::test]
async fn an_unflagged_user_is_unaffected_and_may_change_voluntarily(app: Application) -> laravel::Result<()> {
    let user = make_user(false).await?;
    grant(&user, &["manage_users"]).await?;
    let response = login(&app, &user, CURRENT).await;
    assert_eq!(response.json()["must_change_password"], false);
    let token = token_of(&response);

    let me = app.get("/api/v1/me").token(&token).await;
    assert_eq!(me.json()["must_change_password"], false);
    app.get("/api/v1/users").token(&token).await.assert_ok();
    // Refresh answers its own too-early refusal, not the
    // must-change one.
    assert_envelope(
        &app.post("/api/v1/token/refresh").token(&token).await,
        400,
        "TOKEN_REFRESH_TOO_EARLY",
    );

    // The endpoint is not flagged-only: a voluntary change
    // works the same way and revokes the current token.
    change(&app, &token, CURRENT, NEW).await.assert_ok();
    assert!(!flag_of(&user).await?);
    assert_envelope(&app.get("/api/v1/me").token(&token).await, 401, "AUTH_UNAUTHENTICATED");
    let fresh = token_of(&login(&app, &user, NEW).await);
    app.get("/api/v1/users").token(&fresh).await.assert_ok();

    Ok(())
}

#[laravel::test]
async fn acting_as_without_a_current_token_fails_closed_unchanged(app: Application) -> laravel::Result<()> {
    // Even flagged and fully permissioned, no current token
    // means the answers are exactly what they were before
    // task 9: the gate's 403 AUTH_FORBIDDEN on gated routes
    // (never PASSWORD_CHANGE_REQUIRED) and the self-scoped 401.
    let user = make_user(true).await?;
    grant(&user, &["manage_users"]).await?;

    assert_envelope(&app.get("/api/v1/users").acting_as(&user).await, 403, "AUTH_FORBIDDEN");
    assert_envelope(
        &app.get("/api/v1/me").acting_as(&user).await,
        401,
        "AUTH_UNAUTHENTICATED",
    );
    assert_envelope(
        &app.post("/api/v1/token/refresh").acting_as(&user).await,
        401,
        "AUTH_UNAUTHENTICATED",
    );
    assert_envelope(
        &app.post("/api/v1/auth/password/change")
            .acting_as(&user)
            .json(json!({ "current_password": CURRENT, "new_password": NEW }))
            .await,
        401,
        "AUTH_UNAUTHENTICATED",
    );
    assert!(flag_of(&user).await?, "acting_as changed nothing");

    Ok(())
}

#[laravel::test]
async fn five_wrong_current_passwords_lock_the_change(app: Application) -> laravel::Result<()> {
    let user = make_user(true).await?;
    let token = token_of(&login(&app, &user, CURRENT).await);

    // Policy refusals burn no budget (validation first, as on
    // the web): five of them leave the throttle untouched.
    for _ in 0..5 {
        assert_field_error(
            &change(&app, &token, CURRENT, "short").await,
            "PASSWORD_POLICY_FAILED",
            "new_password",
        );
    }

    // Five wrong current-password guesses burn it.
    for _ in 0..5 {
        assert_field_error(
            &change(&app, &token, "not-the-password", NEW).await,
            "CURRENT_PASSWORD_INVALID",
            "current_password",
        );
    }

    // Even the correct current password is now refused, with
    // Retry-After, and nothing changed.
    let locked = change(&app, &token, CURRENT, NEW).await;
    assert_envelope(&locked, 429, "RATE_LIMITED");
    assert!(locked.header("retry-after").is_some(), "429 carries Retry-After");
    assert!(flag_of(&user).await?);
    app.get("/api/v1/me").token(&token).await.assert_ok();

    Ok(())
}

async fn web_login(app: &Application, user: &User) -> TestResponse {
    app.post("/login")
        .form([("n_code", user.n_code.as_str()), ("password", CURRENT)])
        .await
}

#[laravel::test]
async fn a_flagged_web_user_is_redirected_until_the_password_is_changed(app: Application) -> laravel::Result<()> {
    let user = make_user(true).await?;
    // An API token issued before the web change must be revoked
    // by it, as before task 9.
    let token = token_of(&login(&app, &user, CURRENT).await);

    let session = web_login(&app, &user).await;
    session.assert_redirect_to("/");

    // Every authenticated page redirects to the form; the form
    // itself answers (no loop).
    app.get("/")
        .with_cookies_from(&session)
        .await
        .assert_redirect_to("/change-password");
    app.get("/units")
        .with_cookies_from(&session)
        .await
        .assert_redirect_to("/change-password");
    app.get("/change-password")
        .with_cookies_from(&session)
        .await
        .assert_ok()
        .assert_inertia()
        .component("auth/ChangePassword");

    // Changing it clears the flag, keeps the existing audit
    // row and token revocation, and normal access returns.
    let changed = app
        .post("/change-password")
        .with_cookies_from(&session)
        .from("/change-password")
        .form([
            ("current_password", CURRENT),
            ("password", NEW),
            ("password_confirmation", NEW),
        ])
        .await;
    changed.assert_redirect_to("/change-password");
    assert!(!flag_of(&user).await?, "the web change clears the flag");
    app.get("/").with_cookies_from(&changed).await.assert_ok();
    assert_envelope(&app.get("/api/v1/me").token(&token).await, 401, "AUTH_UNAUTHENTICATED");
    assert_eq!(
        ActivityLog::query()
            .filter(ActivityLog::user_id.eq(user.id))
            .filter(ActivityLog::activity_type.eq("password_change"))
            .count()
            .await?,
        1,
        "the web audit row is kept"
    );

    Ok(())
}

#[laravel::test]
async fn web_logout_works_while_flagged_and_unflagged_users_see_no_change(app: Application) -> laravel::Result<()> {
    let flagged = make_user(true).await?;
    let session = web_login(&app, &flagged).await;
    let logged_out = app.post("/logout").with_cookies_from(&session).await;
    logged_out.assert_redirect_to("/");
    app.get("/")
        .with_cookies_from(&logged_out)
        .await
        .assert_redirect_to("/login");

    let unflagged = make_user(false).await?;
    let session = web_login(&app, &unflagged).await;
    app.get("/").with_cookies_from(&session).await.assert_ok();
    app.get("/change-password")
        .with_cookies_from(&session)
        .await
        .assert_ok();

    Ok(())
}

#[laravel::test]
async fn a_flagged_user_can_cookie_log_out_of_the_api(app: Application) -> laravel::Result<()> {
    // The cookie branch of POST /api/v1/logout (#2448) is exempt
    // from must-change enforcement like the Bearer branch: a
    // flagged session can always log out.
    let flagged = make_user(true).await?;
    let session = web_login(&app, &flagged).await;

    let response = app.post("/api/v1/logout").with_cookies_from(&session).await;
    response.assert_status(200);
    response.assert_header("clear-site-data", "\"cache\"");
    assert_eq!(response.json(), json!({ "message": "با موفقیت خارج شدید." }));
    app.get("/")
        .with_cookies_from(&response)
        .await
        .assert_redirect_to("/login");

    Ok(())
}
