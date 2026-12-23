//! Units section handlers.
//!
//! Step 4 of 11 registers the routes and the `organization` gate.
//! Step 5 fills in `index` — the units list with search, filters,
//! allowlisted sorting and pagination. Step 6 fills in
//! `create`/`store`/`edit`/`update` — the create/edit form with
//! validation mirroring `saveUnit()` in h-dashboard. Step 8 adds the
//! organizational scope (`crate::support::access`): the list shows
//! only the caller's accessible units, the form refuses an edited
//! unit or a parent outside that set with 403, and the region comes
//! from the caller's primary unit unless they are an admin (units
//! plan, decision 12). Step 9 fills in `destroy` (hard delete
//! guarded by the impact service), `set_inactive` and
//! `toggle_tickets`. Step 10 fills in the chart handler — the org
//! chart page (`units/Chart`), the equivalent of
//! `units/chart.blade.php` in h-dashboard.

use laravel::auth::Authenticated;
use laravel::db::{self, Order, col, values};
use laravel::inertia::{self, Page, props};
use laravel::model::{create, update};
use laravel::prelude::*;
use laravel::validation::invalid;
use serde::Serialize;

use crate::models::{Region, Unit, UnitPolicy, UnitType, UnitTypeRelationship, User};
use crate::support::access;
use crate::support::authorization;
use crate::support::unit_deletion;

/// Query-string filters for the units list.
///
/// Every field has a fallback, so a bad or blank parameter (a stale
/// bookmark, an empty search form) falls back cleanly instead of
/// failing the page — `#[laravel::query]` leniency.
#[laravel::query]
#[derive(Serialize)]
pub struct UnitFilters {
    /// Free-text search: every word must match `name` (LIKE).
    /// Folded columns and pg_trgm are deferred to a later phase,
    /// like the personnel list.
    #[validate(max_length(100))]
    pub search: Option<String>,
    /// Exact-match filters on the unit type, the region and the
    /// parent unit.
    pub filter_unit_type_id: Option<i64>,
    pub filter_region_id: Option<i64>,
    pub filter_parent_id: Option<i64>,
    /// Status filter: `"1"` / `"true"` for active only, `"0"` /
    /// `"false"` for inactive only. A string, not a bool, so the
    /// values the select sends (`1` / `0`) parse deterministically;
    /// anything else means "all units".
    pub filter_is_active: Option<String>,
    /// Sort column — the h-dashboard allowlist (`headers()` in the
    /// Livewire list). Anything else falls back to `id`.
    #[validate(one_of("id", "name", "unit_type_name", "region_name", "parent_name"))]
    pub sort: Option<String>,
    #[validate(one_of("asc", "desc"))]
    pub direction: Option<String>,
    /// Page size; only 10 / 20 / 50 are honored, anything else is 20.
    pub per_page: Option<u64>,
}

/// One row of the units list, as the Inertia page receives it. The
/// type, region and parent names come from the eager-loaded
/// `BelongsTo` relations — laravel-rust 0.1.4 has no `withAggregate`,
/// so the names are read off the relations instead (one extra query
/// for the page, no N+1), like the personnel list.
#[derive(Serialize)]
pub struct UnitRow {
    pub id: i64,
    pub name: String,
    pub description: Option<String>,
    pub unit_type_name: Option<String>,
    pub region_name: Option<String>,
    pub parent_name: Option<String>,
    pub can_receive_tickets: bool,
    pub is_active: bool,
}

/// One option of a reference filter dropdown.
#[derive(db::FromRow, Serialize)]
pub struct ReferenceOption {
    pub id: i64,
    pub name: String,
}

/// The filters as the page receives them — resolved defaults included,
/// so the form and the sort headers always reflect the effective state.
#[derive(Serialize)]
pub struct AppliedFilters {
    pub search: Option<String>,
    pub filter_unit_type_id: Option<i64>,
    pub filter_region_id: Option<i64>,
    pub filter_parent_id: Option<i64>,
    pub filter_is_active: Option<bool>,
    pub sort: String,
    pub direction: String,
    pub per_page: u64,
}

/// The units list (step 5 of 11).
///
/// Search, the type / region / parent / status filters, allowlisted
/// sorting and pagination all run in the database; the page gets one
/// page of rows plus the reference values for the filter dropdowns
/// and the unit tree for the parent picker. Step 8 scopes the list
/// to the caller's accessible units (`access::accessible_unit_ids`,
/// the equivalent of h-dashboard's `->whereIn('id',
/// $accessibleIds)` in the Livewire list): search, filters and
/// pagination all run on that set, and a user with no memberships
/// sees an empty list. The type and region filter dropdowns stay
/// unscoped — like PHP, they are presentation; the parent dropdown
/// is scoped to the same set (PHP's `parentUnits` is filtered
/// through `accessibleUnitIds()` too).
pub async fn index(
    Authenticated(user): Authenticated<User>,
    Query(filters): Query<UnitFilters>,
) -> laravel::Result<Page> {
    let per_page = match filters.per_page {
        Some(10) | Some(50) => filters.per_page.unwrap(),
        _ => 20,
    };
    let sort = filters.sort.as_deref().unwrap_or("id");
    let descending = filters.direction.as_deref() == Some("desc");
    let is_active = match filters.filter_is_active.as_deref() {
        Some("1") | Some("true") => Some(true),
        Some("0") | Some("false") => Some(false),
        _ => None,
    };

    let words: Vec<&str> = filters
        .search
        .as_deref()
        .unwrap_or_default()
        .split_whitespace()
        .collect();

    let accessible_ids = access::accessible_unit_ids(&user).await?;
    let mut query = Unit::query()
        .with((Unit::unit_type, Unit::region, Unit::parent))
        .filter(Unit::id.is_in(accessible_ids.clone()))
        .filter(filters.filter_unit_type_id.map(|id| Unit::unit_type_id.eq(id)))
        .filter(filters.filter_region_id.map(|id| Unit::region_id.eq(id)))
        .filter(filters.filter_parent_id.map(|id| Unit::parent_id.eq(id)))
        .filter(is_active.map(|active| Unit::is_active.eq(active)));

    if !words.is_empty() {
        query = query.filter(db::all(words.into_iter().map(|word| Unit::name.contains(word))));
    }

    query = query.order_by(sort_order(sort, descending));
    if sort != "id" {
        // Deterministic pages: the sort column alone may tie.
        query = query.order_by(Unit::id.asc());
    }

    let units = query.paginate(per_page).await?.appends(&filters).map(|unit| UnitRow {
        id: unit.id,
        name: unit.name,
        description: unit.description,
        unit_type_name: unit.unit_type.as_ref().map(|unit_type| unit_type.name.clone()),
        region_name: unit.region.as_ref().map(|region| region.name.clone()),
        parent_name: unit.parent.as_ref().map(|parent| parent.name.clone()),
        can_receive_tickets: unit.can_receive_tickets,
        is_active: unit.is_active,
    });

    let unit_types = reference_options("unit_types").await?;
    let regions = reference_options("regions").await?;
    let parents = Unit::tree_options_in(&accessible_ids).await?;
    // Step 9: the list page only renders the ticket-toggle button
    // for actors who may use it — the handler enforces the same
    // gate, this only hides the button.
    let can_manage_unit_tickets = UnitPolicy::manage_unit_tickets(&user).await?;

    Ok(inertia::render(
        "units/Index",
        props! {
            units,
            filters => AppliedFilters {
                search: filters.search,
                filter_unit_type_id: filters.filter_unit_type_id,
                filter_region_id: filters.filter_region_id,
                filter_parent_id: filters.filter_parent_id,
                filter_is_active: is_active,
                sort: sort.to_string(),
                direction: if descending { "desc".to_string() } else { "asc".to_string() },
                per_page,
            },
            unit_types,
            regions,
            parents,
            can_manage_unit_tickets,
        },
    ))
}

/// The ordering for a sort key. User input never reaches SQL here: the
/// key comes from the allowlisted `sort` field and each branch builds a
/// fixed expression.
fn sort_order(sort: &str, descending: bool) -> Order {
    match sort {
        "name" => {
            if descending {
                Unit::name.desc()
            } else {
                Unit::name.asc()
            }
        }
        "unit_type_name" => reference_name_order("unit_types", "unit_type_id", descending),
        "region_name" => reference_name_order("regions", "region_id", descending),
        "parent_name" => parent_name_order(descending),
        _ => {
            if descending {
                Unit::id.desc()
            } else {
                Unit::id.asc()
            }
        }
    }
}

/// Order by a reference table's `name` for the units whose foreign key
/// points at it, via a correlated subquery — no join, so the model query
/// still selects only `units.*`.
fn reference_name_order(table: &str, foreign_key: &str, descending: bool) -> Order {
    let name = db::table(table)
        .select([col("name")])
        .filter(col(format!("{table}.id")).eq(col(format!("units.{foreign_key}"))));
    if descending { name.desc() } else { name.asc() }
}

/// Order by the parent unit's `name`, via a correlated subquery. The
/// subquery reads `units` under an alias — the unaliased name would
/// refer to the subquery's own table, not the outer row.
fn parent_name_order(descending: bool) -> Order {
    let name = db::table("units as parent_units")
        .select([col("parent_units.name")])
        .filter(col("parent_units.id").eq(col("units.parent_id")));
    if descending { name.desc() } else { name.asc() }
}

/// The reference values for one filter dropdown, ordered by name.
async fn reference_options(table: &str) -> laravel::Result<Vec<ReferenceOption>> {
    db::table(table).order_by("name").get().await
}

/// The provinces (`regions` with `type = 'province'`), ordered by
/// name — the admin-only province select in the unit form (units
/// plan, decision 12). Counties never appear here: an admin picks
/// the province, and the county (if any) comes from `region_id`.
async fn province_options() -> laravel::Result<Vec<ReferenceOption>> {
    db::table("regions")
        .filter(col("type").eq("province"))
        .order_by("name")
        .get()
        .await
}

/// The create-unit form (step 6 of 11).
///
/// Validation mirrors `saveUnit()` in h-dashboard (see the units
/// plan): `name` required, `unit_type_id` required and existing,
/// `region_id` nullable and existing, `parent_id` required unless
/// the type is the ministry root type, `description` at most 20000
/// characters. `lat`/`lng` are not in the web form — in PHP they are
/// API-only — and `is_active` changes through its own toggle (step
/// 9), not this form. `can_receive_tickets` is `#[fill(skip)]`: it
/// is only written when the actor holds `manage_unit_tickets`
/// (PHP comment #1679) — the handler sets it by hand, so a field
/// the actor may not write is dropped, never overwritten. Step 8
/// adds `province_id`: the province an admin picks (units plan,
/// decision 12) — the form shows it only to admins, and the
/// handler resolves the stored `region_id` from it; it is not a
/// `units` column, so it is skipped on fill like the ticket flag.
#[laravel::input(fills = Unit)]
#[validate(authenticated)]
pub struct StoreUnit {
    #[validate(required, max_length(255))]
    pub name: String,
    #[validate(required, exists(UnitType::id))]
    pub unit_type_id: i64,
    #[validate(exists(Region::id))]
    pub region_id: Option<i64>,
    #[validate(required_unless(unit_type_id, 1), exists(Unit::id))]
    pub parent_id: Option<i64>,
    #[validate(max_length(20000))]
    pub description: Option<String>,
    /// An unchecked checkbox is not submitted at all, so the serde
    /// default supplies `false` (see the validation guide's checkbox
    /// note).
    #[fill(skip)]
    #[serde(default)]
    pub can_receive_tickets: bool,
    /// The province the admin picked. Validated as an existing
    /// region when given; the handler ignores it for non-admins.
    #[fill(skip)]
    #[validate(exists(Region::id))]
    pub province_id: Option<i64>,
}

/// The edit-unit form: the same rules as `StoreUnit`. Nothing is
/// immutable here — unlike the personnel form's `n_code`, every
/// field of a unit may change on edit.
#[laravel::input(fills = Unit)]
#[validate(authenticated)]
pub struct UpdateUnit {
    #[validate(required, max_length(255))]
    pub name: String,
    #[validate(required, exists(UnitType::id))]
    pub unit_type_id: i64,
    #[validate(exists(Region::id))]
    pub region_id: Option<i64>,
    #[validate(required_unless(unit_type_id, 1), exists(Unit::id))]
    pub parent_id: Option<i64>,
    #[validate(max_length(20000))]
    pub description: Option<String>,
    #[fill(skip)]
    #[serde(default)]
    pub can_receive_tickets: bool,
    #[fill(skip)]
    #[validate(exists(Region::id))]
    pub province_id: Option<i64>,
}

/// One unit as the edit form receives it. `province_id` is the
/// province the stored region belongs to (the region itself when it
/// is a province), prefilled for admins like PHP's `editUnit()`;
/// `None` when the unit has no region.
#[derive(Serialize)]
pub struct UnitFormData {
    pub id: i64,
    pub name: String,
    pub unit_type_id: Option<i64>,
    pub region_id: Option<i64>,
    pub province_id: Option<i64>,
    pub parent_id: Option<i64>,
    pub description: Option<String>,
    pub can_receive_tickets: bool,
}

impl From<&Unit> for UnitFormData {
    fn from(unit: &Unit) -> Self {
        Self {
            id: unit.id,
            name: unit.name.clone(),
            unit_type_id: unit.unit_type_id,
            region_id: unit.region_id,
            // The province is resolved in the `edit` handler, which
            // can query the region; the model conversion alone
            // cannot. `None` here is replaced there.
            province_id: None,
            parent_id: unit.parent_id,
            description: unit.description.clone(),
            can_receive_tickets: unit.can_receive_tickets,
        }
    }
}

/// The three server rules from `saveUnit()` that validation
/// attributes cannot express, checked after `Valid` passes so the
/// form round-trips with a field error instead of a 500:
///
/// 1. A root unit (`parent_id` null, so the type must be
///    `ROOT_ID` — `required_unless` already forced a parent for
///    every other type) may only be created by an admin, mirroring
///    h-dashboard's `RootUnitPrivilege::allows()`. On update the
///    rule only bites when the unit is *moved* to the root: a unit
///    that is already a root stays editable by any holder of
///    `organization`.
/// 2. The parent's type must be allowed by the
///    `unit_type_relationships` matrix for the child's type
///    (`UnitTypeRelationship::allowsParentType` in PHP) — otherwise
///    «واحد بالادستی انتخاب‌شده مجاز نیست.». A parent with no type
///    matches no edge, so it is rejected the same way. The two
///    intentional self-edges (`[22, 22]` ستادی under ستادی and
///    `[17, 17]` فوریت under فوریت) pass this rule; the cycle rule
///    below still stops a unit from sitting under itself.
/// 3. A unit may not move under itself or one of its descendants
///    (`structural_descendant_ids`, which includes the unit
///    itself). Only an update can create a cycle — a new unit has
///    no descendants — so `existing` is `None` on store.
async fn check_server_rules(
    user: &User,
    unit_type_id: i64,
    parent_id: Option<i64>,
    existing: Option<&Unit>,
) -> laravel::Result<()> {
    if parent_id.is_none()
        && existing.is_none_or(|unit| unit.parent_id.is_some())
        && !authorization::has_role(user, "admin").await?
    {
        invalid!(parent_id => "ایجاد واحد ریشه فقط برای مدیر کل مجاز است.");
    }

    if let Some(parent_id) = parent_id {
        // Re-read under the write lock: a parent deleted between
        // form validation and the lock is a field error, not a 404
        // or a foreign-key 500.
        let Some(parent) = Unit::query().find(parent_id).await? else {
            invalid!(parent_id => "واحد بالادستی یافت نشد.");
        };
        let allowed = match parent.unit_type_id {
            Some(parent_type_id) => UnitTypeRelationship::query()
                .filter(UnitTypeRelationship::child_unit_type_id.eq(unit_type_id))
                .filter(UnitTypeRelationship::allowed_parent_unit_type_id.eq(parent_type_id))
                .first()
                .await?
                .is_some(),
            None => false,
        };
        if !allowed {
            invalid!(parent_id => "واحد بالادستی انتخاب‌شده مجاز نیست.");
        }

        if let Some(unit) = existing
            && Unit::structural_descendant_ids(&[unit.id]).await?.contains(&parent_id)
        {
            invalid!(parent_id => "واحد نمی‌تواند زیر خودش یا یکی از زیرمجموعه‌های خودش قرار گیرد.");
        }
    }

    Ok(())
}

/// The advisory-lock key serializing unit web writes. Arbitrary
/// and fixed; namespaced by value so no other feature picks it.
const UNIT_HIERARCHY_LOCK_KEY: i64 = 8_229_238_596;

/// Take every lock a unit web write needs, in one fixed order, and
/// return the ids of the unit rows actually locked (a missing id
/// locks nothing — the caller re-reads and answers 404 / a field
/// error). Must run inside `db::transaction`; every lock here is
/// released by commit/rollback.
///
/// Order: (1) the hierarchy advisory lock, (2) the actor's `users`
/// row, (3) the actor's `user_units` rows in id order, (4) the
/// touched `units` rows in id order, `FOR UPDATE`.
///
/// Why an advisory lock on top of row locks (upstream-sync task
/// 2 of 6, h-dashboard #2296 / #2292 / #2385 — not yet in the
/// contracts, which are unchanged since 2026-12-14; implemented
/// per upstream behaviour, gap recorded in the task output):
/// locking only the edited unit and its new parent cannot stop
/// two concurrent reparents from closing a cycle through other
/// rows (move A under P while Q, an ancestor of P, moves under a
/// descendant of A — disjoint row sets, both cycle checks pass on
/// the pre-state). Serializing the hierarchy writes themselves
/// makes the in-transaction re-checks authoritative: scope
/// (`accessible_unit_ids`, fail-closed, no admin shortcut), the
/// parent-type matrix, the cycle guard and the delete impact
/// count all judge the state the write actually commits on.
/// Unit writes are rare admin operations, so the serialization
/// costs nothing measurable.
///
/// The actor rows pin the scope inputs: a membership removal
/// waits on the locked `user_units` rows instead of landing
/// between the scope check and the write (#2385's web
/// equivalent), and the `users` row first matches the lock order
/// of `User::set_primary_unit` and user/role management, so no
/// deadlock cycle forms with them (they never take the advisory
/// lock). The `units` row locks also block dependent inserts —
/// a child unit, a person or an account referencing the unit
/// takes a `FOR KEY SHARE` lock through its foreign key, which
/// conflicts with `FOR UPDATE` — so the delete impact count and
/// the delete itself are atomic (#2292).
async fn lock_unit_write(user: &User, unit_ids: &[i64]) -> laravel::Result<Vec<i64>> {
    let key = UNIT_HIERARCHY_LOCK_KEY;
    db::query!("SELECT pg_advisory_xact_lock({key}) AS locked")
        .select()
        .await?;

    let _locked_user: Option<i64> = db::table("users")
        .filter(col("id").eq(user.id))
        .lock_for_update()
        .value("id")
        .await?;
    let _locked_memberships: Vec<i64> = db::table("user_units")
        .filter(col("user_id").eq(user.id))
        .order_by("id")
        .lock_for_update()
        .pluck("id")
        .await?;

    let mut ids = unit_ids.to_vec();
    ids.sort_unstable();
    ids.dedup();
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    db::table("units")
        .filter(col("id").is_in(ids))
        .order_by("id")
        .lock_for_update()
        .pluck("id")
        .await
}

/// The create-unit form (step 6 of 11). The ticket checkbox is only
/// offered to actors who may write it — everyone else never sees
/// the field, and the store handler drops a submitted value from
/// them anyway. Step 8 (units plan, decision 12): the province
/// select is only offered to admins, and the parent picker only
/// offers units inside the caller's accessible set.
pub async fn create(Authenticated(user): Authenticated<User>) -> laravel::Result<Page> {
    let accessible_ids = access::accessible_unit_ids(&user).await?;
    let unit_types = reference_options("unit_types").await?;
    let regions = reference_options("regions").await?;
    let provinces = province_options().await?;
    let parents = Unit::tree_options_in(&accessible_ids).await?;
    let can_manage_unit_tickets = UnitPolicy::manage_unit_tickets(&user).await?;
    let is_admin = authorization::has_role(&user, "admin").await?;

    Ok(inertia::render(
        "units/Create",
        props! {
            unit_types,
            regions,
            provinces,
            parents,
            can_manage_unit_tickets,
            is_admin,
            root_unit_type_id => UnitType::ROOT_ID,
        },
    ))
}

/// Store a new unit (step 6 of 11).
///
/// Step 8: the new parent must sit inside the caller's accessible
/// set (h-dashboard's `saveUnit()` scope check, issue #817) — a
/// parent outside it is a 403, not a validation error — and the
/// stored region comes from `access::determine_region_id`, not
/// from the submitted `region_id` alone.
pub async fn store(
    Authenticated(user): Authenticated<User>,
    Valid(form): Valid<StoreUnit>,
) -> laravel::Result<Redirect> {
    // One locked transaction (upstream-sync task 2 of 6): the
    // scope check, the server rules, the region resolution and
    // the insert judge and commit on the same state — a parent
    // moved, deactivated or taken out of the actor's scope by a
    // concurrent write is re-judged here, not on the pre-state.
    db::transaction(async |_| {
        lock_unit_write(&user, &form.parent_id.into_iter().collect::<Vec<_>>()).await?;
        access::require_optional_unit_in_scope(
            &user,
            form.parent_id,
            "شما مجاز به انجام این عملیات روی این واحد نیستید.",
        )
        .await?;
        check_server_rules(&user, form.unit_type_id, form.parent_id, None).await?;

        // The ticket flag is written only for holders of
        // `manage_unit_tickets`; anyone else gets the default
        // `false`, even if they submitted the checkbox (PHP
        // comment #1679).
        let can_receive_tickets = UnitPolicy::manage_unit_tickets(&user).await? && form.can_receive_tickets;

        // The region is resolved by the scope rules (decision
        // 12), not taken from the form: an admin's
        // `region_id ?: province_id`, anyone else's primary
        // unit's region.
        let region_id = access::determine_region_id(&user, form.region_id, form.province_id).await?;

        create!(Unit {
            can_receive_tickets,
            region_id,
            ..form
        })
        .await?;
        Ok(())
    })
    .await?;

    inertia::flash("status", "واحد جدید با موفقیت ایجاد شد.")?;
    Ok(Redirect::to("/units"))
}

/// The edit-unit form (step 6 of 11).
///
/// Step 8: the unit being edited must sit inside the caller's
/// accessible set (h-dashboard's `editUnit()` scope check, issue
/// #817) — outside it, the form never loads, with a 403 instead of
/// the unit's data. The province is prefilled from the stored
/// region, like PHP's `editUnit()`.
pub async fn edit(Params(id): Params<i64>, Authenticated(user): Authenticated<User>) -> laravel::Result<Page> {
    let unit = Unit::query().find_or_fail(id).await?;
    access::require_unit_in_scope(&user, unit.id, "شما مجاز به انجام این عملیات روی این واحد نیستید.").await?;

    let accessible_ids = access::accessible_unit_ids(&user).await?;
    let mut form_data = UnitFormData::from(&unit);
    form_data.province_id = access::province_id_for_region(unit.region_id).await?;
    let unit_types = reference_options("unit_types").await?;
    let regions = reference_options("regions").await?;
    let provinces = province_options().await?;
    let parents = Unit::tree_options_in(&accessible_ids).await?;
    let can_manage_unit_tickets = UnitPolicy::manage_unit_tickets(&user).await?;
    let is_admin = authorization::has_role(&user, "admin").await?;

    Ok(inertia::render(
        "units/Edit",
        props! {
            unit => form_data,
            unit_types,
            regions,
            provinces,
            parents,
            can_manage_unit_tickets,
            is_admin,
            root_unit_type_id => UnitType::ROOT_ID,
        },
    ))
}

/// Update a unit (step 6 of 11).
///
/// Step 8: both the unit being edited and the new parent must sit
/// inside the caller's accessible set (h-dashboard's `saveUnit()`
/// scope checks, issue #817) — either one outside it is a 403 —
/// and the stored region comes from `access::determine_region_id`.
pub async fn update(
    Params(id): Params<i64>,
    Authenticated(user): Authenticated<User>,
    Valid(form): Valid<UpdateUnit>,
) -> laravel::Result<Redirect> {
    // One locked transaction (upstream-sync task 2 of 6): the
    // unit is re-read fresh under the lock, and the scope checks
    // (edited unit and new parent), the server rules — root
    // privilege judged on the fresh `parent_id`, parent-type
    // matrix, cycle guard — the ticket flag's current value and
    // the region resolution all judge the state the write
    // commits on. Two concurrent reparents cannot close a cycle
    // (#2296): the second waits on the hierarchy lock and its
    // cycle check then sees the first move.
    db::transaction(async |_| {
        let mut touched = vec![id];
        touched.extend(form.parent_id);
        lock_unit_write(&user, &touched).await?;

        let mut unit = Unit::query().find_or_fail(id).await?;
        access::require_unit_in_scope(&user, unit.id, "شما مجاز به انجام این عملیات روی این واحد نیستید.").await?;
        access::require_optional_unit_in_scope(
            &user,
            form.parent_id,
            "شما مجاز به انجام این عملیات روی این واحد نیستید.",
        )
        .await?;
        check_server_rules(&user, form.unit_type_id, form.parent_id, Some(&unit)).await?;

        // Without `manage_unit_tickets` the submitted flag is
        // dropped and the stored value survives — the field is
        // never overwritten with a value the actor may not write
        // (PHP comment #1679). The explicit field keeps the
        // current (freshly locked) value, and `update!` only
        // writes columns that changed, so this is a no-op write
        // for actors without the permission.
        let can_receive_tickets = if UnitPolicy::manage_unit_tickets(&user).await? {
            form.can_receive_tickets
        } else {
            unit.can_receive_tickets
        };

        // The region is resolved by the scope rules (decision
        // 12), like in `store` — the submitted `region_id` only
        // counts for admins.
        let region_id = access::determine_region_id(&user, form.region_id, form.province_id).await?;

        update!(unit {
            can_receive_tickets,
            region_id,
            ..form
        })
        .await?;
        Ok(())
    })
    .await?;

    inertia::flash("status", "تغییرات واحد با موفقیت ذخیره شد.")?;
    Ok(Redirect::to("/units"))
}

/// Delete a unit (step 9 of 11) — a hard delete, like h-dashboard:
/// `units` has no soft deletes.
///
/// The route middleware already gates `organization`; this handler
/// adds the scope check (`assertUnitInScope`, issue #817), then
/// mirrors `deleteUnit()` in the Livewire list: an explicit
/// children guard with its own message, then the impact service —
/// refuse with `describe_impact` unless the impact is clear — then
/// the delete. The `parent_id` FK is `restrict`, so a unit with
/// children is rejected at the database level too; the impact
/// service exists for the clear message and for counting persons
/// and accounts, which the FK would silently orphan (`persons.u_id`
/// is `ON DELETE SET NULL`, `user_units.unit_id` is `CASCADE`).
/// The FK violation catch is the backstop for a child landing in
/// the window between the check and the delete, like the personnel
/// destroy path.
pub async fn destroy(Params(id): Params<i64>, Authenticated(user): Authenticated<User>) -> laravel::Result<Redirect> {
    // One locked transaction (upstream-sync task 2 of 6, #2292):
    // scope re-check, children guard, impact count and the delete
    // itself are atomic. The unit row lock blocks a dependent
    // (child unit / person / account) from landing between the
    // count and the delete — its foreign-key check needs
    // `FOR KEY SHARE`, which conflicts with `FOR UPDATE` — so a
    // refused delete changes nothing and an allowed delete
    // orphans nothing. The outcome travels out of the transaction
    // so the flash is set after commit; a foreign-key violation
    // (a dependent committed by a writer that never took the
    // lock, e.g. a ticket row) rolls the transaction back and is
    // mapped to the children message below, as before.
    enum DestroyOutcome {
        Deleted(String),
        Refused(String),
    }

    let outcome = db::transaction(async |_| {
        lock_unit_write(&user, &[id]).await?;

        let unit = Unit::query().find_or_fail(id).await?;
        access::require_unit_in_scope(&user, unit.id, "شما مجاز به انجام این عملیات روی این واحد نیستید.").await?;

        // #817: the explicit children guard (parity with
        // `UnitController::destroy`) instead of relying on the
        // swallowed FK exception below.
        if db::table("units").filter(col("parent_id").eq(unit.id)).exists().await? {
            return Ok(DestroyOutcome::Refused(
                "امکان حذف واحدی که زیرمجموعه دارد وجود ندارد.".to_string(),
            ));
        }

        // #949: refuse, and say what is actually in the way.
        let impact = unit_deletion::impact(&unit).await?;
        if !impact.is_clear() {
            return Ok(DestroyOutcome::Refused(unit_deletion::describe_impact(&impact)));
        }

        let name = unit.name.clone();
        unit.delete().await?;
        Ok(DestroyOutcome::Deleted(name))
    })
    .await;

    let outcome = match outcome {
        Ok(outcome) => outcome,
        Err(error) if db::is_foreign_key_violation(&error) => {
            DestroyOutcome::Refused("امکان حذف واحدی که زیرمجموعه دارد وجود ندارد.".to_string())
        }
        Err(error) => return Err(error),
    };

    match outcome {
        DestroyOutcome::Deleted(name) => {
            inertia::flash("status", format!("{name} حذف شد."))?;
        }
        DestroyOutcome::Refused(message) => {
            inertia::flash("error", message)?;
        }
    }
    Ok(Redirect::to("/units"))
}

/// The target status for `set_inactive`: the form always sends
/// the value — `"1"` to activate, `"0"` to deactivate (both parse
/// to `bool`, see the framework's `parse_bool_str`).
#[laravel::input]
#[validate(authenticated)]
pub struct SetInactive {
    #[serde(default)]
    pub active: bool,
}

/// Retire or re-activate a unit (step 9 of 11) — `setInactive()` in
/// the Livewire list: `is_active` is written directly, no row is
/// touched. Deactivation is the non-destructive way to retire a
/// unit: `persons.u_id` stays set (a delete sets it to NULL) and
/// `user_units` stays (a delete cascades it). What it does change
/// is the caller's ancestors' view — `Unit::descendant_ids` only
/// walks into active children, so a retired unit leaves its
/// parents' subtree until it is re-activated.
pub async fn set_inactive(
    Params(id): Params<i64>,
    Authenticated(user): Authenticated<User>,
    Valid(form): Valid<SetInactive>,
) -> laravel::Result<Redirect> {
    // One locked transaction (upstream-sync task 2 of 6): scope
    // is re-checked on the fresh row under the hierarchy lock —
    // deactivation changes what descendants the actor's ancestors
    // can see, so it serializes with the other hierarchy writes
    // instead of racing a concurrent reparent or scope change.
    let name = db::transaction(async |_| {
        lock_unit_write(&user, &[id]).await?;

        let mut unit = Unit::query().find_or_fail(id).await?;
        access::require_unit_in_scope(&user, unit.id, "شما مجاز به انجام این عملیات روی این واحد نیستید.").await?;

        update!(unit { is_active: form.active }).await?;
        Ok(unit.name.clone())
    })
    .await?;

    let status = if form.active { "فعال" } else { "غیرفعال" };
    inertia::flash("status", format!("واحد «{name}» {status} شد."))?;
    Ok(Redirect::to("/units"))
}

/// Toggle whether a unit can receive tickets (step 9 of 11) —
/// `toggleTicketCapability()` in the Livewire list.
///
/// The gate is `manage_unit_tickets`, not `organization` (PHP
/// comment #1679): a holder of `organization` without it gets a
/// 403, and the scope check still applies on top of it. The
/// read-invert-save runs in one transaction with the row locked
/// (#1849): two concurrent toggles cannot both read the same old
/// value and have the loser overwrite the winner.
pub async fn toggle_tickets(
    Params(id): Params<i64>,
    Authenticated(user): Authenticated<User>,
) -> laravel::Result<Redirect> {
    if !UnitPolicy::manage_unit_tickets(&user).await? {
        laravel::abort!(403, "شما مجوز مدیریت تیکت‌ها را ندارید.");
    }

    let unit = Unit::query().find_or_fail(id).await?;
    access::require_unit_in_scope(&user, unit.id, "شما مجاز به انجام این عملیات روی این واحد نیستید.").await?;

    let toggled = db::transaction(async |_| {
        let current: Option<bool> = db::table("units")
            .filter(col("id").eq(unit.id))
            .lock_for_update()
            .value("can_receive_tickets")
            .await?;
        let Some(current) = current else {
            return Ok(None);
        };
        let new = !current;
        db::table("units")
            .filter(col("id").eq(unit.id))
            .update(values! { can_receive_tickets: new })
            .await?;
        Ok(Some(new))
    })
    .await?;

    let Some(toggled) = toggled else {
        inertia::flash("error", "واحد یافت نشد.")?;
        return Ok(Redirect::to("/units"));
    };

    let status = if toggled {
        "فعال شد"
    } else {
        "غیرفعال شد"
    };
    inertia::flash("status", format!("واحد «{}» برای پذیرش تیکت {status}.", unit.name))?;
    Ok(Redirect::to("/units"))
}

/// Query string for the org chart page: free-text search and the
/// selected unit for the detail panel. Both optional; a bad value
/// falls back cleanly (`#[laravel::query]` leniency).
#[laravel::query]
#[derive(Serialize)]
pub struct ChartQuery {
    #[validate(max_length(100))]
    pub search: Option<String>,
    pub selected: Option<i64>,
}

/// Search matches are capped at 50, like h-dashboard's
/// `SEARCH_MATCH_LIMIT` — the tree is not filtered by the search,
/// only branches are expanded, so the cap hides no match.
const SEARCH_MATCH_LIMIT: usize = 50;

/// Detail-panel roster rows are capped at 20, like h-dashboard's
/// `ROSTER_LIMIT` (and the org chart, #1746/#1753). A `u64`: the
/// table query builder's `limit` takes a `u64`.
const ROSTER_LIMIT: u64 = 20;

/// The chart opens with the first three levels expanded, like
/// h-dashboard's `expandFirstNLevels(..., 3)`.
const INITIAL_EXPAND_LEVELS: i64 = 3;

/// One node of the org-chart tree, nested — the page renders it
/// recursively, so no `parent_id` travels in the props.
#[derive(Serialize)]
pub struct ChartNode {
    pub id: i64,
    pub name: String,
    pub children: Vec<ChartNode>,
}

/// The detail panel for one unit: names plus the two user counts
/// and the capped roster rows.
#[derive(Serialize)]
pub struct ChartSelectedUnit {
    pub id: i64,
    pub name: String,
    pub unit_type_name: Option<String>,
    pub parent_name: Option<String>,
    pub direct_user_count: u64,
    pub descendant_user_count: u64,
    pub assigned_users: Vec<AssignedUserRow>,
}

/// One roster row: the user id and the full name from their person.
#[derive(Serialize)]
pub struct AssignedUserRow {
    pub id: i64,
    pub name: String,
}

/// One row of the roster query, before the name is joined.
#[derive(db::FromRow)]
struct RosterRow {
    pub id: i64,
    pub f_name: String,
    pub l_name: String,
}

/// The org chart (step 10 of 11) — `units/chart.blade.php` in
/// h-dashboard, as an Inertia page.
///
/// The tree holds only the caller's accessible units (step 8:
/// `access::accessible_unit_ids`, no admin shortcut), built with
/// one query plus an in-memory nesting — `Unit::descendant_ids`
/// and `Unit::ancestor_ids` already carry the recursive CTEs with
/// the depth cap of 100, and the nesting below caps depth the
/// same way, so a `parent_id` cycle can never loop the page.
pub async fn chart(Authenticated(user): Authenticated<User>, Query(query): Query<ChartQuery>) -> laravel::Result<Page> {
    let accessible_ids = access::accessible_unit_ids(&user).await?;
    let units = Unit::query()
        .filter(Unit::id.is_in(accessible_ids.clone()))
        .order_by(Unit::name.asc())
        .get()
        .await?;
    let (tree, initial_expanded) = build_chart_tree(&units);

    // Search: more than 2 characters (counted as characters, like
    // PHP's `mb_strlen`) expands the ancestors of the matches —
    // the tree itself is not filtered. The cap is applied in Rust
    // after an id-ordered fetch, so the cut is deterministic.
    let term = query.search.as_deref().unwrap_or_default().trim().to_string();
    let expanded = if term.chars().count() > 2 {
        let matching: Vec<Unit> = Unit::query()
            .filter(Unit::id.is_in(accessible_ids.clone()))
            .filter(Unit::name.contains(term.clone()))
            .order_by(Unit::id.asc())
            .get()
            .await?;
        let matching_ids: Vec<i64> = matching
            .into_iter()
            .take(SEARCH_MATCH_LIMIT)
            .map(|unit| unit.id)
            .collect();
        Unit::ancestor_ids(&matching_ids).await?
    } else {
        initial_expanded
    };

    let selected = match query.selected {
        Some(id) => Some(selected_unit(&user, id).await?),
        None => None,
    };

    Ok(inertia::render(
        "units/Chart",
        props! {
            tree,
            expanded,
            search => if term.is_empty() { None } else { Some(term) },
            selected,
        },
    ))
}

/// Nest the flat unit list into a tree, in name order (the query
/// already sorts by name). Roots are units with no parent, plus
/// orphans whose parent is outside the set and anything left over
/// after a `parent_id` cycle — nothing is ever hidden. Depth is
/// capped at `Unit::MAX_DEPTH`, like the CTEs.
fn build_chart_tree(units: &[Unit]) -> (Vec<ChartNode>, Vec<i64>) {
    let mut children: std::collections::HashMap<Option<i64>, Vec<&Unit>> = std::collections::HashMap::new();
    for unit in units {
        children.entry(unit.parent_id).or_default().push(unit);
    }
    let mut roots: Vec<&Unit> = children.remove(&None).unwrap_or_default();
    for unit in units {
        if unit
            .parent_id
            .is_some_and(|parent| !units.iter().any(|other| other.id == parent))
        {
            roots.push(unit);
        }
    }
    roots.sort_by(|a, b| a.name.cmp(&b.name));

    let mut expanded = Vec::new();
    let mut tree = Vec::new();
    for root in roots {
        tree.push(build_node(root, &mut children, 0, &mut expanded));
    }
    // Anything left was unreachable — a `parent_id` cycle with no
    // root — list it as a root rather than dropping it.
    let mut seen: std::collections::HashSet<i64> = std::collections::HashSet::new();
    collect_ids(&tree, &mut seen);
    for unit in units {
        if !seen.contains(&unit.id) {
            tree.push(build_node(unit, &mut children, 0, &mut expanded));
        }
    }
    (tree, expanded)
}

fn build_node(
    unit: &Unit,
    children: &mut std::collections::HashMap<Option<i64>, Vec<&Unit>>,
    depth: i64,
    expanded: &mut Vec<i64>,
) -> ChartNode {
    if depth < INITIAL_EXPAND_LEVELS {
        expanded.push(unit.id);
    }
    let mut node = ChartNode {
        id: unit.id,
        name: unit.name.clone(),
        children: Vec::new(),
    };
    if depth < Unit::MAX_DEPTH
        && let Some(kids) = children.remove(&Some(unit.id))
    {
        for kid in kids {
            node.children.push(build_node(kid, children, depth + 1, expanded));
        }
    }
    node
}

fn collect_ids(nodes: &[ChartNode], seen: &mut std::collections::HashSet<i64>) {
    for node in nodes {
        seen.insert(node.id);
        collect_ids(&node.children, seen);
    }
}

/// The detail panel for one unit: the unit (with type and parent
/// names), the direct and descendant user counts, and the capped
/// roster. Outside the caller's scope: 403 with h-dashboard's
/// message. Soft-deleted accounts are not counted (like the
/// impact service, step 9).
async fn selected_unit(user: &User, id: i64) -> laravel::Result<ChartSelectedUnit> {
    access::require_unit_in_scope(user, id, "شما مجاز به مشاهده این واحد نیستید.").await?;
    let unit = Unit::query()
        .with((Unit::unit_type, Unit::parent))
        .find_or_fail(id)
        .await?;

    let direct_user_count = db::table("user_units")
        .join("users", col("users.id").eq(col("user_units.user_id")))
        .filter(col("user_units.unit_id").eq(unit.id))
        .filter(col("users.deleted_at").is_null())
        .count()
        .await?;

    let descendant_ids: Vec<i64> = Unit::descendant_ids(&[unit.id])
        .await?
        .into_iter()
        .filter(|descendant| *descendant != unit.id)
        .collect();
    let descendant_user_count = if descendant_ids.is_empty() {
        0
    } else {
        db::table("user_units")
            .join("users", col("users.id").eq(col("user_units.user_id")))
            .filter(col("user_units.unit_id").is_in(descendant_ids))
            .filter(col("users.deleted_at").is_null())
            .count()
            .await?
    };

    // Roster: at most 20 users of this unit, in `users.id` order,
    // with the full name from their person.
    let rows: Vec<RosterRow> = db::table("user_units")
        .select([col("users.id"), col("persons.f_name"), col("persons.l_name")])
        .join("users", col("users.id").eq(col("user_units.user_id")))
        .join("persons", col("persons.n_code").eq(col("users.n_code")))
        .filter(col("user_units.unit_id").eq(unit.id))
        .filter(col("users.deleted_at").is_null())
        .order_by("users.id")
        .limit(ROSTER_LIMIT)
        .get()
        .await?;

    Ok(ChartSelectedUnit {
        id: unit.id,
        name: unit.name.clone(),
        unit_type_name: unit.unit_type.as_ref().map(|unit_type| unit_type.name.clone()),
        parent_name: unit.parent.as_ref().map(|parent| parent.name.clone()),
        direct_user_count,
        descendant_user_count,
        assigned_users: rows
            .into_iter()
            .map(|row| AssignedUserRow {
                id: row.id,
                name: format!("{} {}", row.f_name, row.l_name),
            })
            .collect(),
    })
}
