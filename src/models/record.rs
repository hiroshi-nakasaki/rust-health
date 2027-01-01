use laravel::model::{BelongsTo, Faker, HasMany, IntoCreate, create, factory, model};
use laravel::time::Timestamp;

use crate::models::{Unit, User};

/// One business record (رکورد) — Records + Audit task 8 of 12
/// (migration `000015`), the core schema of the records contract
/// (records-and-data-ownership v1.1 sections 2, 3, 6, 8).
/// Task 9 of 12 adds the create/list/show API and task 10 of
/// 12 the write operations (PATCH/archive/restore/
/// transfer-ownership/assign, migration `000016` for
/// `updated_by_user_id`) in `src/http/handlers/api_records.rs`
/// (PLANNED 9 -> 6 -> 1); history (task 11) is still unrouted.
///
/// The section-3 concepts are independent columns and must never
/// be merged: Owner (`owner_type` + `owner_id`, polymorphic —
/// deliberately no FK, the service layer of tasks 9/10 validates
/// the reference; explicit gap), Creator (`creator_user_id`, a
/// historical fact, NOT NULL RESTRICT), Recording Unit and
/// Subject Unit (nullable unit FKs, RESTRICT — neither is
/// silently rewritten, section 6) and Assignee
/// (`assignee_user_id`, SET NULL). Collaborator has no table in
/// this phase (plan deferral until Workflow/Files — explicit
/// gap). `type` accepts only `general`, the one reference type
/// of this phase; future types widen the CHECK with their own
/// forward migration. `status` is `active` | `archived` and a
/// database CHECK keeps it consistent with `archived_at`
/// (archived exactly when `archived_at` is set, section 8).
/// `version` starts at 1 for the task-10 `If-Match` writes.
#[model(table = "records")]
pub struct Record {
    pub id: i64,
    /// `type` in the database; `type` is a Rust keyword, so the
    /// field carries a different name (like
    /// `ActivityLog::activity_type`). Only `general` in this
    /// phase (CHECK); database default `general`.
    #[column("type")]
    #[default]
    pub record_type: String,
    pub title: String,
    pub description: Option<String>,
    /// `active | archived` (CHECK); database default `active`.
    #[default]
    pub status: String,
    /// Optimistic-concurrency version for `If-Match` (task 10);
    /// starts at 1, CHECK >= 1, database default 1.
    #[default]
    pub version: i64,
    pub creator_user_id: i64,
    /// `user | unit` (CHECK) — the owner kind is always explicit
    /// (section 3). No FK on the pair: polymorphic owner,
    /// validated in the service layer (tasks 9/10).
    pub owner_type: String,
    pub owner_id: i64,
    pub recording_unit_id: Option<i64>,
    pub subject_unit_id: Option<i64>,
    pub assignee_user_id: Option<i64>,
    /// Who last effectively mutated the record (migration
    /// `000016`, task 10 of 12; records v1.1 section 2's last
    /// editor, paired with `updated_at`). NULL until the first
    /// effective mutation and after that account is hard-deleted
    /// (SET NULL, like the assignee).
    pub updated_by_user_id: Option<i64>,
    pub archived_at: Option<Timestamp>,
    /// Who archived the record (`records.archived_by` →
    /// `users.id`, SET NULL). May be NULL on an archived record
    /// after that account is hard-deleted.
    pub archived_by: Option<i64>,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,

    /// The creator (`records.creator_user_id` → `users.id`,
    /// RESTRICT: history keeps its creator).
    #[belongs_to(foreign_key = "creator_user_id")]
    pub creator: BelongsTo<User>,
    /// The recording unit (`records.recording_unit_id` →
    /// `units.id`, RESTRICT), when the record has one.
    #[belongs_to(foreign_key = "recording_unit_id")]
    pub recording_unit: BelongsTo<Option<Unit>>,
    /// The subject unit (`records.subject_unit_id` →
    /// `units.id`, RESTRICT), when the record has one.
    #[belongs_to(foreign_key = "subject_unit_id")]
    pub subject_unit: BelongsTo<Option<Unit>>,
    /// The current assignee (`records.assignee_user_id` →
    /// `users.id`, SET NULL), when assigned.
    #[belongs_to(foreign_key = "assignee_user_id")]
    pub assignee: BelongsTo<Option<User>>,
    /// The archiving user (`records.archived_by` → `users.id`,
    /// SET NULL). The relation cannot also be named
    /// `archived_by` — that is the column field above.
    #[belongs_to(foreign_key = "archived_by")]
    pub archived_by_user: BelongsTo<Option<User>>,
    /// The last editor (`records.updated_by_user_id` →
    /// `users.id`, SET NULL), when the record has been
    /// effectively mutated since creation.
    #[belongs_to(foreign_key = "updated_by_user_id")]
    pub updated_by: BelongsTo<Option<User>>,
    /// Ownership history rows, oldest first is the caller's
    /// ordering (`record_ownership_history.record_id` → this
    /// record, RESTRICT, append-only).
    #[has_many(foreign_key = "record_id")]
    pub ownership_history: HasMany<RecordOwnershipHistory>,
    /// Assignment history rows (`record_assignment_history`
    /// `.record_id` → this record, RESTRICT, append-only).
    #[has_many(foreign_key = "record_id")]
    pub assignment_history: HasMany<RecordAssignmentHistory>,
}

impl Record {
    /// The one reference type of this phase (CHECK).
    pub const TYPE_GENERAL: &'static str = "general";
    /// The whole type vocabulary of this phase.
    pub const TYPES: [&'static str; 1] = [Self::TYPE_GENERAL];

    pub const STATUS_ACTIVE: &'static str = "active";
    pub const STATUS_ARCHIVED: &'static str = "archived";
    /// The whole lifecycle vocabulary (CHECK), in lifecycle
    /// order. Lifecycle status is independent of any Workflow
    /// state (records v1.1 section 2).
    pub const STATUSES: [&'static str; 2] = [Self::STATUS_ACTIVE, Self::STATUS_ARCHIVED];

    pub const OWNER_USER: &'static str = "user";
    pub const OWNER_UNIT: &'static str = "unit";
    /// The whole owner-kind vocabulary (CHECK): an owner is a
    /// person or a unit, and the kind is always explicit.
    pub const OWNER_TYPES: [&'static str; 2] = [Self::OWNER_USER, Self::OWNER_UNIT];

    /// Archived records leave the default list but keep their
    /// history (section 8); the CHECK ties this to
    /// `archived_at` being set.
    pub fn is_archived(&self) -> bool {
        self.status == Self::STATUS_ARCHIVED
    }
}

#[factory(Record)]
pub struct RecordFactory;

impl RecordFactory {
    fn definition(fake: &mut Faker) -> impl IntoCreate<Record> {
        create!(Record {
            // A standalone factory user has no person row, so the
            // `users.n_code` FK rejects it — callers must supply a
            // real creator (`for_(Record::creator, &user)` or an
            // override), which skips this default entirely. The
            // owner pair is polymorphic with no FK, so no factory
            // can fill it either: `owner_id: 0` is a placeholder
            // callers must override with the real owner.
            creator: User::factory(),
            title: fake.word(),
            owner_type: Record::OWNER_USER.to_string(),
            owner_id: 0,
        })
    }
}

/// One ownership-history row of a record (task 8 of 12,
/// migration `000015`): who owned the record before and after,
/// who changed it and why (records v1.1 section 6 — an ownership
/// change needs its own permission and a recorded reason; the
/// service of task 10 enforces both). Append-only at the
/// database level (trigger, the `000014` pattern): UPDATE and
/// DELETE are rejected, and there is no `updated_at` — a history
/// row is never rewritten. The initial row written at creation
/// (task 9) has a NULL from-owner pair and no reason. The owner
/// pairs are polymorphic with no FK, like `records` itself.
#[model(table = "record_ownership_history")]
pub struct RecordOwnershipHistory {
    pub id: i64,
    pub record_id: i64,
    /// `user | unit` (CHECK), NULL on the initial row.
    pub from_owner_type: Option<String>,
    pub from_owner_id: Option<i64>,
    /// `user | unit` (CHECK).
    pub to_owner_type: String,
    pub to_owner_id: i64,
    pub changed_by_user_id: i64,
    pub reason: Option<String>,
    pub created_at: Timestamp,

    /// The record this row belongs to (RESTRICT on delete: a
    /// record with history cannot be hard-deleted).
    #[belongs_to(foreign_key = "record_id")]
    pub record: BelongsTo<Record>,
    /// The actor (`changed_by_user_id` → `users.id`, RESTRICT:
    /// history keeps its actor).
    #[belongs_to(foreign_key = "changed_by_user_id")]
    pub changed_by: BelongsTo<User>,
}

#[factory(RecordOwnershipHistory)]
pub struct RecordOwnershipHistoryFactory;

impl RecordOwnershipHistoryFactory {
    fn definition(_fake: &mut Faker) -> impl IntoCreate<RecordOwnershipHistory> {
        create!(RecordOwnershipHistory {
            // Callers supply a real record and actor, like
            // `RecordFactory` (a standalone factory user has no
            // person row). `to_owner_id: 0` is the same
            // polymorphic-owner placeholder callers override.
            record: Record::factory(),
            to_owner_type: Record::OWNER_USER.to_string(),
            to_owner_id: 0,
            changed_by: User::factory(),
        })
    }
}

/// One assignment-history row of a record (task 8 of 12,
/// migration `000015`): the assignee before and after, who
/// changed it and why (records v1.1 sections 3 and 6 — changing
/// the assignee never changes the Creator and keeps the earlier
/// assignments). Append-only at the database level (trigger,
/// the `000014` pattern), `created_at` only. A NULL from/to
/// assignee means unassigned; both FKs are RESTRICT so the
/// historical assignee id survives account deletion attempts.
#[model(table = "record_assignment_history")]
pub struct RecordAssignmentHistory {
    pub id: i64,
    pub record_id: i64,
    pub from_assignee_user_id: Option<i64>,
    pub to_assignee_user_id: Option<i64>,
    pub changed_by_user_id: i64,
    pub reason: Option<String>,
    pub created_at: Timestamp,

    /// The record this row belongs to (RESTRICT on delete).
    #[belongs_to(foreign_key = "record_id")]
    pub record: BelongsTo<Record>,
    /// The previous assignee, when there was one (RESTRICT).
    #[belongs_to(foreign_key = "from_assignee_user_id")]
    pub from_assignee: BelongsTo<Option<User>>,
    /// The new assignee, when the record stays assigned
    /// (RESTRICT).
    #[belongs_to(foreign_key = "to_assignee_user_id")]
    pub to_assignee: BelongsTo<Option<User>>,
    /// The actor (`changed_by_user_id` → `users.id`, RESTRICT).
    #[belongs_to(foreign_key = "changed_by_user_id")]
    pub changed_by: BelongsTo<User>,
}

#[factory(RecordAssignmentHistory)]
pub struct RecordAssignmentHistoryFactory;

impl RecordAssignmentHistoryFactory {
    fn definition(_fake: &mut Faker) -> impl IntoCreate<RecordAssignmentHistory> {
        create!(RecordAssignmentHistory {
            // Callers supply a real record and actor, like
            // `RecordFactory`.
            record: Record::factory(),
            changed_by: User::factory(),
        })
    }
}
