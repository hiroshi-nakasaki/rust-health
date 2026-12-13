use app::models::{Person, Region, Unit, UnitType, User, UserUnit};
use app::support::api_tokens::{self, PERSONS_READ, UNITS_READ};
use laravel::model::{create, joined};
use laravel::testing::TestResponse;
use laravel::testing::prelude::*;
use spatie_permission::PermissionRegistrar;

// API-first phase, task 8 of 12: the read-only units group —
// `GET /api/v1/units` and `GET /api/v1/units/{id}`, the end of
// the server-side walking skeleton. Behind the token guard, the
// general rate limit and the `units:read` + `organization`
// gate; scoped fail-closed to the caller's accessible units;
// one pagination shape with strict 422s; search/filters/sort
// allowlisted like the web list; an explicit DTO with exactly
// the contracted keys. Every request carries a real token
// (`.token(...)`); `acting_as` appears only to pin fail-closed.

const DTO_KEYS: [&str; 15] = [
    "can_receive_tickets",
    "created_at",
    "description",
    "id",
    "is_active",
    "lat",
    "lng",
    "name",
    "parent_id",
    "parent_name",
    "region_id",
    "region_name",
    "unit_type_id",
    "unit_type_name",
    "updated_at",
];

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

/// The fully-authorized caller: `organization` + `units:read`.
async fn authorized() -> laravel::Result<(User, String)> {
    user_with_token(&["organization"], &[UNITS_READ]).await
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

async fn make_unit(name: &str) -> laravel::Result<Unit> {
    create!(Unit {
        name: name.to_string(),
        unit_type: UnitType::factory(),
    })
    .await
}

async fn make_unit_under(name: &str, parent_id: i64) -> laravel::Result<Unit> {
    create!(Unit {
        name: name.to_string(),
        parent_id: Some(parent_id),
        unit_type: UnitType::factory(),
    })
    .await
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

fn assert_validation(response: &TestResponse, field: &str) {
    response.assert_status(422);
    let body = response.json();
    assert_eq!(body["code"], "VALIDATION_FAILED", "422 code for {field}");
    assert!(
        body["errors"][field]
            .as_array()
            .is_some_and(|messages| !messages.is_empty()),
        "errors.{field} names the field: {body}"
    );
}

fn assert_dto_keys(unit: &serde_json::Value) {
    let object = unit.as_object().expect("unit is a JSON object");
    let mut keys: Vec<&str> = object.keys().map(String::as_str).collect();
    keys.sort_unstable();
    assert_eq!(keys, DTO_KEYS, "exact DTO keys, nothing extra");
}

#[laravel::test]
async fn the_list_is_scoped_fail_closed_and_the_dto_is_exact(app: Application) -> laravel::Result<()> {
    let (user, token) = authorized().await?;
    let root = make_unit("root-unit").await?;
    let child = make_unit_under("child-unit", root.id).await?;
    let grandchild = make_unit_under("grandchild-unit", child.id).await?;
    let outside = make_unit("outside-unit").await?;
    attach_to(&user, root.id).await?;

    // Only the membership plus its descendants; the outside unit
    // never appears. Default order is id ascending.
    let response = app.get("/api/v1/units").token(&token).await;
    assert_eq!(ids(&response), [root.id, child.id, grandchild.id]);

    let body = response.json();
    let mut keys: Vec<&str> = body.as_object().unwrap().keys().map(String::as_str).collect();
    keys.sort_unstable();
    assert_eq!(keys, ["data", "links", "meta"], "exact list shape");
    for unit in body["data"].as_array().unwrap() {
        assert_dto_keys(unit);
    }
    let root_row = &body["data"][0];
    assert_eq!(root_row["name"], "root-unit");
    assert_eq!(root_row["parent_id"], serde_json::Value::Null);
    assert_eq!(root_row["parent_name"], serde_json::Value::Null);
    assert_eq!(root_row["region_id"], serde_json::Value::Null);
    assert_eq!(root_row["region_name"], serde_json::Value::Null);
    assert!(root_row["unit_type_name"].as_str().is_some());
    assert!(
        root_row["created_at"].as_str().is_some_and(|at| at.ends_with('Z')),
        "created_at is ISO-8601 UTC: {root_row}"
    );
    let child_row = &body["data"][1];
    assert_eq!(child_row["parent_id"], root.id);
    assert_eq!(child_row["parent_name"], "root-unit");

    // Show returns the same DTO in {data: {...}}.
    let response = app.get(format!("/api/v1/units/{}", child.id)).token(&token).await;
    response.assert_ok();
    let body = response.json();
    assert_eq!(body.as_object().unwrap().len(), 1, "show is exactly {{data}}");
    assert_dto_keys(&body["data"]);
    assert_eq!(body["data"]["id"], child.id);

    // Out of scope, missing and non-numeric ids are the exact
    // same 404 — existence never leaks.
    let out_of_scope = app.get(format!("/api/v1/units/{}", outside.id)).token(&token).await;
    let missing = app.get("/api/v1/units/999999999").token(&token).await;
    let non_numeric = app.get("/api/v1/units/abc").token(&token).await;
    let expected = assert_envelope(&out_of_scope, 404, "RESOURCE_NOT_FOUND");
    assert_eq!(assert_envelope(&missing, 404, "RESOURCE_NOT_FOUND"), expected);
    assert_eq!(assert_envelope(&non_numeric, 404, "RESOURCE_NOT_FOUND"), expected);

    Ok(())
}

#[laravel::test]
async fn an_empty_scope_is_an_empty_list_not_an_error(app: Application) -> laravel::Result<()> {
    let (_user, token) = authorized().await?;
    make_unit("someone-elses-unit").await?;

    let response = app.get("/api/v1/units").token(&token).await;
    response.assert_ok();
    let body = response.json();
    assert_eq!(body["data"], json!([]));
    assert_eq!(
        body["meta"],
        json!({ "current_page": 1, "per_page": 20, "total": 0, "last_page": 1 })
    );
    assert_eq!(body["links"]["prev"], serde_json::Value::Null);
    assert_eq!(body["links"]["next"], serde_json::Value::Null);

    Ok(())
}

#[laravel::test]
async fn the_gate_needs_ability_and_permission_on_both_routes(app: Application) -> laravel::Result<()> {
    let root = make_unit("root-unit").await?;
    let paths = ["/api/v1/units".to_string(), format!("/api/v1/units/{}", root.id)];

    // Ability without the permission, and permission without
    // the ability: both 403 (ability only attenuates).
    for (permissions, abilities) in [
        (&[][..], &[UNITS_READ][..]),
        (&["organization"][..], &[PERSONS_READ][..]),
        (&["organization"][..], &[][..]),
    ] {
        let (_user, token) = user_with_token(permissions, abilities).await?;
        for path in &paths {
            assert_envelope(&app.get(path).token(&token).await, 403, "AUTH_FORBIDDEN");
        }
    }

    // No token at all: the guard's generic 401.
    for path in &paths {
        assert_envelope(&app.get(path).await, 401, "AUTH_UNAUTHENTICATED");
    }

    // acting_as without a current token fails closed, even with
    // the permission and a membership.
    let (user, _token) = authorized().await?;
    attach_to(&user, root.id).await?;
    for path in &paths {
        assert_envelope(&app.get(path).acting_as(&user).await, 403, "AUTH_FORBIDDEN");
    }

    Ok(())
}

#[laravel::test]
async fn pagination_is_one_shape_and_strict(app: Application) -> laravel::Result<()> {
    let (user, token) = authorized().await?;
    let root = make_unit("root-unit").await?;
    attach_to(&user, root.id).await?;
    for index in 0..25 {
        make_unit_under(&format!("unit-{index:02}"), root.id).await?;
    }

    // Default per_page 20: 26 in scope, two pages.
    let response = app.get("/api/v1/units").token(&token).await;
    response.assert_ok();
    let body = response.json();
    assert_eq!(body["data"].as_array().unwrap().len(), 20);
    assert_eq!(
        body["meta"],
        json!({ "current_page": 1, "per_page": 20, "total": 26, "last_page": 2 })
    );
    assert!(body["links"]["first"].as_str().unwrap().contains("page=1"));
    assert!(body["links"]["last"].as_str().unwrap().contains("page=2"));
    assert_eq!(body["links"]["prev"], serde_json::Value::Null);
    assert!(body["links"]["next"].as_str().unwrap().contains("page=2"));

    let response = app.get("/api/v1/units?page=2").token(&token).await;
    let body = response.json();
    assert_eq!(body["data"].as_array().unwrap().len(), 6);
    assert_eq!(body["meta"]["current_page"], 2);
    assert!(body["links"]["prev"].as_str().unwrap().contains("page=1"));
    assert_eq!(body["links"]["next"], serde_json::Value::Null);

    // The cap itself is fine.
    let response = app.get("/api/v1/units?per_page=100").token(&token).await;
    assert_eq!(ids(&response).len(), 26);

    // Invalid values are 422 naming the field, never clamped.
    for (query, field) in [
        ("per_page=0", "per_page"),
        ("per_page=-1", "per_page"),
        ("per_page=abc", "per_page"),
        ("per_page=101", "per_page"),
        ("page=0", "page"),
        ("page=-1", "page"),
        ("page=abc", "page"),
    ] {
        let response = app.get(format!("/api/v1/units?{query}")).token(&token).await;
        assert_validation(&response, field);
    }

    Ok(())
}

#[laravel::test]
async fn search_filters_and_sort_match_the_web_list(app: Application) -> laravel::Result<()> {
    let (user, token) = authorized().await?;
    let type_a = create!(UnitType {
        name: "type-a".to_string()
    })
    .await?;
    let type_b = create!(UnitType {
        name: "type-b".to_string()
    })
    .await?;
    let region_a = create!(Region {
        name: "region-a".to_string(),
        region_type: "province".to_string(),
    })
    .await?;
    let region_b = create!(Region {
        name: "region-b".to_string(),
        region_type: "province".to_string(),
    })
    .await?;

    let root = create!(Unit {
        name: "alpha root".to_string(),
        unit_type_id: Some(type_a.id),
        region_id: Some(region_a.id),
    })
    .await?;
    let beta = create!(Unit {
        name: "beta clinic".to_string(),
        parent_id: Some(root.id),
        unit_type_id: Some(type_b.id),
        region_id: Some(region_b.id),
    })
    .await?;
    let gamma = create!(Unit {
        name: "gamma clinic".to_string(),
        parent_id: Some(root.id),
        unit_type_id: Some(type_a.id),
        region_id: Some(region_a.id),
    })
    .await?;
    // An inactive unit is in scope only as a direct membership
    // (descendants are walked active-only), so attach it too.
    let inactive = create!(Unit {
        name: "inactive unit".to_string(),
        unit_type_id: Some(type_b.id),
        region_id: Some(region_a.id),
        is_active: false,
    })
    .await?;
    // Outside the scope but matching the filters below: filters
    // must never widen the scope.
    let outside = create!(Unit {
        name: "beta outside".to_string(),
        unit_type_id: Some(type_b.id),
        region_id: Some(region_b.id),
    })
    .await?;
    attach_to(&user, root.id).await?;
    attach_to(&user, inactive.id).await?;

    let list = |query: &str| {
        let app = &app;
        let token = &token;
        let path = format!("/api/v1/units?{query}");
        async move { ids(&app.get(&path).token(token).await) }
    };

    // Search: every word must match the name.
    assert_eq!(list("search=clinic").await, [beta.id, gamma.id]);
    assert_eq!(list("search=beta%20clinic").await, [beta.id]);
    // Each filter, and filter + scope (outside never leaks).
    assert_eq!(
        list(&format!("unit_type_id={}", type_b.id)).await,
        [beta.id, inactive.id]
    );
    assert_eq!(list(&format!("region_id={}", region_b.id)).await, [beta.id]);
    assert_eq!(list(&format!("parent_id={}", root.id)).await, [beta.id, gamma.id]);
    assert_eq!(list("is_active=false").await, [inactive.id]);
    assert_eq!(list("is_active=1").await, [root.id, beta.id, gamma.id]);
    assert!(!list("search=beta").await.contains(&outside.id));

    // Allowlisted sorts, both directions.
    assert_eq!(
        list("sort=name&direction=desc").await,
        [inactive.id, gamma.id, beta.id, root.id]
    );
    assert_eq!(
        list("sort=id&direction=desc").await,
        [inactive.id, gamma.id, beta.id, root.id]
    );
    let by_type = list("sort=unit_type_name").await;
    assert_eq!(by_type[..2], [root.id, gamma.id], "type-a first: {by_type:?}");
    let by_region = list("sort=region_name&direction=desc").await;
    assert_eq!(by_region[0], beta.id, "region-b first descending: {by_region:?}");
    let by_parent = list("sort=parent_name").await;
    assert!(by_parent.contains(&beta.id) && by_parent.contains(&gamma.id));

    // Invalid sort, direction and filters are 422, not ignored.
    for (query, field) in [
        ("sort=created_at", "sort"),
        ("sort=name&direction=sideways", "direction"),
        ("unit_type_id=abc", "unit_type_id"),
        ("region_id=-1", "region_id"),
        ("parent_id=0", "parent_id"),
        ("is_active=maybe", "is_active"),
    ] {
        let response = app.get(format!("/api/v1/units?{query}")).token(&token).await;
        assert_validation(&response, field);
    }

    Ok(())
}
