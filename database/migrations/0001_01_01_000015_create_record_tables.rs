use laravel::db::{Transaction, col};

// Records + Audit, task 8 of 12: the Record core schema —
// `records` plus the append-only `record_ownership_history` and
// `record_assignment_history` tables (contracts:
// records-and-data-ownership v1.1 sections 2, 3, 6, 8, 12, 13;
// audit-and-event-history v1.3). Schema and models only: no
// handler, route or DTO in this task (create/list/show are
// task 9, the write operations task 10, history task 11), no
// `contracts/openapi.yaml` change and PLANNED stays exactly 9 —
// the records routes still answer 404.
//
// The six section-3 concepts stay independent columns, never one
// merged field: Owner (`owner_type` + `owner_id`), Creator
// (`creator_user_id`, a historical fact that never changes),
// Recording Unit (`recording_unit_id`), Subject Unit
// (`subject_unit_id`) and Assignee (`assignee_user_id`).
// Collaborator deliberately has no table in this phase (plan
// deferral until Workflow/Files — explicit gap, recorded in
// README/AGENTS).
//
// Recorded decisions / explicit gaps:
// - `type` CHECK accepts only `general`, the one reference type
//   of this phase; future types arrive with their own forward
//   migration widening the CHECK (explicit gap).
// - The owner is polymorphic (`user` or `unit`), so
//   `owner_type`/`owner_id` carry no foreign key; referential
//   integrity of the owner reference is validated in the
//   service layer of tasks 9/10 (explicit gap). The same holds
//   for the from/to owner pair in the ownership history.
// - `creator_user_id` is NOT NULL with ON DELETE RESTRICT:
//   accounts are soft-deleted in normal operation, and a hard
//   delete must not erase who created a record.
//   `recording_unit_id` / `subject_unit_id` are nullable FKs to
//   `units` with RESTRICT, so a unit holding records cannot be
//   hard-deleted out from under them and neither relation is
//   silently rewritten (section 6). `assignee_user_id` and
//   `archived_by` are SET NULL: the record survives the account.
// - `status` is `active` | `archived` (default `active`) and a
//   CHECK keeps it consistent with `archived_at`: archived
//   exactly when `archived_at` is set (section 8 — archiving
//   keeps the record and its history, it is not a delete).
//   `archived_by` may still be NULL on an archived record after
//   the archiving account is hard-deleted (SET NULL above).
// - `version` is a bigint starting at 1 (CHECK >= 1) for the
//   task-10 `If-Match` writes; it increments on every effective
//   mutation there, never here.
// - Both history tables are append-only at the database level:
//   BEFORE UPDATE OR DELETE triggers reject every rewrite, the
//   same pattern as `activity_logs` in migration `000014`. They
//   carry `created_at` only, no `updated_at` — a history row is
//   never updated. The initial ownership row (written at create
//   time, task 9) has a NULL from-owner and no reason; a
//   transfer (task 10) requires a reason in the service layer.
//   Assignment from/to are nullable (NULL = unassigned) with
//   RESTRICT so the historical assignee id survives; the actor
//   (`changed_by_user_id`) is NOT NULL RESTRICT on both tables.
// - Scope indexes only, as planned: recording unit, subject
//   unit, (owner_type, owner_id), creator, assignee and
//   (status, created_at) on `records`; (record_id, created_at)
//   on both histories.
//
// Forward-only, like every migration here. PostgreSQL is the
// only supported database (Cargo.toml features), so the
// triggers use plpgsql directly, like `000014`.
pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    tx.schema()
        .create("records", |table| {
            table.id();
            // Only the `general` reference type in this phase.
            table.enumeration("type", ["general"]).default("general");
            table.string("title");
            table.text("description").nullable();
            table
                .enumeration("status", ["active", "archived"])
                .default("active");
            table.big_integer("version").default(1);
            // Creator: historical and immutable, RESTRICT.
            table
                .foreign_id("creator_user_id")
                .references("users")
                .name("records_creator_fk")
                .restrict_on_delete()
                .cascade_on_update();
            // Owner: polymorphic, deliberately no FK (see above).
            table.enumeration("owner_type", ["user", "unit"]);
            table.big_integer("owner_id");
            // Recording / subject unit: independent, RESTRICT.
            table
                .foreign_id("recording_unit_id")
                .nullable()
                .references("units")
                .name("records_recording_unit_fk")
                .restrict_on_delete()
                .cascade_on_update();
            table
                .foreign_id("subject_unit_id")
                .nullable()
                .references("units")
                .name("records_subject_unit_fk")
                .restrict_on_delete()
                .cascade_on_update();
            // Assignee: SET NULL, the record survives the account.
            table
                .foreign_id("assignee_user_id")
                .nullable()
                .references("users")
                .name("records_assignee_fk")
                .null_on_delete()
                .cascade_on_update();
            table.timestamp("archived_at").nullable();
            table
                .foreign_id("archived_by")
                .nullable()
                .references("users")
                .name("records_archived_by_fk")
                .null_on_delete()
                .cascade_on_update();
            table.timestamps();

            table.index(["recording_unit_id"]);
            table.index(["subject_unit_id"]);
            table.index(["owner_type", "owner_id"]);
            table.index(["creator_user_id"]);
            table.index(["assignee_user_id"]);
            table.index(["status", "created_at"]);
            table.check("records_version_check", col("version").ge(1));
        })
        .await?;

    // Archived exactly when `archived_at` is set (section 8).
    tx.query(
        "ALTER TABLE records ADD CONSTRAINT records_archived_consistency_check \
         CHECK ((status = 'archived') = (archived_at IS NOT NULL))",
    )
    .statement()
    .await?;

    tx.schema()
        .create("record_ownership_history", |table| {
            table.id();
            table
                .foreign_id("record_id")
                .references("records")
                .name("roh_record_fk")
                .restrict_on_delete()
                .cascade_on_update();
            // NULL pair on the initial row written at creation.
            table
                .enumeration("from_owner_type", ["user", "unit"])
                .nullable();
            table.big_integer("from_owner_id").nullable();
            table.enumeration("to_owner_type", ["user", "unit"]);
            table.big_integer("to_owner_id");
            table
                .foreign_id("changed_by_user_id")
                .references("users")
                .name("roh_changed_by_fk")
                .restrict_on_delete()
                .cascade_on_update();
            table.text("reason").nullable();
            table.timestamp("created_at");

            table.index(["record_id", "created_at"]);
        })
        .await?;

    tx.schema()
        .create("record_assignment_history", |table| {
            table.id();
            table
                .foreign_id("record_id")
                .references("records")
                .name("rah_record_fk")
                .restrict_on_delete()
                .cascade_on_update();
            // NULL = unassigned; RESTRICT keeps the historical id.
            table
                .foreign_id("from_assignee_user_id")
                .nullable()
                .references("users")
                .name("rah_from_assignee_fk")
                .restrict_on_delete()
                .cascade_on_update();
            table
                .foreign_id("to_assignee_user_id")
                .nullable()
                .references("users")
                .name("rah_to_assignee_fk")
                .restrict_on_delete()
                .cascade_on_update();
            table
                .foreign_id("changed_by_user_id")
                .references("users")
                .name("rah_changed_by_fk")
                .restrict_on_delete()
                .cascade_on_update();
            table.text("reason").nullable();
            table.timestamp("created_at");

            table.index(["record_id", "created_at"]);
        })
        .await?;

    // Append-only triggers, the `000014` pattern: the error
    // names the operation only — no row data.
    tx.query(
        "CREATE FUNCTION record_ownership_history_append_only() RETURNS trigger \
         LANGUAGE plpgsql AS $$ \
         BEGIN \
             RAISE EXCEPTION 'record_ownership_history is append-only: % is not allowed', TG_OP; \
         END; \
         $$",
    )
    .statement()
    .await?;
    tx.query(
        "CREATE TRIGGER record_ownership_history_append_only \
         BEFORE UPDATE OR DELETE ON record_ownership_history \
         FOR EACH ROW EXECUTE FUNCTION record_ownership_history_append_only()",
    )
    .statement()
    .await?;
    tx.query(
        "CREATE FUNCTION record_assignment_history_append_only() RETURNS trigger \
         LANGUAGE plpgsql AS $$ \
         BEGIN \
             RAISE EXCEPTION 'record_assignment_history is append-only: % is not allowed', TG_OP; \
         END; \
         $$",
    )
    .statement()
    .await?;
    tx.query(
        "CREATE TRIGGER record_assignment_history_append_only \
         BEFORE UPDATE OR DELETE ON record_assignment_history \
         FOR EACH ROW EXECUTE FUNCTION record_assignment_history_append_only()",
    )
    .statement()
    .await?;

    Ok(())
}
