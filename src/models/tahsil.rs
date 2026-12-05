use laravel::model::{Faker, IntoCreate, create, factory, model};
use laravel::time::Timestamp;

/// Education level (تحصیلات), a reference value for `persons.t_id`.
/// Mirrors h-dashboard's `Tahsil` (`tahsils`): only `id` + `name`.
/// Seeded by `database/seeders/personnel.rs` from h-dashboard's
/// `TahsilSeeder`; the values are a fixed vocabulary, never user input.
#[model(table = "tahsils")]
pub struct Tahsil {
    pub id: i64,
    pub name: String,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

/// The factory only exists so `PersonFactory` can give each test person
/// its own education level; real rows come from the personnel seeder.
#[factory(Tahsil)]
pub struct TahsilFactory;

impl TahsilFactory {
    fn definition(fake: &mut Faker) -> impl IntoCreate<Tahsil> {
        create!(Tahsil { name: fake.word() })
    }
}
