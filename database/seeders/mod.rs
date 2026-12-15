use laravel::db::seeder;
use laravel::model::create;

use crate::models::{Person, User};

mod permissions;
mod personnel;
mod tickets;
mod units;
mod user_units;

pub use permissions::{PERMISSIONS, ROLES, permissions};
pub use personnel::{ESTEKHDAMS, RADIFS, SAMPLE_PERSONS, SEMATS, SamplePerson, TAHSILS, personnel, sample_persons};
pub use tickets::{SAMPLE_TICKETS, SampleTicket, sample_tickets};
pub use units::{
    REGIONS, RegionSeed, UNIT_TYPE_RELATIONSHIPS, UNIT_TYPES, UNITS, UnitSeed, regions, unit_type_relationships,
    unit_types, units,
};
pub use user_units::user_units;

#[seeder(default, without_events)]
pub async fn database() -> laravel::Result<()> {
    // Roles/permissions first, like PHP's DatabaseSeeder: the test user
    // itself gets no role (fail-closed); roles are assigned by an admin.
    permissions().await?;

    // Reference data first, like PHP's DatabaseSeeder: the personnel
    // reference tables seed before any person row is created.
    personnel().await?;

    // The units section seeds in PHP's DatabaseSeeder order (regions,
    // types, relationships, units) before any person row, so a person
    // can point at a unit once `persons.u_id` exists (step 3).
    units().await?;

    // A user cannot exist without its person row (`users.n_code` is a
    // foreign key to `persons.n_code`), so seed the person first.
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
    .await?;

    // The pivot from `persons.u_id`, like PHP's `DatabaseSeeder`
    // order (`UserUnitSeeder` runs after the persons and users):
    // the test user above gets a `staff` row for the factory person's
    // unit, promoted to their primary unit.
    user_units().await?;

    Ok(())
}
