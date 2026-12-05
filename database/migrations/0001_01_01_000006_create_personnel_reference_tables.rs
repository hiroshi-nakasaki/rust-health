use laravel::db::AnyTransaction;

// Personnel section, step 2 of 10: the four small reference tables
// h-dashboard keeps per person — tahsils (education), estekhdams
// (employment type), semats (position), radifs (organizational row) —
// plus the foreign keys from `persons` to them.
// Source: h-dashboard migrations 2025_03_20_000001..000004
// (create_*_table) and 2025_03_20_000005 (create_persons_table);
// the values are seeded by `database/seeders/personnel.rs`, copied
// from the matching h-dashboard seeders.
//
// The four columns are NULLABLE here, unlike h-dashboard where they
// are NOT NULL: the `Person` model and factory do not set them yet
// (step 3), and the existing tests and DatabaseSeeder create persons
// without them — NOT NULL now would break every person insert. Step 3
// sets the values in the model/factory; a follow-up migration then
// tightens the columns to NOT NULL like h-dashboard. The FK actions
// already match h-dashboard: restrict on delete, cascade on update.
// Indexes on the four columns match h-dashboard's
// 2026_08_06_000001_add_indexes_to_persons_foreign_keys.php.
pub async fn migrate(tx: &mut AnyTransaction<'_>) -> laravel::Result<()> {
    tx.schema()
        .create("tahsils", |table| {
            table.id();
            table.string("name");
            table.timestamps();
        })
        .await?;

    tx.schema()
        .create("estekhdams", |table| {
            table.id();
            table.string("name");
            table.timestamps();
        })
        .await?;

    tx.schema()
        .create("semats", |table| {
            table.id();
            table.string("name");
            table.timestamps();
        })
        .await?;

    tx.schema()
        .create("radifs", |table| {
            table.id();
            table.string("name");
            table.timestamps();
        })
        .await?;

    tx.schema()
        .alter("persons", |table| {
            table
                .foreign_id("t_id")
                .nullable()
                .references("tahsils")
                .name("persons_t_id_fk")
                .restrict_on_delete()
                .cascade_on_update();
            table
                .foreign_id("e_id")
                .nullable()
                .references("estekhdams")
                .name("persons_e_id_fk")
                .restrict_on_delete()
                .cascade_on_update();
            table
                .foreign_id("s_id")
                .nullable()
                .references("semats")
                .name("persons_s_id_fk")
                .restrict_on_delete()
                .cascade_on_update();
            table
                .foreign_id("r_id")
                .nullable()
                .references("radifs")
                .name("persons_r_id_fk")
                .restrict_on_delete()
                .cascade_on_update();

            table.index(["t_id"]);
            table.index(["e_id"]);
            table.index(["s_id"]);
            table.index(["r_id"]);
        })
        .await
}
