use laravel::model::{Faker, IntoCreate, create, factory, model};
use laravel::time::Timestamp;

/// Employment type (استخدام), a reference value for `persons.e_id`.
/// Mirrors h-dashboard's `Estekhdam` (`estekhdams`): only `id` + `name`.
/// Seeded by `database/seeders/personnel.rs` from h-dashboard's
/// `EstekhdamSeeder`; the values are a fixed vocabulary, never user input.
#[model(table = "estekhdams")]
pub struct Estekhdam {
    pub id: i64,
    pub name: String,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

/// The factory only exists so `PersonFactory` can give each test person
/// its own employment type; real rows come from the personnel seeder.
#[factory(Estekhdam)]
pub struct EstekhdamFactory;

impl EstekhdamFactory {
    fn definition(fake: &mut Faker) -> impl IntoCreate<Estekhdam> {
        create!(Estekhdam { name: fake.word() })
    }
}
