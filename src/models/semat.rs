use laravel::model::{Faker, IntoCreate, create, factory, model};
use laravel::time::Timestamp;

/// Position (سمت), a reference value for `persons.s_id`.
/// Mirrors h-dashboard's `Semat` (`semats`): only `id` + `name`.
/// Seeded by `database/seeders/personnel.rs` from h-dashboard's
/// `SematSeeder`; the values are a fixed vocabulary, never user input.
#[model(table = "semats")]
pub struct Semat {
    pub id: i64,
    pub name: String,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

/// The factory only exists so `PersonFactory` can give each test person
/// its own position; real rows come from the personnel seeder.
#[factory(Semat)]
pub struct SematFactory;

impl SematFactory {
    fn definition(fake: &mut Faker) -> impl IntoCreate<Semat> {
        create!(Semat { name: fake.word() })
    }
}
