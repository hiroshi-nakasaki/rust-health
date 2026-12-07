use laravel::model::{BelongsTo, BelongsToMany, Faker, IntoCreate, create, factory, model};
use laravel::time::Timestamp;

/// Organizational unit type (نوع واحد), e.g. وزارت بهداشت، دانشگاه
/// علوم پزشکی، شبکه بهداشت. Mirrors h-dashboard's `UnitType`
/// (`unit_types`): `id`, `name` (unique), `description`, timestamps.
/// Seeded by the units seeder (step 2) from h-dashboard's
/// `UnitTypeSeeder` — 23 types, a fixed vocabulary, never user input.
#[model(table = "unit_types")]
pub struct UnitType {
    pub id: i64,
    pub name: String,
    pub description: Option<String>,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,

    /// The parent types this type may sit under, via
    /// `unit_type_relationships` — the allowed-parent matrix enforced
    /// by validation (step 6). Mirrors h-dashboard's
    /// `UnitType::allowedParentTypes()`.
    #[belongs_to_many(
        table = "unit_type_relationships",
        foreign_join_key = "child_unit_type_id",
        related_join_key = "allowed_parent_unit_type_id"
    )]
    pub allowed_parent_types: BelongsToMany<UnitType>,
}

impl UnitType {
    /// The ministry type (وزارت بهداشت) — the only type that needs no
    /// parent, and the only one whose units may sit at the root.
    /// Mirrors h-dashboard's `UnitType::ROOT_ID`. (The plan's task-1
    /// text puts this constant on `Unit`; in PHP it lives here, on the
    /// type, because the root rule keys off `unit_type_id`.)
    pub const ROOT_ID: i64 = 1;
}

#[factory(UnitType)]
pub struct UnitTypeFactory;

impl UnitTypeFactory {
    fn definition(fake: &mut Faker) -> impl IntoCreate<UnitType> {
        // `name` is unique, so the factory value must not repeat.
        create!(UnitType {
            name: format!("{}-{}", fake.word(), fake.number(1..1_000_000)),
        })
    }
}

/// One allowed parent edge of the type matrix: a unit of
/// `child_unit_type_id` may have a parent of
/// `allowed_parent_unit_type_id`. Mirrors h-dashboard's
/// `UnitTypeRelationship` (`unit_type_relationships`), including the
/// two self-edges `[22, 22]` (ستادی under ستادی) and `[17, 17]`
/// (فوریت under فوریت) from `UnitTypeRelationshipSeeder`.
#[model(table = "unit_type_relationships")]
pub struct UnitTypeRelationship {
    pub id: i64,
    pub child_unit_type_id: i64,
    pub allowed_parent_unit_type_id: i64,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,

    #[belongs_to(foreign_key = "child_unit_type_id")]
    pub child_unit_type: BelongsTo<UnitType>,
    #[belongs_to(foreign_key = "allowed_parent_unit_type_id")]
    pub allowed_parent_unit_type: BelongsTo<UnitType>,
}

#[factory(UnitTypeRelationship)]
pub struct UnitTypeRelationshipFactory;

impl UnitTypeRelationshipFactory {
    fn definition(_fake: &mut Faker) -> impl IntoCreate<UnitTypeRelationship> {
        create!(UnitTypeRelationship {
            child_unit_type: UnitType::factory(),
            allowed_parent_unit_type: UnitType::factory(),
        })
    }
}
