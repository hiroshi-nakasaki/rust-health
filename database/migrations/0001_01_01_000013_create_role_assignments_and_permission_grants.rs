use laravel::db::{AnyTransaction, Driver};

// User/role management, task 7 of 12: the event-sourced
// assignment/grant records behind `POST
// /users/{user_id}/role-assignments`, `POST
// /role-assignments/{assignment_id}/end`, the permission-grant
// pair and the assignment history list (contracts,
// access-control v1.0 sections 4 and 8).
//
// The Spatie pivots (`model_has_roles` / `model_has_permissions`)
// stay the authorization source of truth — every guard reads
// them fresh — and these tables are the grant history beside
// them: who granted, why, when, and who ended it when. The
// service (`crate::support::user_role_management`) writes both
// sides in the same transaction, so an active record here and
// a pivot row always agree for changes made through the
// service. `role_id` / `permission_id` deliberately carry no
// foreign key and the name/label are snapshotted: deleting a
// role or permission ends its assignments/grants but must not
// erase the history (the DTO still names what was held), and a
// rename updates the snapshots in the same transaction.
// `user_id` cascades with the account like the pivots do;
// `granted_by_user_id` / `ended_by_user_id` are plain ids (the
// grantor may later be deleted; the record stays).
//
// Existing pivot rows are backfilled as active records with no
// grantor and no reason — they were granted before this history
// existed, and inventing a grantor would falsify the trail.
// The partial unique indexes keep at most one active record per
// (user, role) / (user, permission) on Postgres/SQLite; MySQL
// falls back to a plain index and the service's locked checks
// keep the invariant, like `user_units` (migration 000009).
// Forward-only, like every migration here.
pub async fn migrate(tx: &mut AnyTransaction<'_>) -> laravel::Result<()> {
    tx.schema()
        .create("role_assignments", |table| {
            table.id();
            table
                .foreign_id("user_id")
                .references("users")
                .name("ra_user_fk")
                .cascade_on_delete();
            table.big_integer("role_id");
            table.string("role_name");
            table.string("role_label").nullable();
            table.big_integer("granted_by_user_id").nullable();
            table.string("reason").length(500).nullable();
            table.timestamp("ended_at").nullable();
            table.big_integer("ended_by_user_id").nullable();
            table.timestamps();

            table.index(["user_id"]);
            table.index(["role_id"]);
        })
        .await?;

    tx.schema()
        .create("permission_grants", |table| {
            table.id();
            table
                .foreign_id("user_id")
                .references("users")
                .name("pg_user_fk")
                .cascade_on_delete();
            table.big_integer("permission_id");
            table.string("permission_name");
            table.string("permission_label").nullable();
            table.big_integer("granted_by_user_id").nullable();
            table.string("reason").length(500).nullable();
            table.timestamp("ended_at").nullable();
            table.big_integer("ended_by_user_id").nullable();
            table.timestamps();

            table.index(["user_id"]);
            table.index(["permission_id"]);
        })
        .await?;

    let indexes = match tx.driver() {
        Driver::Postgres | Driver::Sqlite => [
            "CREATE UNIQUE INDEX role_assignments_one_active \
             ON role_assignments (user_id, role_id) WHERE ended_at IS NULL",
            "CREATE UNIQUE INDEX permission_grants_one_active \
             ON permission_grants (user_id, permission_id) WHERE ended_at IS NULL",
        ],
        Driver::MySql | Driver::MariaDb => [
            "CREATE INDEX role_assignments_one_active ON role_assignments (user_id, role_id)",
            "CREATE INDEX permission_grants_one_active ON permission_grants (user_id, permission_id)",
        ],
    };
    for sql in indexes {
        tx.query(sql).statement().await?;
    }

    // Backfill: every current pivot row becomes one active
    // record. `model_type` is the Spatie morph of `User`
    // (`support::authorization::USER_MORPH`); guard `web` only,
    // like every other read of those tables.
    tx.query(
        "INSERT INTO role_assignments \
         (user_id, role_id, role_name, role_label, granted_by_user_id, reason, \
          ended_at, ended_by_user_id, created_at, updated_at) \
         SELECT m.model_id, r.id, r.name, r.label, NULL, NULL, NULL, NULL, \
                CURRENT_TIMESTAMP, CURRENT_TIMESTAMP \
         FROM model_has_roles m JOIN roles r ON r.id = m.role_id \
         WHERE m.model_type = 'App\\Models\\User' AND r.guard_name = 'web'",
    )
    .statement()
    .await?;
    tx.query(
        "INSERT INTO permission_grants \
         (user_id, permission_id, permission_name, permission_label, granted_by_user_id, \
          reason, ended_at, ended_by_user_id, created_at, updated_at) \
         SELECT m.model_id, p.id, p.name, p.label, NULL, NULL, NULL, NULL, \
                CURRENT_TIMESTAMP, CURRENT_TIMESTAMP \
         FROM model_has_permissions m JOIN permissions p ON p.id = m.permission_id \
         WHERE m.model_type = 'App\\Models\\User' AND p.guard_name = 'web'",
    )
    .statement()
    .await?;

    Ok(())
}
