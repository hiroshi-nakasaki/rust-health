use laravel::model::model;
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
