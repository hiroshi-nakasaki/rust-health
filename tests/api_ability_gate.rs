use app::models::{Person, User};
use app::support::api_tokens::{
    self, AUDIT_READ, PERSONS_READ, RECORDS_READ, RECORDS_TRANSFER, RECORDS_WRITE, ROLES_READ, ROLES_WRITE,
    TICKETS_READ, TICKETS_WRITE, UNITS_READ, USERS_READ, USERS_WRITE,
};
use laravel::model::create;
use laravel::testing::TestResponse;
use laravel::testing::prelude::*;
use spatie_permission::PermissionRegistrar;

// API-first phase, task 4 of 12: the permission -> ability
// mapping (`api_token_abilities`, the single source login will
// issue from in task 5) and the ability + permission gate
// (`require_api_access`). No production endpoint is gated yet —
// units is task 8, persons is task 11 — so the gate is
// feature-tested with real tokens (`.token(...)`): the units
// pairing on the real `GET /api/v1/units` endpoint since task 8
// removed its probe, and the persons pairing on the real
// `GET /api/v1/persons` endpoint since task 11 removed the last
// probe. An ability alone never grants access
// (attenuation only): both halves are required, every request.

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

/// A user holding `permissions`, plus a real issued token
/// carrying exactly `abilities` (issued directly, not through
/// the mapping, so the gate tests can build the mismatched
/// combinations the mapping itself would never produce).
async fn user_with_token(permissions: &[&str], abilities: &[&str]) -> laravel::Result<(User, String)> {
    let user = make_user().await?;
    grant(&user, permissions).await?;
    let issued = api_tokens::issue(
        &user,
        "flutter",
        abilities.iter().map(|ability| (*ability).to_string()).collect(),
    )
    .await?;
    Ok((user, issued.plain_text_token))
}

/// Assert the exact 403 envelope: `{message, code}` and nothing
/// else, code `AUTH_FORBIDDEN` whichever half of the gate failed.
fn assert_forbidden(response: &TestResponse) {
    response.assert_status(403);
    let body = response.json();
    let object = body.as_object().expect("error body is a JSON object");
    let mut keys: Vec<&str> = object.keys().map(String::as_str).collect();
    keys.sort_unstable();
    assert_eq!(keys, ["code", "message"], "exact envelope keys");
    assert_eq!(body["code"], "AUTH_FORBIDDEN");
    assert!(
        body["message"].as_str().is_some_and(|message| !message.is_empty()),
        "message is present"
    );
}

#[laravel::test]
async fn abilities_come_only_from_the_mapped_permissions(_app: Application) -> laravel::Result<()> {
    // No mapped permission: no abilities. An unrelated
    // permission changes nothing.
    let user = make_user().await?;
    assert_eq!(api_tokens::api_token_abilities(&user).await?, Vec::<String>::new());
    grant(&user, &["map"]).await?;
    assert_eq!(api_tokens::api_token_abilities(&user).await?, Vec::<String>::new());

    // User/role management (task 2 of 12): manage_users yields
    // exactly users:read + users:write and no roles:* ability;
    // manage_roles yields exactly roles:read + roles:write and
    // no users:* ability. Without either permission neither
    // pair is minted, and holding both yields all four in
    // table order.
    let users_only = make_user().await?;
    grant(&users_only, &["manage_users"]).await?;
    assert_eq!(
        api_tokens::api_token_abilities(&users_only).await?,
        [USERS_READ, USERS_WRITE]
    );
    let roles_only = make_user().await?;
    grant(&roles_only, &["manage_roles"]).await?;
    assert_eq!(
        api_tokens::api_token_abilities(&roles_only).await?,
        [ROLES_READ, ROLES_WRITE]
    );
    let both_admin = make_user().await?;
    grant(&both_admin, &["manage_users", "manage_roles"]).await?;
    assert_eq!(
        api_tokens::api_token_abilities(&both_admin).await?,
        [USERS_READ, USERS_WRITE, ROLES_READ, ROLES_WRITE]
    );

    // organization -> units:read, then kargozini adds
    // persons:read; holding manage_personnel as well does not
    // duplicate it. Order is the table's: units, then persons.
    grant(&user, &["organization"]).await?;
    assert_eq!(api_tokens::api_token_abilities(&user).await?, [UNITS_READ]);
    grant(&user, &["kargozini"]).await?;
    assert_eq!(
        api_tokens::api_token_abilities(&user).await?,
        [UNITS_READ, PERSONS_READ]
    );
    grant(&user, &["manage_personnel"]).await?;
    let abilities = api_tokens::api_token_abilities(&user).await?;
    assert_eq!(abilities, [UNITS_READ, PERSONS_READ]);

    // Tickets (task 2 of 14) appends read + write, in table order.
    grant(&user, &["create_ticket"]).await?;
    assert_eq!(
        api_tokens::api_token_abilities(&user).await?,
        [UNITS_READ, PERSONS_READ, TICKETS_READ, TICKETS_WRITE]
    );

    // Records + Audit (task 1 of 12): view_audit yields exactly
    // audit:read, manage_records exactly records:read +
    // records:write, transfer_record_ownership exactly
    // records:transfer — none of the three permissions issues
    // another's ability, and holding all three yields the four
    // in table order. Login/refresh mint through this same
    // function, so the new abilities flow from it alone.
    let audit_only = make_user().await?;
    grant(&audit_only, &["view_audit"]).await?;
    assert_eq!(api_tokens::api_token_abilities(&audit_only).await?, [AUDIT_READ]);
    let records_only = make_user().await?;
    grant(&records_only, &["manage_records"]).await?;
    assert_eq!(
        api_tokens::api_token_abilities(&records_only).await?,
        [RECORDS_READ, RECORDS_WRITE]
    );
    let transfer_only = make_user().await?;
    grant(&transfer_only, &["transfer_record_ownership"]).await?;
    assert_eq!(
        api_tokens::api_token_abilities(&transfer_only).await?,
        [RECORDS_TRANSFER]
    );
    let all_three = make_user().await?;
    grant(
        &all_three,
        &["view_audit", "manage_records", "transfer_record_ownership"],
    )
    .await?;
    assert_eq!(
        api_tokens::api_token_abilities(&all_three).await?,
        [AUDIT_READ, RECORDS_READ, RECORDS_WRITE, RECORDS_TRANSFER]
    );

    // Each persons permission on its own is enough (any-of).
    let kargozini_only = make_user().await?;
    grant(&kargozini_only, &["kargozini"]).await?;
    assert_eq!(api_tokens::api_token_abilities(&kargozini_only).await?, [PERSONS_READ]);

    let manager_only = make_user().await?;
    grant(&manager_only, &["manage_personnel"]).await?;
    assert_eq!(api_tokens::api_token_abilities(&manager_only).await?, [PERSONS_READ]);

    Ok(())
}

#[laravel::test]
async fn the_gate_needs_both_the_ability_and_the_permission(app: Application) -> laravel::Result<()> {
    // Both halves: through, to the real units list (empty
    // scope, so an empty page — the gate is what is pinned).
    let (_user, token) = user_with_token(&["organization"], &[UNITS_READ]).await?;
    let response = app.get("/api/v1/units").token(&token).await;
    response.assert_ok();
    assert_eq!(response.json()["data"], json!([]));

    // Ability only (attenuation: the token alone grants
    // nothing): 403.
    let (_user, token) = user_with_token(&[], &[UNITS_READ]).await?;
    assert_forbidden(&app.get("/api/v1/units").token(&token).await);

    // Permission only — token with an unrelated ability, with
    // no abilities, and with a wildcard (not supported in v1):
    // all 403.
    for abilities in [&[PERSONS_READ][..], &[][..], &["*"][..]] {
        let (_user, token) = user_with_token(&["organization"], abilities).await?;
        assert_forbidden(&app.get("/api/v1/units").token(&token).await);
    }

    // Neither half: 403.
    let (_user, token) = user_with_token(&[], &[]).await?;
    assert_forbidden(&app.get("/api/v1/units").token(&token).await);

    // No token at all never reaches the gate: the guard's 401.
    let response = app.get("/api/v1/units").await;
    response.assert_status(401);
    assert_eq!(response.json()["code"], "AUTH_UNAUTHENTICATED");

    Ok(())
}

#[laravel::test]
async fn the_persons_gate_accepts_either_permission(app: Application) -> laravel::Result<()> {
    // Any-of: kargozini or manage_personnel, each with the
    // persons:read ability, passes (empty scope, so an empty
    // page — the gate is what is pinned).
    for permission in ["kargozini", "manage_personnel"] {
        let (_user, token) = user_with_token(&[permission], &[PERSONS_READ]).await?;
        let response = app.get("/api/v1/persons").token(&token).await;
        response.assert_ok();
        assert_eq!(response.json()["data"], json!([]));
    }

    // An unrelated permission does not substitute, and the
    // units ability does not open the persons gate.
    let (_user, token) = user_with_token(&["organization"], &[PERSONS_READ]).await?;
    assert_forbidden(&app.get("/api/v1/persons").token(&token).await);

    let (_user, token) = user_with_token(&["kargozini"], &[UNITS_READ]).await?;
    assert_forbidden(&app.get("/api/v1/persons").token(&token).await);

    Ok(())
}

#[laravel::test]
async fn acting_as_without_a_token_fails_closed(app: Application) -> laravel::Result<()> {
    // `Authenticate::via` skips the guard under `acting_as`, so
    // there is no current token in the context. Even a user
    // holding both permissions gets 403, never a pass — gated
    // API routes are reachable only with a real token.
    let user = make_user().await?;
    grant(&user, &["organization", "kargozini", "create_ticket"]).await?;

    assert_forbidden(&app.get("/api/v1/units").acting_as(&user).await);
    assert_forbidden(&app.get("/api/v1/persons").acting_as(&user).await);
    assert_forbidden(&app.get("/api/v1/tickets/meta").acting_as(&user).await);

    Ok(())
}
