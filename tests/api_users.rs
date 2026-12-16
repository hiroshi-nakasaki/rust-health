use std::sync::atomic::{AtomicU32, Ordering};

use app::models::{Person, Unit, UnitType, User, UserUnit};
use app::support::api_tokens::{self, PERSONS_READ, USERS_READ};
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
