use laravel::db::Transaction;

// Records + Audit, task 10 of 12: `records.updated_by_user_id`,
// the last-editor column the record DTO has carried since
// task 9 (records-and-data-ownership v1.1 section 2 requires a
// last editor beside the last-edit time; the task-8 schema had
// no edit operation yet, so the DTO answered null and the gap
// was recorded instead of inventing the column early).
//
// Nullable: null until the first effective mutation, and SET
// NULL like `assignee_user_id` / `archived_by` — the record
// survives the account, only the attribution is lost. The
// write operations of this task (PATCH/archive/restore/
// transfer-ownership/assign) set it to the actor on every
// effective mutation, paired with `updated_at`; a no-op or a
// refusal never touches it. Forward-only, like every migration
// here; existing rows stay null (no backfill — who edited a
// pre-task-10 record is not knowable, and creation is already
// recorded by `creator_user_id`).
pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    tx.schema()
        .alter("records", |table| {
            table
                .foreign_id("updated_by_user_id")
                .nullable()
                .references("users")
                .name("records_updated_by_fk")
                .null_on_delete()
                .cascade_on_update();

            table.index(["updated_by_user_id"]);
        })
        .await
}
