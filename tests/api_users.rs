use std::sync::atomic::{AtomicU32, Ordering};

use app::models::{ActivityLog, Person, Unit, UnitType, User, UserUnit};
use app::support::api_tokens::{self, PERSONS_READ, ROLES_WRITE, USERS_READ, USERS_WRITE};
use app::support::national_code;
use laravel::db::{self, col, values};
use laravel::model::{create, joined};
use laravel::testing::TestResponse;
use laravel::testing::prelude::*;
use laravel::time::civil::Date;
use spatie_permission::PermissionRegistrar;

// User/role management task 4 of 12: the read-only users group
// — `GET /api/v1/users`, `GET /api/v1/users/person-candidates`
// (literal, before `{id}`) and `GET /api/v1/users/{id}`.
// Behind the token guard, the general rate limit and the
// `users:read` + `manage_users` gate (both halves; the ability
// only attenuates); scoped fail-closed by decision 4 (person
// unit OR a unit membership inside the accessible units, no
// admin shortcut); one pagination shape with strict 422s; an
// explicit DTO with exactly the contracted keys, `n_code`
// masked and no password/phone/birth_date. Person-candidates
// excludes a person with a soft-deleted account too (restore,
// don't recreate). Every request carries a real token
// (`.token(...)`); `acting_as` appears only to pin fail-closed.
//
// Task 5 of 12 adds `POST /api/v1/users` behind the dual
// write gate, with step-up, person/unit scope, the delegation
// ceiling and `Idempotency-Key` replay, delegating to the
// task-3 service layer. Task 6 of 12 adds the full-sync edit
// (`PUT /api/v1/users/{id}`, dual gate, `If-Match`, step-up
// on privilege addition only) and the lifecycle trio
// (reset-password / deactivate / restore). Task 8 of 12
// adds the unit-membership full-sync
// (`PUT /api/v1/users/{id}/units`, `users:write` +
// `manage_users` alone, no step-up).

const USER_KEYS: [&str; 11] = [
    "created_at",
    "direct_permissions",
    "id",
    "is_active",
    "must_change_password",
    "n_code",
    "name",
    "person_id",
    "roles",
    "units",
    "updated_at",
];

const CANDIDATE_KEYS: [&str; 5] = ["n_code", "name", "person_id", "unit_id", "unit_name"];

async fn make_person(f_name: &str, l_name: &str, u_id: Option<i64>) -> laravel::Result<Person> {
    static NEXT: AtomicU32 = AtomicU32::new(300_000_000);
    let prefix = NEXT.fetch_add(1, Ordering::SeqCst);
    let birth: Date = "1990-05-17".parse().unwrap();
    create!(Person {
        n_code: national_code::with_check_digit(prefix),
        f_name: f_name.to_string(),
        l_name: l_name.to_string(),
        u_id,
        // Set on the row so the DTO tests prove they never leave.
        phone: Some("09120000000".to_string()),
        birth_date: Some(birth),
        status: "active".to_string(),
    })
    .await
}

async fn make_account(person: &Person) -> laravel::Result<User> {
    create!(User::factory() {
        n_code: person.n_code.clone(),
        password: "password",
    })
    .await
}

async fn make_user() -> laravel::Result<User> {
    let person = Person::factory().create().await?;
    make_account(&person).await
}

async fn grant(user: &User, permissions: &[&str]) -> laravel::Result<()> {
    let registrar = laravel::resolve::<PermissionRegistrar>().await?;
    for permission in permissions {
        registrar.for_model(user)?.give_permission_to(*permission).await?;
    }
    Ok(())
}

async fn assign_role(user: &User, role_name: &str) -> laravel::Result<()> {
    let registrar = laravel::resolve::<PermissionRegistrar>().await?;
    let role = registrar.find_role(role_name, "web", None).await?;
    registrar.for_model(user)?.assign_role(&role).await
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

/// The fully-authorized caller: `manage_users` + `users:read`.
async fn authorized() -> laravel::Result<(User, String)> {
    user_with_token(&["manage_users"], &[USERS_READ]).await
}

async fn attach_to(user: &User, unit_id: i64, role: &str) -> laravel::Result<()> {
    user.units()
        .attach((
            unit_id,
            joined!(UserUnit {
                role: role,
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

async fn soft_delete(user: &User) -> laravel::Result<()> {
    db::table("users")
        .filter(col("id").eq(user.id))
        .update(values! { deleted_at: laravel::now() })
        .await?;
    Ok(())
}

fn ids(response: &TestResponse) -> Vec<i64> {
    response.assert_ok();
    response.json()["data"]
        .as_array()
        .expect("data is a list")
        .iter()
        .map(|row| row["id"].as_i64().expect("id is a number"))
        .collect()
}

fn candidate_ids(response: &TestResponse) -> Vec<i64> {
    response.assert_ok();
    response.json()["data"]
        .as_array()
        .expect("data is a list")
        .iter()
        .map(|row| row["person_id"].as_i64().expect("person_id is a number"))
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

fn assert_keys(row: &serde_json::Value, expected: &[&str]) {
    let object = row.as_object().expect("row is a JSON object");
    let mut keys: Vec<&str> = object.keys().map(String::as_str).collect();
    keys.sort_unstable();
    assert_eq!(keys, expected, "exact DTO keys, nothing extra");
}

fn persian_digits(code: &str) -> String {
    let persian: String = code
        .chars()
        .map(|digit| char::from_u32('۰' as u32 + digit.to_digit(10).unwrap()).unwrap())
        .collect();
    persian.bytes().map(|byte| format!("%{byte:02X}")).collect()
}

#[laravel::test]
async fn the_list_is_scoped_fail_closed_and_the_dto_is_exact(app: Application) -> laravel::Result<()> {
    let (caller, token) = authorized().await?;
    let root = make_unit("root-unit").await?;
    let child = make_unit_under("child-unit", root.id).await?;
    let outside_unit = make_unit("outside-unit").await?;
    attach_to(&caller, root.id, "staff").await?;

    // In scope through the person's unit (a descendant).
    let person_a = make_person("ali", "zarei", Some(child.id)).await?;
    let user_a = make_account(&person_a).await?;
    assign_role(&user_a, "expert").await?;
    grant(&user_a, &["create_ticket"]).await?;
    attach_to(&user_a, child.id, "responsible").await?;
    user_a.set_primary_unit(child.id).await?;
    db::table("users")
        .filter(col("id").eq(user_a.id))
        .update(values! { must_change_password: true })
        .await?;

    // In scope through a membership, person outside.
    let person_b = make_person("sara", "amini", Some(outside_unit.id)).await?;
    let user_b = make_account(&person_b).await?;
    attach_to(&user_b, child.id, "staff").await?;

    // Outside both ways, and no unit at all: never listed.
    let person_c = make_person("reza", "outside", Some(outside_unit.id)).await?;
    let user_c = make_account(&person_c).await?;
    let person_d = make_person("mina", "nounit", None).await?;
    let user_d = make_account(&person_d).await?;

    // Soft-deleted but in scope: listed by default, inactive.
    let person_e = make_person("omar", "deleted", Some(root.id)).await?;
    let user_e = make_account(&person_e).await?;
    soft_delete(&user_e).await?;

    // The caller is in scope through their own membership.
    let response = app.get("/api/v1/users").token(&token).await;
    assert_eq!(ids(&response), [caller.id, user_a.id, user_b.id, user_e.id]);

    let body = response.json();
    let mut keys: Vec<&str> = body.as_object().unwrap().keys().map(String::as_str).collect();
    keys.sort_unstable();
    assert_eq!(keys, ["data", "links", "meta"], "exact list shape");
    for row in body["data"].as_array().unwrap() {
        assert_keys(row, &USER_KEYS);
    }
    // No full national code, phone or birth date anywhere.
    for person in [&person_a, &person_b, &person_e] {
        assert!(!response.text().contains(&person.n_code), "full n_code leaked in list");
    }
    assert!(!response.text().contains("09120000000"), "phone leaked in list");
    assert!(!response.text().contains("1990-05-17"), "birth_date leaked in list");
    assert!(
        !response.text().contains("\"password\":"),
        "password key leaked in list"
    );

    let row_a = &body["data"][1];
    assert_eq!(row_a["person_id"], person_a.id);
    assert_eq!(row_a["name"], "ali zarei");
    assert_eq!(row_a["n_code"], national_code::mask_national_code(&person_a.n_code));
    assert_eq!(row_a["is_active"], true);
    assert_eq!(row_a["must_change_password"], true);
    assert_eq!(row_a["roles"].as_array().unwrap().len(), 1);
    assert_keys(&row_a["roles"][0], &["id", "label", "name"]);
    assert_eq!(row_a["roles"][0]["name"], "expert");
    assert_eq!(row_a["direct_permissions"].as_array().unwrap().len(), 1);
    assert_keys(&row_a["direct_permissions"][0], &["id", "label", "name"]);
    assert_eq!(row_a["direct_permissions"][0]["name"], "create_ticket");
    assert_eq!(row_a["direct_permissions"][0]["label"], "ثبت تیکت جدید");
    assert_eq!(
        row_a["units"],
        json!([{ "id": child.id, "name": "child-unit", "role": "responsible", "is_primary": true }])
    );
    assert!(
        row_a["created_at"].as_str().is_some_and(|at| at.ends_with('Z')),
        "created_at is ISO-8601 UTC: {row_a}"
    );
    assert!(
        row_a["updated_at"].as_str().is_some_and(|at| at.ends_with('Z')),
        "updated_at is ISO-8601 UTC: {row_a}"
    );
    assert_eq!(body["data"][3]["is_active"], false, "soft-deleted lists as inactive");

    // Show returns the same DTO in {data: {...}}, still masked,
    // with the contract ETag header.
    let response = app.get(format!("/api/v1/users/{}", user_a.id)).token(&token).await;
    response.assert_ok();
    let etag = response.header("etag").expect("show carries an ETag");
    assert!(etag.starts_with('"') && etag.ends_with('"'), "ETag is quoted: {etag}");
    let body = response.json();
    assert_eq!(body.as_object().unwrap().len(), 1, "show is exactly {{data}}");
    assert_keys(&body["data"], &USER_KEYS);
    assert_eq!(body["data"]["id"], user_a.id);
    assert!(
        !response.text().contains(&person_a.n_code),
        "full n_code leaked in show"
    );

    // Membership-scoped show works too.
    app.get(format!("/api/v1/users/{}", user_b.id))
        .token(&token)
        .await
        .assert_ok();

    // Out of scope, unit-less, soft-deleted (ordinary read),
    // missing, non-numeric and non-positive ids are the exact
    // same 404 — existence never leaks.
    let expected = assert_envelope(
        &app.get(format!("/api/v1/users/{}", user_c.id)).token(&token).await,
        404,
        "RESOURCE_NOT_FOUND",
    );
    for path in [
        format!("/api/v1/users/{}", user_d.id),
        format!("/api/v1/users/{}", user_e.id),
        "/api/v1/users/999999999".to_string(),
        "/api/v1/users/abc".to_string(),
        "/api/v1/users/0".to_string(),
        "/api/v1/users/-1".to_string(),
    ] {
        assert_eq!(
            assert_envelope(&app.get(&path).token(&token).await, 404, "RESOURCE_NOT_FOUND"),
            expected,
            "identical 404 for {path}"
        );
    }

    Ok(())
}

#[laravel::test]
async fn an_empty_scope_is_an_empty_list_and_admin_has_no_shortcut(app: Application) -> laravel::Result<()> {
    let unit = make_unit("someone-elses-unit").await?;
    let person = make_person("ali", "zarei", Some(unit.id)).await?;
    let target = make_account(&person).await?;
    make_person("sara", "amini", Some(unit.id)).await?;

    // Authorized but with no memberships: empty scope.
    let (_caller, token) = authorized().await?;
    let response = app.get("/api/v1/users").token(&token).await;
    response.assert_ok();
    let body = response.json();
    assert_eq!(body["data"], json!([]));
    assert_eq!(
        body["meta"],
        json!({ "current_page": 1, "per_page": 20, "total": 0, "last_page": 1 })
    );
    assert_eq!(body["links"]["prev"], serde_json::Value::Null);
    assert_eq!(body["links"]["next"], serde_json::Value::Null);
    assert_envelope(
        &app.get(format!("/api/v1/users/{}", target.id)).token(&token).await,
        404,
        "RESOURCE_NOT_FOUND",
    );
    let response = app.get("/api/v1/users/person-candidates").token(&token).await;
    assert_eq!(candidate_ids(&response), Vec::<i64>::new());

    // An admin (manage_users through the role) with no
    // memberships sees exactly the same nothing.
    let admin = make_user().await?;
    assign_role(&admin, "admin").await?;
    let issued = api_tokens::issue(&admin, "flutter", vec![USERS_READ.to_string()]).await?;
    let response = app.get("/api/v1/users").token(&issued.plain_text_token).await;
    assert_eq!(ids(&response), Vec::<i64>::new());
    assert_envelope(
        &app.get(format!("/api/v1/users/{}", target.id))
            .token(&issued.plain_text_token)
            .await,
        404,
        "RESOURCE_NOT_FOUND",
    );

    Ok(())
}

#[laravel::test]
async fn the_gate_needs_ability_and_manage_users_on_all_three_routes(app: Application) -> laravel::Result<()> {
    let root = make_unit("root-unit").await?;
    let person = make_person("ali", "zarei", Some(root.id)).await?;
    let target = make_account(&person).await?;
    let paths = [
        "/api/v1/users".to_string(),
        "/api/v1/users/person-candidates".to_string(),
        format!("/api/v1/users/{}", target.id),
    ];

    // Both halves pass on every route (the literal
    // person-candidates path is a list, never a user id).
    let (caller, token) = authorized().await?;
    attach_to(&caller, root.id, "staff").await?;
    for path in &paths {
        app.get(path).token(&token).await.assert_ok();
    }

    // Ability without the permission, the wrong permission,
    // the permission without the ability (unrelated, none,
    // wildcard), and neither: all 403 (ability only
    // attenuates, and `manage_roles` does not open users).
    for (permissions, abilities) in [
        (&[][..], &[USERS_READ][..]),
        (&["manage_roles"][..], &[USERS_READ][..]),
        (&["organization"][..], &[USERS_READ][..]),
        (&["manage_users"][..], &[PERSONS_READ][..]),
        (&["manage_users"][..], &[][..]),
        (&["manage_users"][..], &["*"][..]),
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

    // acting_as without a current token fails closed, even
    // with the permission and a membership.
    for path in &paths {
        assert_envelope(&app.get(path).acting_as(&caller).await, 403, "AUTH_FORBIDDEN");
    }

    Ok(())
}

#[laravel::test]
async fn pagination_is_one_shape_and_strict(app: Application) -> laravel::Result<()> {
    let (caller, token) = authorized().await?;
    let root = make_unit("root-unit").await?;
    attach_to(&caller, root.id, "staff").await?;
    for _ in 0..24 {
        let person = make_person("ali", "zarei", Some(root.id)).await?;
        make_account(&person).await?;
    }

    // 24 targets + the caller = 25 in scope, two pages.
    let response = app.get("/api/v1/users").token(&token).await;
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

    let response = app.get("/api/v1/users?page=2").token(&token).await;
    let body = response.json();
    assert_eq!(body["data"].as_array().unwrap().len(), 5);
    assert_eq!(body["meta"]["current_page"], 2);
    assert!(body["links"]["prev"].as_str().unwrap().contains("page=1"));
    assert_eq!(body["links"]["next"], serde_json::Value::Null);

    let response = app.get("/api/v1/users?per_page=100").token(&token).await;
    assert_eq!(ids(&response).len(), 25);

    for (query, field) in [
        ("per_page=0", "per_page"),
        ("per_page=-1", "per_page"),
        ("per_page=abc", "per_page"),
        ("per_page=101", "per_page"),
        ("page=0", "page"),
        ("page=-1", "page"),
        ("page=abc", "page"),
    ] {
        let response = app.get(format!("/api/v1/users?{query}")).token(&token).await;
        assert_validation(&response, field);
    }

    Ok(())
}

#[laravel::test]
async fn search_filters_and_sort_only_narrow_the_scope(app: Application) -> laravel::Result<()> {
    // A caller whose name sorts first, so name order is exact.
    let caller_person = make_person("aaa", "caller", None).await?;
    let caller = make_account(&caller_person).await?;
    grant(&caller, &["manage_users"]).await?;
    let token = api_tokens::issue(&caller, "flutter", vec![USERS_READ.to_string()])
        .await?
        .plain_text_token;
    let root = make_unit("root-unit").await?;
    let child = make_unit_under("child-unit", root.id).await?;
    let outside_unit = make_unit("outside-unit").await?;
    attach_to(&caller, root.id, "staff").await?;

    let person_ali = make_person("ali", "zarei", Some(root.id)).await?;
    let ali = make_account(&person_ali).await?;
    assign_role(&ali, "expert").await?;
    attach_to(&ali, root.id, "staff").await?;

    let person_sara = make_person("sara", "amini", Some(child.id)).await?;
    let sara = make_account(&person_sara).await?;
    assign_role(&sara, "user").await?;
    attach_to(&sara, child.id, "staff").await?;

    let person_omar = make_person("omar", "deleted", Some(root.id)).await?;
    let omar = make_account(&person_omar).await?;
    soft_delete(&omar).await?;

    // Outside the scope but matching the filters below:
    // filters must never widen the scope.
    let person_out = make_person("ali", "outside", Some(outside_unit.id)).await?;
    let outside = make_account(&person_out).await?;
    assign_role(&outside, "expert").await?;
    attach_to(&outside, outside_unit.id, "staff").await?;

    let expert_id: Option<i64> = db::table("roles").filter(col("name").eq("expert")).value("id").await?;
    let expert_id = expert_id.expect("expert role is seeded");

    let list = |query: String| {
        let app = &app;
        let token = &token;
        async move { ids(&app.get(format!("/api/v1/users?{query}")).token(token).await) }
    };

    // Search: name words (every word must match), the
    // national code with Persian digits normalized, and a
    // blank search ignored.
    assert_eq!(list("search=ali".to_string()).await, [ali.id]);
    assert_eq!(list("search=sara%20amini".to_string()).await, [sara.id]);
    assert_eq!(list("search=ali%20amini".to_string()).await, Vec::<i64>::new());
    assert_eq!(
        list(format!("search={}", persian_digits(&person_ali.n_code))).await,
        [ali.id]
    );
    assert_eq!(list("search=%20%20".to_string()).await.len(), 4);

    // Status: default all, active, inactive.
    assert_eq!(list("status=all".to_string()).await.len(), 4);
    assert_eq!(list("status=active".to_string()).await, [caller.id, ali.id, sara.id]);
    assert_eq!(list("status=inactive".to_string()).await, [omar.id]);

    // Role and unit filters, always inside the scope: a unit
    // outside the scope is an empty page, not an error, even
    // though a matching member exists there.
    assert_eq!(list(format!("role_id={expert_id}")).await, [ali.id]);
    assert_eq!(list(format!("unit_id={}", child.id)).await, [sara.id]);
    assert_eq!(list(format!("unit_id={}", root.id)).await, [caller.id, ali.id]);
    assert_eq!(list(format!("unit_id={}", outside_unit.id)).await, Vec::<i64>::new());
    assert!(!list("search=ali".to_string()).await.contains(&outside.id));

    // Allowlisted sorts, both directions.
    assert_eq!(
        list("status=active&sort=name&direction=desc".to_string()).await,
        [sara.id, ali.id, caller.id]
    );
    assert_eq!(
        list("status=active&sort=name".to_string()).await,
        [caller.id, ali.id, sara.id]
    );
    assert_eq!(list("sort=id&direction=desc".to_string()).await[0], omar.id);
    for sort in ["name", "created_at", "updated_at"] {
        assert_eq!(list(format!("sort={sort}")).await.len(), 4, "sort={sort}");
        assert_eq!(
            list(format!("sort={sort}&direction=desc")).await.len(),
            4,
            "sort={sort} desc"
        );
    }

    // Invalid sort (including n_code), direction, status and
    // id filters are 422, not ignored.
    for (query, field) in [
        ("sort=n_code", "sort"),
        ("sort=password", "sort"),
        ("sort=name&direction=sideways", "direction"),
        ("status=unknown", "status"),
        ("role_id=abc", "role_id"),
        ("role_id=0", "role_id"),
        ("unit_id=-1", "unit_id"),
        ("unit_id=abc", "unit_id"),
    ] {
        let response = app.get(format!("/api/v1/users?{query}")).token(&token).await;
        assert_validation(&response, field);
    }

    Ok(())
}

#[laravel::test]
async fn person_candidates_are_in_scope_persons_without_any_account(app: Application) -> laravel::Result<()> {
    let (caller, token) = authorized().await?;
    let root = make_unit("root-unit").await?;
    let child = make_unit_under("child-unit", root.id).await?;
    let outside_unit = make_unit("outside-unit").await?;
    attach_to(&caller, root.id, "staff").await?;

    let ali = make_person("ali", "zarei", Some(root.id)).await?;
    let sara = make_person("sara", "amini", Some(child.id)).await?;

    // An active account and a soft-deleted account both take
    // the person out of the picker (restore, don't recreate).
    let with_account = make_person("reza", "account", Some(root.id)).await?;
    make_account(&with_account).await?;
    let deleted_account = make_person("omar", "deleted", Some(root.id)).await?;
    let deleted = make_account(&deleted_account).await?;
    soft_delete(&deleted).await?;

    let outside = make_person("mina", "outside", Some(outside_unit.id)).await?;
    let no_unit = make_person("neda", "nounit", None).await?;

    // The literal route answers the picker, never a user 404.
    let response = app.get("/api/v1/users/person-candidates").token(&token).await;
    assert_eq!(candidate_ids(&response), [ali.id, sara.id]);
    let body = response.json();
    let mut keys: Vec<&str> = body.as_object().unwrap().keys().map(String::as_str).collect();
    keys.sort_unstable();
    assert_eq!(keys, ["data", "links", "meta"], "exact list shape");
    for row in body["data"].as_array().unwrap() {
        assert_keys(row, &CANDIDATE_KEYS);
    }
    let row = &body["data"][0];
    assert_eq!(row["name"], "ali zarei");
    assert_eq!(row["n_code"], national_code::mask_national_code(&ali.n_code));
    assert_eq!(row["unit_id"], root.id);
    assert_eq!(row["unit_name"], "root-unit");
    assert_eq!(body["data"][1]["unit_name"], "child-unit");
    assert!(!response.text().contains(&ali.n_code), "full n_code leaked");
    assert!(!response.text().contains("09120000000"), "phone leaked");
    assert!(!response.text().contains("1990-05-17"), "birth_date leaked");
    assert!(!candidate_ids(&response).contains(&outside.id));
    assert!(!candidate_ids(&response).contains(&no_unit.id));

    let list = |query: String| {
        let app = &app;
        let token = &token;
        async move {
            candidate_ids(
                &app.get(format!("/api/v1/users/person-candidates?{query}"))
                    .token(token)
                    .await,
            )
        }
    };

    // Search (name words, Persian-digit national code, blank
    // ignored), unit filter inside/outside the scope, sorts.
    assert_eq!(list("search=sara".to_string()).await, [sara.id]);
    assert_eq!(list("search=ali%20zarei".to_string()).await, [ali.id]);
    assert_eq!(
        list(format!("search={}", persian_digits(&sara.n_code))).await,
        [sara.id]
    );
    assert_eq!(list("search=%20".to_string()).await, [ali.id, sara.id]);
    assert_eq!(list(format!("unit_id={}", child.id)).await, [sara.id]);
    assert_eq!(list(format!("unit_id={}", outside_unit.id)).await, Vec::<i64>::new());
    assert_eq!(list("sort=name&direction=desc".to_string()).await, [sara.id, ali.id]);
    assert_eq!(list("sort=name".to_string()).await, [ali.id, sara.id]);
    assert_eq!(list("sort=id&direction=desc".to_string()).await, [sara.id, ali.id]);
    assert_eq!(list("per_page=1&page=2".to_string()).await, [sara.id]);

    for (query, field) in [
        ("sort=created_at", "sort"),
        ("sort=n_code", "sort"),
        ("direction=sideways", "direction"),
        ("unit_id=abc", "unit_id"),
        ("unit_id=0", "unit_id"),
        ("per_page=101", "per_page"),
        ("per_page=0", "per_page"),
        ("page=abc", "page"),
    ] {
        let response = app
            .get(format!("/api/v1/users/person-candidates?{query}"))
            .token(&token)
            .await;
        assert_validation(&response, field);
    }

    Ok(())
}

// ---------------------------------------------------------------------
// Task 5 of 12: POST /api/v1/users (createUser).
// ---------------------------------------------------------------------

/// The fully-authorized creator: both write abilities and both
/// permissions, plus the privileges the happy path grants
/// (`expert` holds create_ticket + view_assigned_tickets; the
/// direct grant is organization) so the ceiling passes.
async fn creator() -> laravel::Result<(User, String)> {
    user_with_token(
        &[
            "manage_users",
            "manage_roles",
            "create_ticket",
            "view_assigned_tickets",
            "organization",
        ],
        &[USERS_WRITE, ROLES_WRITE],
    )
    .await
}

async fn role_id(name: &str) -> laravel::Result<i64> {
    let id: Option<i64> = db::table("roles").filter(col("name").eq(name)).value("id").await?;
    Ok(id.expect("role is seeded"))
}

async fn permission_id(name: &str) -> laravel::Result<i64> {
    let id: Option<i64> = db::table("permissions")
        .filter(col("name").eq(name))
        .value("id")
        .await?;
    Ok(id.expect("permission is seeded"))
}

/// A valid create body for `person_id` granting `role_ids`;
/// the caller's password is `make_account`'s "password".
fn create_body(person_id: i64, role_ids: &[i64]) -> serde_json::Value {
    json!({
        "person_id": person_id,
        "password": "initial-password",
        "role_ids": role_ids,
        "current_password": "password",
    })
}

async fn account_count(person: &Person) -> laravel::Result<u64> {
    db::table("users")
        .filter(col("n_code").eq(person.n_code.clone()))
        .count()
        .await
}

/// SUCCESS rows only: since Records + Audit task 5 of 12 a
/// refused sensitive mutation also writes a DENIED row
/// (pinned in `tests/audit_migration.rs`); this helper counts
/// the successful-mutation trail it always counted.
async fn user_created_audits() -> laravel::Result<Vec<ActivityLog>> {
    Ok(ActivityLog::query()
        .get()
        .await?
        .into_iter()
        .filter(|row| row.activity_type == "user.created" && row.outcome == "SUCCESS")
        .collect())
}

fn assert_scope_invalid(response: &TestResponse) {
    response.assert_status(422);
    let body = response.json();
    assert_eq!(body["code"], "SCOPE_INVALID");
    assert!(
        body["errors"]["units"]
            .as_array()
            .is_some_and(|messages| !messages.is_empty()),
        "errors.units names the field: {body}"
    );
}

#[laravel::test]
async fn create_returns_the_exact_dto_and_writes_one_audit_row(app: Application) -> laravel::Result<()> {
    let (caller, token) = creator().await?;
    let root = make_unit("root-unit").await?;
    let child = make_unit_under("child-unit", root.id).await?;
    attach_to(&caller, root.id, "staff").await?;

    let person = make_person("ali", "zarei", Some(child.id)).await?;
    let expert = role_id("expert").await?;
    let organization = permission_id("organization").await?;
    let mut body = create_body(person.id, &[expert]);
    body["direct_permission_ids"] = json!([organization]);
    body["units"] = json!([
        { "unit_id": root.id, "role": "staff" },
        { "unit_id": child.id, "role": "responsible", "is_primary": true },
    ]);

    let response = app.post("/api/v1/users").token(&token).json(body).await;
    response.assert_status(201);
    let etag = response.header("etag").expect("create carries an ETag");
    assert!(etag.starts_with('"') && etag.ends_with('"'), "ETag is quoted: {etag}");
    let body = response.json();
    assert_eq!(body.as_object().unwrap().len(), 1, "create is exactly {{data}}");
    let data = &body["data"];
    assert_keys(data, &USER_KEYS);
    assert_eq!(data["person_id"], person.id);
    assert_eq!(data["name"], "ali zarei");
    assert_eq!(data["n_code"], national_code::mask_national_code(&person.n_code));
    assert_eq!(data["is_active"], true);
    assert_eq!(data["must_change_password"], true);
    assert_eq!(data["roles"].as_array().unwrap().len(), 1);
    assert_keys(&data["roles"][0], &["id", "label", "name"]);
    assert_eq!(data["roles"][0]["id"], expert);
    assert_eq!(data["roles"][0]["name"], "expert");
    assert_eq!(data["direct_permissions"].as_array().unwrap().len(), 1);
    assert_keys(&data["direct_permissions"][0], &["id", "label", "name"]);
    assert_eq!(data["direct_permissions"][0]["name"], "organization");
    assert_eq!(
        data["units"],
        json!([
            { "id": root.id, "name": "root-unit", "role": "staff", "is_primary": false },
            { "id": child.id, "name": "child-unit", "role": "responsible", "is_primary": true },
        ])
    );
    assert!(
        !response.text().contains(&person.n_code),
        "full n_code leaked in create"
    );
    assert!(
        !response.text().contains("initial-password"),
        "initial password leaked in create"
    );
    assert!(
        !response.text().contains("\"password\":"),
        "password key leaked in create"
    );

    // The handed-over password is the account's password
    // (bcrypt, verified like login does).
    let created = User::query()
        .filter(User::n_code.eq(person.n_code.clone()))
        .first()
        .await?
        .expect("account exists");
    assert_eq!(data["id"], created.id);
    assert!(laravel::hash::check("initial-password", &created.password).await);
    assert!(!laravel::hash::check("wrong-password", &created.password).await);
    assert_eq!(account_count(&person).await?, 1);

    // Exactly one audit row, by the caller, on the new user,
    // carrying ids and names only — never the password or the
    // full national code.
    let audits = user_created_audits().await?;
    assert_eq!(audits.len(), 1);
    assert_eq!(audits[0].user_id, Some(caller.id));
    assert_eq!(audits[0].subject_id, Some(created.id));
    let serialized = format!("{:?} {:?}", audits[0].old_values, audits[0].new_values);
    assert!(!serialized.contains("initial-password"), "audit carries the password");
    assert!(!serialized.contains(&person.n_code), "audit carries the full n_code");

    // Optional fields omitted entirely: no direct permissions,
    // no memberships; a single membership without an explicit
    // primary becomes primary (the service rule).
    let second = make_person("sara", "amini", Some(root.id)).await?;
    let user_role = role_id("user").await?;
    let response = app
        .post("/api/v1/users")
        .token(&token)
        .json(create_body(second.id, &[user_role]))
        .await;
    response.assert_status(201);
    assert_eq!(response.json()["data"]["direct_permissions"], json!([]));
    assert_eq!(response.json()["data"]["units"], json!([]));

    let third = make_person("reza", "karimi", Some(root.id)).await?;
    let mut body = create_body(third.id, &[user_role]);
    body["units"] = json!([{ "unit_id": child.id, "role": "staff" }]);
    let response = app.post("/api/v1/users").token(&token).json(body).await;
    response.assert_status(201);
    assert_eq!(
        response.json()["data"]["units"],
        json!([{ "id": child.id, "name": "child-unit", "role": "staff", "is_primary": true }])
    );

    Ok(())
}

#[laravel::test]
async fn create_needs_both_write_gates(app: Application) -> laravel::Result<()> {
    let root = make_unit("root-unit").await?;
    let person = make_person("ali", "zarei", Some(root.id)).await?;
    let user_role = role_id("user").await?;
    let body = create_body(person.id, &[user_role]);

    // Each half of each gate missing in turn: abilities
    // without permissions, one permission only, permissions
    // without one (or either) ability, read abilities instead
    // of write. All 403, and no account is created.
    for (permissions, abilities) in [
        (&[][..], &[USERS_WRITE, ROLES_WRITE][..]),
        (&["manage_users"][..], &[USERS_WRITE, ROLES_WRITE][..]),
        (&["manage_roles"][..], &[USERS_WRITE, ROLES_WRITE][..]),
        (&["manage_users", "manage_roles"][..], &[USERS_WRITE][..]),
        (&["manage_users", "manage_roles"][..], &[ROLES_WRITE][..]),
        (&["manage_users", "manage_roles"][..], &[][..]),
        (&["manage_users", "manage_roles"][..], &[USERS_READ, "roles:read"][..]),
    ] {
        let (caller, token) = user_with_token(permissions, abilities).await?;
        attach_to(&caller, root.id, "staff").await?;
        grant(&caller, &["create_ticket"]).await?;
        assert_envelope(
            &app.post("/api/v1/users").token(&token).json(body.clone()).await,
            403,
            "AUTH_FORBIDDEN",
        );
    }
    assert_eq!(account_count(&person).await?, 0);

    // No token at all: the guard's generic 401.
    assert_envelope(
        &app.post("/api/v1/users").json(body.clone()).await,
        401,
        "AUTH_UNAUTHENTICATED",
    );

    // acting_as without a current token fails closed, even
    // fully authorized and in scope.
    let (caller, _token) = creator().await?;
    attach_to(&caller, root.id, "staff").await?;
    assert_envelope(
        &app.post("/api/v1/users").acting_as(&caller).json(body).await,
        403,
        "AUTH_FORBIDDEN",
    );
    assert_eq!(account_count(&person).await?, 0);

    Ok(())
}

#[laravel::test]
async fn create_person_scope_is_fail_closed_and_existing_accounts_conflict(app: Application) -> laravel::Result<()> {
    let (caller, token) = creator().await?;
    let root = make_unit("root-unit").await?;
    let outside_unit = make_unit("outside-unit").await?;
    attach_to(&caller, root.id, "staff").await?;
    let user_role = role_id("user").await?;

    // Out of scope, no unit and missing are the identical 404.
    let outside = make_person("ali", "outside", Some(outside_unit.id)).await?;
    let no_unit = make_person("mina", "nounit", None).await?;
    let expected = assert_envelope(
        &app.post("/api/v1/users")
            .token(&token)
            .json(create_body(outside.id, &[user_role]))
            .await,
        404,
        "RESOURCE_NOT_FOUND",
    );
    for person_id in [no_unit.id, 999_999_999] {
        assert_eq!(
            assert_envelope(
                &app.post("/api/v1/users")
                    .token(&token)
                    .json(create_body(person_id, &[user_role]))
                    .await,
                404,
                "RESOURCE_NOT_FOUND",
            ),
            expected,
            "identical 404 for person {person_id}"
        );
    }
    assert_eq!(account_count(&outside).await?, 0);

    // An active account conflicts; so does a soft-deleted one
    // (restore, don't recreate).
    let active = make_person("sara", "amini", Some(root.id)).await?;
    make_account(&active).await?;
    assert_envelope(
        &app.post("/api/v1/users")
            .token(&token)
            .json(create_body(active.id, &[user_role]))
            .await,
        409,
        "CONFLICT",
    );
    let deleted = make_person("omar", "deleted", Some(root.id)).await?;
    let deleted_account = make_account(&deleted).await?;
    soft_delete(&deleted_account).await?;
    assert_envelope(
        &app.post("/api/v1/users")
            .token(&token)
            .json(create_body(deleted.id, &[user_role]))
            .await,
        409,
        "CONFLICT",
    );
    assert_eq!(account_count(&active).await?, 1);
    assert_eq!(account_count(&deleted).await?, 1);
    assert_eq!(user_created_audits().await?.len(), 0);

    Ok(())
}

#[laravel::test]
async fn create_respects_the_delegation_ceiling(app: Application) -> laravel::Result<()> {
    // A non-admin creator holding only the dual gate plus
    // create_ticket: the `user` role is within the ceiling,
    // everything above it is not.
    let (caller, token) = user_with_token(
        &["manage_users", "manage_roles", "create_ticket"],
        &[USERS_WRITE, ROLES_WRITE],
    )
    .await?;
    let root = make_unit("root-unit").await?;
    attach_to(&caller, root.id, "staff").await?;
    let person = make_person("ali", "zarei", Some(root.id)).await?;

    // A role whose permissions the caller does not all hold.
    let unit_manager = role_id("unit_manager").await?;
    assert_envelope(
        &app.post("/api/v1/users")
            .token(&token)
            .json(create_body(person.id, &[unit_manager]))
            .await,
        403,
        "AUTH_FORBIDDEN",
    );

    // The admin role, reserved for admins.
    let admin = role_id("admin").await?;
    assert_envelope(
        &app.post("/api/v1/users")
            .token(&token)
            .json(create_body(person.id, &[admin]))
            .await,
        403,
        "AUTH_FORBIDDEN",
    );

    // A direct permission the caller does not hold.
    let user_role = role_id("user").await?;
    let manage_hardware = permission_id("manage_hardware").await?;
    let mut body = create_body(person.id, &[user_role]);
    body["direct_permission_ids"] = json!([manage_hardware]);
    assert_envelope(
        &app.post("/api/v1/users").token(&token).json(body).await,
        403,
        "AUTH_FORBIDDEN",
    );

    assert_eq!(account_count(&person).await?, 0);
    assert_eq!(user_created_audits().await?.len(), 0);

    // Within the ceiling the same person is created.
    let response = app
        .post("/api/v1/users")
        .token(&token)
        .json(create_body(person.id, &[user_role]))
        .await;
    response.assert_status(201);
    assert_eq!(account_count(&person).await?, 1);

    Ok(())
}

#[laravel::test]
async fn create_step_up_and_validation(app: Application) -> laravel::Result<()> {
    let (caller, token) = creator().await?;
    let root = make_unit("root-unit").await?;
    attach_to(&caller, root.id, "staff").await?;
    let person = make_person("ali", "zarei", Some(root.id)).await?;
    let user_role = role_id("user").await?;

    // Step-up missing, empty and wrong are all the same 403
    // (never a 422), and no account is created.
    for current in [None, Some(""), Some("wrong-password")] {
        let mut body = create_body(person.id, &[user_role]);
        match current {
            Some(current) => body["current_password"] = json!(current),
            None => {
                body.as_object_mut().unwrap().remove("current_password");
            }
        }
        assert_envelope(
            &app.post("/api/v1/users").token(&token).json(body).await,
            403,
            "STEP_UP_REQUIRED",
        );
    }
    assert_eq!(account_count(&person).await?, 0);

    // Structural validation names each field in one 422.
    let cases: Vec<(serde_json::Value, &str)> = vec![
        (
            json!({ "person_id": person.id, "password": "short", "role_ids": [user_role], "current_password": "password" }),
            "password",
        ),
        (
            json!({ "person_id": person.id, "password": "initial-password", "role_ids": [], "current_password": "password" }),
            "role_ids",
        ),
        (
            json!({ "person_id": person.id, "password": "initial-password", "role_ids": [user_role, user_role], "current_password": "password" }),
            "role_ids",
        ),
        (
            json!({ "person_id": 0, "password": "initial-password", "role_ids": [user_role], "current_password": "password" }),
            "person_id",
        ),
        (
            json!({ "person_id": "1", "password": "initial-password", "role_ids": [user_role], "current_password": "password" }),
            "person_id",
        ),
        (
            json!({ "person_id": person.id, "password": "initial-password", "role_ids": [user_role], "direct_permission_ids": [1, 1], "current_password": "password" }),
            "direct_permission_ids",
        ),
        (
            json!({ "person_id": person.id, "password": "initial-password", "role_ids": [user_role], "current_password": "password", "is_admin": true }),
            "is_admin",
        ),
        (
            json!({ "password": "initial-password", "role_ids": [user_role], "current_password": "password" }),
            "person_id",
        ),
    ];
    for (body, field) in cases {
        assert_validation(&app.post("/api/v1/users").token(&token).json(body).await, field);
    }
    assert_eq!(account_count(&person).await?, 0);
    assert_eq!(user_created_audits().await?.len(), 0);

    Ok(())
}

#[laravel::test]
async fn create_unknown_role_or_permission_rolls_back(app: Application) -> laravel::Result<()> {
    let (caller, token) = creator().await?;
    let root = make_unit("root-unit").await?;
    attach_to(&caller, root.id, "staff").await?;
    let person = make_person("ali", "zarei", Some(root.id)).await?;
    let user_role = role_id("user").await?;

    assert_envelope(
        &app.post("/api/v1/users")
            .token(&token)
            .json(create_body(person.id, &[999_999_999]))
            .await,
        404,
        "ROLE_NOT_FOUND",
    );

    let mut body = create_body(person.id, &[user_role]);
    body["direct_permission_ids"] = json!([999_999_999]);
    assert_envelope(
        &app.post("/api/v1/users").token(&token).json(body).await,
        404,
        "PERMISSION_NOT_FOUND",
    );

    // Nothing was written: no account, no audit row.
    assert_eq!(account_count(&person).await?, 0);
    assert_eq!(user_created_audits().await?.len(), 0);

    Ok(())
}

#[laravel::test]
async fn create_unit_membership_scope(app: Application) -> laravel::Result<()> {
    let (caller, token) = creator().await?;
    let root = make_unit("root-unit").await?;
    let child = make_unit_under("child-unit", root.id).await?;
    let outside_unit = make_unit("outside-unit").await?;
    let inactive = make_unit("inactive-unit").await?;
    db::table("units")
        .filter(col("id").eq(inactive.id))
        .update(values! { is_active: false })
        .await?;
    attach_to(&caller, root.id, "staff").await?;
    let person = make_person("ali", "zarei", Some(root.id)).await?;
    let user_role = role_id("user").await?;

    let with_units = |units: serde_json::Value| {
        let mut body = create_body(person.id, &[user_role]);
        body["units"] = units;
        body
    };

    // Unknown and inactive units are the same 422.
    for units in [
        json!([{ "unit_id": 999_999_999, "role": "staff" }]),
        json!([{ "unit_id": inactive.id, "role": "staff" }]),
        // Duplicate unit, and more than one primary.
        json!([
            { "unit_id": child.id, "role": "staff" },
            { "unit_id": child.id, "role": "responsible" },
        ]),
        json!([
            { "unit_id": root.id, "role": "staff", "is_primary": true },
            { "unit_id": child.id, "role": "staff", "is_primary": true },
        ]),
    ] {
        assert_scope_invalid(&app.post("/api/v1/users").token(&token).json(with_units(units)).await);
    }

    // An existing active unit beyond the caller's authority.
    assert_envelope(
        &app.post("/api/v1/users")
            .token(&token)
            .json(with_units(json!([{ "unit_id": outside_unit.id, "role": "staff" }])))
            .await,
        403,
        "SCOPE_OUT_OF_AUTHORITY",
    );

    // A malformed membership is a plain validation 422.
    assert_validation(
        &app.post("/api/v1/users")
            .token(&token)
            .json(with_units(json!([{ "unit_id": child.id, "role": "boss" }])))
            .await,
        "units",
    );

    assert_eq!(account_count(&person).await?, 0);
    assert_eq!(user_created_audits().await?.len(), 0);

    Ok(())
}

#[laravel::test]
async fn create_idempotency_replay_conflict_and_expiry(app: Application) -> laravel::Result<()> {
    let (caller, token) = creator().await?;
    let root = make_unit("root-unit").await?;
    attach_to(&caller, root.id, "staff").await?;
    let person = make_person("ali", "zarei", Some(root.id)).await?;
    let user_role = role_id("user").await?;
    let body = create_body(person.id, &[user_role]);

    let first = app
        .post("/api/v1/users")
        .token(&token)
        .header("idempotency-key", "create-ali-0001")
        .json(body.clone())
        .await;
    first.assert_status(201);
    let first_etag = first.header("etag").expect("ETag").to_string();

    // Same key, same body: the same 201, byte for byte in the
    // DTO, with no second account or audit row.
    let replay = app
        .post("/api/v1/users")
        .token(&token)
        .header("idempotency-key", "create-ali-0001")
        .json(body.clone())
        .await;
    replay.assert_status(201);
    assert_eq!(replay.json(), first.json());
    assert_eq!(replay.header("etag"), Some(first_etag.as_str()));
    assert_eq!(account_count(&person).await?, 1);
    assert_eq!(user_created_audits().await?.len(), 1);

    // Same key, different body: 409, still one account.
    let mut different = body.clone();
    different["password"] = json!("another-password");
    assert_envelope(
        &app.post("/api/v1/users")
            .token(&token)
            .header("idempotency-key", "create-ali-0001")
            .json(different)
            .await,
        409,
        "CONFLICT",
    );
    assert_eq!(account_count(&person).await?, 1);

    // A malformed key is a 422 before anything is created.
    let second = make_person("sara", "amini", Some(root.id)).await?;
    assert_validation(
        &app.post("/api/v1/users")
            .token(&token)
            .header("idempotency-key", "short")
            .json(create_body(second.id, &[user_role]))
            .await,
        "idempotency_key",
    );
    assert_eq!(account_count(&second).await?, 0);

    // After the 24-hour retention the key is free again, even
    // for a different body.
    db::table("idempotency_keys")
        .filter(col("user_id").eq(caller.id))
        .update(values! { expires_at: laravel::now() - laravel::time::ToSpan::hours(1) })
        .await?;
    let reused = app
        .post("/api/v1/users")
        .token(&token)
        .header("idempotency-key", "create-ali-0001")
        .json(create_body(second.id, &[user_role]))
        .await;
    reused.assert_status(201);
    assert_eq!(account_count(&second).await?, 1);
    assert_eq!(user_created_audits().await?.len(), 2);

    Ok(())
}

// ---------------------------------------------------------------------
// Task 6 of 12: full-sync edit (`PUT /api/v1/users/{id}`, dual
// gate) and the lifecycle trio (reset-password / deactivate /
// restore, `users:write` + `manage_users`). Real tokens
// throughout; `acting_as` only to pin fail-closed.
// ---------------------------------------------------------------------

/// The fully-authorized editor: the dual write gate plus the
/// permissions the ceiling tests grant from.
async fn editor() -> laravel::Result<(User, String)> {
    creator().await
}

/// The lifecycle caller: `manage_users` + `users:write` only.
async fn lifecycle_caller() -> laravel::Result<(User, String)> {
    user_with_token(&["manage_users"], &[USERS_WRITE]).await
}

/// A person in `unit_id` with an account holding `role_name`.
async fn target_in(unit_id: i64, role_name: &str) -> laravel::Result<(Person, User)> {
    let person = make_person("target", "user", Some(unit_id)).await?;
    let account = make_account(&person).await?;
    assign_role(&account, role_name).await?;
    Ok((person, account))
}

/// A valid full-sync edit body (no step-up password; tests
/// add it when the diff adds privilege).
fn update_body(role_ids: &[i64], permission_ids: &[i64], units: serde_json::Value) -> serde_json::Value {
    json!({
        "role_ids": role_ids,
        "direct_permission_ids": permission_ids,
        "units": units,
    })
}

/// Audit rows on one subject user, in write order.
async fn audit_rows_for(subject_id: i64) -> laravel::Result<Vec<ActivityLog>> {
    let mut rows: Vec<ActivityLog> = ActivityLog::query()
        .get()
        .await?
        .into_iter()
        .filter(|row| row.subject_id == Some(subject_id) && row.outcome == "SUCCESS")
        .collect();
    rows.sort_by_key(|row| row.id);
    Ok(rows)
}

async fn audit_types_for(subject_id: i64) -> laravel::Result<Vec<String>> {
    Ok(audit_rows_for(subject_id)
        .await?
        .into_iter()
        .map(|row| row.activity_type)
        .collect())
}

async fn api_token_count(user_id: i64) -> laravel::Result<u64> {
    db::table("api_tokens").filter(col("user_id").eq(user_id)).count().await
}

/// A real token for an existing user with exactly `abilities`.
async fn give_token(user: &User, abilities: &[&str]) -> laravel::Result<String> {
    let issued = api_tokens::issue(
        user,
        "flutter",
        abilities.iter().map(|ability| (*ability).to_string()).collect(),
    )
    .await?;
    Ok(issued.plain_text_token)
}

#[laravel::test]
async fn update_full_sync_audits_each_aspect_and_revokes_tokens(app: Application) -> laravel::Result<()> {
    let (caller, token) = editor().await?;
    let root = make_unit("root-unit").await?;
    let child = make_unit_under("child-unit", root.id).await?;
    attach_to(&caller, root.id, "staff").await?;

    let (_person, target) = target_in(child.id, "expert").await?;
    let expert = role_id("expert").await?;
    let user_role = role_id("user").await?;
    let organization = permission_id("organization").await?;
    let view_assigned = permission_id("view_assigned_tickets").await?;
    grant(&target, &["organization"]).await?;
    attach_to(&target, root.id, "staff").await?;
    let target_token = give_token(&target, &[USERS_READ]).await?;

    // Add a role and a direct permission, move the primary
    // membership: all three aspects change in one PUT.
    let mut body = update_body(
        &[expert, user_role],
        &[organization, view_assigned],
        json!([
            { "unit_id": root.id, "role": "staff" },
            { "unit_id": child.id, "role": "responsible", "is_primary": true },
        ]),
    );
    body["current_password"] = json!("password");
    let response = app
        .put(format!("/api/v1/users/{}", target.id))
        .token(&token)
        .json(body.clone())
        .await;
    response.assert_ok();
    let etag = response.header("etag").expect("update carries an ETag").to_string();
    assert!(etag.starts_with('"') && etag.ends_with('"'), "ETag is quoted: {etag}");
    let data = &response.json()["data"];
    assert_keys(data, &USER_KEYS);
    assert_eq!(data["id"], target.id);
    assert_eq!(data["is_active"], true);
    let role_ids: Vec<i64> = data["roles"]
        .as_array()
        .unwrap()
        .iter()
        .map(|role| role["id"].as_i64().unwrap())
        .collect();
    assert_eq!(role_ids, [expert, user_role]);
    let permission_ids: Vec<i64> = data["direct_permissions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|permission| permission["id"].as_i64().unwrap())
        .collect();
    assert_eq!(permission_ids, [organization, view_assigned]);
    assert_eq!(
        data["units"],
        json!([
            { "id": root.id, "name": "root-unit", "role": "staff", "is_primary": false },
            { "id": child.id, "name": "child-unit", "role": "responsible", "is_primary": true },
        ])
    );
    assert!(!response.text().contains("\"password\":"), "password key leaked");

    // One audit row per changed aspect, all by the caller;
    // the target's token is revoked.
    assert_eq!(
        audit_types_for(target.id).await?,
        ["user.roles_changed", "user.permissions_changed", "user.units_changed"]
    );
    assert!(
        audit_rows_for(target.id)
            .await?
            .iter()
            .all(|row| row.user_id == Some(caller.id)),
        "audit actor is the caller"
    );
    assert_eq!(api_token_count(target.id).await?, 0);
    assert_envelope(
        &app.get("/api/v1/me").token(&target_token).await,
        401,
        "AUTH_UNAUTHENTICATED",
    );

    // The identical edit again is neutral: no step-up
    // needed, no new audit row, no revocation, same ETag.
    let target_token = give_token(&target, &[USERS_READ]).await?;
    body.as_object_mut().unwrap().remove("current_password");
    let response = app
        .put(format!("/api/v1/users/{}", target.id))
        .token(&token)
        .json(body)
        .await;
    response.assert_ok();
    assert_eq!(
        response.header("etag").expect("ETag"),
        etag,
        "neutral edit keeps the ETag"
    );
    assert_eq!(audit_types_for(target.id).await?.len(), 3);
    assert_eq!(api_token_count(target.id).await?, 1);
    app.get("/api/v1/me").token(&target_token).await.assert_ok();

    Ok(())
}

#[laravel::test]
async fn update_needs_the_dual_gate_and_lifecycle_the_single_gate(app: Application) -> laravel::Result<()> {
    let root = make_unit("root-unit").await?;
    let (_person, target) = target_in(root.id, "user").await?;
    let user_role = role_id("user").await?;
    let body = update_body(&[user_role], &[], json!([]));
    let url = format!("/api/v1/users/{}", target.id);

    // Each half of each PUT gate missing in turn.
    for (permissions, abilities) in [
        (&[][..], &[USERS_WRITE, ROLES_WRITE][..]),
        (&["manage_users"][..], &[USERS_WRITE, ROLES_WRITE][..]),
        (&["manage_roles"][..], &[USERS_WRITE, ROLES_WRITE][..]),
        (&["manage_users", "manage_roles"][..], &[USERS_WRITE][..]),
        (&["manage_users", "manage_roles"][..], &[ROLES_WRITE][..]),
        (&["manage_users", "manage_roles"][..], &[][..]),
    ] {
        let (caller, token) = user_with_token(permissions, abilities).await?;
        attach_to(&caller, root.id, "staff").await?;
        assert_envelope(
            &app.put(&url).token(&token).json(body.clone()).await,
            403,
            "AUTH_FORBIDDEN",
        );
    }
    assert_envelope(&app.put(&url).json(body.clone()).await, 401, "AUTH_UNAUTHENTICATED");
    let (caller, _token) = editor().await?;
    attach_to(&caller, root.id, "staff").await?;
    assert_envelope(
        &app.put(&url).acting_as(&caller).json(body).await,
        403,
        "AUTH_FORBIDDEN",
    );

    // The lifecycle trio needs `users:write` + `manage_users`
    // — the roles half never substitutes, and neither half
    // alone is enough.
    let lifecycle: Vec<(String, Option<serde_json::Value>)> = vec![
        (
            format!("/api/v1/users/{}/reset-password", target.id),
            Some(json!({ "password": "new-password-1", "current_password": "password" })),
        ),
        (
            format!("/api/v1/users/{}/deactivate", target.id),
            Some(json!({ "current_password": "password" })),
        ),
        (format!("/api/v1/users/{}/restore", target.id), None),
    ];
    for (permissions, abilities) in [
        (&[][..], &[USERS_WRITE][..]),
        (&["manage_users"][..], &[][..]),
        (&["manage_roles"][..], &[USERS_WRITE, ROLES_WRITE][..]),
        (&["manage_users"][..], &[ROLES_WRITE][..]),
    ] {
        let (caller, token) = user_with_token(permissions, abilities).await?;
        attach_to(&caller, root.id, "staff").await?;
        for (url, payload) in &lifecycle {
            let request = app.post(url).token(&token);
            let response = match payload {
                Some(payload) => request.json(payload.clone()).await,
                None => request.await,
            };
            assert_envelope(&response, 403, "AUTH_FORBIDDEN");
        }
    }
    let (caller, _token) = lifecycle_caller().await?;
    attach_to(&caller, root.id, "staff").await?;
    for (url, payload) in &lifecycle {
        let request = app.post(url).acting_as(&caller);
        let response = match payload {
            Some(payload) => request.json(payload.clone()).await,
            None => request.await,
        };
        assert_envelope(&response, 403, "AUTH_FORBIDDEN");
    }
    assert_envelope(
        &app.post(format!("/api/v1/users/{}/restore", target.id)).await,
        401,
        "AUTH_UNAUTHENTICATED",
    );

    // Nothing was touched.
    assert_eq!(audit_types_for(target.id).await?.len(), 0);
    let reloaded = User::query().find_or_fail(target.id).await?;
    assert!(reloaded.deleted_at.is_none());
    assert!(laravel::hash::check("password", &reloaded.password).await);

    Ok(())
}

#[laravel::test]
async fn edit_and_lifecycle_scope_is_fail_closed_with_identical_404s(app: Application) -> laravel::Result<()> {
    let (caller, token) = editor().await?;
    let root = make_unit("root-unit").await?;
    let outside_unit = make_unit("outside-unit").await?;
    attach_to(&caller, root.id, "staff").await?;
    let user_role = role_id("user").await?;
    let body = update_body(&[user_role], &[], json!([]));

    let (_p, _inside) = target_in(root.id, "user").await?;
    let (_p, outside) = target_in(outside_unit.id, "user").await?;
    let (_p, deleted) = target_in(root.id, "user").await?;
    soft_delete(&deleted).await?;

    // Out of scope, missing, non-numeric, zero and (except
    // restore) soft-deleted are the exact same 404 on every
    // operation.
    let expected = assert_envelope(
        &app.put(format!("/api/v1/users/{}", outside.id))
            .token(&token)
            .json(body.clone())
            .await,
        404,
        "RESOURCE_NOT_FOUND",
    );
    for id in [
        "999999999".to_string(),
        "abc".to_string(),
        "0".to_string(),
        deleted.id.to_string(),
    ] {
        assert_eq!(
            assert_envelope(
                &app.put(format!("/api/v1/users/{id}"))
                    .token(&token)
                    .json(body.clone())
                    .await,
                404,
                "RESOURCE_NOT_FOUND",
            ),
            expected,
            "identical PUT 404 for {id}"
        );
        assert_eq!(
            assert_envelope(
                &app.post(format!("/api/v1/users/{id}/reset-password"))
                    .token(&token)
                    .json(json!({ "password": "new-password-1", "current_password": "password" }))
                    .await,
                404,
                "RESOURCE_NOT_FOUND",
            ),
            expected,
            "identical reset 404 for {id}"
        );
        assert_eq!(
            assert_envelope(
                &app.post(format!("/api/v1/users/{id}/deactivate"))
                    .token(&token)
                    .json(json!({ "current_password": "password" }))
                    .await,
                404,
                "RESOURCE_NOT_FOUND",
            ),
            expected,
            "identical deactivate 404 for {id}"
        );
    }
    for id in [outside.id.to_string(), "999999999".to_string(), "abc".to_string()] {
        assert_eq!(
            assert_envelope(
                &app.post(format!("/api/v1/users/{id}/restore")).token(&token).await,
                404,
                "RESOURCE_NOT_FOUND",
            ),
            expected,
            "identical restore 404 for {id}"
        );
    }

    // No admin shortcut: an admin outside the scope sees the
    // same 404, restore included.
    let admin = make_user().await?;
    assign_role(&admin, "admin").await?;
    let admin_token = give_token(&admin, &[USERS_WRITE, ROLES_WRITE]).await?;
    assert_envelope(
        &app.put(format!("/api/v1/users/{}", _inside.id))
            .token(&admin_token)
            .json(body.clone())
            .await,
        404,
        "RESOURCE_NOT_FOUND",
    );
    assert_envelope(
        &app.post(format!("/api/v1/users/{}/restore", deleted.id))
            .token(&admin_token)
            .await,
        404,
        "RESOURCE_NOT_FOUND",
    );

    // Visible through a membership alone (person outside),
    // and through the person's unit alone (no membership).
    let (_p, member_only) = target_in(outside_unit.id, "user").await?;
    attach_to(&member_only, root.id, "staff").await?;
    app.put(format!("/api/v1/users/{}", member_only.id))
        .token(&token)
        .json(update_body(
            &[user_role],
            &[],
            json!([{ "unit_id": root.id, "role": "staff", "is_primary": true }]),
        ))
        .await
        .assert_ok();
    app.put(format!("/api/v1/users/{}", _inside.id))
        .token(&token)
        .json(body)
        .await
        .assert_ok();

    Ok(())
}

#[laravel::test]
async fn self_edit_ceiling_delta_and_admin_reservation(app: Application) -> laravel::Result<()> {
    let (caller, token) = editor().await?;
    let root = make_unit("root-unit").await?;
    attach_to(&caller, root.id, "staff").await?;
    let user_role = role_id("user").await?;
    let unit_manager = role_id("unit_manager").await?;
    let manage_hardware = permission_id("manage_hardware").await?;

    // Nobody edits their own access.
    let mut body = update_body(&[user_role], &[], json!([]));
    body["current_password"] = json!("password");
    assert_envelope(
        &app.put(format!("/api/v1/users/{}", caller.id))
            .token(&token)
            .json(body)
            .await,
        403,
        "AUTH_FORBIDDEN",
    );

    // Adding above the ceiling is refused and changes
    // nothing: a role whose permissions the caller does not
    // all hold, and a direct permission they do not hold.
    let (_p, target) = target_in(root.id, "user").await?;
    let mut body = update_body(&[user_role, unit_manager], &[], json!([]));
    body["current_password"] = json!("password");
    assert_envelope(
        &app.put(format!("/api/v1/users/{}", target.id))
            .token(&token)
            .json(body)
            .await,
        403,
        "AUTH_FORBIDDEN",
    );
    let mut body = update_body(&[user_role], &[manage_hardware], json!([]));
    body["current_password"] = json!("password");
    assert_envelope(
        &app.put(format!("/api/v1/users/{}", target.id))
            .token(&token)
            .json(body)
            .await,
        403,
        "AUTH_FORBIDDEN",
    );
    assert_eq!(audit_types_for(target.id).await?.len(), 0);

    // Neutral and removing edits above the ceiling are
    // allowed, without step-up (nothing is added).
    let (_p, senior) = target_in(root.id, "unit_manager").await?;
    assign_role(&senior, "user").await?;
    grant(&senior, &["manage_hardware"]).await?;
    app.put(format!("/api/v1/users/{}", senior.id))
        .token(&token)
        .json(update_body(&[unit_manager, user_role], &[manage_hardware], json!([])))
        .await
        .assert_ok();
    assert_eq!(audit_types_for(senior.id).await?.len(), 0, "neutral above ceiling");
    app.put(format!("/api/v1/users/{}", senior.id))
        .token(&token)
        .json(update_body(&[user_role], &[], json!([])))
        .await
        .assert_ok();
    assert_eq!(
        audit_types_for(senior.id).await?,
        ["user.roles_changed", "user.permissions_changed"]
    );

    // An admin holder is reserved: a non-admin cannot edit,
    // reset, deactivate or even no-op-restore them.
    let (_p, admin_target) = target_in(root.id, "admin").await?;
    let admin_role = role_id("admin").await?;
    assert_envelope(
        &app.put(format!("/api/v1/users/{}", admin_target.id))
            .token(&token)
            .json(update_body(&[admin_role], &[], json!([])))
            .await,
        403,
        "AUTH_FORBIDDEN",
    );
    let (manager, manager_token) = lifecycle_caller().await?;
    attach_to(&manager, root.id, "staff").await?;
    assert_envelope(
        &app.post(format!("/api/v1/users/{}/reset-password", admin_target.id))
            .token(&manager_token)
            .json(json!({ "password": "new-password-1", "current_password": "password" }))
            .await,
        403,
        "AUTH_FORBIDDEN",
    );
    assert_envelope(
        &app.post(format!("/api/v1/users/{}/deactivate", admin_target.id))
            .token(&manager_token)
            .json(json!({ "current_password": "password" }))
            .await,
        403,
        "AUTH_FORBIDDEN",
    );
    assert_envelope(
        &app.post(format!("/api/v1/users/{}/restore", admin_target.id))
            .token(&manager_token)
            .await,
        403,
        "AUTH_FORBIDDEN",
    );

    // Self-deactivation is refused; self-reset is not access
    // self-edit and works (revoking the caller's own token).
    assert_envelope(
        &app.post(format!("/api/v1/users/{}/deactivate", manager.id))
            .token(&manager_token)
            .json(json!({ "current_password": "password" }))
            .await,
        403,
        "AUTH_FORBIDDEN",
    );
    let response = app
        .post(format!("/api/v1/users/{}/reset-password", manager.id))
        .token(&manager_token)
        .json(json!({ "password": "my-new-password", "current_password": "password" }))
        .await;
    response.assert_ok();
    assert_eq!(response.json()["data"]["must_change_password"], true);
    assert_envelope(
        &app.get("/api/v1/me").token(&manager_token).await,
        401,
        "AUTH_UNAUTHENTICATED",
    );

    // An admin edits another admin, and removing the admin
    // role from one of two admins is allowed (the last
    // active admin survives; a sequential last-admin
    // refusal is unreachable by design).
    let admin_caller = make_user().await?;
    assign_role(&admin_caller, "admin").await?;
    attach_to(&admin_caller, root.id, "staff").await?;
    let admin_token = give_token(&admin_caller, &[USERS_WRITE, ROLES_WRITE]).await?;
    app.put(format!("/api/v1/users/{}", admin_target.id))
        .token(&admin_token)
        .json(update_body(&[admin_role], &[], json!([])))
        .await
        .assert_ok();
    let mut body = update_body(&[user_role], &[], json!([]));
    body["current_password"] = json!("password");
    let response = app
        .put(format!("/api/v1/users/{}", admin_target.id))
        .token(&admin_token)
        .json(body)
        .await;
    response.assert_ok();
    assert_eq!(response.json()["data"]["roles"][0]["name"], "user");

    Ok(())
}

#[laravel::test]
async fn update_if_match_and_step_up_follow_the_diff(app: Application) -> laravel::Result<()> {
    let (caller, _token) = editor().await?;
    let root = make_unit("root-unit").await?;
    attach_to(&caller, root.id, "staff").await?;
    let token = give_token(&caller, &[USERS_READ, USERS_WRITE, ROLES_WRITE]).await?;
    let (_p, target) = target_in(root.id, "expert").await?;
    let expert = role_id("expert").await?;
    let user_role = role_id("user").await?;
    let url = format!("/api/v1/users/{}", target.id);

    let show = app.get(&url).token(&token).await;
    show.assert_ok();
    let etag = show.header("etag").expect("show ETag").to_string();

    // Adding a role without step-up (missing or wrong) is
    // 403 STEP_UP_REQUIRED and changes nothing.
    for current in [None, Some("wrong-password")] {
        let mut body = update_body(&[expert, user_role], &[], json!([]));
        if let Some(current) = current {
            body["current_password"] = json!(current);
        }
        assert_envelope(&app.put(&url).token(&token).json(body).await, 403, "STEP_UP_REQUIRED");
    }
    assert_eq!(audit_types_for(target.id).await?.len(), 0);

    // A stale If-Match is 412 and changes nothing, even
    // with step-up satisfied.
    let mut body = update_body(&[expert, user_role], &[], json!([]));
    body["current_password"] = json!("password");
    assert_envelope(
        &app.put(&url)
            .token(&token)
            .header("if-match", format!("\"user-{}-1\"", target.id))
            .json(body.clone())
            .await,
        412,
        "PRECONDITION_FAILED",
    );
    assert_eq!(audit_types_for(target.id).await?.len(), 0);

    // The fresh ETag proceeds; absent If-Match proceeds too
    // (the removal below), and neither removal nor a
    // unit-only change needs step-up.
    app.put(&url)
        .token(&token)
        .header("if-match", &etag)
        .json(body)
        .await
        .assert_ok();
    app.put(&url)
        .token(&token)
        .json(update_body(&[expert], &[], json!([])))
        .await
        .assert_ok();
    app.put(&url)
        .token(&token)
        .json(update_body(
            &[expert],
            &[],
            json!([{ "unit_id": root.id, "role": "responsible", "is_primary": true }]),
        ))
        .await
        .assert_ok();
    assert_eq!(
        audit_types_for(target.id).await?,
        ["user.roles_changed", "user.roles_changed", "user.units_changed"]
    );

    Ok(())
}

#[laravel::test]
async fn reset_password_step_up_revocation_and_login(app: Application) -> laravel::Result<()> {
    let (caller, token) = lifecycle_caller().await?;
    let root = make_unit("root-unit").await?;
    attach_to(&caller, root.id, "staff").await?;
    let (person, target) = target_in(root.id, "user").await?;
    let target_token = give_token(&target, &[USERS_READ]).await?;
    let url = format!("/api/v1/users/{}/reset-password", target.id);

    // Step-up missing or wrong: 403, nothing changes.
    for current in [None, Some("wrong-password")] {
        let mut body = json!({ "password": "reset-secret-1" });
        if let Some(current) = current {
            body["current_password"] = json!(current);
        }
        assert_envelope(&app.post(&url).token(&token).json(body).await, 403, "STEP_UP_REQUIRED");
    }
    // Validation: short password, unknown field.
    assert_validation(
        &app.post(&url)
            .token(&token)
            .json(json!({ "password": "short", "current_password": "password" }))
            .await,
        "password",
    );
    assert_validation(
        &app.post(&url)
            .token(&token)
            .json(json!({ "password": "reset-secret-1", "current_password": "password", "role_ids": [] }))
            .await,
        "role_ids",
    );
    assert_eq!(audit_types_for(target.id).await?.len(), 0);
    assert_eq!(api_token_count(target.id).await?, 1);

    let response = app
        .post(&url)
        .token(&token)
        .json(json!({ "password": "reset-secret-1", "current_password": "password" }))
        .await;
    response.assert_ok();
    assert!(response.header("etag").is_some(), "reset carries an ETag");
    let data = &response.json()["data"];
    assert_keys(data, &USER_KEYS);
    assert_eq!(data["must_change_password"], true);
    assert_eq!(data["is_active"], true);
    assert!(!response.text().contains("reset-secret-1"), "new password leaked");

    assert_eq!(audit_types_for(target.id).await?, ["user.password_reset"]);
    assert_eq!(api_token_count(target.id).await?, 0);
    assert_envelope(
        &app.get("/api/v1/me").token(&target_token).await,
        401,
        "AUTH_UNAUTHENTICATED",
    );

    // The old password no longer logs in; the new one does.
    assert_envelope(
        &app.post("/api/v1/login")
            .json(json!({ "n_code": person.n_code, "password": "password" }))
            .await,
        401,
        "AUTH_INVALID_CREDENTIALS",
    );
    app.post("/api/v1/login")
        .json(json!({ "n_code": person.n_code, "password": "reset-secret-1" }))
        .await
        .assert_ok();

    Ok(())
}

#[laravel::test]
async fn deactivate_and_restore_lifecycle(app: Application) -> laravel::Result<()> {
    let (caller, token) = lifecycle_caller().await?;
    let root = make_unit("root-unit").await?;
    attach_to(&caller, root.id, "staff").await?;
    let (person, target) = target_in(root.id, "user").await?;
    let target_token = give_token(&target, &[USERS_READ]).await?;
    let deactivate_url = format!("/api/v1/users/{}/deactivate", target.id);
    let restore_url = format!("/api/v1/users/{}/restore", target.id);

    // Step-up missing or wrong: 403. Validation: over-long
    // reason, unknown field.
    for current in [None, Some("wrong-password")] {
        let mut body = json!({});
        if let Some(current) = current {
            body["current_password"] = json!(current);
        }
        assert_envelope(
            &app.post(&deactivate_url).token(&token).json(body).await,
            403,
            "STEP_UP_REQUIRED",
        );
    }
    assert_validation(
        &app.post(&deactivate_url)
            .token(&token)
            .json(json!({ "current_password": "password", "reason": "x".repeat(501) }))
            .await,
        "reason",
    );
    assert_validation(
        &app.post(&deactivate_url)
            .token(&token)
            .json(json!({ "current_password": "password", "force": true }))
            .await,
        "force",
    );

    // The reason is accepted but never persisted (audit
    // carries ids/booleans only).
    let response = app
        .post(&deactivate_url)
        .token(&token)
        .json(json!({ "current_password": "password", "reason": "reason-secret-text" }))
        .await;
    response.assert_ok();
    assert!(response.header("etag").is_some(), "deactivate carries an ETag");
    let data = &response.json()["data"];
    assert_keys(data, &USER_KEYS);
    assert_eq!(data["is_active"], false);
    assert!(!response.text().contains("reason-secret-text"));
    assert_eq!(audit_types_for(target.id).await?, ["user.deactivated"]);
    let rows = audit_rows_for(target.id).await?;
    let serialized = format!("{:?} {:?}", rows[0].old_values, rows[0].new_values);
    assert!(
        !serialized.contains("reason-secret-text"),
        "reason reached the audit trail"
    );

    // Login and the old token are refused; deactivating or
    // resetting again is the identical 404.
    assert_eq!(api_token_count(target.id).await?, 0);
    assert_envelope(
        &app.get("/api/v1/me").token(&target_token).await,
        401,
        "AUTH_UNAUTHENTICATED",
    );
    assert_envelope(
        &app.post("/api/v1/login")
            .json(json!({ "n_code": person.n_code, "password": "password" }))
            .await,
        401,
        "AUTH_INVALID_CREDENTIALS",
    );
    assert_envelope(
        &app.post(&deactivate_url)
            .token(&token)
            .json(json!({ "current_password": "password" }))
            .await,
        404,
        "RESOURCE_NOT_FOUND",
    );

    // Restore takes no body: a non-empty one is a 422.
    assert_validation(
        &app.post(&restore_url)
            .token(&token)
            .json(json!({ "force": true }))
            .await,
        "body",
    );
    let response = app.post(&restore_url).token(&token).await;
    response.assert_ok();
    assert!(response.header("etag").is_some(), "restore carries an ETag");
    assert_eq!(response.json()["data"]["is_active"], true);
    assert_eq!(audit_types_for(target.id).await?, ["user.deactivated", "user.restored"]);
    // The old token stays revoked; a fresh login works.
    assert_envelope(
        &app.get("/api/v1/me").token(&target_token).await,
        401,
        "AUTH_UNAUTHENTICATED",
    );
    let login = app
        .post("/api/v1/login")
        .json(json!({ "n_code": person.n_code, "password": "password" }))
        .await;
    login.assert_ok();
    let fresh_token = login.json()["token"].as_str().expect("login token").to_string();

    // Restoring the already active user is a no-op success:
    // no audit row, the live token keeps working.
    app.post(&restore_url).token(&token).json(json!({})).await.assert_ok();
    assert_eq!(audit_types_for(target.id).await?.len(), 2);
    app.get("/api/v1/me").token(&fresh_token).await.assert_ok();

    // A stray token row created while deactivated is
    // deleted by restore, never revived.
    let (_p, second) = target_in(root.id, "user").await?;
    app.post(format!("/api/v1/users/{}/deactivate", second.id))
        .token(&token)
        .json(json!({ "current_password": "password" }))
        .await
        .assert_ok();
    let stray = give_token(&second, &[USERS_READ]).await?;
    assert_eq!(api_token_count(second.id).await?, 1);
    app.post(format!("/api/v1/users/{}/restore", second.id))
        .token(&token)
        .await
        .assert_ok();
    assert_eq!(api_token_count(second.id).await?, 0);
    assert_envelope(&app.get("/api/v1/me").token(&stray).await, 401, "AUTH_UNAUTHENTICATED");

    Ok(())
}

#[laravel::test]
async fn update_validation_unknown_ids_and_unit_scope(app: Application) -> laravel::Result<()> {
    let (caller, token) = editor().await?;
    let root = make_unit("root-unit").await?;
    let child = make_unit_under("child-unit", root.id).await?;
    let outside_unit = make_unit("outside-unit").await?;
    let inactive_unit = make_unit_under("inactive-unit", root.id).await?;
    db::table("units")
        .filter(col("id").eq(inactive_unit.id))
        .update(values! { is_active: false })
        .await?;
    attach_to(&caller, root.id, "staff").await?;
    let (_p, target) = target_in(root.id, "user").await?;
    let user_role = role_id("user").await?;
    let expert = role_id("expert").await?;
    let url = format!("/api/v1/users/{}", target.id);

    // Structural validation names each field.
    let cases: Vec<(serde_json::Value, &str)> = vec![
        (update_body(&[], &[], json!([])), "role_ids"),
        (update_body(&[user_role, user_role], &[], json!([])), "role_ids"),
        (update_body(&[0], &[], json!([])), "role_ids"),
        (json!({ "role_ids": [user_role], "units": [] }), "direct_permission_ids"),
        (json!({ "role_ids": [user_role], "direct_permission_ids": [] }), "units"),
        (
            json!({ "role_ids": [user_role], "direct_permission_ids": [], "units": [], "person_id": 1 }),
            "person_id",
        ),
        (
            update_body(
                &[user_role],
                &[],
                json!([{ "unit_id": root.id, "role": "staff", "extra": true }]),
            ),
            "units",
        ),
        (
            update_body(&[user_role], &[], json!([{ "unit_id": root.id, "role": "boss" }])),
            "units",
        ),
    ];
    for (body, field) in cases {
        assert_validation(&app.put(&url).token(&token).json(body).await, field);
    }
    assert_validation(&app.put(&url).token(&token).json(json!([user_role])).await, "body");

    // Unknown role/permission ids keep their contract codes
    // (after step-up: an unknown id counts as added).
    let mut body = update_body(&[999_999], &[], json!([]));
    body["current_password"] = json!("password");
    assert_envelope(&app.put(&url).token(&token).json(body).await, 404, "ROLE_NOT_FOUND");
    let mut body = update_body(&[user_role], &[999_999], json!([]));
    body["current_password"] = json!("password");
    assert_envelope(
        &app.put(&url).token(&token).json(body).await,
        404,
        "PERMISSION_NOT_FOUND",
    );

    // Atomicity: a valid role addition beside an unknown
    // permission applies nothing at all.
    let mut body = update_body(&[user_role, expert], &[999_999], json!([]));
    body["current_password"] = json!("password");
    assert_envelope(
        &app.put(&url).token(&token).json(body).await,
        404,
        "PERMISSION_NOT_FOUND",
    );
    assert_eq!(audit_types_for(target.id).await?.len(), 0);
    let role_rows: Vec<i64> = db::table("model_has_roles")
        .filter(col("model_id").eq(target.id))
        .pluck("role_id")
        .await?;
    assert_eq!(role_rows, [user_role], "the valid half was not applied");

    // Unit scope: duplicate, two primaries, unknown and
    // inactive are SCOPE_INVALID; an active unit beyond the
    // caller's authority is SCOPE_OUT_OF_AUTHORITY.
    for units in [
        json!([
            { "unit_id": root.id, "role": "staff" },
            { "unit_id": root.id, "role": "responsible" },
        ]),
        json!([
            { "unit_id": root.id, "role": "staff", "is_primary": true },
            { "unit_id": child.id, "role": "staff", "is_primary": true },
        ]),
        json!([{ "unit_id": 999_999, "role": "staff" }]),
        json!([{ "unit_id": inactive_unit.id, "role": "staff" }]),
    ] {
        assert_scope_invalid(
            &app.put(&url)
                .token(&token)
                .json(update_body(&[user_role], &[], units))
                .await,
        );
    }
    assert_envelope(
        &app.put(&url)
            .token(&token)
            .json(update_body(
                &[user_role],
                &[],
                json!([{ "unit_id": outside_unit.id, "role": "staff" }]),
            ))
            .await,
        403,
        "SCOPE_OUT_OF_AUTHORITY",
    );
    assert_eq!(audit_types_for(target.id).await?.len(), 0);

    // Keeping an existing membership that sits outside the
    // caller's scope is refused the same way (the edit
    // never re-grants scope the caller no longer has);
    // removing it is fine.
    attach_to(&target, outside_unit.id, "staff").await?;
    assert_envelope(
        &app.put(&url)
            .token(&token)
            .json(update_body(
                &[user_role],
                &[],
                json!([{ "unit_id": outside_unit.id, "role": "staff", "is_primary": true }]),
            ))
            .await,
        403,
        "SCOPE_OUT_OF_AUTHORITY",
    );
    app.put(&url)
        .token(&token)
        .json(update_body(&[user_role], &[], json!([])))
        .await
        .assert_ok();
    assert_eq!(audit_types_for(target.id).await?, ["user.units_changed"]);

    Ok(())
}

// ---------------------------------------------------------------------
// Task 8 of 12: PUT /api/v1/users/{id}/units (replaceUserUnits) —
// the unit-membership full-sync behind `users:write` +
// `manage_users` alone (no roles half, no step-up), scoped
// fail-closed like the edit, delegating to the service's
// `sync_user_units`. Real tokens throughout; `acting_as` only
// to pin fail-closed.
// ---------------------------------------------------------------------

/// A replace-units body: the complete desired membership set.
fn units_body(units: serde_json::Value) -> serde_json::Value {
    json!({ "units": units })
}

/// The stored memberships of a user as `(unit_id, role,
/// is_primary)` in unit-id order.
async fn membership_rows(user_id: i64) -> laravel::Result<Vec<(i64, String, bool)>> {
    let unit_ids: Vec<i64> = db::table("user_units")
        .filter(col("user_id").eq(user_id))
        .order_by("unit_id")
        .pluck("unit_id")
        .await?;
    let roles: Vec<String> = db::table("user_units")
        .filter(col("user_id").eq(user_id))
        .order_by("unit_id")
        .pluck("role")
        .await?;
    let primaries: Vec<bool> = db::table("user_units")
        .filter(col("user_id").eq(user_id))
        .order_by("unit_id")
        .pluck("is_primary")
        .await?;
    Ok(unit_ids
        .into_iter()
        .zip(roles)
        .zip(primaries)
        .map(|((unit_id, role), is_primary)| (unit_id, role, is_primary))
        .collect())
}

#[laravel::test]
async fn replace_units_full_sync_primary_rules_audit_and_revocation(app: Application) -> laravel::Result<()> {
    let (caller, token) = lifecycle_caller().await?;
    let root = make_unit("root-unit").await?;
    let child = make_unit_under("child-unit", root.id).await?;
    let sibling = make_unit_under("sibling-unit", root.id).await?;
    attach_to(&caller, root.id, "staff").await?;

    // The target's person sits in `child`; the memberships
    // start as root (primary) + child.
    let (person, target) = target_in(child.id, "user").await?;
    attach_to(&target, root.id, "staff").await?;
    attach_to(&target, child.id, "staff").await?;
    target.set_primary_unit(root.id).await?;
    let target_token = give_token(&target, &[USERS_READ]).await?;
    // Backdated so the fresh ETag after the change is
    // distinguishable from the pre-change validator.
    db::table("users")
        .filter(col("id").eq(target.id))
        .update(values! { updated_at: laravel::now() - laravel::time::ToSpan::hours(1) })
        .await?;
    let backdated = User::query().find_or_fail(target.id).await?;
    let stale_etag = format!("\"user-{}-{}\"", target.id, backdated.updated_at.as_second());
    let url = format!("/api/v1/users/{}/units", target.id);

    // No explicit primary and the previous primary (root)
    // stays in the set: root stays primary, child's role
    // flips to responsible, sibling joins.
    let response = app
        .put(&url)
        .token(&token)
        .header("user-agent", "rust-health-test")
        .json(units_body(json!([
            { "unit_id": child.id, "role": "responsible" },
            { "unit_id": root.id, "role": "staff" },
            { "unit_id": sibling.id, "role": "staff" },
        ])))
        .await;
    response.assert_ok();
    let etag = response.header("etag").expect("replace carries an ETag").to_string();
    assert!(etag.starts_with('"') && etag.ends_with('"'), "ETag is quoted: {etag}");
    assert_ne!(etag, stale_etag, "an effective change moves the ETag");
    let data = &response.json()["data"];
    assert_keys(data, &USER_KEYS);
    assert_eq!(data["id"], target.id);
    assert_eq!(data["n_code"], national_code::mask_national_code(&person.n_code));
    assert_eq!(
        data["units"],
        json!([
            { "id": root.id, "name": "root-unit", "role": "staff", "is_primary": true },
            { "id": child.id, "name": "child-unit", "role": "responsible", "is_primary": false },
            { "id": sibling.id, "name": "sibling-unit", "role": "staff", "is_primary": false },
        ])
    );
    assert!(!response.text().contains(&person.n_code), "full n_code leaked");
    assert!(!response.text().contains("\"password\":"), "password key leaked");

    // Exactly one audit row: caller, subject, unit ids +
    // roles + primary flags only, ip/user-agent recorded,
    // never the full national code.
    let audits = audit_rows_for(target.id).await?;
    assert_eq!(audits.len(), 1);
    assert_eq!(audits[0].activity_type, "user.units_changed");
    assert_eq!(audits[0].user_id, Some(caller.id));
    assert_eq!(audits[0].subject_id, Some(target.id));
    assert_eq!(
        audits[0].old_values,
        Some(json!({ "unit_memberships": [
            { "unit_id": root.id, "role": "staff", "is_primary": true },
            { "unit_id": child.id, "role": "staff", "is_primary": false },
        ] }))
    );
    assert_eq!(
        audits[0].new_values,
        Some(json!({ "unit_memberships": [
            { "unit_id": root.id, "role": "staff", "is_primary": true },
            { "unit_id": child.id, "role": "responsible", "is_primary": false },
            { "unit_id": sibling.id, "role": "staff", "is_primary": false },
        ] }))
    );
    assert!(audits[0].ip_address.is_some(), "audit ip recorded");
    assert_eq!(audits[0].user_agent.as_deref(), Some("rust-health-test"));
    let serialized = format!("{:?} {:?}", audits[0].old_values, audits[0].new_values);
    assert!(!serialized.contains(&person.n_code), "audit carries the full n_code");

    // The effective change revoked every target token.
    assert_eq!(api_token_count(target.id).await?, 0);
    assert_envelope(
        &app.get("/api/v1/me").token(&target_token).await,
        401,
        "AUTH_UNAUTHENTICATED",
    );

    // Previous primary not in the new set and none explicit:
    // the first unit in the list becomes primary.
    let target_token = give_token(&target, &[USERS_READ]).await?;
    let response = app
        .put(&url)
        .token(&token)
        .json(units_body(json!([
            { "unit_id": sibling.id, "role": "staff" },
            { "unit_id": child.id, "role": "responsible" },
        ])))
        .await;
    response.assert_ok();
    assert_eq!(
        membership_rows(target.id).await?,
        [
            (child.id, "responsible".to_string(), false),
            (sibling.id, "staff".to_string(), true),
        ]
    );
    assert_eq!(api_token_count(target.id).await?, 0);
    assert_envelope(
        &app.get("/api/v1/me").token(&target_token).await,
        401,
        "AUTH_UNAUTHENTICATED",
    );

    // An empty list removes every membership (still an
    // effective change: audit + revocation).
    let _target_token = give_token(&target, &[USERS_READ]).await?;
    let response = app.put(&url).token(&token).json(units_body(json!([]))).await;
    response.assert_ok();
    assert_eq!(response.json()["data"]["units"], json!([]));
    assert_eq!(membership_rows(target.id).await?, []);
    assert_eq!(api_token_count(target.id).await?, 0);
    assert_eq!(
        audit_types_for(target.id).await?,
        ["user.units_changed", "user.units_changed", "user.units_changed"]
    );

    // No previous primary at all and none explicit: the
    // first unit in the list becomes primary; an explicit
    // primary wins over list order.
    let response = app
        .put(&url)
        .token(&token)
        .json(units_body(json!([
            { "unit_id": child.id, "role": "staff" },
            { "unit_id": root.id, "role": "staff" },
        ])))
        .await;
    response.assert_ok();
    assert_eq!(
        membership_rows(target.id).await?,
        [
            (root.id, "staff".to_string(), false),
            (child.id, "staff".to_string(), true)
        ]
    );
    let response = app
        .put(&url)
        .token(&token)
        .json(units_body(json!([
            { "unit_id": child.id, "role": "staff" },
            { "unit_id": root.id, "role": "responsible", "is_primary": true },
        ])))
        .await;
    response.assert_ok();
    assert_eq!(
        membership_rows(target.id).await?,
        [
            (root.id, "responsible".to_string(), true),
            (child.id, "staff".to_string(), false)
        ]
    );

    Ok(())
}

#[laravel::test]
async fn replace_units_no_op_revokes_nothing_and_writes_no_audit(app: Application) -> laravel::Result<()> {
    let (caller, token) = lifecycle_caller().await?;
    let root = make_unit("root-unit").await?;
    let child = make_unit_under("child-unit", root.id).await?;
    attach_to(&caller, root.id, "staff").await?;
    let (_person, target) = target_in(child.id, "user").await?;
    attach_to(&target, root.id, "staff").await?;
    attach_to(&target, child.id, "responsible").await?;
    target.set_primary_unit(child.id).await?;
    let target_token = give_token(&target, &[USERS_READ]).await?;
    let url = format!("/api/v1/users/{}/units", target.id);

    // The identical set, explicit primary included.
    let response = app
        .put(&url)
        .token(&token)
        .json(units_body(json!([
            { "unit_id": root.id, "role": "staff" },
            { "unit_id": child.id, "role": "responsible", "is_primary": true },
        ])))
        .await;
    response.assert_ok();
    let etag = response.header("etag").expect("ETag").to_string();
    assert_eq!(audit_types_for(target.id).await?.len(), 0, "no-op writes no audit row");
    assert_eq!(api_token_count(target.id).await?, 1, "no-op revokes nothing");
    app.get("/api/v1/me").token(&target_token).await.assert_ok();

    // The identical set with the primary omitted: the
    // previous primary is in the set, so the resolved set
    // is identical — still a no-op, same ETag.
    let response = app
        .put(&url)
        .token(&token)
        .json(units_body(json!([
            { "unit_id": child.id, "role": "responsible" },
            { "unit_id": root.id, "role": "staff" },
        ])))
        .await;
    response.assert_ok();
    assert_eq!(response.header("etag").expect("ETag"), etag, "no-op keeps the ETag");
    assert_eq!(audit_types_for(target.id).await?.len(), 0);
    assert_eq!(api_token_count(target.id).await?, 1);
    app.get("/api/v1/me").token(&target_token).await.assert_ok();

    // An empty set on a user with no memberships is a no-op
    // too.
    let (_person, bare) = target_in(root.id, "user").await?;
    let bare_token = give_token(&bare, &[USERS_READ]).await?;
    app.put(format!("/api/v1/users/{}/units", bare.id))
        .token(&token)
        .json(units_body(json!([])))
        .await
        .assert_ok();
    assert_eq!(audit_types_for(bare.id).await?.len(), 0);
    assert_eq!(api_token_count(bare.id).await?, 1);
    app.get("/api/v1/me").token(&bare_token).await.assert_ok();

    Ok(())
}

#[laravel::test]
async fn replace_units_needs_users_write_and_manage_users(app: Application) -> laravel::Result<()> {
    let root = make_unit("root-unit").await?;
    let (_person, target) = target_in(root.id, "user").await?;
    let url = format!("/api/v1/users/{}/units", target.id);
    let body = units_body(json!([{ "unit_id": root.id, "role": "staff", "is_primary": true }]));

    // Each half missing in turn; the roles half never
    // substitutes for the users half.
    for (permissions, abilities) in [
        (&[][..], &[USERS_WRITE][..]),
        (&["manage_users"][..], &[][..]),
        (&["manage_users"][..], &[USERS_READ][..]),
        (&["manage_roles"][..], &[USERS_WRITE][..]),
        (&["manage_roles"][..], &[ROLES_WRITE][..]),
        (&["manage_users", "manage_roles"][..], &[ROLES_WRITE][..]),
    ] {
        let (caller, token) = user_with_token(permissions, abilities).await?;
        attach_to(&caller, root.id, "staff").await?;
        assert_envelope(
            &app.put(&url).token(&token).json(body.clone()).await,
            403,
            "AUTH_FORBIDDEN",
        );
    }
    assert_envelope(&app.put(&url).json(body.clone()).await, 401, "AUTH_UNAUTHENTICATED");

    // No current token (`acting_as`) fails closed even with
    // the permission.
    let (caller, _token) = lifecycle_caller().await?;
    attach_to(&caller, root.id, "staff").await?;
    assert_envelope(
        &app.put(&url).acting_as(&caller).json(body.clone()).await,
        403,
        "AUTH_FORBIDDEN",
    );

    // A stale permission closes the gate at once: the token
    // still carries the ability, but `manage_users` is gone.
    let (stale, stale_token) = lifecycle_caller().await?;
    attach_to(&stale, root.id, "staff").await?;
    db::table("model_has_permissions")
        .filter(col("model_id").eq(stale.id) & col("permission_id").eq(permission_id("manage_users").await?))
        .delete()
        .await?;
    assert_envelope(
        &app.put(&url).token(&stale_token).json(body).await,
        403,
        "AUTH_FORBIDDEN",
    );

    // Nothing was touched.
    assert_eq!(membership_rows(target.id).await?, []);
    assert_eq!(audit_types_for(target.id).await?.len(), 0);

    Ok(())
}

#[laravel::test]
async fn replace_units_scope_is_fail_closed_with_identical_404s(app: Application) -> laravel::Result<()> {
    let (caller, token) = lifecycle_caller().await?;
    let root = make_unit("root-unit").await?;
    let outside_unit = make_unit("outside-unit").await?;
    attach_to(&caller, root.id, "staff").await?;
    let body = units_body(json!([{ "unit_id": root.id, "role": "staff", "is_primary": true }]));

    let (_p, inside) = target_in(root.id, "user").await?;
    let (_p, outside) = target_in(outside_unit.id, "user").await?;
    let (_p, deleted) = target_in(root.id, "user").await?;
    soft_delete(&deleted).await?;

    // Out of scope, missing, soft-deleted and non-numeric
    // are byte-identical.
    let expected = assert_envelope(
        &app.put(format!("/api/v1/users/{}/units", outside.id))
            .token(&token)
            .json(body.clone())
            .await,
        404,
        "RESOURCE_NOT_FOUND",
    );
    for id in [
        deleted.id.to_string(),
        "999999999".to_string(),
        "abc".to_string(),
        "0".to_string(),
    ] {
        assert_eq!(
            assert_envelope(
                &app.put(format!("/api/v1/users/{id}/units"))
                    .token(&token)
                    .json(body.clone())
                    .await,
                404,
                "RESOURCE_NOT_FOUND",
            ),
            expected,
            "identical 404 for {id}"
        );
    }

    // No admin shortcut: an admin whose scope does not cover
    // the target sees the same 404.
    let admin = make_user().await?;
    assign_role(&admin, "admin").await?;
    let admin_token = give_token(&admin, &[USERS_WRITE]).await?;
    assert_envelope(
        &app.put(format!("/api/v1/users/{}/units", inside.id))
            .token(&admin_token)
            .json(body.clone())
            .await,
        404,
        "RESOURCE_NOT_FOUND",
    );

    // Visible through a membership alone (person outside),
    // and through the person's unit alone (no membership).
    let (_p, member_only) = target_in(outside_unit.id, "user").await?;
    attach_to(&member_only, root.id, "staff").await?;
    app.put(format!("/api/v1/users/{}/units", member_only.id))
        .token(&token)
        .json(body.clone())
        .await
        .assert_ok();
    app.put(format!("/api/v1/users/{}/units", inside.id))
        .token(&token)
        .json(body)
        .await
        .assert_ok();

    // The refused targets were not touched.
    assert_eq!(membership_rows(outside.id).await?, []);
    assert_eq!(audit_types_for(outside.id).await?.len(), 0);
    assert_eq!(audit_types_for(deleted.id).await?.len(), 0);

    Ok(())
}

#[laravel::test]
async fn replace_units_scope_codes_and_validation(app: Application) -> laravel::Result<()> {
    let (caller, token) = lifecycle_caller().await?;
    let root = make_unit("root-unit").await?;
    let child = make_unit_under("child-unit", root.id).await?;
    let outside_unit = make_unit("outside-unit").await?;
    let inactive_unit = make_unit_under("inactive-unit", root.id).await?;
    db::table("units")
        .filter(col("id").eq(inactive_unit.id))
        .update(values! { is_active: false })
        .await?;
    let inactive_outside = make_unit("inactive-outside-unit").await?;
    db::table("units")
        .filter(col("id").eq(inactive_outside.id))
        .update(values! { is_active: false })
        .await?;
    attach_to(&caller, root.id, "staff").await?;
    let (_person, target) = target_in(root.id, "user").await?;
    attach_to(&target, root.id, "staff").await?;
    target.set_primary_unit(root.id).await?;
    let target_token = give_token(&target, &[USERS_READ]).await?;
    let url = format!("/api/v1/users/{}/units", target.id);

    // Duplicate, two primaries, unknown and inactive (in
    // scope or not — an inactive out-of-authority unit is
    // indistinguishable from a missing one) are one
    // identical 422 SCOPE_INVALID.
    for units in [
        json!([
            { "unit_id": root.id, "role": "staff" },
            { "unit_id": root.id, "role": "responsible" },
        ]),
        json!([
            { "unit_id": root.id, "role": "staff", "is_primary": true },
            { "unit_id": child.id, "role": "staff", "is_primary": true },
        ]),
        json!([{ "unit_id": 999_999, "role": "staff" }]),
        json!([{ "unit_id": inactive_unit.id, "role": "staff" }]),
        json!([{ "unit_id": inactive_outside.id, "role": "staff" }]),
    ] {
        assert_scope_invalid(&app.put(&url).token(&token).json(units_body(units)).await);
    }

    // An existing active unit beyond the caller's authority
    // is 403 SCOPE_OUT_OF_AUTHORITY.
    assert_envelope(
        &app.put(&url)
            .token(&token)
            .json(units_body(json!([{ "unit_id": outside_unit.id, "role": "staff" }])))
            .await,
        403,
        "SCOPE_OUT_OF_AUTHORITY",
    );

    // Structural problems are 422 VALIDATION_FAILED naming
    // the field — never a silent clamp or default. No
    // step-up exists here, so `current_password` is an
    // unknown field.
    let cases: Vec<(serde_json::Value, &str)> = vec![
        (json!({}), "units"),
        (json!({ "units": "root" }), "units"),
        (units_body(json!([{ "unit_id": root.id }])), "units"),
        (units_body(json!([{ "role": "staff" }])), "units"),
        (units_body(json!([{ "unit_id": 0, "role": "staff" }])), "units"),
        (units_body(json!([{ "unit_id": root.id, "role": "boss" }])), "units"),
        (
            units_body(json!([{ "unit_id": root.id, "role": "staff", "is_primary": "yes" }])),
            "units",
        ),
        (
            units_body(json!([{ "unit_id": root.id, "role": "staff", "extra": true }])),
            "units",
        ),
        (
            json!({ "units": [], "current_password": "password" }),
            "current_password",
        ),
        (json!({ "units": [], "role_ids": [] }), "role_ids"),
    ];
    for (body, field) in cases {
        assert_validation(&app.put(&url).token(&token).json(body).await, field);
    }
    assert_validation(&app.put(&url).token(&token).json(json!([])).await, "body");

    // Every refusal left memberships, tokens and audit
    // untouched.
    assert_eq!(
        membership_rows(target.id).await?,
        [(root.id, "staff".to_string(), true)]
    );
    assert_eq!(audit_types_for(target.id).await?.len(), 0);
    assert_eq!(api_token_count(target.id).await?, 1);
    app.get("/api/v1/me").token(&target_token).await.assert_ok();

    // Keeping an existing membership that sits outside the
    // caller's scope is refused the same 403 (the replace
    // never re-grants scope the caller no longer has);
    // removing it is fine.
    attach_to(&target, outside_unit.id, "staff").await?;
    assert_envelope(
        &app.put(&url)
            .token(&token)
            .json(units_body(json!([
                { "unit_id": root.id, "role": "staff", "is_primary": true },
                { "unit_id": outside_unit.id, "role": "staff" },
            ])))
            .await,
        403,
        "SCOPE_OUT_OF_AUTHORITY",
    );
    app.put(&url)
        .token(&token)
        .json(units_body(
            json!([{ "unit_id": root.id, "role": "staff", "is_primary": true }]),
        ))
        .await
        .assert_ok();
    assert_eq!(
        membership_rows(target.id).await?,
        [(root.id, "staff".to_string(), true)]
    );
    assert_eq!(audit_types_for(target.id).await?, ["user.units_changed"]);

    Ok(())
}

#[laravel::test]
async fn replace_units_self_edit_and_admin_reservation(app: Application) -> laravel::Result<()> {
    let (caller, token) = lifecycle_caller().await?;
    let root = make_unit("root-unit").await?;
    let child = make_unit_under("child-unit", root.id).await?;
    attach_to(&caller, root.id, "staff").await?;
    let body = units_body(json!([{ "unit_id": child.id, "role": "staff", "is_primary": true }]));

    // Nobody edits their own memberships — the caller is
    // visible to themselves through their root membership,
    // so this is the service's self-edit refusal, not a 404.
    assert_envelope(
        &app.put(format!("/api/v1/users/{}/units", caller.id))
            .token(&token)
            .json(body.clone())
            .await,
        403,
        "AUTH_FORBIDDEN",
    );
    assert_eq!(
        membership_rows(caller.id).await?,
        [(root.id, "staff".to_string(), false)]
    );

    // Not even an admin edits their own memberships.
    let admin = make_user().await?;
    assign_role(&admin, "admin").await?;
    attach_to(&admin, root.id, "staff").await?;
    let admin_token = give_token(&admin, &[USERS_WRITE]).await?;
    assert_envelope(
        &app.put(format!("/api/v1/users/{}/units", admin.id))
            .token(&admin_token)
            .json(body.clone())
            .await,
        403,
        "AUTH_FORBIDDEN",
    );

    // An admin holder is reserved: a non-admin cannot
    // replace their memberships; an admin can.
    assert_envelope(
        &app.put(format!("/api/v1/users/{}/units", admin.id))
            .token(&token)
            .json(body.clone())
            .await,
        403,
        "AUTH_FORBIDDEN",
    );
    assert_eq!(
        membership_rows(admin.id).await?,
        [(root.id, "staff".to_string(), false)]
    );
    let other_admin = make_user().await?;
    assign_role(&other_admin, "admin").await?;
    attach_to(&other_admin, root.id, "staff").await?;
    let other_admin_token = give_token(&other_admin, &[USERS_WRITE]).await?;
    app.put(format!("/api/v1/users/{}/units", admin.id))
        .token(&other_admin_token)
        .json(body)
        .await
        .assert_ok();
    assert_eq!(
        membership_rows(admin.id).await?,
        [(child.id, "staff".to_string(), true)]
    );

    Ok(())
}

/// Raw SQL for the rollback test's audit-failure trigger
/// (the test database is Postgres, like CI).
async fn raw_sql(sql: &'static str) -> laravel::Result<()> {
    db::transaction(async move |tx| {
        tx.query(sql).statement().await?;
        Ok::<(), laravel::Error>(())
    })
    .await
}

#[laravel::test]
async fn replace_units_audit_failure_rolls_back_everything(app: Application) -> laravel::Result<()> {
    let (caller, token) = lifecycle_caller().await?;
    let root = make_unit("root-unit").await?;
    let child = make_unit_under("child-unit", root.id).await?;
    attach_to(&caller, root.id, "staff").await?;
    let (_person, target) = target_in(root.id, "user").await?;
    attach_to(&target, root.id, "staff").await?;
    target.set_primary_unit(root.id).await?;
    let target_token = give_token(&target, &[USERS_READ]).await?;
    let url = format!("/api/v1/users/{}/units", target.id);
    let body = units_body(json!([{ "unit_id": child.id, "role": "responsible", "is_primary": true }]));

    // The audit insert fails inside the mutation
    // transaction: memberships, token revocation and the
    // audit row all roll back together.
    raw_sql(
        "CREATE FUNCTION fail_units_audit() RETURNS trigger AS $$ \
         BEGIN RAISE EXCEPTION 'audit unavailable'; END; $$ LANGUAGE plpgsql",
    )
    .await?;
    raw_sql(
        "CREATE TRIGGER fail_units_audit BEFORE INSERT ON activity_logs \
         FOR EACH ROW WHEN (NEW.type = 'user.units_changed') \
         EXECUTE FUNCTION fail_units_audit()",
    )
    .await?;
    assert_envelope(
        &app.put(&url).token(&token).json(body.clone()).await,
        500,
        "SERVER_ERROR",
    );
    assert_eq!(
        membership_rows(target.id).await?,
        [(root.id, "staff".to_string(), true)],
        "the membership write rolled back"
    );
    assert_eq!(audit_types_for(target.id).await?.len(), 0);
    assert_eq!(api_token_count(target.id).await?, 1, "the revocation rolled back");
    app.get("/api/v1/me").token(&target_token).await.assert_ok();

    // With the failure gone the same request applies whole.
    raw_sql("DROP TRIGGER fail_units_audit ON activity_logs").await?;
    raw_sql("DROP FUNCTION fail_units_audit()").await?;
    app.put(&url).token(&token).json(body).await.assert_ok();
    assert_eq!(
        membership_rows(target.id).await?,
        [(child.id, "responsible".to_string(), true)]
    );
    assert_eq!(audit_types_for(target.id).await?, ["user.units_changed"]);
    assert_eq!(api_token_count(target.id).await?, 0);

    Ok(())
}
