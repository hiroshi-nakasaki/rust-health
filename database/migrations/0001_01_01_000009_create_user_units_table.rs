use laravel::db::{AnyTransaction, Driver};

// Units section, step 7 of 11: the `user_units` pivot — which units
// a user belongs to, and which one is their primary unit.
//
// Mirrors h-dashboard migrations
// `2026_06_29_000001_create_user_units_table.php` (fork
// hiroshi-nakasaki/h-dashboard, branch beta) and
// `2026_11_25_000002_add_primary_unique_index_to_user_units.php`:
// `id`, `user_id`, `unit_id` (indexed), `role` enum
// (`responsible | staff`, default `staff`), `is_primary` boolean
// (default `false`), timestamps, `unique(user_id, unit_id)`, both
// FKs `cascade` on delete, plus the partial unique index
// `user_units_one_primary_per_user` — at most one primary unit per
// user. The partial index is raw SQL because the schema builder has
// no partial-index API (see the framework's migrations guide); on
// MySQL/MariaDB, which have no partial indexes, it falls back to a
// plain index and the `setPrimaryUnit` write path still keeps the
// invariant. Forward-only: the earlier migrations are untouched.
pub async fn migrate(tx: &mut AnyTransaction<'_>) -> laravel::Result<()> {
    tx.schema()
        .create("user_units", |table| {
            table.id();
            table
                .foreign_id("user_id")
                .references("users")
                .name("uu_user_fk")
                .cascade_on_delete();
            table
                .foreign_id("unit_id")
                .references("units")
                .name("uu_unit_fk")
                .cascade_on_delete();
            table.enumeration("role", ["responsible", "staff"]).default("staff");
            table.boolean("is_primary").default(false);
            table.timestamps();

            table.index(["unit_id"]);
            table.unique(["user_id", "unit_id"]);
        })
        .await?;

    let sql = match tx.driver() {
        Driver::Postgres | Driver::Sqlite => {
            "CREATE UNIQUE INDEX user_units_one_primary_per_user \
             ON user_units (user_id) WHERE is_primary = true"
        }
        Driver::MySql | Driver::MariaDb => {
            "CREATE INDEX user_units_one_primary_per_user ON user_units (user_id)"
        }
    };
    tx.query(sql).statement().await?;

    Ok(())
}
