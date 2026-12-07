use laravel::db;
use laravel::model::{BelongsTo, Faker, HasMany, IntoCreate, create, factory, model};
use laravel::time::Timestamp;

use crate::models::{Region, UnitType};

/// Organizational unit (واحد). Mirrors h-dashboard's `Unit`
/// (`units`): `id`, nullable `region_id` / `parent_id` /
/// `unit_type_id`, `name`, nullable `lat` / `lng` / `description`,
/// `is_active` (default `true`), `can_receive_tickets` (default
/// `false`), timestamps. No soft deletes — deleting a unit is a hard
/// delete, and the impact service (step 9) guards dangerous ones.
/// No `boundary_id` column and no `geom` in this phase — those come
/// with GIS, as the plan decides. The `persons` HasMany on `u_id`
/// also waits for step 3: the framework resolves relationship keys
/// as typed columns, so the relation cannot compile until the `u_id`
/// column exists on `persons`.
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
