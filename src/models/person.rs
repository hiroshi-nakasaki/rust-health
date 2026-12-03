use laravel::model::{Faker, IntoCreate, create, factory, model};
use laravel::time::Timestamp;

use crate::support::national_code;

/// The table is `persons`, as in h-dashboard — the default plural of
/// `Person` would be `people`, which does not exist.
#[model(table = "persons")]
pub struct Person {
    pub id: i64,
    pub n_code: String,
    pub f_name: String,
    pub l_name: String,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

impl Person {
    /// Display name, exactly as h-dashboard builds it: first + last name.
    pub fn full_name(&self) -> String {
        format!("{} {}", self.f_name, self.l_name)
    }
}

#[factory(Person)]
pub struct PersonFactory;

impl PersonFactory {
    fn definition(fake: &mut Faker) -> impl IntoCreate<Person> {
        create!(Person {
            // A factory national code must pass the check-digit rule, so
            // the check digit is computed from nine random digits.
            n_code: national_code::with_check_digit(
                fake.number(100_000_000..1_000_000_000) as u32
            ),
            f_name: fake.first_name(),
            l_name: fake.last_name(),
        })
    }
}
