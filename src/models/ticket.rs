use laravel::model::{BelongsTo, Faker, HasMany, IntoCreate, create, factory, model};
use laravel::str;
use laravel::time::{Timestamp, civil::Date};

use crate::models::{Attachment, TaskActivity, TicketComment, Unit, User};

/// One ticket (تیکت) sent to a destination unit — tickets section,
/// task 1 of 14 (migration `000011`). Data layer only: no endpoint,
/// policy or state machine here (abilities/policy/meta are task 2,
/// transitions tasks 6–7).
///
/// Mirrors h-dashboard's `Ticket` with the plan's decisions: no
/// `task_id` / `schedule_id` until the todos section exists,
/// `priority` is only `low | normal | urgent`, `status` defaults to
/// `created`, and `version` starts at 1 for the future
/// `If-Match`/ETag writes. The creator is nullable with
/// `ON DELETE SET NULL`; the destination unit is `RESTRICT` and the
/// current assignee is `SET NULL` on account deletion.
#[model(table = "tickets")]
pub struct Ticket {
    pub id: i64,
    /// `T-` + 8 uppercase alphanumerics, unique. See
    /// [`Ticket::generate_code`].
    pub ticket_code: String,
    pub user_id: Option<i64>,
    pub unit_id: i64,
    pub subject: String,
    pub content: String,
    /// `low | normal | urgent` (CHECK); database default `normal`.
    #[default]
    pub priority: String,
    /// `created | forwarded | accepted | completed | rejected`
    /// (CHECK); database default `created`.
    #[default]
    pub status: String,
    pub current_assignee_id: Option<i64>,
    pub deadline: Option<Date>,
    pub accepted_at: Option<Timestamp>,
    pub completed_at: Option<Timestamp>,
    pub archived_at: Option<Timestamp>,
    /// Optimistic-concurrency version for `If-Match`; starts at 1
    /// and increments on every successful write (task 5).
    #[default]
    pub version: i32,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,

    /// The creator (`tickets.user_id` → `users.id`, SET NULL).
    #[belongs_to(foreign_key = "user_id")]
    pub creator: BelongsTo<Option<User>>,
    /// The destination unit (`tickets.unit_id` → `units.id`,
    /// RESTRICT on delete).
    #[belongs_to(foreign_key = "unit_id")]
    pub unit: BelongsTo<Unit>,
    /// The current assignee (`tickets.current_assignee_id` →
    /// `users.id`, SET NULL on delete).
    #[belongs_to(foreign_key = "current_assignee_id")]
    pub current_assignee: BelongsTo<Option<User>>,
    /// History rows (`task_activities.ticket_id` → this ticket).
    #[has_many(foreign_key = "ticket_id")]
    pub activities: HasMany<TaskActivity>,
    /// Uploaded files (`attachments.ticket_id` → this ticket,
    /// cascade on delete).
    #[has_many(foreign_key = "ticket_id")]
    pub attachments: HasMany<Attachment>,
    /// Comments (`ticket_comments.ticket_id` → this ticket). The
    /// relation does NOT filter soft-deleted comments — laravel-rust
    /// 0.1.4 has no automatic soft-delete scoping, so callers must
    /// add `TicketComment::deleted_at.is_null()` explicitly.
    #[has_many(foreign_key = "ticket_id")]
    pub comments: HasMany<TicketComment>,
}

impl Ticket {
    pub const PRIORITY_LOW: &'static str = "low";
    pub const PRIORITY_NORMAL: &'static str = "normal";
    pub const PRIORITY_URGENT: &'static str = "urgent";
    /// The whole priority vocabulary, in display order.
    pub const PRIORITIES: [&'static str; 3] = [Self::PRIORITY_LOW, Self::PRIORITY_NORMAL, Self::PRIORITY_URGENT];

    pub const STATUS_CREATED: &'static str = "created";
    pub const STATUS_FORWARDED: &'static str = "forwarded";
    pub const STATUS_ACCEPTED: &'static str = "accepted";
    pub const STATUS_COMPLETED: &'static str = "completed";
    pub const STATUS_REJECTED: &'static str = "rejected";
    /// The whole status vocabulary, in lifecycle order.
    pub const STATUSES: [&'static str; 5] = [
        Self::STATUS_CREATED,
        Self::STATUS_FORWARDED,
        Self::STATUS_ACCEPTED,
        Self::STATUS_COMPLETED,
        Self::STATUS_REJECTED,
    ];
    /// Open statuses — the one shared definition for inbox,
    /// monitoring, reports and the dashboard chart.
    pub const OPEN_STATUSES: [&'static str; 3] = [Self::STATUS_CREATED, Self::STATUS_FORWARDED, Self::STATUS_ACCEPTED];
    /// Closed statuses. An archived ticket is also closed even
    /// though archiving keeps its status (see [`Ticket::is_closed`]).
    pub const CLOSED_STATUSES: [&'static str; 2] = [Self::STATUS_COMPLETED, Self::STATUS_REJECTED];

    /// Bounded retries when generating a collision-free code.
    pub const CODE_GENERATION_ATTEMPTS: usize = 10;

    /// Open = an open status and not archived.
    pub fn is_open(&self) -> bool {
        self.archived_at.is_none() && Self::OPEN_STATUSES.contains(&self.status.as_str())
    }

    /// Closed = `completed`/`rejected`, or archived (archiving sits
    /// on a completed ticket and never changes its status, and an
    /// archived ticket is closed and irreversible). For every valid
    /// status exactly one of `is_open` / `is_closed` holds.
    pub fn is_closed(&self) -> bool {
        self.archived_at.is_some() || Self::CLOSED_STATUSES.contains(&self.status.as_str())
    }

    /// A fresh ticket code: `T-` + 8 uppercase alphanumerics from
    /// the OS CSPRNG (`str::random`, like the API tokens), the same
    /// shape h-dashboard generates.
    pub fn generate_code() -> String {
        format!("T-{}", str::random(8).to_uppercase())
    }

    /// A code that no existing ticket holds, with bounded retries
    /// ([`Ticket::CODE_GENERATION_ATTEMPTS`]). `None` means every
    /// attempt collided — practically unreachable with 36^8 codes,
    /// but the caller (task 4) decides the error instead of this
    /// looping forever. The existence check is not a reservation:
    /// the unique index stays the final guard, and the creating
    /// transaction must still retry on a unique violation.
    pub async fn generate_unique_code() -> laravel::Result<Option<String>> {
        for _ in 0..Self::CODE_GENERATION_ATTEMPTS {
            let code = Self::generate_code();
            if !Ticket::query()
                .filter(Ticket::ticket_code.eq(code.clone()))
                .exists()
                .await?
            {
                return Ok(Some(code));
            }
        }
        Ok(None)
    }
}

#[factory(Ticket)]
pub struct TicketFactory;

impl TicketFactory {
    fn definition(fake: &mut Faker) -> impl IntoCreate<Ticket> {
        create!(Ticket {
            // Unique per factory instance, same `T-` + 8 shape as
            // `Ticket::generate_code`.
            ticket_code: format!("T-{}", fake.unique().alphanumeric(8).to_uppercase()),
            // No creator by default: a standalone factory user has no
            // person row, so the `users.n_code` FK rejects it (same
            // rule as `ApiTokenFactory`). Callers supply a real user
            // with `for_(Ticket::creator, &user)` or an override.
            unit: Unit::factory(),
            subject: fake.word(),
            content: fake.word(),
        })
    }
}
