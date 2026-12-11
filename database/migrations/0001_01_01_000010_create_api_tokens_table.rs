use laravel::db::AnyTransaction;

// API-first phase, task 2 of 12: the `api_tokens` table — the data
// layer for the hand-built bearer-token system (Laravel Rust 0.1.4
// has no Sanctum: no token table, issuing, or abilities middleware).
// Issuing/resolving and the guard come in task 3, the ability +
// permission middleware in task 4, login/logout/me in task 5 — this
// migration only creates the table, no endpoint or issuing logic.
//
// Only the SHA-256 hash of the opaque token is stored
// (`token_hash`, unique, 64 hex chars); there is deliberately no
// plaintext token column. `abilities` is a jsonb list of strings
// (v1 issues read abilities only, task 4). `family_id` groups a
// token with its refresh rotations so reuse can revoke the whole
// family (task 6). The lifecycle columns are created now so later
// tasks need no extra migration: `expires_at` is required (every
// token expires, 24h by plan), while `last_used_at`, `rotated_at`
// and `revoked_at` start NULL. Deleting a user cascades to their
// tokens. Forward-only, like every migration here — the framework
// has no `down`/rollback; `migrate:fresh` is the local reset.
pub async fn migrate(tx: &mut AnyTransaction<'_>) -> laravel::Result<()> {
    tx.schema()
        .create("api_tokens", |table| {
            table.id();
            table
                .foreign_id("user_id")
                .references("users")
                .name("at_user_fk")
                .cascade_on_delete();
            table.string("name");
            table.string("token_hash").length(64).unique();
            table.jsonb("abilities");
            table.uuid("family_id");
            table.timestamp("expires_at");
            table.timestamp("last_used_at").nullable();
            table.timestamp("rotated_at").nullable();
            table.timestamp("revoked_at").nullable();
            table.timestamps();

            table.index(["user_id"]);
            table.index(["family_id"]);
        })
        .await
}
