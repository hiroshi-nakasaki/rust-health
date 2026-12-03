use laravel::db::AnyTransaction;

// Authentication tables for rust-health.
//
// This migration is still unshipped: the repository was created on
// 2026-12-03 and no environment has run migrations against a real
// database yet, so the skeleton's placeholder users table (name/email)
// is replaced here in place instead of a new forward migration.
// `persons` is created first because `users.n_code` references it.
pub async fn migrate(tx: &mut AnyTransaction<'_>) -> laravel::Result<()> {
    tx.schema()
        .create("persons", |table| {
            table.id();
            table.string("n_code").length(10).unique();
            table.string("f_name");
            table.string("l_name");
            table.timestamps();
        })
        .await?;

    tx.schema()
        .create("users", |table| {
            table.id();
            table.string("n_code").length(10).unique();
            table.string("password");
            table.jsonb("settings").nullable();
            table.remember_token();
            table.soft_deletes();
            table.timestamps();

            // Same rule as h-dashboard (`users_n_code_fk`): a user cannot
            // exist without its person row, and a national-code change
            // propagates to users.
            table
                .foreign(["n_code"])
                .references("persons", ["n_code"])
                .name("users_n_code_fk")
                .restrict_on_delete()
                .cascade_on_update();
        })
        .await?;

    tx.schema()
        .create("sessions", |table| {
            table.string("id").primary();
            table.big_integer("user_id").nullable().index();
            table.string("ip_address").length(45).nullable();
            table.text("user_agent").nullable();
            table.long_text("payload");
            table.timestamp("last_activity").index();
        })
        .await
}
