use laravel::db::Json;
use laravel::model::model;
use laravel::time::Timestamp;

/// One audit row, mirroring h-dashboard's `ActivityLog`
/// (`activity_logs`): actor, action type, optional subject,
/// description, IP and user agent. Only the action is stored —
/// never a password, token or national code.
///
/// Records + Audit task 2 of 12 (migration `000014`) evolved the
/// table in place into the general Audit table: actor type,
/// outcome, request id, authority context, normalized `changes`,
/// occurred/recorded times and the write-time visibility
/// snapshot, with a database trigger making the table
/// append-only. Since task 5 of 12 every production writer
/// goes through the single Audit writer
/// (`support::audit_writer`) and sets the new fields
/// explicitly; the database defaults remain only as the
/// fail-closed backstop for a writer that omits them (and
/// for the legacy-shape inserts the schema tests pin).
#[model]
pub struct ActivityLog {
    pub id: i64,
    /// The acting user. Nullable with ON DELETE SET NULL: the trail
    /// survives a deleted account, as in h-dashboard. Since
    /// migration `000014` the append-only trigger also blocks
    /// that SET NULL update, so hard-deleting a user who has
    /// audit rows fails instead of rewriting the trail.
    pub user_id: Option<i64>,
    /// `user | system | service` (CHECK); database default `user`.
    #[default]
    pub actor_type: String,
    /// `type` in the database (h-dashboard's column name); `type` is
    /// a Rust keyword, so the field carries a different name. This
    /// is the audit action code; it is not renamed.
    #[column("type")]
    pub activity_type: String,
    pub subject_type: Option<String>,
    pub subject_id: Option<i64>,
    /// `SUCCESS | DENIED | FAILURE` (CHECK); database default
    /// `SUCCESS`.
    #[default]
    pub outcome: String,
    pub description: String,
    pub old_values: Option<serde_json::Value>,
    pub new_values: Option<serde_json::Value>,
    /// Normalized `[{field, before, after}]` (jsonb array, CHECK);
    /// database default `[]`. Sensitive keys are removed at write
    /// time (task 3 writer; the migration backfilled legacy rows
    /// the same way).
    #[default]
    pub changes: serde_json::Value,
    /// Correlation id of the originating request (task-4
    /// middleware, recorded by the writer since task 5); NULL
    /// on legacy rows and outside a request.
    pub request_id: Option<String>,
    /// Where the authority came from (role/permission or system
    /// origin; delegation later), as a jsonb object. NULL on
    /// legacy rows.
    pub authority_context: Option<serde_json::Value>,
    pub ip_address: Option<String>,
    pub user_agent: Option<String>,
    /// `global | units | hidden` (CHECK) — the write-time
    /// visibility snapshot the Audit writer computes;
    /// database default `hidden` (fail-closed backstop).
    #[default]
    pub visibility: String,
    /// Unit ids the event is visible to when `visibility` is
    /// `units` (jsonb array of numbers, CHECK); database
    /// default `[]`.
    #[default]
    pub visibility_unit_ids: Json<Vec<i64>>,
    /// When the operation happened; database default `now()`,
    /// backfilled from `created_at` on legacy rows.
    #[default]
    pub occurred_at: Timestamp,
    /// When the event was recorded; database default `now()`,
    /// backfilled from `created_at` on legacy rows.
    #[default]
    pub recorded_at: Timestamp,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}
