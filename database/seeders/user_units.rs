//! The `user_units` pivot, derived from `persons.u_id` — mapped 1:1
//! from h-dashboard's `UserUnitSeeder.php` (fork
//! hiroshi-nakasaki/h-dashboard, branch beta).
//!
//! Re-running is safe: each `(user_id, unit_id)` pair is found by
//! `update_or_insert` (the unique index is the backstop), and
//! `set_primary_unit` is idempotent, so a second run changes nothing
//! unless a person's unit changed — then the new unit becomes the
//! primary and the old row stays as a plain `staff` membership.
//!
//! Run it with `laravel db:seed user_units`. The default `database`
//! seeder calls it after the test user is created, so a fresh dev
//! database has the test user's primary unit set, like PHP.

use laravel::db::seeder;
use laravel::db::{self, values};

use crate::models::User;

/// Seed `user_units` from `persons.u_id`: every user whose person
/// has a unit gets a `staff` row for that unit, then the unit is
/// promoted to the user's primary — never written as `is_primary =>
/// true` in the upsert itself, because the user may already have a
/// primary on another unit and the partial unique index
/// `user_units_one_primary_per_user` rejects a second one. The
/// promotion goes through the single sanctioned write path,
/// `User::set_primary_unit`.
#[seeder]
pub async fn user_units() -> laravel::Result<()> {
    let rows = db::query!(
        "SELECT users.id AS user_id, persons.u_id AS unit_id \
         FROM users \
         INNER JOIN persons ON users.n_code = persons.n_code \
         WHERE persons.u_id IS NOT NULL"
    )
    .select()
    .await?;

    for row in rows {
        let user_id: i64 = row.try_get("user_id")?;
        let unit_id: i64 = row.try_get("unit_id")?;
        db::table("user_units")
            .update_or_insert(
                values! { user_id: user_id, unit_id: unit_id },
                values! { role: "staff", is_primary: false, created_at: laravel::now(), updated_at: laravel::now() },
            )
            .await?;

        let user = User::query().find_or_fail(user_id).await?;
        user.set_primary_unit(unit_id).await?;
    }

    Ok(())
}
