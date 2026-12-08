//! Units section handlers.
//!
//! Step 4 of 11 registers the routes and the `organization` gate.
//! Step 5 fills in `index` — the units list with search, filters,
//! allowlisted sorting and pagination. Steps 6, 9 and 10 fill in
//! the remaining handlers (validation + create/edit form,
//! delete/impact, chart). A stub returns a placeholder string, so a
//! 200 means the request reached the handler through the route table
//! and the middleware.

use laravel::db::{self, Order, col};
use laravel::inertia::{self, Page, props};
use laravel::prelude::*;
use serde::Serialize;

use crate::models::Unit;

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
/// and the unit tree for the parent picker. There is deliberately no
/// organizational scope yet — `user_units` does not exist, so every
/// holder of `organization` sees every unit until step 8 adds the
/// scope (see the units plan). The ticket toggle and delete are not
/// in this task either (step 9) — the list only links to the edit
/// form, whose handler step 6 fills in.
pub async fn index(Query(filters): Query<UnitFilters>) -> laravel::Result<Page> {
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

    let mut query = Unit::query()
        .with((Unit::unit_type, Unit::region, Unit::parent))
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
    let parents = Unit::tree_options().await?;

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

pub async fn create() -> &'static str {
    "units.create (stub)"
}

pub async fn store() -> &'static str {
    "units.store (stub)"
}

pub async fn edit(Params(id): Params<i64>) -> String {
    format!("units.edit {id} (stub)")
}

pub async fn update(Params(id): Params<i64>) -> String {
    format!("units.update {id} (stub)")
}

pub async fn destroy(Params(id): Params<i64>) -> String {
    format!("units.destroy {id} (stub)")
}

pub async fn chart() -> &'static str {
    "units.chart (stub)"
}
