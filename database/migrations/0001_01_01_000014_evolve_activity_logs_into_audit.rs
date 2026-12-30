use laravel::db::Transaction;

// Records + Audit, task 2 of 12: evolve `activity_logs` in place
// into the general Audit table (contracts: audit-and-event-history
// v1.3 sections 2, 5-8; plan gap decisions 1, 4, 5). No parallel
// table and no rename: the current DTO (`ActivityLogEntry`), the
// read paths (`GET /api/v1/activity-log`, web
// `/admin/activity-log`) and the current writers keep working
// unchanged. Schema only — no handler, no behavior change beyond
// the append-only guarantee below. The single Audit writer is
// task 3, Request ID is task 4 and migrating the current writers
// onto the writer is task 5; PLANNED stays exactly 11.
//
// New columns: `actor_type` (`user|system|service`), `outcome`
// (`SUCCESS|DENIED|FAILURE`), nullable `request_id` and
// `authority_context`, normalized `changes`
// (`[{field, before, after}]`; `old_values`/`new_values` stay for
// compatibility), `occurred_at`/`recorded_at`, and the write-time
// visibility snapshot `visibility` (`global|units|hidden` — the
// planner-recorded vocabulary; the audit contract requires an
// independent permission plus organizational scope but names no
// visibility values) with `visibility_unit_ids`. The database
// defaults are deliberate: the current writers (auth listeners,
// user/role service) do not set the new columns until task 5, so
// rows they write in the meantime get `actor_type='user'`,
// `outcome='SUCCESS'`, `changes='[]'` and — the temporary
// fail-closed approximation, recorded explicitly —
// `visibility='hidden'` with no units, instead of a computed
// snapshot. No insert trigger or hidden logic compensates; the
// task-3 writer will write the snapshot explicitly.
//
// Backfill (same migration, BEFORE the append-only trigger
// exists): every legacy row is `actor_type='user'` /
// `outcome='SUCCESS'` (all legacy writers were successful human
// actions), `occurred_at`/`recorded_at` come from `created_at`
// (a naive UTC framework timestamp, hence `AT TIME ZONE 'UTC'`
// so the conversion does not depend on the server timezone),
// `request_id`/`authority_context` stay NULL, `changes` is
// derived from `old_values`/`new_values` only when both are jsonb
// objects (union of keys, a missing key is `null`, sensitive keys
// removed at every depth — see the strip function below —
// otherwise `'[]'`), and the visibility snapshot applies the
// current `scoped_page` rules to today's data, which is an
// approximation for legacy rows and is recorded as such:
// Role/Permission subject => `global`; User subject => `units`
// from that user's `persons.u_id` (through `n_code`) union
// `user_units.unit_id`, deduplicated and sorted, soft-deleted
// accounts included exactly like the read rule; no subject =>
// the same from the actor; unknown subject, a user/actor with no
// unit, or a missing actor => `hidden` with no units.
//
// Indexes: `(type, created_at)` — the plan called it
// `(action, created_at)`, but the column is `type` and is not
// renamed; the naming difference is recorded here and in
// README/AGENTS — plus `(subject_type, subject_id, created_at)`,
// `(request_id)` and `(outcome, created_at)`. The existing
// `(user_id, created_at)` index from migration 000003 stays; no
// duplicate is created.
//
// Append-only: a BEFORE UPDATE OR DELETE trigger rejects every
// update and delete of an audit row (audit contract section 7).
// That also blocks the `ON DELETE SET NULL` on `user_id` from
// ever firing: hard-deleting a user who has audit rows —
// including the personnel destroy path that first removes a
// soft-deleted account — now fails instead of rewriting the
// trail. That is the intended Audit behavior; the FK is not
// changed to work around it (SET NULL would itself update the
// audit row). No update/delete path exists in the API or web,
// and none is added. Forward-only, like every migration here.
// PostgreSQL is the only supported database (Cargo.toml
// features), so the backfill uses jsonb operators directly.
pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    // 1. Columns with their database defaults (existing rows take
    //    the defaults; the backfill below overwrites the ones
    //    that must come from the legacy row itself).
    tx.query(
        "ALTER TABLE activity_logs \
         ADD COLUMN actor_type text DEFAULT 'user', \
         ADD COLUMN outcome text DEFAULT 'SUCCESS', \
         ADD COLUMN request_id text, \
         ADD COLUMN authority_context jsonb, \
         ADD COLUMN changes jsonb DEFAULT '[]'::jsonb, \
         ADD COLUMN occurred_at timestamptz DEFAULT now(), \
         ADD COLUMN recorded_at timestamptz DEFAULT now(), \
         ADD COLUMN visibility text DEFAULT 'hidden', \
         ADD COLUMN visibility_unit_ids jsonb DEFAULT '[]'::jsonb",
    )
    .statement()
    .await?;

    // 2. Sensitive-key stripper for the `changes` backfill,
    //    dropped again below once the backfill is done. A key is
    //    sensitive when its lower-cased name contains a secret /
    //    credential / identity marker (password, token, secret,
    //    national code, phone, email, identifying dates — the
    //    h-dashboard masking family from the plan) or is exactly
    //    `settings` (free-form preferences; the writers only ever
    //    record the boolean `settings_present`). The one explicit
    //    exception is `must_change_password`: a boolean flag the
    //    current writers record, not a credential. Removal is
    //    recursive, so a sensitive key nested inside a value
    //    cannot leak into `changes` either.
    tx.query(
        "CREATE FUNCTION activity_logs_backfill_strip_sensitive(value jsonb) \
         RETURNS jsonb LANGUAGE plpgsql IMMUTABLE AS $$ \
         BEGIN \
             IF jsonb_typeof(value) = 'object' THEN \
                 RETURN COALESCE(( \
                     SELECT jsonb_object_agg(key, \
                         activity_logs_backfill_strip_sensitive(val)) \
                     FROM jsonb_each(value) AS e(key, val) \
                     WHERE lower(key) = 'must_change_password' \
                        OR (lower(key) <> 'settings' \
                        AND lower(key) !~ '(password|passwd|secret|token|credential|api_key|private_key|n_code|national|phone|mobile|email|birth_date|date_of_birth|hire_date)') \
                 ), '{}'::jsonb); \
             ELSIF jsonb_typeof(value) = 'array' THEN \
                 RETURN COALESCE(( \
                     SELECT jsonb_agg( \
                         activity_logs_backfill_strip_sensitive(elem) ORDER BY ord) \
                     FROM jsonb_array_elements(value) \
                         WITH ORDINALITY AS a(elem, ord) \
                 ), '[]'::jsonb); \
             ELSE \
                 RETURN value; \
             END IF; \
         END; \
         $$",
    )
    .statement()
    .await?;

    // 3. Backfill every legacy row, before the trigger exists.
    //    `unit_snapshot` holds one row per user who has at least
    //    one unit (person `u_id` union `user_units`), soft-deleted
    //    accounts included; a missing snapshot row therefore
    //    means "no such user, or no unit" and both fail closed to
    //    `hidden`, exactly like the current read rule.
    tx.query(
        "WITH unit_snapshot AS ( \
             SELECT user_id, \
                    jsonb_agg(unit_id ORDER BY unit_id) AS unit_ids \
             FROM ( \
                 SELECT u.id AS user_id, p.u_id AS unit_id \
                 FROM users u \
                 JOIN persons p ON p.n_code = u.n_code \
                 WHERE p.u_id IS NOT NULL \
                 UNION \
                 SELECT user_id, unit_id FROM user_units \
             ) AS memberships \
             GROUP BY user_id \
         ) \
         UPDATE activity_logs al SET \
             actor_type = 'user', \
             outcome = 'SUCCESS', \
             request_id = NULL, \
             authority_context = NULL, \
             occurred_at = al.created_at AT TIME ZONE 'UTC', \
             recorded_at = al.created_at AT TIME ZONE 'UTC', \
             changes = CASE \
                 WHEN jsonb_typeof(al.old_values) = 'object' \
                  AND jsonb_typeof(al.new_values) = 'object' THEN \
                     COALESCE(( \
                         SELECT jsonb_agg( \
                             jsonb_build_object( \
                                 'field', keys.key, \
                                 'before', activity_logs_backfill_strip_sensitive( \
                                     COALESCE(al.old_values -> keys.key, 'null'::jsonb)), \
                                 'after', activity_logs_backfill_strip_sensitive( \
                                     COALESCE(al.new_values -> keys.key, 'null'::jsonb))) \
                             ORDER BY keys.key) \
                         FROM ( \
                             SELECT jsonb_object_keys(al.old_values) AS key \
                             UNION \
                             SELECT jsonb_object_keys(al.new_values) AS key \
                         ) AS keys \
                         WHERE lower(keys.key) = 'must_change_password' \
                            OR (lower(keys.key) <> 'settings' \
                            AND lower(keys.key) !~ '(password|passwd|secret|token|credential|api_key|private_key|n_code|national|phone|mobile|email|birth_date|date_of_birth|hire_date)') \
                     ), '[]'::jsonb) \
                 ELSE '[]'::jsonb \
             END, \
             visibility = CASE \
                 WHEN al.subject_type IN ('Role', 'Permission') THEN 'global' \
                 WHEN al.subject_type = 'User' AND EXISTS ( \
                     SELECT 1 FROM unit_snapshot s \
                     WHERE s.user_id = al.subject_id) THEN 'units' \
                 WHEN al.subject_type IS NULL AND EXISTS ( \
                     SELECT 1 FROM unit_snapshot s \
                     WHERE s.user_id = al.user_id) THEN 'units' \
                 ELSE 'hidden' \
             END, \
             visibility_unit_ids = CASE \
                 WHEN al.subject_type = 'User' THEN COALESCE(( \
                     SELECT s.unit_ids FROM unit_snapshot s \
                     WHERE s.user_id = al.subject_id), '[]'::jsonb) \
                 WHEN al.subject_type IS NULL THEN COALESCE(( \
                     SELECT s.unit_ids FROM unit_snapshot s \
                     WHERE s.user_id = al.user_id), '[]'::jsonb) \
                 ELSE '[]'::jsonb \
             END",
    )
    .statement()
    .await?;

    // The stripper was backfill-only; the task-3 writer owns
    // redaction in code from here on.
    tx.query("DROP FUNCTION activity_logs_backfill_strip_sensitive(jsonb)")
        .statement()
        .await?;

    // 4. Tighten: NOT NULL after the backfill, closed vocabularies
    //    as CHECKs, and the two jsonb arrays really are arrays.
    tx.query(
        "ALTER TABLE activity_logs \
         ALTER COLUMN actor_type SET NOT NULL, \
         ALTER COLUMN outcome SET NOT NULL, \
         ALTER COLUMN changes SET NOT NULL, \
         ALTER COLUMN occurred_at SET NOT NULL, \
         ALTER COLUMN recorded_at SET NOT NULL, \
         ALTER COLUMN visibility SET NOT NULL, \
         ALTER COLUMN visibility_unit_ids SET NOT NULL, \
         ADD CONSTRAINT activity_logs_actor_type_check \
             CHECK (actor_type IN ('user', 'system', 'service')), \
         ADD CONSTRAINT activity_logs_outcome_check \
             CHECK (outcome IN ('SUCCESS', 'DENIED', 'FAILURE')), \
         ADD CONSTRAINT activity_logs_visibility_check \
             CHECK (visibility IN ('global', 'units', 'hidden')), \
         ADD CONSTRAINT activity_logs_changes_check \
             CHECK (jsonb_typeof(changes) = 'array'), \
         ADD CONSTRAINT activity_logs_visibility_unit_ids_check \
             CHECK (jsonb_typeof(visibility_unit_ids) = 'array')",
    )
    .statement()
    .await?;

    // 5. Indexes (Laravel naming style, like the schema builder's).
    for sql in [
        "CREATE INDEX activity_logs_type_created_at_index \
         ON activity_logs (type, created_at)",
        "CREATE INDEX activity_logs_subject_type_subject_id_created_at_index \
         ON activity_logs (subject_type, subject_id, created_at)",
        "CREATE INDEX activity_logs_request_id_index \
         ON activity_logs (request_id)",
        "CREATE INDEX activity_logs_outcome_created_at_index \
         ON activity_logs (outcome, created_at)",
    ] {
        tx.query(sql).statement().await?;
    }

    // 6. Append-only trigger, created last so the backfill above
    //    is the final UPDATE this table ever accepts. The error
    //    names the operation only — no row data.
    tx.query(
        "CREATE FUNCTION activity_logs_append_only() RETURNS trigger \
         LANGUAGE plpgsql AS $$ \
         BEGIN \
             RAISE EXCEPTION 'activity_logs is append-only: % is not allowed', TG_OP; \
         END; \
         $$",
    )
    .statement()
    .await?;
    tx.query(
        "CREATE TRIGGER activity_logs_append_only \
         BEFORE UPDATE OR DELETE ON activity_logs \
         FOR EACH ROW EXECUTE FUNCTION activity_logs_append_only()",
    )
    .statement()
    .await?;

    Ok(())
}
