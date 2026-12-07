use laravel::db::AnyTransaction;

// Units section, step 1 of 11: the four unit tables — `unit_types`,
// `unit_type_relationships`, `regions`, and `units` — mirroring
// h-dashboard migrations 2025_03_20_000007..000011 (fork
// hiroshi-nakasaki/h-dashboard, branch beta).
//
// Deferred to the GIS phase, as the plan decides: `boundaries`, the
// `geom` column, `units.boundary_id`, and the PostGIS scopes.
// `regions.boundary_id` stays a plain nullable column with no FK
// until then. The `units.parent_id` index and the composite
// (`is_active`, `parent_id`) index come from h-dashboard's 2026_07_29
// migrations and are included here so the recursive-CTE descendant
// queries use them from the start.
pub async fn migrate(tx: &mut AnyTransaction<'_>) -> laravel::Result<()> {
    tx.schema()
        .create("unit_types", |table| {
            table.id();
            table.string("name").unique();
            table.string("description").nullable();
            table.timestamps();
        })
        .await?;

    tx.schema()
        .create("unit_type_relationships", |table| {
            table.id();
            table
                .foreign_id("child_unit_type_id")
                .references("unit_types")
                .name("utr_child_fk")
                .cascade_on_delete();
            table
                .foreign_id("allowed_parent_unit_type_id")
                .references("unit_types")
                .name("utr_parent_fk")
                .cascade_on_delete();
            table.timestamps();
        })
        .await?;

    tx.schema()
        .create("regions", |table| {
            table.id();
            table.string("name");
            table
                .foreign_id("parent_id")
                .nullable()
                .references("regions")
                .name("regions_parent_fk")
                .restrict_on_delete()
                .cascade_on_update();
            table.string("type");
            // No FK in this phase: `boundaries` comes with GIS.
            table.big_integer("boundary_id").nullable();
            table.timestamps();
        })
        .await?;

    tx.schema()
        .create("units", |table| {
            table.id();
            table
                .foreign_id("region_id")
                .nullable()
                .references("regions")
                .name("units_region_fk")
                .restrict_on_delete()
                .cascade_on_update();
            table
                .foreign_id("parent_id")
                .nullable()
                .references("units")
                .name("units_parent_fk")
                .restrict_on_delete()
                .cascade_on_update();
            table.string("name");
            table
                .foreign_id("unit_type_id")
                .nullable()
                .references("unit_types")
                .name("units_type_fk");
            table.double("lat").nullable();
            table.double("lng").nullable();
            table.text("description").nullable();
            table.boolean("is_active").default(true);
            table.boolean("can_receive_tickets").default(false);
            table.timestamps();

            table.index(["parent_id"]);
            table.index(["is_active", "parent_id"]);
        })
        .await
}
