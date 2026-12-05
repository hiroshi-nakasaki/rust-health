use laravel::model::model;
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
