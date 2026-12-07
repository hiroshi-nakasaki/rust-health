use laravel::model::{BelongsTo, Faker, HasMany, IntoCreate, create, factory, model};
use laravel::time::Timestamp;

/// Administrative region (منطقه) — a province (`province`) or a
/// county (`county`) under it. Mirrors h-dashboard's `Region`
/// (`regions`): `id`, `name`, self-referencing `parent_id`,
/// `type`, `boundary_id`, timestamps. `boundary_id` has no FK in this
/// phase — `boundaries` comes with GIS — so it stays a plain nullable
/// column. Seeded by the units seeder (step 2) from h-dashboard's
/// `RegionSeeder`: 1 province (زنجان) + 8 counties.
#[model(table = "regions")]
pub struct Region {
    pub id: i64,
    pub name: String,
    pub parent_id: Option<i64>,
    /// `province` or `county`. Named `region_type` in Rust because
    /// `type` is a keyword; the column stays `type` via `#[column]`.
    #[column("type")]
    pub region_type: String,
    pub boundary_id: Option<i64>,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,

    /// The parent region (`regions.parent_id` → `regions.id`).
    #[belongs_to(foreign_key = "parent_id")]
    pub parent: BelongsTo<Option<Region>>,
    /// Child regions (`regions.parent_id` → this region).
    #[has_many(foreign_key = "parent_id")]
    pub children: HasMany<Region>,
}

#[factory(Region)]
pub struct RegionFactory;

impl RegionFactory {
    fn definition(fake: &mut Faker) -> impl IntoCreate<Region> {
        create!(Region {
            name: fake.word(),
            region_type: "county".to_string(),
        })
    }
}
