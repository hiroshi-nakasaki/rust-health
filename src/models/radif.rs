use laravel::model::{Faker, IntoCreate, create, factory, model};
use laravel::time::Timestamp;

/// Organizational row (ردیف سازمانی), a reference value for `persons.r_id`.
/// Mirrors h-dashboard's `Radif` (`radifs`): only `id` + `name`.
/// Seeded by `database/seeders/personnel.rs` from h-dashboard's
/// `RadifSeeder`; the values are a fixed vocabulary, never user input.
#[model(table = "radifs")]
pub struct Radif {
    pub id: i64,
    pub name: String,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

/// The factory only exists so `PersonFactory` can give each test person
/// its own organizational row; real rows come from the personnel seeder.
#[factory(Radif)]
pub struct RadifFactory;

impl RadifFactory {
    fn definition(fake: &mut Faker) -> impl IntoCreate<Radif> {
        create!(Radif { name: fake.word() })
    }
}
