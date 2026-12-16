use std::sync::atomic::{AtomicU32, Ordering};

use app::models::{Person, Region, Ticket, TicketPolicy, Unit, UnitType, User, UserUnit};
use app::support::api_tokens::{self, TICKETS_READ, TICKETS_WRITE};
use app::support::{national_code, tickets};
use laravel::model::{create, joined};
use laravel::testing::TestResponse;
use laravel::testing::prelude::*;
use spatie_permission::PermissionRegistrar;

// Tickets section, task 2 of 14: the access layer and the two
// create-preparation endpoints — `tickets:read`/`tickets:write`
// abilities, `TicketPolicy` scope, the one eligible-destination
// predicate, `GET /api/v1/tickets/meta` and
// `GET /api/v1/tickets/target-units` behind `tickets:write` +
// `create_ticket`. No ticket read/create endpoint yet (tasks 3
// and 4). Every request carries a real token (`.token(...)`);
// `acting_as` appears only to pin fail-closed.

const DTO_KEYS: [&str; 8] = [
    "id",
    "name",
    "parent_id",
    "parent_name",
    "region_id",
    "region_name",
    "unit_type_id",
    "unit_type_name",
];

async fn make_user_in(unit_id: Option<i64>) -> laravel::Result<User> {
    static NEXT: AtomicU32 = AtomicU32::new(300_000_000);
    let prefix = NEXT.fetch_add(1, Ordering::SeqCst);
    let person = create!(Person {
        n_code: national_code::with_check_digit(prefix),
        f_name: "کاربر".to_string(),
        l_name: "تیکت".to_string(),
        u_id: unit_id,
    })
    .await?;
    create!(User::factory() {
        n_code: person.n_code,
        password: "password",
    })
    .await
}

async fn make_user() -> laravel::Result<User> {
    make_user_in(None).await
}

async fn grant(user: &User, permissions: &[&str]) -> laravel::Result<()> {
    let registrar = laravel::resolve::<PermissionRegistrar>().await?;
    for permission in permissions {
        registrar.for_model(user)?.give_permission_to(*permission).await?;
    }
    Ok(())
}

async fn assign_role(user: &User, role: &str) -> laravel::Result<()> {
    let registrar = laravel::resolve::<PermissionRegistrar>().await?;
    let role = registrar.find_role(role, "web", None).await?;
    registrar.for_model(user)?.assign_role(&role).await?;
    Ok(())
}

/// A user holding `permissions`, plus a real token carrying
/// exactly `abilities` (issued directly so mismatched gate
/// combinations can be built).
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

async fn token_for(user: &User, abilities: &[&str]) -> laravel::Result<String> {
    let issued = api_tokens::issue(
        user,
        "flutter",
        abilities.iter().map(|ability| (*ability).to_string()).collect(),
    )
    .await?;
    Ok(issued.plain_text_token)
}

async fn make_unit(name: &str, can_receive_tickets: bool, is_active: bool) -> laravel::Result<Unit> {
    create!(Unit {
        name: name.to_string(),
        can_receive_tickets,
        is_active,
    })
    .await
}

async fn attach_to(user: &User, unit_id: i64) -> laravel::Result<()> {
    user.units()
        .attach((
            unit_id,
            joined!(UserUnit {
                role: "staff",
                is_primary: false
            }),
        ))
        .await?;
    Ok(())
}

fn assert_forbidden(response: &TestResponse) {
    response.assert_status(403);
    let body = response.json();
    let object = body.as_object().expect("error body is a JSON object");
    let mut keys: Vec<&str> = object.keys().map(String::as_str).collect();
    keys.sort_unstable();
    assert_eq!(keys, ["code", "message"], "exact envelope keys");
    assert_eq!(body["code"], "AUTH_FORBIDDEN");
}

fn ids(response: &TestResponse) -> Vec<i64> {
    response.assert_ok();
    response.json()["data"]
        .as_array()
        .expect("data is a list")
        .iter()
        .map(|unit| unit["id"].as_i64().expect("id is a number"))
        .collect()
}

#[laravel::test]
async fn ticket_abilities_come_only_from_ticket_permissions(_app: Application) -> laravel::Result<()> {
    // No ticket permission: neither ability, whatever else held.
    let user = make_user().await?;
    assert_eq!(api_tokens::api_token_abilities(&user).await?, Vec::<String>::new());
    grant(&user, &["manage_users", "organization"]).await?;
    // manage_users yields the users:* pair (user/role management
    // task 2) but still no ticket ability.
    assert_eq!(
        api_tokens::api_token_abilities(&user).await?,
        ["units:read", "users:read", "users:write"]
    );

    // Each read permission on its own yields read only.
    for permission in ["view_assigned_tickets", "view_all_tickets"] {
        let user = make_user().await?;
        grant(&user, &[permission]).await?;
        assert_eq!(api_tokens::api_token_abilities(&user).await?, [TICKETS_READ]);
    }

    // create_ticket alone (the `user` role) yields read + write —
    // the deliberate deviation from h-dashboard.
    let plain = make_user().await?;
    assign_role(&plain, "user").await?;
    assert_eq!(
        api_tokens::api_token_abilities(&plain).await?,
        [TICKETS_READ, TICKETS_WRITE]
    );

    // expert (create + view_assigned) the same, no duplicates.
    let expert = make_user().await?;
    assign_role(&expert, "expert").await?;
    assert_eq!(
        api_tokens::api_token_abilities(&expert).await?,
        [TICKETS_READ, TICKETS_WRITE]
    );

    // manage_unit_tickets alone also yields read + write.
    let manager = make_user().await?;
    grant(&manager, &["manage_unit_tickets"]).await?;
    assert_eq!(
        api_tokens::api_token_abilities(&manager).await?,
        [TICKETS_READ, TICKETS_WRITE]
    );

    Ok(())
}

#[laravel::test]
async fn meta_and_target_units_need_both_gate_halves(app: Application) -> laravel::Result<()> {
    for path in ["/api/v1/tickets/meta", "/api/v1/tickets/target-units"] {
        // Both halves: through.
        let (_user, token) = user_with_token(&["create_ticket"], &[TICKETS_WRITE]).await?;
        app.get(path).token(&token).await.assert_ok();

        // Ability only (attenuation): 403.
        let (_user, token) = user_with_token(&[], &[TICKETS_WRITE]).await?;
        assert_forbidden(&app.get(path).token(&token).await);

        // Permission only — read ability, no ability, wildcard: 403.
        for abilities in [&[TICKETS_READ][..], &[][..], &["*"][..]] {
            let (_user, token) = user_with_token(&["create_ticket"], abilities).await?;
            assert_forbidden(&app.get(path).token(&token).await);
        }

        // manage_unit_tickets issues tickets:write but does not
        // pass this permission gate (create_ticket only).
        let (_user, token) = user_with_token(&["manage_unit_tickets"], &[TICKETS_WRITE]).await?;
        assert_forbidden(&app.get(path).token(&token).await);

        // No token at all: the guard's 401.
        let response = app.get(path).await;
        response.assert_status(401);
        assert_eq!(response.json()["code"], "AUTH_UNAUTHENTICATED");

        // acting_as without a current token fails closed.
        let user = make_user().await?;
        grant(&user, &["create_ticket"]).await?;
        assert_forbidden(&app.get(path).acting_as(&user).await);
    }

    Ok(())
}

#[laravel::test]
async fn meta_returns_the_exact_official_vocabulary(app: Application) -> laravel::Result<()> {
    let (_user, token) = user_with_token(&["create_ticket"], &[TICKETS_WRITE]).await?;

    let response = app.get("/api/v1/tickets/meta").token(&token).await;
    response.assert_ok();
    assert_eq!(
        response.json(),
        json!({
            "data": {
                "statuses": [
                    {"value": "created", "label": "جدید"},
                    {"value": "forwarded", "label": "ارجاع شده"},
                    {"value": "accepted", "label": "در حال پیگیری"},
                    {"value": "completed", "label": "پایان یافته"},
                    {"value": "rejected", "label": "رد شده"},
                ],
                "priorities": [
                    {"value": "low", "label": "کم‌اهمیت"},
                    {"value": "normal", "label": "عادی"},
                    {"value": "urgent", "label": "فوری"},
                ],
            }
        })
    );

    Ok(())
}

#[laravel::test]
async fn target_units_lists_only_eligible_destinations(app: Application) -> laravel::Result<()> {
    let own = make_unit("واحد خودم", true, true).await?;
    let parent = make_unit("واحد والد", false, true).await?;
    let unit_type = UnitType::factory().create().await?;
    let region = create!(Region {
        name: "منطقه تست".to_string(),
        region_type: "county".to_string(),
    })
    .await?;
    let eligible = create!(Unit {
        name: "مرکز بهداشت الف".to_string(),
        can_receive_tickets: true,
        is_active: true,
        unit_type_id: Some(unit_type.id),
        parent_id: Some(parent.id),
        region_id: Some(region.id),
    })
    .await?;
    let eligible_outside_scope = make_unit("مرکز بهداشت ب", true, true).await?;
    let inactive = make_unit("واحد غیرفعال", true, false).await?;
    let not_receiving = make_unit("واحد بدون دریافت", false, true).await?;

    // The caller sits in `own` and is a member of nothing else:
    // eligible units outside their scope still list (cross-unit),
    // their own unit never does.
    let user = make_user_in(Some(own.id)).await?;
    grant(&user, &["create_ticket"]).await?;
    let token = token_for(&user, &[TICKETS_WRITE]).await?;

    let response = app.get("/api/v1/tickets/target-units").token(&token).await;
    assert_eq!(ids(&response), [eligible.id, eligible_outside_scope.id]);
    let body = response.json();
    assert_eq!(body["meta"]["total"], 2);
    assert_eq!(body["meta"]["per_page"], 20);
    assert_eq!(body["meta"]["current_page"], 1);
    assert_eq!(body["meta"]["last_page"], 1);
    assert!(body["links"]["first"].as_str().is_some());
    assert!(body["links"]["last"].as_str().is_some());
    assert_eq!(body["links"]["prev"], json!(null));
    assert_eq!(body["links"]["next"], json!(null));

    // Exact DTO, relation names filled.
    let first = &body["data"][0];
    let object = first.as_object().expect("unit is a JSON object");
    let mut keys: Vec<&str> = object.keys().map(String::as_str).collect();
    keys.sort_unstable();
    assert_eq!(keys, DTO_KEYS, "exact DTO keys, nothing extra");
    assert_eq!(first["name"], "مرکز بهداشت الف");
    assert_eq!(first["unit_type_id"], unit_type.id);
    assert_eq!(first["unit_type_name"], unit_type.name);
    assert_eq!(first["parent_id"], parent.id);
    assert_eq!(first["parent_name"], "واحد والد");
    assert_eq!(first["region_id"], region.id);
    assert_eq!(first["region_name"], "منطقه تست");
    // Absent relations are null, not missing.
    let second = &body["data"][1];
    assert_eq!(second["unit_type_id"], json!(null));
    assert_eq!(second["unit_type_name"], json!(null));
    assert_eq!(second["parent_name"], json!(null));
    assert_eq!(second["region_name"], json!(null));

    // The picker and the validator are the same predicate.
    for unit in [&own, &eligible, &eligible_outside_scope, &inactive, &not_receiving] {
        assert_eq!(
            tickets::is_eligible_target(&user, unit.id).await?,
            [eligible.id, eligible_outside_scope.id].contains(&unit.id),
            "validator agrees with picker for {}",
            unit.name
        );
    }
    assert_eq!(
        tickets::eligible_target_unit_ids(&user).await?,
        [eligible.id, eligible_outside_scope.id]
    );

    // Search narrows by name; pagination pages strictly.
    let response = app
        .get("/api/v1/tickets/target-units?search=مرکز%20الف")
        .token(&token)
        .await;
    assert_eq!(ids(&response), [eligible.id]);

    let response = app
        .get("/api/v1/tickets/target-units?per_page=1&page=2")
        .token(&token)
        .await;
    assert_eq!(ids(&response), [eligible_outside_scope.id]);
    let body = response.json();
    assert_eq!(body["meta"]["last_page"], 2);
    assert!(body["links"]["prev"].as_str().is_some());
    assert_eq!(body["links"]["next"], json!(null));

    for (query, field) in [
        ("per_page=0", "per_page"),
        ("per_page=101", "per_page"),
        ("per_page=abc", "per_page"),
        ("page=0", "page"),
        ("page=-1", "page"),
        ("page=abc", "page"),
    ] {
        let response = app
            .get(format!("/api/v1/tickets/target-units?{query}"))
            .token(&token)
            .await;
        response.assert_status(422);
        let body = response.json();
        assert_eq!(body["code"], "VALIDATION_FAILED", "{query}");
        assert!(
            body["errors"][field]
                .as_array()
                .is_some_and(|messages| !messages.is_empty()),
            "errors.{field} for {query}: {body}"
        );
    }

    // A creator with no unit of their own has no exclusion.
    let unitless = make_user().await?;
    grant(&unitless, &["create_ticket"]).await?;
    let token = token_for(&unitless, &[TICKETS_WRITE]).await?;
    let response = app.get("/api/v1/tickets/target-units").token(&token).await;
    assert_eq!(ids(&response), [own.id, eligible.id, eligible_outside_scope.id]);

    Ok(())
}

#[laravel::test]
async fn ticket_policy_view_manage_create(_app: Application) -> laravel::Result<()> {
    let destination = make_unit("واحد مقصد", true, true).await?;
    let other_unit = make_unit("واحد دیگر", true, true).await?;
    let creator = make_user().await?;
    let assignee = make_user().await?;
    let ticket = create!(Ticket {
        ticket_code: "T-POLICY01".to_string(),
        user_id: Some(creator.id),
        unit_id: destination.id,
        subject: "موضوع".to_string(),
        content: "متن".to_string(),
        current_assignee_id: Some(assignee.id),
    })
    .await?;

    // Creator and assignee view with no permission and no scope.
    assert!(TicketPolicy::view(&creator, &ticket).await?);
    assert!(TicketPolicy::view(&assignee, &ticket).await?);

    // A stranger with no permission does not.
    let stranger = make_user().await?;
    assert!(!TicketPolicy::view(&stranger, &ticket).await?);

    // view_* + destination in scope views; view_* alone does not;
    // scope alone does not.
    for permission in ["view_assigned_tickets", "view_all_tickets"] {
        let viewer = make_user().await?;
        grant(&viewer, &[permission]).await?;
        assert!(!TicketPolicy::view(&viewer, &ticket).await?, "{permission} w/o scope");
        attach_to(&viewer, destination.id).await?;
        assert!(TicketPolicy::view(&viewer, &ticket).await?, "{permission} + scope");
    }
    let scoped_only = make_user().await?;
    attach_to(&scoped_only, destination.id).await?;
    assert!(!TicketPolicy::view(&scoped_only, &ticket).await?);

    // Manage: only manage_unit_tickets + scope. Creator/assignee
    // exceptions do not apply, even with the permission but no
    // scope.
    assert!(!TicketPolicy::manage(&creator, &ticket).await?);
    assert!(!TicketPolicy::manage(&assignee, &ticket).await?);
    let manager = make_user().await?;
    grant(&manager, &["manage_unit_tickets"]).await?;
    assert!(!TicketPolicy::manage(&manager, &ticket).await?);
    attach_to(&manager, other_unit.id).await?;
    assert!(!TicketPolicy::manage(&manager, &ticket).await?, "wrong unit scope");
    attach_to(&manager, destination.id).await?;
    assert!(TicketPolicy::manage(&manager, &ticket).await?);
    grant(&creator, &["manage_unit_tickets"]).await?;
    assert!(!TicketPolicy::manage(&creator, &ticket).await?, "creator w/o scope");

    // Create: create_ticket + eligible destination, cross-unit.
    let sender = make_user_in(Some(other_unit.id)).await?;
    assert!(!TicketPolicy::create(&sender, &destination).await?, "no permission");
    grant(&sender, &["create_ticket"]).await?;
    assert!(TicketPolicy::create(&sender, &destination).await?, "cross-unit");
    assert!(!TicketPolicy::create(&sender, &other_unit).await?, "own unit");
    let inactive = make_unit("مقصد غیرفعال", true, false).await?;
    assert!(!TicketPolicy::create(&sender, &inactive).await?);
    let closed = make_unit("مقصد بسته", false, true).await?;
    assert!(!TicketPolicy::create(&sender, &closed).await?);

    Ok(())
}
