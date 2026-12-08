use laravel::db::AnyTransaction;

// Units section, step 3 of 11: link persons to their unit.
//
// h-dashboard reached this shape in two later migrations: first the
// FK constraint (`2026_09_03_000001`, `ON DELETE SET NULL`,
// `ON UPDATE CASCADE`), then nullable (`2026_09_03_002219`). Here it
// is built that way from the start — nullable `u_id` with the FK —
// so no backfill or second migration is needed (units plan,
// decision 2). Forward-only: the earlier migrations are untouched.
pub async fn migrate(tx: &mut AnyTransaction<'_>) -> laravel::Result<()> {
    tx.schema()
        .alter("persons", |table| {
            table
                .foreign_id("u_id")
                .nullable()
                .references("units")
                .name("persons_u_id_fk")
                .null_on_delete()
                .cascade_on_update();

            table.index(["u_id"]);
        })
        .await
}
