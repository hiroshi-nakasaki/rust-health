//! Organizational scope — which units a user may see and act on.
//!
//! Mirrors h-dashboard's `AccessService::accessibleUnitIds()` (fork
//! `hiroshi-nakasaki/h-dashboard`, branch `beta`): a user's base is
//! their `user_units` memberships, and the accessible set is those
//! units plus all their descendants, via `Unit::descendant_ids`
//! (recursive CTE, depth cap 100, active-only below the anchor —
//! see `Unit::descendant_ids`).
//!
//! Deliberate differences from PHP, all recorded in the units
//! plan's step 8 output:
//!
//! - PHP also takes `session('current_unit_id')` as the base when
//!   one is set (a unit switcher). rust-health has no session-unit
//!   switching, so the base is always the memberships.
//! - PHP has no admin shortcut in `accessibleUnitIds()` — an admin
//!   sees all units only because their memberships include the root
//!   (their `user_units` rows derive from `persons.u_id`, like the
//!   seeder here). There is no `admin` bypass here either: an admin
//!   with no memberships sees nothing, exactly like PHP.
//! - PHP's personnel form requires `u_id`, so a missing unit never
//!   reaches its scope checks. rust-health keeps `u_id` nullable
//!   (units plan, decision 3), so "no unit" is a legitimate state:
//!   [`require_optional_unit_in_scope`] treats `None` as in scope
//!   instead of failing it — otherwise people seeded without a unit
//!   could never be created or edited. Only a real unit id outside
//!   the set is refused.
//!
//! An empty set means "in scope of nothing" and is never widened
//! to "all units": `is_in` on an empty list matches no rows, so
//! the list handlers fail closed for users without memberships.

use laravel::db::{self, col};

use crate::models::{Region, Unit, User};
use crate::support::authorization;

/// The advisory-lock key serializing writes that judge
/// organizational scope. Arbitrary and fixed; namespaced by value
/// so no other feature picks it. One shared key for unit web
/// writes (upstream-sync task 2 of 6) and personnel web writes
/// (task 3 of 6): a personnel scope check reads the hierarchy
/// (descendants of the actor's memberships), so it must serialize
/// with the unit writes that move, deactivate or delete units —
/// otherwise a reparent could land between the personnel scope
/// re-check and its commit and the write would land outside the
/// actor's current scope.
const UNIT_HIERARCHY_LOCK_KEY: i64 = 8_229_238_596;

/// Take the locks every scope-judging web write needs first, in
/// one fixed order, and return nothing — the caller then locks
/// the rows it touches (unit rows, the person row) and re-judges
/// scope on fresh state. Must run inside `db::transaction`;
/// every lock here is released by commit/rollback.
///
/// Order: (1) the hierarchy advisory lock, (2) the actor's
/// `users` row, (3) the actor's `user_units` rows in id order,
/// all `FOR UPDATE` where they are rows. The actor rows pin the
/// scope inputs: a membership removal waits on the locked
/// `user_units` rows instead of landing between the scope check
/// and the write (a membership *insert* only widens scope, so it
/// needs no lock), and the `users` row first matches the lock
/// order of `User::set_primary_unit` and user/role management,
/// so no deadlock cycle forms with them (they never take the
/// advisory lock).
pub async fn lock_scope_write(user: &User) -> laravel::Result<()> {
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
    Ok(())
}

/// The unit ids the user may see and act on: their `user_units`
/// memberships plus every descendant of those units. Empty when the
/// user has no memberships — never "all units".
pub async fn accessible_unit_ids(user: &User) -> laravel::Result<Vec<i64>> {
    let base: Vec<i64> = user.units().query().pluck(Unit::id).await?;
    if base.is_empty() {
        return Ok(Vec::new());
    }
    Unit::descendant_ids(&base).await
}

/// Require the unit to be in the user's accessible set, or abort
/// with 403 and the given message — the PHP message from
/// `assertUnitInScope()` / the personnel component, so the denial
/// reads the same in both apps.
pub async fn require_unit_in_scope(user: &User, unit_id: i64, message: &str) -> laravel::Result<()> {
    if !accessible_unit_ids(user).await?.contains(&unit_id) {
        laravel::abort!(403, "{message}");
    }
    Ok(())
}

/// The same check for a nullable unit id: `None` ("no unit") passes
/// — see the module docs — and `Some(id)` must be in scope.
pub async fn require_optional_unit_in_scope(user: &User, unit_id: Option<i64>, message: &str) -> laravel::Result<()> {
    if let Some(unit_id) = unit_id {
        require_unit_in_scope(user, unit_id, message).await?;
    }
    Ok(())
}

/// The region a saved unit gets (units plan, decision 12 — the
/// three-level `province_id` logic, reviewed in step 8).
///
/// h-dashboard's `determineRegionId()` keys the level off the
/// actor's own unit (`$user->person->unit`): ministry (unit 1) may
/// pick a province, a province-level actor picks a county inside
/// their province, a county-level actor's region is fixed. This
/// phase keeps the plan's simplification instead: the `province_id`
/// field only reaches the form for an `admin` (the ministry
/// equivalent), and for everyone else the region comes from the
/// actor's primary unit. The full three-level logic stays a
/// follow-up — it needs per-level form behaviour (a county list
/// for province actors, a fixed region for county actors) that the
/// shared form does not have yet.
///
/// - admin: the submitted `region_id`, falling back to the submitted
///   `province_id` — like PHP's ministry branch (`region_id ?:
///   province_id`). Either may be absent; the column is nullable.
/// - anyone else: the primary unit's `region_id`, ignoring whatever
///   the form submitted — the same "server ignores the payload"
///   rule as the ticket flag (PHP comment #1679). `None` when the
///   actor has no primary unit; such an actor cannot pass the scope
///   checks on the same request anyway.
pub async fn determine_region_id(
    user: &User,
    region_id: Option<i64>,
    province_id: Option<i64>,
) -> laravel::Result<Option<i64>> {
    if authorization::has_role(user, "admin").await? {
        return Ok(region_id.or(province_id));
    }
    Ok(user.primary_unit().await?.and_then(|unit| unit.region_id))
}

/// The province to prefill in the edit form for a stored region —
/// h-dashboard's `editUnit()`: the region itself when it is a
/// province, its parent when it is a county, `None` when the unit
/// has no region (or the region is gone).
pub async fn province_id_for_region(region_id: Option<i64>) -> laravel::Result<Option<i64>> {
    let Some(region_id) = region_id else {
        return Ok(None);
    };
    let Some(region) = Region::query().find(region_id).await? else {
        return Ok(None);
    };
    if region.region_type == "province" {
        Ok(Some(region.id))
    } else {
        Ok(region.parent_id)
    }
}
