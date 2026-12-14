use std::sync::atomic::{AtomicU32, Ordering};

use app::models::{Estekhdam, Person, Radif, Semat, Tahsil, Unit, UnitType, User, UserUnit};
use app::support::api_tokens::{self, PERSONS_READ, UNITS_READ};
use app::support::national_code;
use laravel::db::{self, col, values};
use laravel::model::{create, joined};
use laravel::testing::TestResponse;
use laravel::testing::prelude::*;
use laravel::time::civil::Date;
use spatie_permission::PermissionRegistrar;

// API-first phase, task 11 of 12: the read-only persons group —
// `GET /api/v1/persons` and `GET /api/v1/persons/{id}`. Behind
// the token guard, the general rate limit and the
// `persons:read` + `kargozini`/`manage_personnel` gate (any-of;
// the ability only attenuates); scoped fail-closed to persons
// whose unit is in the caller's accessible set; one pagination
// shape with strict 422s; search/filters/sort like the web list
// minus `n_code` sorting; an explicit DTO with exactly the
// contracted keys, `n_code` masked and no `phone`/`birth_date`.
// Every request carries a real token (`.token(...)`);
// `acting_as` appears only to pin fail-closed.

const DTO_KEYS: [&str; 19] = [
    "created_at",
    "e_id",
    "estekhdam_name",
    "f_name",
    "has_user_account",
    "hire_date",
    "id",
    "l_name",
    "n_code",
    "r_id",
    "radif_name",
    "s_id",
    "semat_name",
    "status",
    "t_id",
    "tahsil_name",
    "u_id",
    "unit_name",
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

/// The fully-authorized caller: `kargozini` + `persons:read`.
async fn authorized() -> laravel::Result<(User, String)> {
    user_with_token(&["kargozini"], &[PERSONS_READ]).await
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

#[derive(Default)]
struct PersonSpec {
    f_name: &'static str,
    l_name: &'static str,
    u_id: Option<i64>,
    t_id: Option<i64>,
    e_id: Option<i64>,
    s_id: Option<i64>,
    r_id: Option<i64>,
    status: &'static str,
}

async fn make_person(spec: PersonSpec) -> laravel::Result<Person> {
    static NEXT: AtomicU32 = AtomicU32::new(200_000_000);
    let prefix = NEXT.fetch_add(1, Ordering::SeqCst);
    let birth: Date = "1990-05-17".parse().unwrap();
    let hire: Date = "2020-01-15".parse().unwrap();
    create!(Person {
        n_code: national_code::with_check_digit(prefix),
        f_name: if spec.f_name.is_empty() { "first" } else { spec.f_name }.to_string(),
        l_name: if spec.l_name.is_empty() { "last" } else { spec.l_name }.to_string(),
        t_id: spec.t_id,
        e_id: spec.e_id,
        s_id: spec.s_id,
        r_id: spec.r_id,
        u_id: spec.u_id,
        // Set on the row so the DTO test proves they never leave.
        phone: Some("09120000000".to_string()),
        birth_date: Some(birth),
        hire_date: Some(hire),
        status: if spec.status.is_empty() { "active" } else { spec.status }.to_string(),
    })
    .await
}

fn ids(response: &TestResponse) -> Vec<i64> {
    response.assert_ok();
    response.json()["data"]
        .as_array()
        .expect("data is a list")
        .iter()
        .map(|person| person["id"].as_i64().expect("id is a number"))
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

fn assert_dto_keys(person: &serde_json::Value) {
    let object = person.as_object().expect("person is a JSON object");
    let mut keys: Vec<&str> = object.keys().map(String::as_str).collect();
    keys.sort_unstable();
    assert_eq!(keys, DTO_KEYS, "exact DTO keys, nothing extra");
}

#[laravel::test]
async fn the_list_is_scoped_fail_closed_and_the_dto_is_exact(app: Application) -> laravel::Result<()> {
    let (user, token) = authorized().await?;
    let root = make_unit("root-unit").await?;
    let child = make_unit_under("child-unit", root.id).await?;
    let outside_unit = make_unit("outside-unit").await?;
    attach_to(&user, root.id).await?;

    let tahsil = create!(Tahsil {
        name: "tahsil-a".to_string()
    })
    .await?;
    let in_root = make_person(PersonSpec {
        f_name: "root",
        l_name: "person",
        u_id: Some(root.id),
        t_id: Some(tahsil.id),
        ..Default::default()
    })
    .await?;
    let in_child = make_person(PersonSpec {
        f_name: "child",
        l_name: "person",
        u_id: Some(child.id),
        ..Default::default()
    })
    .await?;
    let no_account = make_person(PersonSpec {
        f_name: "plain",
        l_name: "person",
        u_id: Some(child.id),
        ..Default::default()
    })
    .await?;
    let outside = make_person(PersonSpec {
        u_id: Some(outside_unit.id),
        ..Default::default()
    })
    .await?;
    let no_unit = make_person(PersonSpec::default()).await?;

    // An active account for one, a soft-deleted account for
    // another, none for the third.
    create!(User::factory() {
        n_code: in_child.n_code.clone(),
        password: "password",
    })
    .await?;
    let deleted = create!(User::factory() {
        n_code: in_root.n_code.clone(),
        password: "password",
    })
    .await?;
    db::table("users")
        .filter(col("id").eq(deleted.id))
        .update(values! { deleted_at: laravel::now() })
        .await?;

    // Only persons in the membership plus its descendants; the
    // outside and unit-less persons never appear. Default order
    // is id ascending.
    let response = app.get("/api/v1/persons").token(&token).await;
    assert_eq!(ids(&response), [in_root.id, in_child.id, no_account.id]);

    let body = response.json();
    let mut keys: Vec<&str> = body.as_object().unwrap().keys().map(String::as_str).collect();
    keys.sort_unstable();
    assert_eq!(keys, ["data", "links", "meta"], "exact list shape");
    for person in body["data"].as_array().unwrap() {
        assert_dto_keys(person);
    }
    // No full national code anywhere in the list.
    for person in [&in_root, &in_child, &no_account] {
        assert!(!response.text().contains(&person.n_code), "full n_code leaked in list");
    }

    let root_row = &body["data"][0];
    assert_eq!(root_row["n_code"], national_code::mask_national_code(&in_root.n_code));
    assert_eq!(root_row["hire_date"], "2020-01-15");
    assert_eq!(root_row["status"], "active");
    assert_eq!(root_row["t_id"], tahsil.id);
    assert_eq!(root_row["tahsil_name"], "tahsil-a");
    assert_eq!(root_row["e_id"], serde_json::Value::Null);
    assert_eq!(root_row["estekhdam_name"], serde_json::Value::Null);
    assert_eq!(root_row["u_id"], root.id);
    assert_eq!(root_row["unit_name"], "root-unit");
    assert_eq!(root_row["has_user_account"], false, "soft-deleted is not an account");
    assert!(
        root_row["created_at"].as_str().is_some_and(|at| at.ends_with('Z')),
        "created_at is ISO-8601 UTC: {root_row}"
    );
    assert_eq!(body["data"][1]["has_user_account"], true);
    assert_eq!(body["data"][1]["unit_name"], "child-unit");
    assert_eq!(body["data"][2]["has_user_account"], false);

    // Show returns the same DTO in {data: {...}}, still masked.
    let response = app.get(format!("/api/v1/persons/{}", in_child.id)).token(&token).await;
    response.assert_ok();
    let body = response.json();
    assert_eq!(body.as_object().unwrap().len(), 1, "show is exactly {{data}}");
    assert_dto_keys(&body["data"]);
    assert_eq!(body["data"]["id"], in_child.id);
    assert!(
        !response.text().contains(&in_child.n_code),
        "full n_code leaked in show"
    );

    // Out of scope, no unit, missing and non-numeric ids are the
    // exact same 404 — existence never leaks.
    let out_of_scope = app.get(format!("/api/v1/persons/{}", outside.id)).token(&token).await;
    let unit_less = app.get(format!("/api/v1/persons/{}", no_unit.id)).token(&token).await;
    let missing = app.get("/api/v1/persons/999999999").token(&token).await;
    let non_numeric = app.get("/api/v1/persons/abc").token(&token).await;
    let expected = assert_envelope(&out_of_scope, 404, "RESOURCE_NOT_FOUND");
    assert_eq!(assert_envelope(&unit_less, 404, "RESOURCE_NOT_FOUND"), expected);
    assert_eq!(assert_envelope(&missing, 404, "RESOURCE_NOT_FOUND"), expected);
    assert_eq!(assert_envelope(&non_numeric, 404, "RESOURCE_NOT_FOUND"), expected);

    Ok(())
}

#[laravel::test]
async fn an_empty_scope_is_an_empty_list_not_an_error(app: Application) -> laravel::Result<()> {
    let (_user, token) = authorized().await?;
    let unit = make_unit("someone-elses-unit").await?;
    make_person(PersonSpec {
        u_id: Some(unit.id),
        ..Default::default()
    })
    .await?;

    let response = app.get("/api/v1/persons").token(&token).await;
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
async fn the_gate_needs_ability_and_either_permission_on_both_routes(app: Application) -> laravel::Result<()> {
    let root = make_unit("root-unit").await?;
    let person = make_person(PersonSpec {
        u_id: Some(root.id),
        ..Default::default()
    })
    .await?;
    let paths = ["/api/v1/persons".to_string(), format!("/api/v1/persons/{}", person.id)];

    // Any-of: each permission with the ability passes.
    for permission in ["kargozini", "manage_personnel"] {
        let (user, token) = user_with_token(&[permission], &[PERSONS_READ]).await?;
        attach_to(&user, root.id).await?;
        for path in &paths {
            app.get(path).token(&token).await.assert_ok();
        }
    }

    // Ability without a permission, a permission without the
    // ability (unrelated ability, none, wildcard), and neither:
    // all 403 (ability only attenuates).
    for (permissions, abilities) in [
        (&[][..], &[PERSONS_READ][..]),
        (&["organization"][..], &[PERSONS_READ][..]),
        (&["kargozini"][..], &[UNITS_READ][..]),
        (&["manage_personnel"][..], &[][..]),
        (&["kargozini"][..], &["*"][..]),
        (&[][..], &[][..]),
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
    for _ in 0..25 {
        make_person(PersonSpec {
            u_id: Some(root.id),
            ..Default::default()
        })
        .await?;
    }

    // Default per_page 20: 25 in scope, two pages.
    let response = app.get("/api/v1/persons").token(&token).await;
    response.assert_ok();
    let body = response.json();
    assert_eq!(body["data"].as_array().unwrap().len(), 20);
    assert_eq!(
        body["meta"],
        json!({ "current_page": 1, "per_page": 20, "total": 25, "last_page": 2 })
    );
    assert!(body["links"]["first"].as_str().unwrap().contains("page=1"));
    assert!(body["links"]["last"].as_str().unwrap().contains("page=2"));
    assert_eq!(body["links"]["prev"], serde_json::Value::Null);
    assert!(body["links"]["next"].as_str().unwrap().contains("page=2"));

    let response = app.get("/api/v1/persons?page=2").token(&token).await;
    let body = response.json();
    assert_eq!(body["data"].as_array().unwrap().len(), 5);
    assert_eq!(body["meta"]["current_page"], 2);
    assert!(body["links"]["prev"].as_str().unwrap().contains("page=1"));
    assert_eq!(body["links"]["next"], serde_json::Value::Null);

    // The cap itself is fine.
    let response = app.get("/api/v1/persons?per_page=100").token(&token).await;
    assert_eq!(ids(&response).len(), 25);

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
        let response = app.get(format!("/api/v1/persons?{query}")).token(&token).await;
        assert_validation(&response, field);
    }

    Ok(())
}

#[laravel::test]
async fn search_filters_and_sort_match_the_web_list(app: Application) -> laravel::Result<()> {
    let (user, token) = authorized().await?;
    let tahsil_a = create!(Tahsil {
        name: "tahsil-a".to_string()
    })
    .await?;
    let tahsil_b = create!(Tahsil {
        name: "tahsil-b".to_string()
    })
    .await?;
    let estekhdam_a = create!(Estekhdam {
        name: "estekhdam-a".to_string()
    })
    .await?;
    let semat_a = create!(Semat {
        name: "semat-a".to_string()
    })
    .await?;
    let radif_a = create!(Radif {
        name: "radif-a".to_string()
    })
    .await?;

    let root = make_unit("alpha-unit").await?;
    let child = make_unit_under("beta-unit", root.id).await?;
    let outside_unit = make_unit("outside-unit").await?;
    attach_to(&user, root.id).await?;

    let ali = make_person(PersonSpec {
        f_name: "ali",
        l_name: "zarei",
        u_id: Some(root.id),
        t_id: Some(tahsil_b.id),
        e_id: Some(estekhdam_a.id),
        s_id: Some(semat_a.id),
        r_id: Some(radif_a.id),
        status: "active",
    })
    .await?;
    let sara = make_person(PersonSpec {
        f_name: "sara",
        l_name: "amini",
        u_id: Some(child.id),
        t_id: Some(tahsil_a.id),
        status: "retired",
        ..Default::default()
    })
    .await?;
    // Outside the scope but matching the filters below: filters
    // must never widen the scope.
    let outside = make_person(PersonSpec {
        f_name: "ali",
        l_name: "outside",
        u_id: Some(outside_unit.id),
        t_id: Some(tahsil_b.id),
        status: "active",
        ..Default::default()
    })
    .await?;

    let list = |query: String| {
        let app = &app;
        let token = &token;
        async move { ids(&app.get(format!("/api/v1/persons?{query}")).token(token).await) }
    };

    // Search: name words, and the national code with Persian
    // digits normalized like the web list.
    assert_eq!(list("search=ali".to_string()).await, [ali.id]);
    assert_eq!(list("search=sara%20amini".to_string()).await, [sara.id]);
    let persian: String = ali
        .n_code
        .chars()
        .map(|digit| char::from_u32('۰' as u32 + digit.to_digit(10).unwrap()).unwrap())
        .collect();
    let encoded: String = persian.bytes().map(|byte| format!("%{byte:02X}")).collect();
    assert_eq!(list(format!("search={encoded}")).await, [ali.id]);

    // Each filter, and filter + scope (outside never leaks; a
    // u_id filter outside the scope is empty, not an error).
    assert_eq!(list(format!("t_id={}", tahsil_b.id)).await, [ali.id]);
    assert_eq!(list(format!("e_id={}", estekhdam_a.id)).await, [ali.id]);
    assert_eq!(list(format!("s_id={}", semat_a.id)).await, [ali.id]);
    assert_eq!(list(format!("r_id={}", radif_a.id)).await, [ali.id]);
    assert_eq!(list(format!("u_id={}", child.id)).await, [sara.id]);
    assert_eq!(list(format!("u_id={}", outside_unit.id)).await, Vec::<i64>::new());
    assert_eq!(list("status=retired".to_string()).await, [sara.id]);
    assert_eq!(list("status=active".to_string()).await, [ali.id]);
    assert!(!list("search=ali".to_string()).await.contains(&outside.id));

    // Allowlisted sorts, both directions.
    assert_eq!(list("sort=f_name&direction=desc".to_string()).await, [sara.id, ali.id]);
    assert_eq!(list("sort=l_name".to_string()).await, [sara.id, ali.id]);
    assert_eq!(list("sort=tahsil_name".to_string()).await, [sara.id, ali.id]);
    assert_eq!(list("sort=unit_name".to_string()).await, [ali.id, sara.id]);
    assert_eq!(list("sort=id&direction=desc".to_string()).await, [sara.id, ali.id]);
    for sort in ["estekhdam_name", "semat_name", "radif_name"] {
        let sorted = list(format!("sort={sort}")).await;
        assert_eq!(sorted.len(), 2, "sort={sort} lists both: {sorted:?}");
    }

    // Invalid sort (including n_code), direction and filters
    // are 422, not ignored.
    for (query, field) in [
        ("sort=n_code", "sort"),
        ("sort=phone", "sort"),
        ("sort=f_name&direction=sideways", "direction"),
        ("t_id=abc", "t_id"),
        ("e_id=0", "e_id"),
        ("s_id=-1", "s_id"),
        ("r_id=abc", "r_id"),
        ("u_id=abc", "u_id"),
        ("status=unknown", "status"),
    ] {
        let response = app.get(format!("/api/v1/persons?{query}")).token(&token).await;
        assert_validation(&response, field);
    }

    Ok(())
}
