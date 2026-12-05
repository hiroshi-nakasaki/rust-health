use laravel::model::model;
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
