use laravel::config::app::Environment;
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

/// Whether sample/demo seeding may run in `env`: everywhere except
/// production. `APP_ENV` defaults to production in the framework
/// config, so an unset or misspelled-to-`production` environment
/// fails closed; only an explicit non-production name (`local`,
/// `testing`, `staging`, …) allows sample data.
pub fn sample_seeding_allowed(env: &Environment) -> bool {
    // `Environment` parsing is case-sensitive, so `APP_ENV=Production`
    // lands in `Other` — treat any case spelling of the name as
    // production too, never as an allow.
    !env.is_production() && !env.as_str().eq_ignore_ascii_case("production")
}

/// Fail-closed guard for the sample/demo seeders (upstream sync
/// task 6 of 6, h-dashboard #2353): call it first, before any row
/// is created, so a refused run creates nothing. Reference
/// seeders (`permissions`, `personnel`, `units`, …) never call
/// it and stay runnable in production, where they belong. The
/// shared contracts (unchanged since 2026-12-14) are silent on
/// seeder environment guards — a recorded gap, no silent
/// divergence.
pub fn ensure_sample_seeding_allowed(seeder: &str) -> laravel::Result<()> {
    if sample_seeding_allowed(&laravel::config().app.env) {
        Ok(())
    } else {
        Err(laravel::Error::msg(format!(
            "seeder `{seeder}` seeds sample/demo data and refuses to run in production (APP_ENV=production)"
        )))
    }
}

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

#[cfg(test)]
mod sample_seeder_guard_tests {
    use super::sample_seeding_allowed;
    use laravel::config::app::Environment;

    #[test]
    fn sample_seeding_is_refused_only_in_production() {
        assert!(!sample_seeding_allowed(&Environment::Production));
        assert!(
            !sample_seeding_allowed(&Environment::Other("Production".to_string())),
            "a capitalised APP_ENV=Production is still production"
        );
        assert!(
            !sample_seeding_allowed(&Environment::default()),
            "the framework default environment is production, so an unset APP_ENV fails closed"
        );
        for env in [
            Environment::Local,
            Environment::Testing,
            Environment::Staging,
            Environment::Other("preview".to_string()),
        ] {
            assert!(sample_seeding_allowed(&env), "{env} may seed sample data");
        }
    }
}
