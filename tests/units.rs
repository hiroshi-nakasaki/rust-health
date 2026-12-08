use app::models::{Person, Region, Unit, UnitPolicy, UnitType, UnitTypeRelationship, User};
use app::seeders;
use app::support::national_code;
use laravel::db;
use laravel::model::create;
use laravel::testing::TestResponse;
use laravel::testing::prelude::*;
use spatie_permission::PermissionRegistrar;

// Units section, step 1 of 11: the `unit_types`,
// `unit_type_relationships`, `regions`, and `units` tables and models —
// hierarchy via recursive CTE (`ancestor_ids` / `descendant_ids`,
// depth cap `Unit::MAX_DEPTH`), relations, and FK actions. Seeders
// (step 2) and `persons.u_id` + the `Unit::persons` relation (step 3)
// are separate steps.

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

fn sorted(mut ids: Vec<i64>) -> Vec<i64> {
    ids.sort_unstable();
    ids
}

#[laravel::test]
async fn factory_creates_unit_with_database_defaults(_app: Application) -> laravel::Result<()> {
    let unit = Unit::factory().create().await?;

    assert!(!unit.name.is_empty());
    assert!(unit.unit_type_id.is_some());
    assert_eq!(unit.region_id, None);
    assert_eq!(unit.parent_id, None);
    assert_eq!(unit.lat, None);
    assert_eq!(unit.lng, None);
    assert_eq!(unit.description, None);
    // Database defaults, supplied back by `create!`.
    assert!(unit.is_active);
    assert!(!unit.can_receive_tickets);

    Ok(())
}

#[laravel::test]
async fn unit_type_name_is_unique(_app: Application) -> laravel::Result<()> {
    create!(UnitType {
        name: "وزارت بهداشت".to_string(),
    })
    .await?;

    let duplicate = create!(UnitType {
        name: "وزارت بهداشت".to_string(),
    })
    .await;

    assert!(duplicate.is_err());
    assert_eq!(UnitType::ROOT_ID, 1);
    assert_eq!(Unit::MAX_DEPTH, 100);

    Ok(())
}

#[laravel::test]
async fn relationships_load(_app: Application) -> laravel::Result<()> {
    let region = Region::factory().create().await?;
    let unit_type = create!(UnitType {
        name: "دانشگاه علوم پزشکی".to_string(),
    })
    .await?;
    let parent = create!(Unit {
        name: "وزارت بهداشت".to_string(),
        region_id: Some(region.id),
        unit_type_id: Some(unit_type.id),
    })
    .await?;
    let child = make_unit_under("دانشگاه علوم پزشکی زنجان", parent.id).await?;

    let loaded = Unit::query()
        .with((Unit::parent, Unit::children, Unit::unit_type, Unit::region))
        .find_or_fail(child.id)
        .await?;

    assert_eq!(loaded.parent.as_ref().map(|unit| unit.id), Some(parent.id));
    assert_eq!(loaded.unit_type.as_ref().map(|kind| kind.id), child.unit_type_id);
    assert!(loaded.region.is_none());

    let loaded_parent = Unit::query()
        .with((Unit::children, Unit::unit_type, Unit::region))
        .find_or_fail(parent.id)
        .await?;

    assert_eq!(loaded_parent.children.len(), 1);
    assert_eq!(loaded_parent.children[0].id, child.id);
    assert_eq!(
        loaded_parent.unit_type.as_ref().map(|kind| kind.name.as_str()),
        Some("دانشگاه علوم پزشکی")
    );
    assert_eq!(loaded_parent.region.as_ref().map(|region| region.id), Some(region.id));

    Ok(())
}

#[laravel::test]
async fn region_parent_and_children_load(_app: Application) -> laravel::Result<()> {
    let province = create!(Region {
        name: "زنجان".to_string(),
        region_type: "province".to_string(),
    })
    .await?;
    let county = create!(Region {
        name: "ابهر".to_string(),
        parent_id: Some(province.id),
        region_type: "county".to_string(),
    })
    .await?;

    let loaded = Region::query()
        .with((Region::parent, Region::children))
        .find_or_fail(county.id)
        .await?;
    assert_eq!(loaded.parent.as_ref().map(|region| region.id), Some(province.id));
    assert_eq!(loaded.region_type, "county");
    assert_eq!(loaded.boundary_id, None);

    let loaded_province = Region::query().with(Region::children).find_or_fail(province.id).await?;
    assert_eq!(loaded_province.children.len(), 1);
    assert_eq!(loaded_province.children[0].id, county.id);

    Ok(())
}

#[laravel::test]
async fn unit_type_relationship_links_types(_app: Application) -> laravel::Result<()> {
    let ministry = create!(UnitType {
        name: "وزارت بهداشت".to_string(),
    })
    .await?;
    let university = create!(UnitType {
        name: "دانشگاه علوم پزشکی".to_string(),
    })
    .await?;

    let edge = create!(UnitTypeRelationship {
        child_unit_type_id: university.id,
        allowed_parent_unit_type_id: ministry.id,
    })
    .await?;

    let loaded = UnitTypeRelationship::query()
        .with((
            UnitTypeRelationship::child_unit_type,
            UnitTypeRelationship::allowed_parent_unit_type,
        ))
        .find_or_fail(edge.id)
        .await?;
    assert_eq!(loaded.child_unit_type.name, "دانشگاه علوم پزشکی");
    assert_eq!(loaded.allowed_parent_unit_type.name, "وزارت بهداشت");

    // The same edge is visible from the child type's allowed parents.
    let loaded_type = UnitType::query()
        .with(UnitType::allowed_parent_types)
        .find_or_fail(university.id)
        .await?;
    assert_eq!(loaded_type.allowed_parent_types.len(), 1);
    assert_eq!(loaded_type.allowed_parent_types[0].id, ministry.id);

    Ok(())
}

#[laravel::test]
async fn ancestor_ids_returns_full_chain(_app: Application) -> laravel::Result<()> {
    let root = make_unit("وزارت بهداشت").await?;
    let level1 = make_unit_under("دانشگاه", root.id).await?;
    let level2 = make_unit_under("معاونت بهداشت", level1.id).await?;
    let leaf = make_unit_under("شبکه بهداشت", level2.id).await?;

    assert_eq!(
        sorted(Unit::ancestor_ids(&[leaf.id]).await?),
        sorted(vec![root.id, level1.id, level2.id]),
    );
    assert_eq!(Unit::ancestor_ids(&[root.id]).await?, Vec::<i64>::new());
    assert!(Unit::ancestor_ids(&[]).await?.is_empty());
    // An input id appears when it is an ancestor of another input.
    assert_eq!(
        sorted(Unit::ancestor_ids(&[level2.id, leaf.id]).await?),
        sorted(vec![root.id, level1.id, level2.id]),
    );

    Ok(())
}

#[laravel::test]
async fn descendant_ids_includes_self_and_only_active(_app: Application) -> laravel::Result<()> {
    let root = make_unit("وزارت بهداشت").await?;
    let active_child = make_unit_under("دانشگاه", root.id).await?;
    let inactive_child = create!(Unit {
        name: "شبکه غیرفعال".to_string(),
        parent_id: Some(root.id),
        unit_type: UnitType::factory(),
        is_active: false,
    })
    .await?;
    let grandchild_of_inactive = make_unit_under("مرکز", inactive_child.id).await?;

    // Active-only: the inactive child and its subtree are not walked.
    assert_eq!(
        sorted(Unit::descendant_ids(&[root.id]).await?),
        sorted(vec![root.id, active_child.id]),
    );
    // Structural: everything, regardless of status.
    assert_eq!(
        sorted(Unit::structural_descendant_ids(&[root.id]).await?),
        sorted(vec![
            root.id,
            active_child.id,
            inactive_child.id,
            grandchild_of_inactive.id
        ]),
    );
    // A single inactive unit is still returned as the anchor itself —
    // and, like PHP, the filter applies to the child row, not the
    // path: its active grandchild is walked into as well.
    assert_eq!(
        sorted(Unit::descendant_ids(&[inactive_child.id]).await?),
        sorted(vec![inactive_child.id, grandchild_of_inactive.id]),
    );
    assert!(Unit::descendant_ids(&[]).await?.is_empty());

    Ok(())
}

#[laravel::test]
async fn ancestor_and_descendant_ids_terminate_on_parent_cycle(_app: Application) -> laravel::Result<()> {
    let first = make_unit("الف").await?;
    let second = make_unit_under("ب", first.id).await?;

    // A `parent_id` cycle is representable — the FK blocks dangling
    // references, not cycles — so close one directly in SQL.
    let second_id = second.id;
    let first_id = first.id;
    db::query!("UPDATE units SET parent_id = {second_id} WHERE id = {first_id}")
        .update()
        .await?;

    // UNION dedupes and the MAX_DEPTH cap bounds the walk: both calls
    // must return instead of recursing forever.
    assert_eq!(
        sorted(Unit::descendant_ids(&[first.id]).await?),
        sorted(vec![first.id, second.id]),
    );
    assert_eq!(
        sorted(Unit::ancestor_ids(&[first.id]).await?),
        sorted(vec![first.id, second.id]),
    );

    Ok(())
}

#[laravel::test]
async fn foreign_keys_restrict_delete(_app: Application) -> laravel::Result<()> {
    let region = Region::factory().create().await?;
    let unit_type = UnitType::factory().create().await?;
    let parent = create!(Unit {
        name: "وزارت بهداشت".to_string(),
        region_id: Some(region.id),
        unit_type_id: Some(unit_type.id),
    })
    .await?;
    let child = make_unit_under("دانشگاه", parent.id).await?;
    let parent_id = parent.id;

    // `parent_id` is restrict on delete: a unit with children cannot
    // be deleted. Neither can a region or a type still in use.
    // `delete()` takes ownership, so the failing attempts use clones.
    assert!(parent.clone().delete().await.is_err());
    assert!(region.clone().delete().await.is_err());
    assert!(unit_type.clone().delete().await.is_err());

    // Deleting the child first unblocks the parent.
    child.delete().await?;
    parent.delete().await?;
    region.delete().await?;
    unit_type.delete().await?;

    assert!(Unit::query().find(parent_id).await?.is_none());

    Ok(())
}

#[laravel::test]
async fn unit_type_relationship_cascades_on_type_delete(_app: Application) -> laravel::Result<()> {
    let child_type = UnitType::factory().create().await?;
    let parent_type = UnitType::factory().create().await?;
    let edge = create!(UnitTypeRelationship {
        child_unit_type_id: child_type.id,
        allowed_parent_unit_type_id: parent_type.id,
    })
    .await?;

    // Both FKs on `unit_type_relationships` are cascade on delete.
    child_type.delete().await?;
    assert!(UnitTypeRelationship::query().find(edge.id).await?.is_none());

    Ok(())
}

// Units section, step 2 of 11: the seeders — 23 types, the 30-edge
// relationship matrix, 9 regions, and the 834 units from h-dashboard.
#[laravel::test]
async fn units_seeder_seeds_reference_counts(_app: Application) -> laravel::Result<()> {
    seeders::units().await?;

    assert_eq!(UnitType::query().get().await?.len(), 23);
    assert_eq!(UnitTypeRelationship::query().get().await?.len(), 30);
    assert_eq!(Region::query().get().await?.len(), 9);
    assert_eq!(Unit::query().get().await?.len(), 834);

    // The ministry is the root: no region, no parent, type 1.
    let ministry = Unit::query().find_or_fail(1).await?;
    assert_eq!(ministry.name, "وزارت بهداشت");
    assert_eq!(ministry.region_id, None);
    assert_eq!(ministry.parent_id, None);
    assert_eq!(ministry.unit_type_id, Some(1));
    assert_eq!(ministry.description.as_deref(), Some("وزارت بهداشت مرکزی"));
    assert_eq!(ministry.lat, None);
    assert_eq!(ministry.lng, None);

    // The highest id (857) exists despite the 23 gaps in 1..=857.
    let last = Unit::query().find_or_fail(857).await?;
    assert_eq!(last.name, "آی تی");
    assert_eq!(last.unit_type_id, Some(22));

    // A worker-health house under its parent (id 795), whose id is
    // larger than its children's — the PHP file order seeds parents
    // before children, so the single upsert satisfies the FK.
    let child = Unit::query().find_or_fail(92).await?;
    assert_eq!(child.parent_id, Some(795));
    assert_eq!(child.name, "ایران ترانسفو");

    // Regions: the province has no parent and no boundary in this phase.
    let province = Region::query().find_or_fail(1).await?;
    assert_eq!(province.name, "زنجان");
    assert_eq!(province.region_type, "province");
    assert_eq!(province.parent_id, None);
    assert_eq!(province.boundary_id, None);
    let county = Region::query().find_or_fail(9).await?;
    assert_eq!(county.name, "طارم");
    assert_eq!(county.parent_id, Some(1));

    // The two intentional self-edges of the type matrix survive.
    let edges = UnitTypeRelationship::query().get().await?;
    assert!(
        edges
            .iter()
            .any(|edge| edge.child_unit_type_id == 22 && edge.allowed_parent_unit_type_id == 22)
    );
    assert!(
        edges
            .iter()
            .any(|edge| edge.child_unit_type_id == 17 && edge.allowed_parent_unit_type_id == 17)
    );

    Ok(())
}

#[laravel::test]
async fn units_seeder_is_idempotent(_app: Application) -> laravel::Result<()> {
    seeders::units().await?;
    seeders::units().await?;

    assert_eq!(UnitType::query().get().await?.len(), 23);
    assert_eq!(UnitTypeRelationship::query().get().await?.len(), 30);
    assert_eq!(Region::query().get().await?.len(), 9);
    assert_eq!(Unit::query().get().await?.len(), 834);

    Ok(())
}

#[laravel::test]
async fn units_seeder_resets_sequences(_app: Application) -> laravel::Result<()> {
    seeders::units().await?;

    // A new row takes an id past the seeded max (857), not past 834.
    let extra = make_unit("واحد تازه").await?;
    assert!(extra.id > 857);

    Ok(())
}

// Units section, step 3 of 11: `persons.u_id` — the `Unit::persons`
// relation and the FK's `ON DELETE SET NULL`, plus the tree options
// for the unit picker.
#[laravel::test]
async fn persons_relation_lists_the_units_people(_app: Application) -> laravel::Result<()> {
    let unit = make_unit("مرکز بهداشت").await?;
    let code = national_code::with_check_digit(123_456_789);
    let person = create!(Person {
        n_code: code.clone(),
        f_name: "سارا".to_string(),
        l_name: "احمدی".to_string(),
        u_id: Some(unit.id),
    })
    .await?;
    // A factory person gets its own unit, so it must not appear here.
    Person::factory().create().await?;

    let loaded = Unit::query().with(Unit::persons).find_or_fail(unit.id).await?;
    assert_eq!(loaded.persons.len(), 1);
    assert_eq!(loaded.persons[0].id, person.id);
    assert_eq!(loaded.persons[0].n_code, code);

    Ok(())
}

#[laravel::test]
async fn deleting_a_unit_nulls_its_persons_u_id(_app: Application) -> laravel::Result<()> {
    let unit = make_unit("مرکز بهداشت").await?;
    let person = create!(Person {
        n_code: national_code::with_check_digit(123_456_789),
        f_name: "سارا".to_string(),
        l_name: "احمدی".to_string(),
        u_id: Some(unit.id),
    })
    .await?;

    unit.delete().await?;

    let reloaded = Person::query().find_or_fail(person.id).await?;
    assert_eq!(reloaded.u_id, None);
    assert!(Person::query().find(person.id).await?.is_some());

    Ok(())
}

#[laravel::test]
async fn tree_options_orders_by_depth_with_paths(_app: Application) -> laravel::Result<()> {
    let root = make_unit("ریشه").await?;
    let child = make_unit_under("فرزند", root.id).await?;
    let grandchild = make_unit_under("نوه", child.id).await?;
    // A second root, to check roots stay in name order.
    let other_root = make_unit("الف").await?;

    let options = Unit::tree_options().await?;
    assert_eq!(options.len(), 4);

    let find = |id: i64| {
        options
            .iter()
            .find(|option| option.id == id)
            .expect("the unit is listed")
    };
    // Roots first, in name order: "الف" before "ریشه".
    assert_eq!(options[0].id, other_root.id);
    assert_eq!(find(other_root.id).depth, 0);
    assert_eq!(find(other_root.id).path, "الف");
    assert_eq!(find(root.id).depth, 0);
    assert_eq!(find(root.id).path, "ریشه");
    // Depth-first: the child follows its parent, then the grandchild.
    assert_eq!(find(child.id).depth, 1);
    assert_eq!(find(child.id).path, "ریشه / فرزند");
    assert_eq!(find(grandchild.id).depth, 2);
    assert_eq!(find(grandchild.id).path, "ریشه / فرزند / نوه");
    let positions: Vec<i64> = options.iter().map(|option| option.id).collect();
    let root_at = positions.iter().position(|id| *id == root.id).unwrap();
    assert_eq!(positions[root_at + 1], child.id);
    assert_eq!(positions[root_at + 2], grandchild.id);

    Ok(())
}

// Units section, step 4 of 11: `UnitPolicy` and the `/units` routes
// behind `organization`. The handlers are stubs in this step, so a
// 200 means the request reached the placeholder.

/// A signed-in user with a person row, like the personnel tests.
async fn seed_user() -> laravel::Result<User> {
    let person = create!(Person::factory() {
        n_code: "0012345679",
        f_name: "کاربر",
        l_name: "تستی",
    })
    .await?;

    create!(User::factory() {
        n_code: person.n_code,
        password: "password",
    })
    .await
}

async fn login(app: &Application) -> laravel::Result<TestResponse> {
    Ok(app
        .post("/login")
        .form([("n_code", "0012345679"), ("password", "password")])
        .await)
}

async fn grant(user: &User, permission: &str) -> laravel::Result<()> {
    let registrar = laravel::resolve::<PermissionRegistrar>().await?;
    registrar.for_model(user)?.give_permission_to(permission).await?;
    Ok(())
}

async fn assign_role(user: &User, role: &str) -> laravel::Result<()> {
    let registrar = laravel::resolve::<PermissionRegistrar>().await?;
    let role = registrar.find_role(role, "web", None).await?;
    registrar.for_model(user)?.assign_role(&role).await?;
    Ok(())
}

#[laravel::test]
async fn unit_policy_read_and_write_need_organization(_app: Application) -> laravel::Result<()> {
    let user = seed_user().await?;

    assert!(!user.can(UnitPolicy::view_units, ()).await?);
    assert!(!user.can(UnitPolicy::manage_units, ()).await?);
    assert!(!user.can(UnitPolicy::manage_unit_tickets, ()).await?);

    grant(&user, "organization").await?;
    assert!(user.can(UnitPolicy::view_units, ()).await?);
    assert!(user.can(UnitPolicy::manage_units, ()).await?);
    // The ticket toggle has its own gate.
    assert!(!user.can(UnitPolicy::manage_unit_tickets, ()).await?);

    grant(&user, "manage_unit_tickets").await?;
    assert!(user.can(UnitPolicy::manage_unit_tickets, ()).await?);

    Ok(())
}

#[laravel::test]
async fn unit_policy_unit_manager_can_read_write_and_toggle_tickets(_app: Application) -> laravel::Result<()> {
    // `unit_manager` holds `organization` and `manage_unit_tickets`
    // (see the permissions seeder), so all three abilities come from
    // the one role.
    let user = seed_user().await?;
    assign_role(&user, "unit_manager").await?;

    assert!(user.can(UnitPolicy::view_units, ()).await?);
    assert!(user.can(UnitPolicy::manage_units, ()).await?);
    assert!(user.can(UnitPolicy::manage_unit_tickets, ()).await?);

    Ok(())
}

#[laravel::test]
async fn unit_policy_expert_has_no_unit_access(_app: Application) -> laravel::Result<()> {
    // `expert` holds neither `organization` nor `manage_unit_tickets`.
    let user = seed_user().await?;
    assign_role(&user, "expert").await?;

    assert!(!user.can(UnitPolicy::view_units, ()).await?);
    assert!(!user.can(UnitPolicy::manage_units, ()).await?);
    assert!(!user.can(UnitPolicy::manage_unit_tickets, ()).await?);

    Ok(())
}

// Like h-dashboard, where the units routes live inside the `auth`
// group, a guest hitting any of them is sent to the login page.
#[laravel::test]
async fn guests_are_redirected_from_unit_routes(app: Application) {
    app.get("/units").await.assert_redirect_to("/login");
    app.get("/units/create").await.assert_redirect_to("/login");
    app.get("/units/chart").await.assert_redirect_to("/login");
    app.get("/units/1/edit").await.assert_redirect_to("/login");
    app.post("/units").await.assert_redirect_to("/login");
    app.put("/units/1").await.assert_redirect_to("/login");
    app.delete("/units/1").await.assert_redirect_to("/login");
}

#[laravel::test]
async fn users_without_organization_get_403(app: Application) -> laravel::Result<()> {
    seed_user().await?;
    let response = login(&app).await?;
    response.assert_redirect_to("/");

    app.get("/units").with_cookies_from(&response).await.assert_forbidden();
    app.get("/units/chart")
        .with_cookies_from(&response)
        .await
        .assert_forbidden();
    app.post("/units").with_cookies_from(&response).await.assert_forbidden();

    Ok(())
}

#[laravel::test]
async fn organization_users_reach_all_unit_routes(app: Application) -> laravel::Result<()> {
    let user = seed_user().await?;
    grant(&user, "organization").await?;
    let response = login(&app).await?;
    response.assert_redirect_to("/");

    // The index handler renders the real list page since step 5;
    // the other handlers are still stubs, so a 200 means the request
    // reached the placeholder.
    app.get("/units").with_cookies_from(&response).await.assert_ok();
    app.get("/units/create").with_cookies_from(&response).await.assert_ok();
    app.get("/units/chart").with_cookies_from(&response).await.assert_ok();
    app.get("/units/1/edit").with_cookies_from(&response).await.assert_ok();
    app.post("/units").with_cookies_from(&response).await.assert_ok();
    app.put("/units/1").with_cookies_from(&response).await.assert_ok();
    app.delete("/units/1").with_cookies_from(&response).await.assert_ok();

    Ok(())
}

// Step 5 of 11: the units list — search, filters, sorting,
// pagination, and the `units/Index` page.

/// A signed-in user who can read the units list.
async fn list_user() -> laravel::Result<User> {
    let user = seed_user().await?;
    grant(&user, "organization").await?;
    Ok(user)
}

/// Percent-encode a query value: the test client's `http::Uri` needs
/// ASCII, so Persian text goes in encoded.
fn encode(value: &str) -> String {
    let mut encoded = String::new();
    for byte in value.as_bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => encoded.push(*byte as char),
            _ => encoded.push_str(&format!("%{byte:02X}")),
        }
    }
    encoded
}

async fn create_unit(name: &str) -> laravel::Result<Unit> {
    create!(Unit {
        name: name.to_string(),
        unit_type: UnitType::factory(),
    })
    .await
}

#[laravel::test]
async fn units_list_shows_relation_names(app: Application) -> laravel::Result<()> {
    let user = list_user().await?;
    let unit_type = create!(UnitType {
        name: "بیمارستان".to_string(),
    })
    .await?;
    let region = create!(Region {
        name: "زنجان".to_string(),
        region_type: "county".to_string(),
    })
    .await?;
    let parent = create_unit("واحد بالادستی").await?;
    create!(Unit {
        name: "واحد تستی".to_string(),
        description: Some("توضیح تستی".to_string()),
        unit_type_id: Some(unit_type.id),
        region_id: Some(region.id),
        parent_id: Some(parent.id),
        can_receive_tickets: true,
    })
    .await?;

    app.get(format!("/units?search={}", encode("تستی")))
        .acting_as(&user)
        .await
        .assert_ok()
        .assert_inertia()
        .component("units/Index")
        .satisfies("units.total", |total: u64| total == 1)
        .first("units.data", |row| {
            row.equals("name", "واحد تستی")
                .equals("description", "توضیح تستی")
                .equals("unit_type_name", "بیمارستان")
                .equals("region_name", "زنجان")
                .equals("parent_name", "واحد بالادستی")
                .equals("can_receive_tickets", true)
                .equals("is_active", true)
                .etc()
        });

    Ok(())
}

#[laravel::test]
async fn units_search_matches_name_words(app: Application) -> laravel::Result<()> {
    let user = list_user().await?;
    create_unit("مرکز بهداشت شمال").await?;
    create_unit("مرکز بهداشت جنوب").await?;

    let search = |query: &str| app.get(format!("/units?search={}", encode(query))).acting_as(&user);

    search("مرکز")
        .await
        .assert_inertia()
        .satisfies("units.total", |total: u64| total == 2);

    // Both words must match the same row, in either order.
    search("مرکز شمال")
        .await
        .assert_inertia()
        .satisfies("units.total", |total: u64| total == 1)
        .first("units.data", |row| row.equals("name", "مرکز بهداشت شمال").etc());

    search("شمال مرکز")
        .await
        .assert_inertia()
        .satisfies("units.total", |total: u64| total == 1);

    Ok(())
}

#[laravel::test]
async fn units_filters_narrow_the_list(app: Application) -> laravel::Result<()> {
    let user = list_user().await?;
    let unit_type = create!(UnitType {
        name: "بیمارستان".to_string(),
    })
    .await?;
    let region = create!(Region {
        name: "زنجان".to_string(),
        region_type: "county".to_string(),
    })
    .await?;
    let parent = create_unit("واحد بالادستی").await?;
    let matching = create!(Unit {
        name: "واحد فیلتر".to_string(),
        unit_type_id: Some(unit_type.id),
        region_id: Some(region.id),
        parent_id: Some(parent.id),
    })
    .await?;
    // A second unit with none of the matching references, and
    // inactive, so each filter can only match the first one.
    create!(Unit {
        name: "واحد دیگر".to_string(),
        unit_type: UnitType::factory(),
        is_active: false,
    })
    .await?;

    for (param, id) in [
        ("filter_unit_type_id", unit_type.id),
        ("filter_region_id", region.id),
        ("filter_parent_id", parent.id),
    ] {
        app.get(format!("/units?{param}={id}"))
            .acting_as(&user)
            .await
            .assert_ok()
            .assert_inertia()
            .satisfies("units.total", |total: u64| total == 1)
            .first("units.data", |row| row.equals("id", matching.id).etc());
    }

    // The parent unit and the seed user's unit (the `Person`
    // factory gives every person a unit) are active too, so the
    // active list holds three rows, and the inactive list holds only
    // the other unit.
    app.get("/units?filter_is_active=1")
        .acting_as(&user)
        .await
        .assert_inertia()
        .satisfies("units.total", |total: u64| total == 3)
        .satisfies("units.data", |rows: Vec<serde_json::Value>| {
            rows.iter().any(|row| row["id"] == matching.id) && rows.iter().all(|row| row["name"] != "واحد دیگر")
        });

    app.get("/units?filter_is_active=0")
        .acting_as(&user)
        .await
        .assert_inertia()
        .satisfies("units.total", |total: u64| total == 1)
        .first("units.data", |row| row.equals("name", "واحد دیگر").etc());

    // An unknown status value means "all units" instead of failing
    // the page — the parent unit and the seed user's unit are rows
    // too, so there are four.
    app.get("/units?filter_is_active=bogus")
        .acting_as(&user)
        .await
        .assert_inertia()
        .satisfies("units.total", |total: u64| total == 4)
        .equals("filters.filter_is_active", None::<bool>);

    Ok(())
}

#[laravel::test]
async fn units_sorting_uses_the_allowlist(app: Application) -> laravel::Result<()> {
    let user = list_user().await?;
    let type_alef = create!(UnitType {
        name: "الف".to_string(),
    })
    .await?;
    let type_beh = create!(UnitType { name: "ب".to_string() }).await?;
    let region_alef = create!(Region {
        name: "الف".to_string(),
        region_type: "county".to_string(),
    })
    .await?;
    let region_beh = create!(Region {
        name: "ب".to_string(),
        region_type: "county".to_string(),
    })
    .await?;
    let parent_alef = create_unit("الف").await?;
    let parent_beh = create_unit("ب").await?;
    // The shared first word narrows the list to these two rows; each
    // row carries the "الف" reference in one column and "ب" in the
    // others, so the sort direction decides which comes first.
    let first = create!(Unit {
        name: "مرتب اول".to_string(),
        unit_type_id: Some(type_alef.id),
        region_id: Some(region_beh.id),
        parent_id: Some(parent_alef.id),
    })
    .await?;
    let second = create!(Unit {
        name: "مرتب دوم".to_string(),
        unit_type_id: Some(type_beh.id),
        region_id: Some(region_alef.id),
        parent_id: Some(parent_beh.id),
    })
    .await?;

    // The shared first word narrows the list to these two rows.
    let list = |query: &str| {
        app.get(format!("/units?search={}&{query}", encode("مرتب")))
            .acting_as(&user)
    };

    list("sort=name&direction=desc")
        .await
        .assert_inertia()
        .first("units.data", |row| row.equals("id", second.id).etc());

    list("sort=name&direction=asc")
        .await
        .assert_inertia()
        .first("units.data", |row| row.equals("id", first.id).etc());

    list("sort=unit_type_name&direction=asc")
        .await
        .assert_inertia()
        .first("units.data", |row| row.equals("id", first.id).etc());

    list("sort=unit_type_name&direction=desc")
        .await
        .assert_inertia()
        .first("units.data", |row| row.equals("id", second.id).etc());

    list("sort=region_name&direction=asc")
        .await
        .assert_inertia()
        .first("units.data", |row| row.equals("id", second.id).etc());

    list("sort=region_name&direction=desc")
        .await
        .assert_inertia()
        .first("units.data", |row| row.equals("id", first.id).etc());

    list("sort=parent_name&direction=asc")
        .await
        .assert_inertia()
        .first("units.data", |row| row.equals("id", first.id).etc());

    list("sort=parent_name&direction=desc")
        .await
        .assert_inertia()
        .first("units.data", |row| row.equals("id", second.id).etc());

    // An unknown column falls back to `id` ascending — the first-created
    // row comes first — and an unknown direction falls back to `asc`.
    list("sort=bogus")
        .await
        .assert_inertia()
        .first("units.data", |row| row.equals("id", first.id).etc())
        .equals("filters.sort", "id");

    list("sort=name&direction=bogus")
        .await
        .assert_inertia()
        .first("units.data", |row| row.equals("id", first.id).etc())
        .equals("filters.direction", "asc");

    Ok(())
}

#[laravel::test]
async fn units_pagination_defaults_to_twenty_and_honors_per_page(app: Application) -> laravel::Result<()> {
    let user = list_user().await?;
    // Twenty-five units here, plus the seed user's unit from the
    // `Person` factory — 26 rows, which still pages 2 / 3 / 1 at
    // 20 / 10 / 50 per page.
    for index in 0..25 {
        create!(Unit {
            name: format!("واحد {index}"),
            unit_type: UnitType::factory(),
        })
        .await?;
    }

    let list = |query: &str| app.get(format!("/units{query}")).acting_as(&user);

    list("")
        .await
        .assert_inertia()
        .satisfies("units.last_page", |page: u64| page == 2)
        .satisfies("units.current_page", |page: u64| page == 1)
        .equals("filters.per_page", 20);

    list("?per_page=10")
        .await
        .assert_inertia()
        .satisfies("units.last_page", |page: u64| page == 3);

    list("?per_page=50")
        .await
        .assert_inertia()
        .satisfies("units.last_page", |page: u64| page == 1);

    // Outside 10 / 20 / 50, or not a number at all, the page size falls
    // back to 20 instead of failing the page.
    list("?per_page=99")
        .await
        .assert_inertia()
        .satisfies("units.last_page", |page: u64| page == 2)
        .equals("filters.per_page", 20);

    list("?per_page=abc")
        .await
        .assert_inertia()
        .satisfies("units.last_page", |page: u64| page == 2)
        .equals("filters.per_page", 20);

    list("?page=2")
        .await
        .assert_inertia()
        .satisfies("units.current_page", |page: u64| page == 2);

    Ok(())
}

#[laravel::test]
async fn units_list_page_includes_filter_options(app: Application) -> laravel::Result<()> {
    let user = list_user().await?;
    let unit_type = create!(UnitType {
        name: "بیمارستان".to_string(),
    })
    .await?;
    let region = create!(Region {
        name: "زنجان".to_string(),
        region_type: "county".to_string(),
    })
    .await?;
    let parent = create_unit("ریشه").await?;
    create_unit("فرزند").await?;

    app.get("/units")
        .acting_as(&user)
        .await
        .assert_ok()
        .assert_inertia()
        .component("units/Index")
        .satisfies("unit_types", |types: Vec<serde_json::Value>| {
            types.iter().any(|row| row["id"] == unit_type.id)
        })
        .satisfies("regions", |regions: Vec<serde_json::Value>| {
            regions.iter().any(|row| row["id"] == region.id)
        })
        .satisfies("parents", |parents: Vec<serde_json::Value>| {
            parents.iter().any(|row| row["id"] == parent.id)
        });

    Ok(())
}
