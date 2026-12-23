use app::models::{Person, Region, Unit, UnitPolicy, UnitType, UnitTypeRelationship, User, UserUnit};
use app::seeders;
use app::support::access;
use app::support::national_code;
use app::support::unit_deletion;
use laravel::db::{self, col, values};
use laravel::model::{create, joined};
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

/// Attach the user to a unit (role `staff`), so the unit — and its
/// active descendants — are inside the user's accessible set
/// (step 8). The scope service reads memberships only, so a test
/// that needs a user to see or act on a unit must attach them.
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

/// The unit of the seeded test user's person — the `Person`
/// factory gives every person a unit, and the list tests count it
/// as a visible row once the user is a member of it.
async fn seed_users_unit() -> laravel::Result<i64> {
    let person = Person::query()
        .filter(Person::n_code.eq("0012345679"))
        .first()
        .await?
        .expect("the seeded test user has a person row");
    Ok(person.u_id.expect("the factory gives the person a unit"))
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
    app.post("/units/1/set-inactive").await.assert_redirect_to("/login");
    app.post("/units/1/toggle-tickets").await.assert_redirect_to("/login");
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

    // The index handler renders the real list page since step 5, and
    // create/edit render the real form since step 6; store/update
    // validate, so an empty form is rejected with field errors
    // instead of reaching a placeholder. The chart renders the real
    // org-chart page since step 10. The child unit, the store/update
    // forms and the delete all run against a unit inside the caller's
    // accessible set (step 8).
    // Step 9: the unit itself must carry no accounts, or the
    // destroy handler refuses the delete — so the membership sits
    // on the parent and the unit is in scope through it.
    let parent = create_unit("واحد بالادستی").await?;
    attach_to(&user, parent.id).await?;
    let unit = make_unit_under("واحد تستی", parent.id).await?;

    app.get("/units").with_cookies_from(&response).await.assert_ok();
    app.get("/units/create").with_cookies_from(&response).await.assert_ok();
    app.get("/units/chart")
        .with_cookies_from(&response)
        .await
        .assert_ok()
        .assert_inertia()
        .component("units/Chart");
    app.get(format!("/units/{}/edit", unit.id))
        .with_cookies_from(&response)
        .await
        .assert_ok();
    app.post("/units")
        .with_cookies_from(&response)
        .from("/units/create")
        .await
        .assert_redirect_back_with_errors(&["name", "unit_type_id", "parent_id"]);
    app.put(format!("/units/{}", unit.id))
        .with_cookies_from(&response)
        .from(&format!("/units/{}/edit", unit.id))
        .await
        .assert_redirect_back_with_errors(&["name", "unit_type_id", "parent_id"]);
    // Step 9: destroy is a real handler now — deleting a unit with
    // no dependencies redirects to the list with a success flash,
    // instead of reaching the old placeholder.
    app.delete(format!("/units/{}", unit.id))
        .with_cookies_from(&response)
        .await
        .assert_redirect_to("/units");
    assert!(Unit::query().find(unit.id).await?.is_none());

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
    // The tested unit sits under the parent, so membership in the
    // parent covers it (step 8: descendants are accessible).
    attach_to(&user, parent.id).await?;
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
    let north = create_unit("مرکز بهداشت شمال").await?;
    let south = create_unit("مرکز بهداشت جنوب").await?;
    attach_to(&user, north.id).await?;
    attach_to(&user, south.id).await?;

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
    let other = create!(Unit {
        name: "واحد دیگر".to_string(),
        unit_type: UnitType::factory(),
        is_active: false,
    })
    .await?;
    // Step 8: the list only shows accessible units — the parent
    // (which covers the matching child), the seed user's unit, and
    // the inactive unit, so the old counts still hold. The anchor
    // of `descendant_ids` is not filtered by `is_active`, so the
    // inactive unit is accessible as a membership itself.
    attach_to(&user, parent.id).await?;
    attach_to(&user, seed_users_unit().await?).await?;
    attach_to(&user, other.id).await?;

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
    // The sorted rows sit under these parents, so membership in
    // the parents covers them (step 8).
    attach_to(&user, parent_alef.id).await?;
    attach_to(&user, parent_beh.id).await?;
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
        let unit = create!(Unit {
            name: format!("واحد {index}"),
            unit_type: UnitType::factory(),
        })
        .await?;
        // Step 8: every row must be accessible to be listed.
        attach_to(&user, unit.id).await?;
    }
    // The seed user's unit is the 26th row, like before step 8.
    attach_to(&user, seed_users_unit().await?).await?;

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
    // Step 8: the parent picker only offers accessible units.
    attach_to(&user, parent.id).await?;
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

// Step 6 of 11: the create/edit form — validation mirroring
// `saveUnit()` in h-dashboard, the three server rules (parent-type
// matrix, cycle guard, root only for admins), the ticket flag
// gated on `manage_unit_tickets`, and the `units/Create` /
// `units/Edit` pages.

/// A signed-in user who can write units.
async fn write_user() -> laravel::Result<User> {
    let user = seed_user().await?;
    grant(&user, "organization").await?;
    Ok(user)
}

/// A signed-in user with a person row under a different national
/// code, for tests that need two users at once — `seed_user` always
/// uses the same code, so a second call would violate the unique
/// `n_code` constraint.
async fn seed_user_with(code: &str) -> laravel::Result<User> {
    let person = create!(Person::factory() {
        n_code: code,
        f_name: "کاربر",
        l_name: "دوم",
    })
    .await?;

    create!(User::factory() {
        n_code: person.n_code,
        password: "password",
    })
    .await
}

async fn write_user_with(code: &str) -> laravel::Result<User> {
    let user = seed_user_with(code).await?;
    grant(&user, "organization").await?;
    Ok(user)
}

/// A signed-in user who can also toggle ticket acceptance.
async fn ticket_user() -> laravel::Result<User> {
    let user = write_user().await?;
    grant(&user, "manage_unit_tickets").await?;
    Ok(user)
}

async fn ticket_user_with(code: &str) -> laravel::Result<User> {
    let user = write_user_with(code).await?;
    grant(&user, "manage_unit_tickets").await?;
    Ok(user)
}

/// A ministry type and a child type with a matrix edge between them.
/// The ids are whatever the database assigns — the `Person` factory
/// already created one type, so these are not 1 and 2 — which is
/// fine: only the seeded types carry the fixed `ROOT_ID = 1`.
async fn create_type_matrix() -> laravel::Result<(UnitType, UnitType)> {
    let ministry = create!(UnitType {
        name: "وزارت بهداشت".to_string(),
    })
    .await?;
    let university = create!(UnitType {
        name: "دانشگاه علوم پزشکی".to_string(),
    })
    .await?;
    create!(UnitTypeRelationship {
        child_unit_type_id: university.id,
        allowed_parent_unit_type_id: ministry.id,
    })
    .await?;
    Ok((ministry, university))
}

/// The unit form as the browser submits it: a parent unit of the
/// ministry type, a region, a description, and — unless the caller
/// adds it — no ticket checkbox.
fn unit_form(name: &str, unit_type_id: i64, parent_id: i64, region_id: i64) -> Vec<(String, String)> {
    vec![
        ("name".to_string(), name.to_string()),
        ("unit_type_id".to_string(), unit_type_id.to_string()),
        ("region_id".to_string(), region_id.to_string()),
        ("parent_id".to_string(), parent_id.to_string()),
        ("description".to_string(), "توضیح تستی".to_string()),
    ]
}

fn set_unit_field(form: &mut [(String, String)], field: &str, value: &str) {
    form.iter_mut()
        .find(|(key, _)| key == field)
        .expect("the form has the field")
        .1 = value.to_string();
}

#[laravel::test]
async fn unit_form_pages_render_with_options(app: Application) -> laravel::Result<()> {
    let user = write_user().await?;
    let (ministry, university) = create_type_matrix().await?;
    let region = create!(Region {
        name: "زنجان".to_string(),
        region_type: "county".to_string(),
    })
    .await?;
    let parent = create!(Unit {
        name: "وزارت بهداشت".to_string(),
        unit_type_id: Some(ministry.id),
    })
    .await?;
    // Step 8: the parent picker and the edit form only work inside
    // the caller's accessible set.
    attach_to(&user, parent.id).await?;

    // The create form offers the ticket checkbox only to holders of
    // `manage_unit_tickets`.
    app.get("/units/create")
        .acting_as(&user)
        .await
        .assert_ok()
        .assert_inertia()
        .component("units/Create")
        .equals("can_manage_unit_tickets", false)
        .equals("root_unit_type_id", 1)
        .satisfies("unit_types", |types: Vec<serde_json::Value>| {
            types.iter().any(|row| row["id"] == university.id)
        })
        .satisfies("regions", |regions: Vec<serde_json::Value>| {
            regions.iter().any(|row| row["id"] == region.id)
        })
        .satisfies("parents", |parents: Vec<serde_json::Value>| {
            parents.iter().any(|row| row["id"] == parent.id)
        });

    let ticket_holder = ticket_user_with(&national_code::with_check_digit(123_456_788)).await?;
    app.get("/units/create")
        .acting_as(&ticket_holder)
        .await
        .assert_inertia()
        .equals("can_manage_unit_tickets", true);

    // The edit form is prefilled with the unit's values.
    app.get(format!("/units/{}/edit", parent.id))
        .acting_as(&user)
        .await
        .assert_ok()
        .assert_inertia()
        .component("units/Edit")
        .equals("unit.id", parent.id)
        .equals("unit.name", "وزارت بهداشت")
        .equals("unit.unit_type_id", ministry.id)
        .equals("unit.parent_id", None::<i64>)
        .equals("unit.can_receive_tickets", false);

    Ok(())
}

#[laravel::test]
async fn store_creates_a_unit_and_redirects_to_the_list(app: Application) -> laravel::Result<()> {
    let user = ticket_user().await?;
    let (ministry, university) = create_type_matrix().await?;
    let region = create!(Region {
        name: "زنجان".to_string(),
        region_type: "county".to_string(),
    })
    .await?;
    // The parent carries the region the form submits, and it is the
    // actor's primary unit — so the stored region comes from the
    // primary unit (step 8, decision 12), not from the payload.
    let parent = create!(Unit {
        name: "وزارت بهداشت".to_string(),
        unit_type_id: Some(ministry.id),
        region_id: Some(region.id),
    })
    .await?;
    attach_to(&user, parent.id).await?;
    user.set_primary_unit(parent.id).await?;

    let mut form = unit_form("دانشگاه علوم پزشکی زنجان", university.id, parent.id, region.id);
    form.push(("can_receive_tickets".to_string(), "on".to_string()));

    app.post("/units")
        .acting_as(&user)
        .from("/units/create")
        .form(form)
        .await
        .assert_redirect_to("/units");

    let unit = Unit::query()
        .filter(Unit::name.eq("دانشگاه علوم پزشکی زنجان"))
        .first()
        .await?
        .expect("the unit was stored");
    assert_eq!(unit.unit_type_id, Some(university.id));
    assert_eq!(unit.region_id, Some(region.id));
    assert_eq!(unit.parent_id, Some(parent.id));
    assert_eq!(unit.description.as_deref(), Some("توضیح تستی"));
    assert!(unit.can_receive_tickets);
    assert!(unit.is_active);

    Ok(())
}

#[laravel::test]
async fn store_rejects_missing_fields_bad_references_and_bad_values(app: Application) -> laravel::Result<()> {
    let user = write_user().await?;
    let (ministry, university) = create_type_matrix().await?;
    let region = create!(Region {
        name: "زنجان".to_string(),
        region_type: "county".to_string(),
    })
    .await?;
    let parent = create!(Unit {
        name: "وزارت بهداشت".to_string(),
        unit_type_id: Some(ministry.id),
    })
    .await?;
    let base = unit_form("دانشگاه", university.id, parent.id, region.id);

    // A missing required name.
    let mut form = base.clone();
    form.retain(|(key, _)| key != "name");
    app.post("/units")
        .acting_as(&user)
        .from("/units/create")
        .form(form)
        .await
        .assert_redirect_back_with_errors(&["name"]);

    // A unit type that does not exist.
    let mut form = base.clone();
    set_unit_field(&mut form, "unit_type_id", "999999");
    app.post("/units")
        .acting_as(&user)
        .from("/units/create")
        .form(form)
        .await
        .assert_redirect_back_with_errors(&["unit_type_id"]);

    // A region that does not exist.
    let mut form = base.clone();
    set_unit_field(&mut form, "region_id", "999999");
    app.post("/units")
        .acting_as(&user)
        .from("/units/create")
        .form(form)
        .await
        .assert_redirect_back_with_errors(&["region_id"]);

    // A parent that does not exist.
    let mut form = base.clone();
    set_unit_field(&mut form, "parent_id", "999999");
    app.post("/units")
        .acting_as(&user)
        .from("/units/create")
        .form(form)
        .await
        .assert_redirect_back_with_errors(&["parent_id"]);

    // No parent for a non-root type — the ministry root type is the
    // only one that may sit at the root.
    let mut form = base.clone();
    form.retain(|(key, _)| key != "parent_id");
    app.post("/units")
        .acting_as(&user)
        .from("/units/create")
        .form(form)
        .await
        .assert_redirect_back_with_errors(&["parent_id"]);

    // A description longer than 20000 characters.
    let mut form = base.clone();
    set_unit_field(&mut form, "description", &"x".repeat(20001));
    app.post("/units")
        .acting_as(&user)
        .from("/units/create")
        .form(form)
        .await
        .assert_redirect_back_with_errors(&["description"]);

    Ok(())
}

#[laravel::test]
async fn store_rejects_a_parent_type_outside_the_matrix(app: Application) -> laravel::Result<()> {
    let user = write_user().await?;
    let (ministry, university) = create_type_matrix().await?;
    let hospital = create!(UnitType {
        name: "بیمارستان".to_string(),
    })
    .await?;
    let region = create!(Region {
        name: "زنجان".to_string(),
        region_type: "county".to_string(),
    })
    .await?;
    // The hospital type has no matrix edge under the ministry type,
    // so a university may not sit under a hospital.
    let hospital_unit = create!(Unit {
        name: "بیمارستان".to_string(),
        unit_type_id: Some(hospital.id),
    })
    .await?;
    // The parent is in scope, so the matrix rule — not the scope
    // check — is what rejects the form (step 8).
    attach_to(&user, hospital_unit.id).await?;
    let _ministry_unit = create!(Unit {
        name: "وزارت بهداشت".to_string(),
        unit_type_id: Some(ministry.id),
    })
    .await?;

    let form = unit_form("دانشگاه", university.id, hospital_unit.id, region.id);
    app.post("/units")
        .acting_as(&user)
        .from("/units/create")
        .form(form)
        .await
        .assert_redirect_back_with_errors(&["parent_id"]);

    assert!(Unit::query().filter(Unit::name.eq("دانشگاه")).first().await?.is_none());

    Ok(())
}

#[laravel::test]
async fn store_accepts_the_self_edges_of_the_type_matrix(app: Application) -> laravel::Result<()> {
    // The seeded matrix has two intentional self-edges — [22, 22]
    // (ستادی under ستادی) and [17, 17] (فوریت under فوریت) — and
    // the "allowed parent type" rule must accept them; only the
    // cycle rule stops a unit from sitting under itself.
    let user = write_user().await?;
    let setadi = create!(UnitType {
        name: "ستادی".to_string(),
    })
    .await?;
    create!(UnitTypeRelationship {
        child_unit_type_id: setadi.id,
        allowed_parent_unit_type_id: setadi.id,
    })
    .await?;
    let region = create!(Region {
        name: "زنجان".to_string(),
        region_type: "county".to_string(),
    })
    .await?;
    let parent = create!(Unit {
        name: "ستاد مرکزی".to_string(),
        unit_type_id: Some(setadi.id),
    })
    .await?;
    attach_to(&user, parent.id).await?;

    let form = unit_form("ستاد فرعی", setadi.id, parent.id, region.id);
    app.post("/units")
        .acting_as(&user)
        .from("/units/create")
        .form(form)
        .await
        .assert_redirect_to("/units");

    let unit = Unit::query()
        .filter(Unit::name.eq("ستاد فرعی"))
        .first()
        .await?
        .expect("the unit was stored");
    assert_eq!(unit.parent_id, Some(parent.id));

    Ok(())
}

#[laravel::test]
async fn store_rejects_root_creation_for_non_admins(app: Application) -> laravel::Result<()> {
    // The seeded ministry type (id 1) is the root type: a unit of
    // that type with no parent is a root unit, and only admins may
    // create one (h-dashboard's `RootUnitPrivilege`).
    seeders::units().await?;
    let user = write_user().await?;

    let form = vec![
        ("name".to_string(), "وزارت دوم".to_string()),
        ("unit_type_id".to_string(), "1".to_string()),
    ];
    app.post("/units")
        .acting_as(&user)
        .from("/units/create")
        .form(form)
        .await
        .assert_redirect_back_with_errors(&["parent_id"]);

    assert!(
        Unit::query()
            .filter(Unit::name.eq("وزارت دوم"))
            .first()
            .await?
            .is_none()
    );

    // An admin may create the root.
    let admin = write_user_with(&national_code::with_check_digit(123_456_788)).await?;
    assign_role(&admin, "admin").await?;
    let form = vec![
        ("name".to_string(), "وزارت دوم".to_string()),
        ("unit_type_id".to_string(), "1".to_string()),
    ];
    app.post("/units")
        .acting_as(&admin)
        .from("/units/create")
        .form(form)
        .await
        .assert_redirect_to("/units");

    let root = Unit::query()
        .filter(Unit::name.eq("وزارت دوم"))
        .first()
        .await?
        .expect("the root unit was stored");
    assert_eq!(root.unit_type_id, Some(1));
    assert_eq!(root.parent_id, None);

    Ok(())
}

#[laravel::test]
async fn update_allows_a_root_unit_to_stay_a_root_for_non_admins(app: Application) -> laravel::Result<()> {
    // The exception to the root rule: a unit that is already a root
    // stays editable by any holder of `organization` — only *moving*
    // a unit to the root needs an admin.
    seeders::units().await?;
    let user = write_user().await?;
    let ministry = Unit::query().find_or_fail(1).await?;
    // Step 8: the root unit itself must be in scope to edit it —
    // membership in the root covers the whole tree.
    attach_to(&user, ministry.id).await?;

    let form = vec![
        ("name".to_string(), "وزارت بهداشت مرکزی".to_string()),
        ("unit_type_id".to_string(), "1".to_string()),
    ];
    app.put(format!("/units/{}", ministry.id))
        .acting_as(&user)
        .from(&format!("/units/{}/edit", ministry.id))
        .form(form)
        .await
        .assert_redirect_to("/units");

    let reloaded = Unit::query().find_or_fail(ministry.id).await?;
    assert_eq!(reloaded.name, "وزارت بهداشت مرکزی");
    assert_eq!(reloaded.parent_id, None);

    Ok(())
}

#[laravel::test]
async fn update_rejects_moving_a_unit_to_the_root_for_non_admins(app: Application) -> laravel::Result<()> {
    // The other half of the root rule: a unit that is already a root
    // stays editable, but *moving* a non-root unit to the root needs
    // an admin (`check_server_rules`, rule 1).
    seeders::units().await?;
    let user = write_user().await?;
    let ministry = Unit::query().find_or_fail(1).await?;
    let child = make_unit_under("دانشگاه", ministry.id).await?;
    attach_to(&user, child.id).await?;

    // No parent in the form: type 1 is the root type, so validation
    // passes and only the server rule rejects the move.
    let form = vec![
        ("name".to_string(), "دانشگاه".to_string()),
        ("unit_type_id".to_string(), "1".to_string()),
    ];
    app.put(format!("/units/{}", child.id))
        .acting_as(&user)
        .from(&format!("/units/{}/edit", child.id))
        .form(form)
        .await
        .assert_redirect_back_with_errors(&["parent_id"]);

    let reloaded = Unit::query().find_or_fail(child.id).await?;
    assert_eq!(reloaded.parent_id, Some(ministry.id));

    // An admin may move it to the root.
    let admin = write_user_with(&national_code::with_check_digit(123_456_788)).await?;
    assign_role(&admin, "admin").await?;
    attach_to(&admin, child.id).await?;
    let form = vec![
        ("name".to_string(), "دانشگاه".to_string()),
        ("unit_type_id".to_string(), "1".to_string()),
    ];
    app.put(format!("/units/{}", child.id))
        .acting_as(&admin)
        .from(&format!("/units/{}/edit", child.id))
        .form(form)
        .await
        .assert_redirect_to("/units");

    let reloaded = Unit::query().find_or_fail(child.id).await?;
    assert_eq!(reloaded.parent_id, None);

    Ok(())
}

#[laravel::test]
async fn update_rejects_moving_a_unit_under_itself_or_a_descendant(app: Application) -> laravel::Result<()> {
    let user = write_user().await?;
    let (ministry, university) = create_type_matrix().await?;
    // The child type may sit under its own type and under the
    // university type, so the matrix allows both moves below and
    // only the cycle rule rejects them.
    let other = create!(UnitType {
        name: "معاونت".to_string(),
    })
    .await?;
    for allowed_parent in [university.id, other.id] {
        create!(UnitTypeRelationship {
            child_unit_type_id: university.id,
            allowed_parent_unit_type_id: allowed_parent,
        })
        .await?;
    }
    let region = create!(Region {
        name: "زنجان".to_string(),
        region_type: "county".to_string(),
    })
    .await?;
    let root = create!(Unit {
        name: "وزارت بهداشت".to_string(),
        unit_type_id: Some(ministry.id),
    })
    .await?;
    let child = create!(Unit {
        name: "دانشگاه".to_string(),
        unit_type_id: Some(university.id),
        parent_id: Some(root.id),
    })
    .await?;
    let grandchild = create!(Unit {
        name: "معاونت بهداشت".to_string(),
        unit_type_id: Some(other.id),
        parent_id: Some(child.id),
    })
    .await?;
    // Membership in the child covers the child and the grandchild,
    // so the cycle rule — not the scope check — rejects the moves.
    attach_to(&user, child.id).await?;

    // Under its own descendant.
    let form = unit_form("دانشگاه", university.id, grandchild.id, region.id);
    app.put(format!("/units/{}", child.id))
        .acting_as(&user)
        .from(&format!("/units/{}/edit", child.id))
        .form(form)
        .await
        .assert_redirect_back_with_errors(&["parent_id"]);

    // Under itself.
    let form = unit_form("دانشگاه", university.id, child.id, region.id);
    app.put(format!("/units/{}", child.id))
        .acting_as(&user)
        .from(&format!("/units/{}/edit", child.id))
        .form(form)
        .await
        .assert_redirect_back_with_errors(&["parent_id"]);

    let reloaded = Unit::query().find_or_fail(child.id).await?;
    assert_eq!(reloaded.parent_id, Some(root.id));

    Ok(())
}

#[laravel::test]
async fn can_receive_tickets_is_only_written_with_the_ticket_permission(app: Application) -> laravel::Result<()> {
    let plain = write_user().await?;
    let ticket_holder = ticket_user_with(&national_code::with_check_digit(123_456_788)).await?;
    let (ministry, university) = create_type_matrix().await?;
    let region = create!(Region {
        name: "زنجان".to_string(),
        region_type: "county".to_string(),
    })
    .await?;
    let parent = create!(Unit {
        name: "وزارت بهداشت".to_string(),
        unit_type_id: Some(ministry.id),
    })
    .await?;
    // Both actors are members of the parent, so the scope checks
    // pass and the ticket-permission rule is what decides.
    attach_to(&plain, parent.id).await?;
    attach_to(&ticket_holder, parent.id).await?;

    // A submitted checkbox from a user without the permission is
    // dropped: the unit is created without ticket acceptance.
    let mut form = unit_form("دانشگاه الف", university.id, parent.id, region.id);
    form.push(("can_receive_tickets".to_string(), "on".to_string()));
    app.post("/units")
        .acting_as(&plain)
        .from("/units/create")
        .form(form)
        .await
        .assert_redirect_to("/units");
    let first = Unit::query()
        .filter(Unit::name.eq("دانشگاه الف"))
        .first()
        .await?
        .expect("the unit was stored");
    assert!(!first.can_receive_tickets);

    // The same checkbox from a ticket holder is honored.
    let mut form = unit_form("دانشگاه ب", university.id, parent.id, region.id);
    form.push(("can_receive_tickets".to_string(), "on".to_string()));
    app.post("/units")
        .acting_as(&ticket_holder)
        .from("/units/create")
        .form(form)
        .await
        .assert_redirect_to("/units");
    let second = Unit::query()
        .filter(Unit::name.eq("دانشگاه ب"))
        .first()
        .await?
        .expect("the unit was stored");
    assert!(second.can_receive_tickets);

    // On update, a user without the permission cannot clear the flag
    // by omitting the checkbox, nor set it by submitting one: the
    // stored value survives either way (PHP comment #1679).
    let form = unit_form("دانشگاه ب", university.id, parent.id, region.id);
    app.put(format!("/units/{}", second.id))
        .acting_as(&plain)
        .from(&format!("/units/{}/edit", second.id))
        .form(form)
        .await
        .assert_redirect_to("/units");
    assert!(Unit::query().find_or_fail(second.id).await?.can_receive_tickets);

    let mut form = unit_form("دانشگاه الف", university.id, parent.id, region.id);
    form.push(("can_receive_tickets".to_string(), "on".to_string()));
    app.put(format!("/units/{}", first.id))
        .acting_as(&plain)
        .from(&format!("/units/{}/edit", first.id))
        .form(form)
        .await
        .assert_redirect_to("/units");
    assert!(!Unit::query().find_or_fail(first.id).await?.can_receive_tickets);

    // A ticket holder unchecking the box clears the flag.
    let form = unit_form("دانشگاه ب", university.id, parent.id, region.id);
    app.put(format!("/units/{}", second.id))
        .acting_as(&ticket_holder)
        .from(&format!("/units/{}/edit", second.id))
        .form(form)
        .await
        .assert_redirect_to("/units");
    assert!(!Unit::query().find_or_fail(second.id).await?.can_receive_tickets);

    Ok(())
}

// Units section, step 7 of 11: the `user_units` pivot —
// `User::units()` (BelongsToMany with the `role` / `is_primary`
// pivot), `primary_unit()`, `set_primary_unit()` (the only writer
// of `is_primary`), the partial unique index, the FK cascades, and
// the seeder derived from `persons.u_id`.

#[laravel::test]
async fn primary_unit_is_none_without_memberships(_app: Application) -> laravel::Result<()> {
    let user = seed_user().await?;

    assert!(user.primary_unit().await?.is_none());
    assert_eq!(user.units().count().await?, 0);

    Ok(())
}

#[laravel::test]
async fn set_primary_unit_attaches_as_staff_and_promotes(_app: Application) -> laravel::Result<()> {
    let user = seed_user().await?;
    let unit = create_unit("واحد تستی").await?;

    user.set_primary_unit(unit.id).await?;

    let primary = user.primary_unit().await?.expect("the unit is primary");
    assert_eq!(primary.id, unit.id);
    let joined = user.units().joined().find(unit.id).await?.expect("the row is linked");
    assert_eq!(joined.join.role, "staff");
    assert!(joined.join.is_primary);

    Ok(())
}

#[laravel::test]
async fn set_primary_unit_switches_the_primary_and_keeps_the_role(_app: Application) -> laravel::Result<()> {
    let user = seed_user().await?;
    let first = create_unit("واحد اول").await?;
    let second = create_unit("واحد دوم").await?;

    // The first unit is attached as `responsible` first, so the
    // switch must preserve the existing role instead of resetting it.
    user.units()
        .attach((
            first.id,
            joined!(UserUnit {
                role: "responsible",
                is_primary: false
            }),
        ))
        .await?;
    user.set_primary_unit(first.id).await?;
    assert_eq!(user.primary_unit().await?.expect("primary").id, first.id);

    user.set_primary_unit(second.id).await?;
    assert_eq!(user.primary_unit().await?.expect("primary").id, second.id);

    let old = user
        .units()
        .joined()
        .find(first.id)
        .await?
        .expect("the first row stays linked");
    assert!(!old.join.is_primary);
    assert_eq!(old.join.role, "responsible");
    let new = user
        .units()
        .joined()
        .find(second.id)
        .await?
        .expect("the second row is linked");
    assert!(new.join.is_primary);
    assert_eq!(new.join.role, "staff");

    Ok(())
}

#[laravel::test]
async fn user_units_pair_is_unique(_app: Application) -> laravel::Result<()> {
    let user = seed_user().await?;
    let unit = create_unit("واحد تستی").await?;

    user.units()
        .attach((
            unit.id,
            joined!(UserUnit {
                role: "staff",
                is_primary: false
            }),
        ))
        .await?;
    let duplicate = user
        .units()
        .attach((
            unit.id,
            joined!(UserUnit {
                role: "staff",
                is_primary: false
            }),
        ))
        .await;
    assert!(duplicate.is_err());
    assert!(db::is_unique_violation(&duplicate.unwrap_err()));
    assert_eq!(user.units().count().await?, 1);

    Ok(())
}

#[laravel::test]
async fn partial_unique_index_rejects_a_second_primary(_app: Application) -> laravel::Result<()> {
    let user = seed_user().await?;
    let first = create_unit("واحد اول").await?;
    let second = create_unit("واحد دوم").await?;

    user.set_primary_unit(first.id).await?;

    // A second primary written behind `set_primary_unit`'s back
    // must fail at the database, not silently coexist.
    let second_primary = db::table("user_units")
        .insert(values! {
            user_id: user.id,
            unit_id: second.id,
            role: "staff",
            is_primary: true,
            created_at: laravel::now(),
            updated_at: laravel::now(),
        })
        .await;
    assert!(second_primary.is_err());
    assert!(db::is_unique_violation(&second_primary.unwrap_err()));
    assert_eq!(user.primary_unit().await?.expect("primary").id, first.id);

    Ok(())
}

#[laravel::test]
async fn user_units_cascade_on_unit_and_user_delete(_app: Application) -> laravel::Result<()> {
    let user = seed_user().await?;
    let unit = create_unit("واحد تستی").await?;
    user.set_primary_unit(unit.id).await?;
    assert_eq!(user.units().count().await?, 1);

    // Deleting the unit removes the pivot row (cascade).
    unit.delete().await?;
    assert_eq!(user.units().count().await?, 0);

    // Deleting the user row removes their rows too. Users are
    // soft-deleted by the model, so the hard delete goes through the
    // query builder to exercise the FK itself.
    let other = create_unit("واحد دیگر").await?;
    user.set_primary_unit(other.id).await?;
    db::table("users").filter(col("id").eq(user.id)).delete().await?;
    assert_eq!(db::table("user_units").count().await?, 0);

    Ok(())
}

#[laravel::test]
async fn user_units_seeder_derives_from_persons_u_id(_app: Application) -> laravel::Result<()> {
    let unit_a = create_unit("واحد الف").await?;
    let unit_b = create_unit("واحد ب").await?;
    let person_a = create!(Person {
        n_code: national_code::with_check_digit(111_111_111),
        f_name: "علی".to_string(),
        l_name: "رضایی".to_string(),
        u_id: Some(unit_a.id),
    })
    .await?;
    let user_a = create!(User::factory() {
        n_code: person_a.n_code,
        password: "password",
    })
    .await?;
    let person_b = create!(Person {
        n_code: national_code::with_check_digit(222_222_222),
        f_name: "مریم".to_string(),
        l_name: "کریمی".to_string(),
        u_id: Some(unit_b.id),
    })
    .await?;
    let user_b = create!(User::factory() {
        n_code: person_b.n_code,
        password: "password",
    })
    .await?;
    // A user whose person has no unit gets no pivot row.
    let person_c = create!(Person {
        n_code: national_code::with_check_digit(333_333_333),
        f_name: "حسن".to_string(),
        l_name: "محمدی".to_string(),
        u_id: None,
    })
    .await?;
    let user_c = create!(User::factory() {
        n_code: person_c.n_code,
        password: "password",
    })
    .await?;

    seeders::user_units().await?;

    assert_eq!(user_a.primary_unit().await?.expect("primary").id, unit_a.id);
    assert_eq!(user_b.primary_unit().await?.expect("primary").id, unit_b.id);
    assert!(user_c.primary_unit().await?.is_none());
    assert_eq!(user_c.units().count().await?, 0);
    let joined_a = user_a
        .units()
        .joined()
        .find(unit_a.id)
        .await?
        .expect("the row is linked");
    assert_eq!(joined_a.join.role, "staff");
    assert!(joined_a.join.is_primary);

    // Re-running changes nothing.
    seeders::user_units().await?;
    assert_eq!(db::table("user_units").count().await?, 2);
    assert_eq!(user_a.primary_unit().await?.expect("primary").id, unit_a.id);

    Ok(())
}

// Units section, step 8 of 11: the organizational scope —
// `accessible_unit_ids` (the equivalent of h-dashboard's
// `AccessService::accessibleUnitIds()`), the scoped units list,
// the scope checks on the unit form, and the region rule
// (decision 12).

#[laravel::test]
async fn accessible_unit_ids_is_memberships_plus_descendants(_app: Application) -> laravel::Result<()> {
    // A tree: root → child → grandchild, plus an unrelated sibling.
    let root = create_unit("ریشه").await?;
    let child = make_unit_under("فرزند", root.id).await?;
    let grandchild = make_unit_under("نوه", child.id).await?;
    let sibling = create_unit("واحد دیگر").await?;
    let inactive_child = create!(Unit {
        name: "فرزند غیرفعال".to_string(),
        unit_type: UnitType::factory(),
        parent_id: Some(root.id),
        is_active: false,
    })
    .await?;

    let user = seed_user().await?;
    // No memberships: in scope of nothing — never "all units".
    assert_eq!(access::accessible_unit_ids(&user).await?, Vec::<i64>::new());

    // An admin role without memberships is no different: PHP has no
    // admin shortcut in `accessibleUnitIds()` either — an admin sees
    // all units only when their memberships include the root.
    assign_role(&user, "admin").await?;
    assert_eq!(access::accessible_unit_ids(&user).await?, Vec::<i64>::new());

    attach_to(&user, root.id).await?;
    let mut ids = access::accessible_unit_ids(&user).await?;
    ids.sort_unstable();
    // The root, the active child and grandchild — but not the
    // sibling, and not the inactive child: the recursive step only
    // follows into active units, like PHP's `descendantIds()`.
    let mut expected = vec![root.id, child.id, grandchild.id];
    expected.sort_unstable();
    assert_eq!(ids, expected);
    assert!(!ids.contains(&sibling.id));
    assert!(!ids.contains(&inactive_child.id));

    Ok(())
}

#[laravel::test]
async fn units_list_shows_only_accessible_units(app: Application) -> laravel::Result<()> {
    let user = list_user().await?;
    let root = create_unit("ریشه").await?;
    let child = make_unit_under("فرزند", root.id).await?;
    let other = create_unit("واحد دیگر").await?;
    attach_to(&user, root.id).await?;

    app.get("/units")
        .acting_as(&user)
        .await
        .assert_ok()
        .assert_inertia()
        .component("units/Index")
        .satisfies("units.total", |total: u64| total == 2)
        .satisfies("units.data", |rows: Vec<serde_json::Value>| {
            let ids: Vec<i64> = rows.iter().filter_map(|row| row.get("id")?.as_i64()).collect();
            ids.contains(&root.id) && ids.contains(&child.id) && !ids.contains(&other.id)
        });

    // A user with no memberships sees an empty list — a 200, not a
    // 403: the permission gate passed, the scope is just empty.
    let stranger = write_user_with(&national_code::with_check_digit(123_456_788)).await?;
    app.get("/units")
        .acting_as(&stranger)
        .await
        .assert_ok()
        .assert_inertia()
        .satisfies("units.total", |total: u64| total == 0);

    Ok(())
}

#[laravel::test]
async fn units_create_form_offers_only_accessible_parents(app: Application) -> laravel::Result<()> {
    let user = write_user().await?;
    let root = create_unit("ریشه").await?;
    let other = create_unit("واحد دیگر").await?;
    attach_to(&user, root.id).await?;

    app.get("/units/create")
        .acting_as(&user)
        .await
        .assert_ok()
        .assert_inertia()
        .component("units/Create")
        .satisfies("parents", |parents: Vec<serde_json::Value>| {
            let ids: Vec<i64> = parents.iter().filter_map(|row| row.get("id")?.as_i64()).collect();
            ids.contains(&root.id) && !ids.contains(&other.id)
        });

    Ok(())
}

#[laravel::test]
async fn store_rejects_a_parent_outside_the_scope(app: Application) -> laravel::Result<()> {
    let user = write_user().await?;
    let (ministry, university) = create_type_matrix().await?;
    let region = create!(Region {
        name: "زنجان".to_string(),
        region_type: "county".to_string(),
    })
    .await?;
    let inside = create!(Unit {
        name: "وزارت بهداشت".to_string(),
        unit_type_id: Some(ministry.id),
    })
    .await?;
    let outside = create!(Unit {
        name: "واحد دیگر".to_string(),
        unit_type_id: Some(ministry.id),
    })
    .await?;
    attach_to(&user, inside.id).await?;

    // The parent is outside the scope: a 403, not a validation
    // error (h-dashboard issue #817).
    let form = unit_form("دانشگاه", university.id, outside.id, region.id);
    app.post("/units")
        .acting_as(&user)
        .from("/units/create")
        .form(form)
        .await
        .assert_forbidden();
    assert!(Unit::query().filter(Unit::name.eq("دانشگاه")).first().await?.is_none());

    // The same form under an in-scope parent is accepted.
    let form = unit_form("دانشگاه", university.id, inside.id, region.id);
    app.post("/units")
        .acting_as(&user)
        .from("/units/create")
        .form(form)
        .await
        .assert_redirect_to("/units");
    assert!(Unit::query().filter(Unit::name.eq("دانشگاه")).first().await?.is_some());

    Ok(())
}

#[laravel::test]
async fn edit_and_update_reject_a_unit_outside_the_scope(app: Application) -> laravel::Result<()> {
    let user = write_user().await?;
    let (ministry, _university) = create_type_matrix().await?;
    let region = create!(Region {
        name: "زنجان".to_string(),
        region_type: "county".to_string(),
    })
    .await?;
    let inside = create!(Unit {
        name: "واحد در دسترس".to_string(),
        unit_type_id: Some(ministry.id),
    })
    .await?;
    let outside = create!(Unit {
        name: "واحد دیگر".to_string(),
        unit_type_id: Some(ministry.id),
    })
    .await?;
    attach_to(&user, inside.id).await?;

    // The edit form never loads for a unit outside the scope.
    app.get(format!("/units/{}/edit", outside.id))
        .acting_as(&user)
        .await
        .assert_forbidden();

    // Updating the outside unit is refused even with a valid form.
    let form = unit_form("واحد دیگر", ministry.id, inside.id, region.id);
    app.put(format!("/units/{}", outside.id))
        .acting_as(&user)
        .from(&format!("/units/{}/edit", outside.id))
        .form(form)
        .await
        .assert_forbidden();

    // Updating the inside unit under an outside parent is refused too.
    let form = unit_form("واحد در دسترس", ministry.id, outside.id, region.id);
    app.put(format!("/units/{}", inside.id))
        .acting_as(&user)
        .from(&format!("/units/{}/edit", inside.id))
        .form(form)
        .await
        .assert_forbidden();
    assert_eq!(Unit::query().find_or_fail(inside.id).await?.parent_id, None);

    Ok(())
}

#[laravel::test]
async fn determine_region_id_uses_the_primary_unit_region_for_non_admins(app: Application) -> laravel::Result<()> {
    let user = write_user().await?;
    let (ministry, university) = create_type_matrix().await?;
    let primary_region = create!(Region {
        name: "تهران".to_string(),
        region_type: "province".to_string(),
    })
    .await?;
    let submitted_region = create!(Region {
        name: "زنجان".to_string(),
        region_type: "county".to_string(),
    })
    .await?;
    let primary = create!(Unit {
        name: "واحد اصلی".to_string(),
        unit_type_id: Some(ministry.id),
        region_id: Some(primary_region.id),
    })
    .await?;
    let parent = create!(Unit {
        name: "وزارت بهداشت".to_string(),
        unit_type_id: Some(ministry.id),
    })
    .await?;
    attach_to(&user, primary.id).await?;
    attach_to(&user, parent.id).await?;
    user.set_primary_unit(primary.id).await?;

    // The submitted region is ignored: the stored region comes from
    // the primary unit (decision 12) — the same "server ignores the
    // payload" rule as the ticket flag.
    let form = unit_form("دانشگاه", university.id, parent.id, submitted_region.id);
    app.post("/units")
        .acting_as(&user)
        .from("/units/create")
        .form(form)
        .await
        .assert_redirect_to("/units");
    let stored = Unit::query()
        .filter(Unit::name.eq("دانشگاه"))
        .first()
        .await?
        .expect("the unit was stored");
    assert_eq!(stored.region_id, Some(primary_region.id));

    Ok(())
}

#[laravel::test]
async fn determine_region_id_uses_the_submitted_region_for_admins(app: Application) -> laravel::Result<()> {
    let admin = write_user().await?;
    assign_role(&admin, "admin").await?;
    let (ministry, university) = create_type_matrix().await?;
    let province = create!(Region {
        name: "تهران".to_string(),
        region_type: "province".to_string(),
    })
    .await?;
    let county = create!(Region {
        name: "زنجان".to_string(),
        region_type: "county".to_string(),
        parent_id: Some(province.id),
    })
    .await?;
    let parent = create!(Unit {
        name: "وزارت بهداشت".to_string(),
        unit_type_id: Some(ministry.id),
    })
    .await?;
    attach_to(&admin, parent.id).await?;

    // An admin's submitted region wins (PHP's ministry branch:
    // `region_id ?: province_id`).
    let form = unit_form("دانشگاه الف", university.id, parent.id, county.id);
    app.post("/units")
        .acting_as(&admin)
        .from("/units/create")
        .form(form)
        .await
        .assert_redirect_to("/units");
    assert_eq!(
        Unit::query()
            .filter(Unit::name.eq("دانشگاه الف"))
            .first()
            .await?
            .expect("the unit was stored")
            .region_id,
        Some(county.id)
    );

    // With no region, the submitted province is the region.
    let mut form = unit_form("دانشگاه ب", university.id, parent.id, county.id);
    form.retain(|(key, _)| key != "region_id");
    form.push(("province_id".to_string(), province.id.to_string()));
    app.post("/units")
        .acting_as(&admin)
        .from("/units/create")
        .form(form)
        .await
        .assert_redirect_to("/units");
    assert_eq!(
        Unit::query()
            .filter(Unit::name.eq("دانشگاه ب"))
            .first()
            .await?
            .expect("the unit was stored")
            .region_id,
        Some(province.id)
    );

    Ok(())
}

#[laravel::test]
async fn edit_form_prefills_province_id_from_the_stored_region(app: Application) -> laravel::Result<()> {
    let admin = write_user().await?;
    assign_role(&admin, "admin").await?;
    let (ministry, _university) = create_type_matrix().await?;
    let province = create!(Region {
        name: "تهران".to_string(),
        region_type: "province".to_string(),
    })
    .await?;
    let county = create!(Region {
        name: "زنجان".to_string(),
        region_type: "county".to_string(),
        parent_id: Some(province.id),
    })
    .await?;
    // A unit in the county: the form shows its province.
    let in_county = create!(Unit {
        name: "واحد شهرستانی".to_string(),
        unit_type_id: Some(ministry.id),
        region_id: Some(county.id),
    })
    .await?;
    // A unit in the province itself: the form shows the region.
    let in_province = create!(Unit {
        name: "واحد استانی".to_string(),
        unit_type_id: Some(ministry.id),
        region_id: Some(province.id),
    })
    .await?;
    attach_to(&admin, in_county.id).await?;
    attach_to(&admin, in_province.id).await?;

    app.get(format!("/units/{}/edit", in_county.id))
        .acting_as(&admin)
        .await
        .assert_ok()
        .assert_inertia()
        .component("units/Edit")
        .equals("unit.province_id", province.id);

    app.get(format!("/units/{}/edit", in_province.id))
        .acting_as(&admin)
        .await
        .assert_ok()
        .assert_inertia()
        .component("units/Edit")
        .equals("unit.province_id", province.id);

    Ok(())
}

// Units section, step 9 of 11: delete + deactivate + ticket toggle
// — the impact service (`crate::support::unit_deletion`, the
// equivalent of h-dashboard's `UnitDeletionService`), the `destroy`
// handler for `DELETE /units/{id}`, `set_inactive` and the
// `toggle_tickets` gate (`manage_unit_tickets`), and the buttons on
// the list page.

#[laravel::test]
async fn unit_deletion_impact_counts_children_persons_and_accounts(_app: Application) -> laravel::Result<()> {
    let unit = create_unit("واحد تستی").await?;
    let child = make_unit_under("فرزند", unit.id).await?;
    let person = create!(Person {
        n_code: national_code::with_check_digit(123_456_789),
        f_name: "سارا".to_string(),
        l_name: "احمدی".to_string(),
        u_id: Some(unit.id),
    })
    .await?;
    // One live account on the unit...
    let user = seed_user().await?;
    attach_to(&user, unit.id).await?;
    // ...and one soft-deleted account, which must not count
    // (decision 11: `deleted_at IS NULL` is explicit).
    let gone = seed_user_with(&national_code::with_check_digit(123_456_788)).await?;
    attach_to(&gone, unit.id).await?;
    db::table("users")
        .filter(col("id").eq(gone.id))
        .update(values! { deleted_at: laravel::now() })
        .await?;

    let impact = unit_deletion::impact(&unit).await?;
    assert_eq!(impact.children, 1);
    assert_eq!(impact.persons, 1);
    assert_eq!(impact.accounts, 1);
    assert!(!impact.is_clear());
    assert_eq!(
        unit_deletion::describe_impact(&impact),
        "امکان حذف این واحد وجود ندارد؛ این واحد هنوز دارد: 1 زیرمجموعه، 1 پرسنل، 1 حساب کاربری. ابتدا آن‌ها را به واحد دیگری منتقل کنید یا واحد را غیرفعال کنید."
    );

    // A unit with no dependencies is clear — and so is the child,
    // which has no children of its own.
    let clean = unit_deletion::impact(&child).await?;
    assert!(clean.is_clear());
    assert!(clean.blockers().is_empty());
    assert_eq!(person.u_id, Some(unit.id));

    Ok(())
}

#[laravel::test]
async fn destroy_rejects_a_unit_with_a_child(app: Application) -> laravel::Result<()> {
    let user = write_user().await?;
    let parent = create_unit("واحد بالادستی").await?;
    let child = make_unit_under("فرزند", parent.id).await?;
    attach_to(&user, parent.id).await?;

    let response = login(&app).await?;
    response.assert_redirect_to("/");

    // The children guard has its own message (PHP's `deleteUnit`),
    // before the impact service runs.
    app.delete(format!("/units/{}", parent.id))
        .with_cookies_from(&response)
        .follow_redirects()
        .await
        .assert_ok()
        .assert_inertia()
        .component("units/Index")
        .flash("error", "امکان حذف واحدی که زیرمجموعه دارد وجود ندارد.");

    assert!(Unit::query().find(parent.id).await?.is_some());
    assert!(Unit::query().find(child.id).await?.is_some());

    Ok(())
}

#[laravel::test]
async fn destroy_rejects_a_unit_with_a_person(app: Application) -> laravel::Result<()> {
    let user = write_user().await?;
    let unit = create_unit("مرکز بهداشت").await?;
    attach_to(&user, unit.id).await?;
    let person = create!(Person {
        n_code: national_code::with_check_digit(123_456_789),
        f_name: "سارا".to_string(),
        l_name: "احمدی".to_string(),
        u_id: Some(unit.id),
    })
    .await?;

    let response = login(&app).await?;
    response.assert_redirect_to("/");

    app.delete(format!("/units/{}", unit.id))
        .with_cookies_from(&response)
        .follow_redirects()
        .await
        .assert_ok()
        .assert_inertia()
        .component("units/Index")
        .flash(
            "error",
            "امکان حذف این واحد وجود ندارد؛ این واحد هنوز دارد: 1 پرسنل، 1 حساب کاربری. ابتدا آن‌ها را به واحد دیگری منتقل کنید یا واحد را غیرفعال کنید.",
        );

    // The delete was refused, so the person keeps their unit — the
    // FK's `ON DELETE SET NULL` never ran. The account blocker is
    // the actor's own membership on the unit.
    assert!(Unit::query().find(unit.id).await?.is_some());
    assert_eq!(Person::query().find_or_fail(person.id).await?.u_id, Some(unit.id));

    Ok(())
}

#[laravel::test]
async fn destroy_rejects_a_unit_with_an_account(app: Application) -> laravel::Result<()> {
    let user = write_user().await?;
    let unit = create_unit("مرکز بهداشت").await?;
    attach_to(&user, unit.id).await?;

    let response = login(&app).await?;
    response.assert_redirect_to("/");

    // The actor's own membership is an account on the unit, so the
    // delete is refused with the impact message.
    app.delete(format!("/units/{}", unit.id))
        .with_cookies_from(&response)
        .follow_redirects()
        .await
        .assert_ok()
        .assert_inertia()
        .component("units/Index")
        .flash(
            "error",
            "امکان حذف این واحد وجود ندارد؛ این واحد هنوز دارد: 1 حساب کاربری. ابتدا آن‌ها را به واحد دیگری منتقل کنید یا واحد را غیرفعال کنید.",
        );

    assert!(Unit::query().find(unit.id).await?.is_some());

    Ok(())
}

#[laravel::test]
async fn destroy_ignores_a_soft_deleted_account(app: Application) -> laravel::Result<()> {
    let user = write_user().await?;
    let parent = create_unit("واحد بالادستی").await?;
    // The unit is in scope through the parent, but the actor has no
    // membership on the unit itself — so the only account on it is
    // the soft-deleted one below.
    let unit = make_unit_under("مرکز بهداشت", parent.id).await?;
    attach_to(&user, parent.id).await?;
    let gone = seed_user_with(&national_code::with_check_digit(123_456_788)).await?;
    attach_to(&gone, unit.id).await?;
    db::table("users")
        .filter(col("id").eq(gone.id))
        .update(values! { deleted_at: laravel::now() })
        .await?;

    let response = login(&app).await?;
    response.assert_redirect_to("/");

    app.delete(format!("/units/{}", unit.id))
        .with_cookies_from(&response)
        .follow_redirects()
        .await
        .assert_ok()
        .assert_inertia()
        .component("units/Index")
        .flash("status", "مرکز بهداشت حذف شد.");

    assert!(Unit::query().find(unit.id).await?.is_none());

    Ok(())
}

#[laravel::test]
async fn destroy_deletes_a_unit_with_no_dependencies(app: Application) -> laravel::Result<()> {
    let user = write_user().await?;
    let parent = create_unit("واحد بالادستی").await?;
    let unit = make_unit_under("مرکز بهداشت", parent.id).await?;
    attach_to(&user, parent.id).await?;
    // A person on another unit: the delete must not touch them.
    let other = create_unit("واحد دیگر").await?;
    let person = create!(Person {
        n_code: national_code::with_check_digit(123_456_789),
        f_name: "سارا".to_string(),
        l_name: "احمدی".to_string(),
        u_id: Some(other.id),
    })
    .await?;

    let response = login(&app).await?;
    response.assert_redirect_to("/");

    app.delete(format!("/units/{}", unit.id))
        .with_cookies_from(&response)
        .follow_redirects()
        .await
        .assert_ok()
        .assert_inertia()
        .component("units/Index")
        .flash("status", "مرکز بهداشت حذف شد.");

    assert!(Unit::query().find(unit.id).await?.is_none());
    assert!(Unit::query().find(parent.id).await?.is_some());
    assert_eq!(Person::query().find_or_fail(person.id).await?.u_id, Some(other.id));

    Ok(())
}

#[laravel::test]
async fn set_inactive_flips_the_status(app: Application) -> laravel::Result<()> {
    let user = write_user().await?;
    let unit = create_unit("واحد تستی").await?;
    attach_to(&user, unit.id).await?;

    let response = login(&app).await?;
    response.assert_redirect_to("/");

    // Deactivate with the "0" value, like the list page sends.
    app.post(format!("/units/{}/set-inactive", unit.id))
        .with_cookies_from(&response)
        .form([("active", "0")])
        .follow_redirects()
        .await
        .assert_ok()
        .assert_inertia()
        .component("units/Index")
        .flash("status", "واحد «واحد تستی» غیرفعال شد.");
    assert!(!Unit::query().find_or_fail(unit.id).await?.is_active);

    // Re-activate with the "1" value.
    app.post(format!("/units/{}/set-inactive", unit.id))
        .with_cookies_from(&response)
        .form([("active", "1")])
        .follow_redirects()
        .await
        .assert_ok()
        .assert_inertia()
        .component("units/Index")
        .flash("status", "واحد «واحد تستی» فعال شد.");
    assert!(Unit::query().find_or_fail(unit.id).await?.is_active);

    Ok(())
}

#[laravel::test]
async fn toggle_tickets_needs_manage_unit_tickets(app: Application) -> laravel::Result<()> {
    let user = write_user().await?;
    let unit = create_unit("واحد تستی").await?;
    attach_to(&user, unit.id).await?;

    let response = login(&app).await?;
    response.assert_redirect_to("/");

    // `organization` alone is not enough: the toggle has its own
    // gate (PHP comment #1679).
    app.post(format!("/units/{}/toggle-tickets", unit.id))
        .with_cookies_from(&response)
        .await
        .assert_forbidden();
    assert!(!Unit::query().find_or_fail(unit.id).await?.can_receive_tickets);

    Ok(())
}

#[laravel::test]
async fn toggle_tickets_flips_the_flag(app: Application) -> laravel::Result<()> {
    let user = ticket_user().await?;
    let unit = create_unit("واحد تستی").await?;
    attach_to(&user, unit.id).await?;

    let response = login(&app).await?;
    response.assert_redirect_to("/");

    app.post(format!("/units/{}/toggle-tickets", unit.id))
        .with_cookies_from(&response)
        .follow_redirects()
        .await
        .assert_ok()
        .assert_inertia()
        .component("units/Index")
        .flash("status", "واحد «واحد تستی» برای پذیرش تیکت فعال شد.");
    assert!(Unit::query().find_or_fail(unit.id).await?.can_receive_tickets);

    app.post(format!("/units/{}/toggle-tickets", unit.id))
        .with_cookies_from(&response)
        .follow_redirects()
        .await
        .assert_ok()
        .assert_inertia()
        .component("units/Index")
        .flash("status", "واحد «واحد تستی» برای پذیرش تیکت غیرفعال شد.");
    assert!(!Unit::query().find_or_fail(unit.id).await?.can_receive_tickets);

    Ok(())
}

#[laravel::test]
async fn delete_deactivate_and_toggle_reject_units_outside_the_scope(app: Application) -> laravel::Result<()> {
    let user = ticket_user().await?;
    let inside = create_unit("واحد در دسترس").await?;
    let outside = create_unit("واحد دیگر").await?;
    attach_to(&user, inside.id).await?;

    let response = login(&app).await?;
    response.assert_redirect_to("/");

    // The ticket gate passes for this user, so the 403s below come
    // from the scope check, not the permission (issue #817).
    app.delete(format!("/units/{}", outside.id))
        .with_cookies_from(&response)
        .await
        .assert_forbidden();
    app.post(format!("/units/{}/set-inactive", outside.id))
        .with_cookies_from(&response)
        .form([("active", "0")])
        .await
        .assert_forbidden();
    app.post(format!("/units/{}/toggle-tickets", outside.id))
        .with_cookies_from(&response)
        .await
        .assert_forbidden();

    // Nothing changed on the outside unit.
    let reloaded = Unit::query().find_or_fail(outside.id).await?;
    assert!(reloaded.is_active);
    assert!(!reloaded.can_receive_tickets);

    Ok(())
}

#[laravel::test]
async fn units_list_page_passes_can_manage_unit_tickets(app: Application) -> laravel::Result<()> {
    let user = write_user().await?;
    app.get("/units")
        .acting_as(&user)
        .await
        .assert_ok()
        .assert_inertia()
        .component("units/Index")
        .equals("can_manage_unit_tickets", false);

    let ticket_holder = ticket_user_with(&national_code::with_check_digit(123_456_788)).await?;
    app.get("/units")
        .acting_as(&ticket_holder)
        .await
        .assert_inertia()
        .equals("can_manage_unit_tickets", true);

    Ok(())
}

// Step 10 of 11: the org chart page — the scoped tree, the search
// that expands the ancestors of its matches, and the detail panel
// with the user counts and the capped roster.

/// Every unit id in a nested `tree` prop, depth-first.
fn collect_tree_ids(node: &serde_json::Value, ids: &mut Vec<i64>) {
    if let Some(id) = node.get("id").and_then(serde_json::Value::as_i64) {
        ids.push(id);
    }
    if let Some(children) = node.get("children").and_then(serde_json::Value::as_array) {
        for child in children {
            collect_tree_ids(child, ids);
        }
    }
}

#[laravel::test]
async fn chart_renders_scoped_tree(app: Application) -> laravel::Result<()> {
    let user = list_user().await?;
    let parent = create_unit("واحد بالادستی").await?;
    let child = make_unit_under("فرزند", parent.id).await?;
    let outside = create_unit("واحد نامربوط").await?;
    attach_to(&user, parent.id).await?;

    app.get("/units/chart")
        .acting_as(&user)
        .await
        .assert_ok()
        .assert_inertia()
        .component("units/Chart")
        .satisfies("tree", |tree: Vec<serde_json::Value>| {
            let mut ids = Vec::new();
            for node in &tree {
                collect_tree_ids(node, &mut ids);
            }
            ids.contains(&parent.id) && ids.contains(&child.id) && !ids.contains(&outside.id)
        })
        // The first three levels open: the parent and the child.
        .satisfies("expanded", |expanded: Vec<i64>| {
            expanded.contains(&parent.id) && expanded.contains(&child.id)
        })
        .equals("search", None::<String>)
        .equals("selected", None::<serde_json::Value>);

    Ok(())
}

#[laravel::test]
async fn chart_search_expands_matching_branch(app: Application) -> laravel::Result<()> {
    let user = list_user().await?;
    let grandparent = create_unit("واحد پدربزرگ").await?;
    let parent = make_unit_under("واحد بالادستی", grandparent.id).await?;
    let deep = make_unit_under("واحد عمیق یکتا", parent.id).await?;
    attach_to(&user, grandparent.id).await?;

    // A term longer than 2 characters expands the ancestors of the
    // match — the match itself is not in `expanded`, it becomes
    // visible once its ancestors open.
    app.get(format!("/units/chart?search={}", encode("عمیق یکتا")))
        .acting_as(&user)
        .await
        .assert_ok()
        .assert_inertia()
        .component("units/Chart")
        .satisfies("expanded", |expanded: Vec<i64>| {
            expanded.contains(&grandparent.id) && expanded.contains(&parent.id) && !expanded.contains(&deep.id)
        });

    // Two characters or fewer: no search expansion, the first three
    // levels stay open — grandparent, parent and the deep unit.
    app.get(format!("/units/chart?search={}", encode("عم")))
        .acting_as(&user)
        .await
        .assert_ok()
        .assert_inertia()
        .component("units/Chart")
        .satisfies("expanded", |expanded: Vec<i64>| {
            expanded.contains(&grandparent.id) && expanded.contains(&parent.id) && expanded.contains(&deep.id)
        });

    Ok(())
}

#[laravel::test]
async fn chart_search_caps_matches_at_fifty(app: Application) -> laravel::Result<()> {
    let user = list_user().await?;
    let parent = create_unit("واحد بالادستی").await?;
    let intermediate = make_unit_under("زنجیره پنجاه‌ویکم", parent.id).await?;
    attach_to(&user, parent.id).await?;

    // Fifty units with the same name under the parent, then a
    // fifty-first under the intermediate unit: the cap cuts the
    // fifty-first match, so its ancestor chain never expands.
    for _ in 0..50 {
        make_unit_under("واحد هم‌نام", parent.id).await?;
    }
    make_unit_under("واحد هم‌نام", intermediate.id).await?;

    app.get(format!("/units/chart?search={}", encode("هم‌نام")))
        .acting_as(&user)
        .await
        .assert_ok()
        .assert_inertia()
        .component("units/Chart")
        .satisfies("expanded", |expanded: Vec<i64>| {
            expanded.contains(&parent.id) && !expanded.contains(&intermediate.id)
        });

    Ok(())
}

#[laravel::test]
async fn chart_selected_shows_counts_and_roster(app: Application) -> laravel::Result<()> {
    let user = list_user().await?;
    let parent = create_unit("واحد بالادستی").await?;
    let child = make_unit_under("فرزند", parent.id).await?;
    attach_to(&user, parent.id).await?;

    // One user on the descendant...
    let descendant_user = seed_user_with(&national_code::with_check_digit(123_456_789)).await?;
    attach_to(&descendant_user, child.id).await?;
    // ...and twenty-one directly on the unit, plus the actor's own
    // membership: 22 direct users, so the 20-row roster leaves 2.
    let mut direct_ids = vec![user.id];
    for index in 0..21 {
        let member = seed_user_with(&national_code::with_check_digit(200_000_000 + index)).await?;
        attach_to(&member, parent.id).await?;
        direct_ids.push(member.id);
    }

    app.get(format!("/units/chart?selected={}", parent.id))
        .acting_as(&user)
        .await
        .assert_ok()
        .assert_inertia()
        .component("units/Chart")
        .satisfies("selected.direct_user_count", |count: u64| count == 22)
        .satisfies("selected.descendant_user_count", |count: u64| count == 1)
        .satisfies("selected.assigned_users", |rows: Vec<serde_json::Value>| {
            rows.len() == 20
        })
        // The roster is cut in `users.id` order: the actor (the
        // lowest id) is first, the last member created is cut off.
        .first("selected.assigned_users", |row| row.equals("id", user.id).etc())
        .satisfies("selected.assigned_users", |rows: Vec<serde_json::Value>| {
            let last = direct_ids[direct_ids.len() - 1];
            !rows
                .iter()
                .any(|row| row.get("id").and_then(serde_json::Value::as_i64) == Some(last))
        });

    Ok(())
}

#[laravel::test]
async fn chart_selected_out_of_scope_is_forbidden(app: Application) -> laravel::Result<()> {
    let user = list_user().await?;
    let inside = create_unit("واحد در دسترس").await?;
    let outside = create_unit("واحد دیگر").await?;
    attach_to(&user, inside.id).await?;

    app.get(format!("/units/chart?selected={}", outside.id))
        .acting_as(&user)
        .await
        .assert_forbidden();

    Ok(())
}

#[laravel::test]
async fn chart_soft_deleted_accounts_not_counted(app: Application) -> laravel::Result<()> {
    let user = list_user().await?;
    let unit = create_unit("واحد تستی").await?;
    attach_to(&user, unit.id).await?;
    let live = seed_user_with(&national_code::with_check_digit(123_456_789)).await?;
    attach_to(&live, unit.id).await?;
    let gone = seed_user_with(&national_code::with_check_digit(123_456_788)).await?;
    attach_to(&gone, unit.id).await?;
    db::table("users")
        .filter(col("id").eq(gone.id))
        .update(values! { deleted_at: laravel::now() })
        .await?;

    app.get(format!("/units/chart?selected={}", unit.id))
        .acting_as(&user)
        .await
        .assert_ok()
        .assert_inertia()
        .component("units/Chart")
        // The actor and the live account count; the soft-deleted
        // account counts in neither the total nor the roster.
        .satisfies("selected.direct_user_count", |count: u64| count == 2)
        .satisfies("selected.assigned_users", |rows: Vec<serde_json::Value>| {
            rows.len() == 2
                && !rows
                    .iter()
                    .any(|row| row.get("id").and_then(serde_json::Value::as_i64) == Some(gone.id))
        });

    Ok(())
}

// Upstream-sync task 2 of 6 (h-dashboard #2296 / #2292 / #2385):
// the four web writes run in one locked transaction and re-judge
// scope / server rules / impact on the state at write time. The
// tests below change that state after the form would have been
// rendered — membership removed, parent moved out of scope — and
// pin that every write path refuses and changes nothing; the
// cycle and impact refusals above already pin their messages.

#[laravel::test]
async fn locked_writes_recheck_scope_after_membership_removed(app: Application) -> laravel::Result<()> {
    let user = write_user().await?;
    let (ministry, university) = create_type_matrix().await?;
    let region = create!(Region {
        name: "زنجان".to_string(),
        region_type: "county".to_string(),
    })
    .await?;
    let parent = create!(Unit {
        name: "وزارت بهداشت".to_string(),
        unit_type_id: Some(ministry.id),
    })
    .await?;
    let child = create!(Unit {
        name: "دانشگاه".to_string(),
        unit_type_id: Some(university.id),
        parent_id: Some(parent.id),
    })
    .await?;
    attach_to(&user, parent.id).await?;

    // The membership that put parent and child in scope is gone
    // by the time the writes arrive.
    db::table("user_units")
        .filter(col("user_id").eq(user.id))
        .delete()
        .await?;

    // store under the now out-of-scope parent.
    let form = unit_form("دانشگاه تازه", university.id, parent.id, region.id);
    app.post("/units")
        .acting_as(&user)
        .from("/units/create")
        .form(form)
        .await
        .assert_forbidden();
    assert!(
        Unit::query()
            .filter(Unit::name.eq("دانشگاه تازه"))
            .first()
            .await?
            .is_none()
    );

    // update, set_inactive and destroy on the child.
    let form = unit_form("نام تازه", university.id, parent.id, region.id);
    app.put(format!("/units/{}", child.id))
        .acting_as(&user)
        .from(&format!("/units/{}/edit", child.id))
        .form(form)
        .await
        .assert_forbidden();
    app.post(format!("/units/{}/set-inactive", child.id))
        .acting_as(&user)
        .form([("active", "0")])
        .await
        .assert_forbidden();
    app.delete(format!("/units/{}", child.id))
        .acting_as(&user)
        .await
        .assert_forbidden();

    let reloaded = Unit::query().find_or_fail(child.id).await?;
    assert_eq!(reloaded.name, "دانشگاه");
    assert_eq!(reloaded.parent_id, Some(parent.id));
    assert!(reloaded.is_active);

    Ok(())
}

#[laravel::test]
async fn locked_update_rechecks_parent_scope_and_rolls_back_on_cycle(app: Application) -> laravel::Result<()> {
    let user = write_user().await?;
    let (ministry, university) = create_type_matrix().await?;
    // The university type may also sit under itself, so the cycle
    // move below passes the matrix and only the cycle rule bites.
    create!(UnitTypeRelationship {
        child_unit_type_id: university.id,
        allowed_parent_unit_type_id: university.id,
    })
    .await?;
    let region = create!(Region {
        name: "زنجان".to_string(),
        region_type: "county".to_string(),
    })
    .await?;
    let root = create!(Unit {
        name: "وزارت بهداشت".to_string(),
        unit_type_id: Some(ministry.id),
    })
    .await?;
    let child = create!(Unit {
        name: "دانشگاه".to_string(),
        unit_type_id: Some(university.id),
        parent_id: Some(root.id),
    })
    .await?;
    let grandchild = create!(Unit {
        name: "دانشگاه زیرمجموعه".to_string(),
        unit_type_id: Some(university.id),
        parent_id: Some(child.id),
    })
    .await?;
    // A second ministry unit outside the actor's scope.
    let outside = create!(Unit {
        name: "وزارت دیگر".to_string(),
        unit_type_id: Some(ministry.id),
    })
    .await?;
    attach_to(&user, root.id).await?;

    // Reparenting under the out-of-scope unit is refused at write
    // time and the name change in the same form does not land.
    let form = unit_form("نام تازه", university.id, outside.id, region.id);
    app.put(format!("/units/{}", child.id))
        .acting_as(&user)
        .from(&format!("/units/{}/edit", child.id))
        .form(form)
        .await
        .assert_forbidden();

    // Reparenting under its own descendant is refused and rolls
    // the whole form back — no partial rename.
    let form = unit_form("نام تازه", university.id, grandchild.id, region.id);
    app.put(format!("/units/{}", child.id))
        .acting_as(&user)
        .from(&format!("/units/{}/edit", child.id))
        .form(form)
        .await
        .assert_redirect_back_with_errors(&["parent_id"]);

    let reloaded = Unit::query().find_or_fail(child.id).await?;
    assert_eq!(reloaded.name, "دانشگاه");
    assert_eq!(reloaded.parent_id, Some(root.id));

    Ok(())
}

#[laravel::test]
async fn locked_destroy_refusal_leaves_dependents_untouched(app: Application) -> laravel::Result<()> {
    let user = write_user().await?;
    let parent = create_unit("واحد بالادستی").await?;
    let unit = make_unit_under("مرکز بهداشت", parent.id).await?;
    attach_to(&user, parent.id).await?;
    let person = create!(Person {
        n_code: national_code::with_check_digit(123_456_789),
        f_name: "سارا".to_string(),
        l_name: "احمدی".to_string(),
        u_id: Some(unit.id),
    })
    .await?;
    let member = seed_user_with(&national_code::with_check_digit(123_456_788)).await?;
    attach_to(&member, unit.id).await?;

    // Impact (person + account) is counted and judged in the same
    // locked transaction as the delete: refusal, nothing orphaned.
    app.delete(format!("/units/{}", unit.id))
        .acting_as(&user)
        .follow_redirects()
        .await
        .assert_ok()
        .assert_inertia()
        .component("units/Index")
        .flash(
            "error",
            "امکان حذف این واحد وجود ندارد؛ این واحد هنوز دارد: 1 پرسنل، 1 حساب کاربری. ابتدا آن‌ها را به واحد دیگری منتقل کنید یا واحد را غیرفعال کنید.",
        );

    assert!(Unit::query().find(unit.id).await?.is_some());
    assert_eq!(Person::query().find_or_fail(person.id).await?.u_id, Some(unit.id));
    assert_eq!(
        db::table("user_units")
            .filter(col("unit_id").eq(unit.id))
            .count()
            .await?,
        1
    );

    Ok(())
}
