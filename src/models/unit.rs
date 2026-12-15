use laravel::auth::policy;
use laravel::db;
use laravel::model::{BelongsTo, Faker, HasMany, IntoCreate, create, factory, model};
use laravel::time::Timestamp;
use serde::Serialize;

use crate::models::{Person, Region, TaskActivity, Ticket, UnitType, User};
use crate::support::authorization;

/// Organizational unit (واحد). Mirrors h-dashboard's `Unit`
/// (`units`): `id`, nullable `region_id` / `parent_id` /
/// `unit_type_id`, `name`, nullable `lat` / `lng` / `description`,
/// `is_active` (default `true`), `can_receive_tickets` (default
/// `false`), timestamps. No soft deletes — deleting a unit is a hard
/// delete, and the impact service (step 9) guards dangerous ones.
/// No `boundary_id` column and no `geom` in this phase — those come
/// with GIS, as the plan decides.
#[model(table = "units")]
pub struct Unit {
    pub id: i64,
    pub region_id: Option<i64>,
    pub parent_id: Option<i64>,
    pub name: String,
    pub unit_type_id: Option<i64>,
    pub lat: Option<f64>,
    pub lng: Option<f64>,
    pub description: Option<String>,
    /// Database default `true`; `create!` may omit it.
    #[default]
    pub is_active: bool,
    /// Database default `false`; `create!` may omit it.
    #[default]
    pub can_receive_tickets: bool,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,

    /// The parent unit (`units.parent_id` → `units.id`).
    #[belongs_to(foreign_key = "parent_id")]
    pub parent: BelongsTo<Option<Unit>>,
    /// Child units (`units.parent_id` → this unit).
    #[has_many(foreign_key = "parent_id")]
    pub children: HasMany<Unit>,
    /// The unit's type (`units.unit_type_id` → `unit_types.id`).
    #[belongs_to(foreign_key = "unit_type_id")]
    pub unit_type: BelongsTo<Option<UnitType>>,
    /// The unit's region (`units.region_id` → `regions.id`).
    #[belongs_to(foreign_key = "region_id")]
    pub region: BelongsTo<Option<Region>>,
    /// The unit's personnel (`persons.u_id` → this unit). Deleting
    /// the unit sets their `u_id` to NULL (FK `ON DELETE SET NULL`,
    /// units plan step 3) instead of blocking the delete.
    #[has_many(foreign_key = "u_id")]
    pub persons: HasMany<Person>,
    /// Tickets addressed to this unit (`tickets.unit_id`, tickets
    /// task 1). RESTRICT on delete: a unit holding tickets cannot
    /// be hard-deleted.
    #[has_many(foreign_key = "unit_id")]
    pub tickets: HasMany<Ticket>,
    /// History rows that forwarded a ticket to this unit
    /// (`task_activities.to_unit_id`, SET NULL on delete).
    #[has_many(foreign_key = "to_unit_id")]
    pub forwarded_activities: HasMany<TaskActivity>,
}

impl Unit {
    /// Safety cap on hierarchy depth, mirroring h-dashboard's
    /// `UnitAncestry::MAX_DEPTH`. It is a safety ceiling, not a domain
    /// rule — the deepest chain in dev is six levels. The CTEs below
    /// stop recursing at this depth even if a `parent_id` cycle exists.
    pub const MAX_DEPTH: i64 = 100;

    /// All ancestor ids of the given units — the full chain up to the
    /// root, via one recursive CTE. An input id appears only if it is
    /// an ancestor of another input, matching h-dashboard's
    /// `ancestorChainIds()`; PHP splits this into `ancestorIds()`
    /// (direct parents only, a single JOIN) and `ancestorChainIds()`
    /// (the chain), and this method follows the chain semantics the
    /// task requires. `UNION` (not `UNION ALL`) dedupes, so a
    /// `parent_id` cycle terminates instead of recursing forever.
    pub async fn ancestor_ids(ids: &[i64]) -> laravel::Result<Vec<i64>> {
        if ids.is_empty() {
            return Ok(Vec::new());
        }
        let max_depth = Self::MAX_DEPTH;
        let rows = db::query!(
            "WITH RECURSIVE unit_ancestors AS (
                SELECT p.id, p.parent_id, 1 AS depth
                FROM units p
                INNER JOIN units base ON base.parent_id = p.id
                WHERE base.id IN ({...ids})
                UNION
                SELECT p.id, p.parent_id, a.depth + 1
                FROM units p
                INNER JOIN unit_ancestors a ON p.id = a.parent_id
                WHERE a.depth < {max_depth}
            )
            SELECT DISTINCT id FROM unit_ancestors"
        )
        .select()
        .await?;

        let mut out = Vec::with_capacity(rows.len());
        for row in rows {
            let id: i64 = row.try_get("id")?;
            out.push(id);
        }
        Ok(out)
    }

    /// All descendant ids of the given units, **including the inputs
    /// themselves**, via one recursive CTE — matching h-dashboard's
    /// `descendantIds()`. Only active units are walked: like PHP, the
    /// anchor (the inputs) is not filtered by `is_active`, but the
    /// recursive step only follows into active children, so an
    /// inactive unit's subtree is not traversed. Use
    /// `structural_descendant_ids` when the cycle guard needs the
    /// full structure regardless of status.
    pub async fn descendant_ids(ids: &[i64]) -> laravel::Result<Vec<i64>> {
        Self::recursive_descendant_ids(ids, true).await
    }

    /// All descendant ids including the inputs, **without** the
    /// `is_active` filter — matching h-dashboard's
    /// `structuralDescendantIds()`. Only for the `parent_id` cycle
    /// guard (step 6): a scope must stay active-only, so use
    /// `descendant_ids` for scopes and reports.
    pub async fn structural_descendant_ids(ids: &[i64]) -> laravel::Result<Vec<i64>> {
        Self::recursive_descendant_ids(ids, false).await
    }

    async fn recursive_descendant_ids(ids: &[i64], only_active: bool) -> laravel::Result<Vec<i64>> {
        if ids.is_empty() {
            return Ok(Vec::new());
        }
        // The depth column is in the CTE so the walk stops at
        // MAX_DEPTH, which means UNION dedupes on (id, depth) — a
        // cycle revisits ids at new depths. The outer DISTINCT id
        // collapses those repeat visits back to one row per unit.
        let max_depth = Self::MAX_DEPTH;
        let rows = if only_active {
            db::query!(
                "WITH RECURSIVE unit_tree AS (
                    SELECT id, 1 AS depth FROM units WHERE id IN ({...ids})
                    UNION
                    SELECT u.id, ut.depth + 1 FROM units u
                    INNER JOIN unit_tree ut ON u.parent_id = ut.id
                    WHERE u.is_active = true AND ut.depth < {max_depth}
                )
                SELECT DISTINCT id FROM unit_tree"
            )
            .select()
            .await?
        } else {
            db::query!(
                "WITH RECURSIVE unit_tree AS (
                    SELECT id, 1 AS depth FROM units WHERE id IN ({...ids})
                    UNION
                    SELECT u.id, ut.depth + 1 FROM units u
                    INNER JOIN unit_tree ut ON u.parent_id = ut.id
                    WHERE ut.depth < {max_depth}
                )
                SELECT DISTINCT id FROM unit_tree"
            )
            .select()
            .await?
        };

        let mut out = Vec::with_capacity(rows.len());
        for row in rows {
            let id: i64 = row.try_get("id")?;
            out.push(id);
        }
        Ok(out)
    }

    /// All units as a depth-first tree order — roots first (by name),
    /// each unit followed by its children (by name) — with the depth
    /// and the full path from the root, for the tree picker select
    /// (units plan, decision 10). A unit whose parent is missing or
    /// part of a `parent_id` cycle is listed as a root, so a broken
    /// link can never hide a unit from the form.
    pub async fn tree_options() -> laravel::Result<Vec<UnitTreeOption>> {
        let units = Unit::query().order_by(Unit::name.asc()).get().await?;
        Ok(Self::build_tree_options(&units))
    }

    /// The same tree, restricted to the given ids — the pickers in
    /// the unit and personnel forms only offer units inside the
    /// caller's accessible set, like h-dashboard (its personnel
    /// picker queries `whereIn('id', $accessibleIds)` and its unit
    /// picker filters through the same set). A unit whose parent is
    /// outside the set is listed as a root, so it stays reachable
    /// instead of vanishing with its parent.
    pub async fn tree_options_in(ids: &[i64]) -> laravel::Result<Vec<UnitTreeOption>> {
        if ids.is_empty() {
            return Ok(Vec::new());
        }
        let units = Unit::query()
            .filter(Unit::id.is_in(ids.to_vec()))
            .order_by(Unit::name.asc())
            .get()
            .await?;
        Ok(Self::build_tree_options(&units))
    }

    fn build_tree_options(units: &[Unit]) -> Vec<UnitTreeOption> {
        // Children grouped by parent, in name order (the query above
        // already sorts by name, so insertion order is the order).
        let mut children: std::collections::HashMap<Option<i64>, Vec<&Unit>> = std::collections::HashMap::new();
        for unit in units {
            children.entry(unit.parent_id).or_default().push(unit);
        }

        let mut out = Vec::with_capacity(units.len());
        let mut visited = std::collections::HashSet::new();
        // Roots: units with no parent, plus orphans whose parent id
        // points nowhere — they never appear under any parent, so
        // they are listed as roots instead of being hidden. Sorted
        // by name, pushed in reverse so the first pops first.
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
        let mut stack: Vec<(&Unit, i64, String)> = roots
            .into_iter()
            .rev()
            .map(|unit| (unit, 0, unit.name.clone()))
            .collect();
        // Depth-first walk, children pushed in reverse so the first
        // child pops first.
        while let Some((unit, depth, path)) = stack.pop() {
            if !visited.insert(unit.id) {
                continue;
            }
            out.push(UnitTreeOption {
                id: unit.id,
                name: unit.name.clone(),
                depth,
                path: path.clone(),
            });
            if let Some(kids) = children.remove(&Some(unit.id)) {
                for kid in kids.into_iter().rev() {
                    stack.push((kid, depth + 1, format!("{path} / {}", kid.name)));
                }
            }
        }
        // Anything left was unreachable — a `parent_id` cycle with no
        // root — list it as a root rather than dropping it.
        for unit in units {
            if !visited.contains(&unit.id) {
                out.push(UnitTreeOption {
                    id: unit.id,
                    name: unit.name.clone(),
                    depth: 0,
                    path: unit.name.clone(),
                });
            }
        }
        out
    }
}

/// Authorization for the units section, backed by Spatie permissions.
///
/// h-dashboard gates the whole `/units*` group on
/// `role_or_permission:organization` and has no `manage_units`
/// permission — the same grant gates reading and writing here. Only
/// the ticket-receiving toggle has its own gate,
/// `manage_unit_tickets` (PHP comment #1679). Fail-closed, like
/// `PersonPolicy`: no permission, no access. The organizational
/// scope is enforced in the handlers (`crate::support::access`,
/// step 8): the list shows only the caller's accessible units, and
/// the form refuses a unit or a parent outside that set with 403.
pub struct UnitPolicy;

#[policy]
impl UnitPolicy {
    /// Read units (list / chart): `organization`.
    pub async fn view_units(user: &User) -> laravel::Result<bool> {
        authorization::has_permission(user, "organization").await
    }

    /// Write units (create / edit / delete): `organization`.
    pub async fn manage_units(user: &User) -> laravel::Result<bool> {
        authorization::has_permission(user, "organization").await
    }

    /// Toggle whether a unit can receive tickets: `manage_unit_tickets`.
    pub async fn manage_unit_tickets(user: &User) -> laravel::Result<bool> {
        authorization::has_permission(user, "manage_unit_tickets").await
    }
}

/// One row of the unit tree picker: the id, the name, the depth in
/// the hierarchy (0 for roots) and the full path from the root, so
/// the select can indent by depth and show where the unit sits.
#[derive(Serialize)]
pub struct UnitTreeOption {
    pub id: i64,
    pub name: String,
    pub depth: i64,
    pub path: String,
}

#[factory(Unit)]
pub struct UnitFactory;

impl UnitFactory {
    fn definition(fake: &mut Faker) -> impl IntoCreate<Unit> {
        create!(Unit {
            name: fake.word(),
            unit_type: UnitType::factory(),
        })
    }
}
