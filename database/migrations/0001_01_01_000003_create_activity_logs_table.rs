use laravel::db::AnyTransaction;

// Activity log for auth events (login, logout, password change),
// mirroring h-dashboard's `activity_logs` table and
// `ActivityLogService`: actor, type, subject, description, IP and
// user agent. `user_id` is nullable with ON DELETE SET NULL so the
// trail survives a deleted account, and no credentials or national
// codes are ever stored here — only the action that happened.
pub async fn migrate(tx: &mut AnyTransaction<'_>) -> laravel::Result<()> {
    tx.schema()
        .create("activity_logs", |table| {
            table.id();
            table
                .foreign_id("user_id")
                .nullable()
                .references("users")
                .null_on_delete();
            table.string("type");
            table.string("subject_type").nullable();
            table.big_integer("subject_id").nullable();
            table.text("description");
            table.jsonb("old_values").nullable();
            table.jsonb("new_values").nullable();
            table.string("ip_address").length(45).nullable();
            table.text("user_agent").nullable();
            table.timestamps();

            table.index(["user_id", "created_at"]);
        })
        .await
}
