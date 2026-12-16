use laravel::auth::policy;
use laravel::model::{BelongsTo, Faker, HasMany, IntoCreate, create, factory, model};
use laravel::str;
use laravel::time::{Timestamp, civil::Date};

use crate::models::{Attachment, TaskActivity, TicketComment, Unit, User};
use crate::support::{access, authorization, tickets};

/// One ticket (تیکت) sent to a destination unit — tickets section,
/// task 1 of 14 (migration `000011`), with [`TicketPolicy`] from
/// task 2. No state machine here (transitions are tasks 6–7).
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

    /// The Persian label of a status — the official vocabulary
    /// `GET /api/v1/tickets/meta` returns (task 2). `None` for a
    /// value outside [`Ticket::STATUSES`].
    pub fn status_label(status: &str) -> Option<&'static str> {
        match status {
            Self::STATUS_CREATED => Some("جدید"),
            Self::STATUS_FORWARDED => Some("ارجاع شده"),
            Self::STATUS_ACCEPTED => Some("در حال پیگیری"),
            Self::STATUS_COMPLETED => Some("پایان یافته"),
            Self::STATUS_REJECTED => Some("رد شده"),
            _ => None,
        }
    }

    /// The Persian label of a priority — the official vocabulary
    /// `GET /api/v1/tickets/meta` returns (task 2); the legacy
    /// `medium`/`high` values never appear. `None` for a value
    /// outside [`Ticket::PRIORITIES`].
    pub fn priority_label(priority: &str) -> Option<&'static str> {
        match priority {
            Self::PRIORITY_LOW => Some("کم‌اهمیت"),
            Self::PRIORITY_NORMAL => Some("عادی"),
            Self::PRIORITY_URGENT => Some("فوری"),
            _ => None,
        }
    }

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

/// Authorization for tickets (task 2 of 14), backed by Spatie
/// permissions and the organizational scope
/// (`crate::support::access`). Fail-closed throughout: an empty
/// scope is no unit at all, and there is no admin shortcut —
/// exactly like units/personnel. The API endpoints from task 3
/// render an out-of-scope ticket as the same 404
/// `RESOURCE_NOT_FOUND` as a missing one; these predicates are
/// what decides that.
pub struct TicketPolicy;

#[policy]
impl TicketPolicy {
    /// View one existing ticket: its creator or its current
    /// assignee, or — with `view_assigned_tickets` or
    /// `view_all_tickets` — anyone whose accessible scope holds
    /// the destination unit. The creator/assignee exception needs
    /// no permission and no scope, so a plain `user` always sees
    /// the tickets they sent or hold.
    pub async fn view(user: &User, ticket: &Ticket) -> laravel::Result<bool> {
        if ticket.user_id == Some(user.id) || ticket.current_assignee_id == Some(user.id) {
            return Ok(true);
        }
        if !authorization::has_permission(user, "view_assigned_tickets").await?
            && !authorization::has_permission(user, "view_all_tickets").await?
        {
            return Ok(false);
        }
        Ok(access::accessible_unit_ids(user).await?.contains(&ticket.unit_id))
    }

    /// Manage one existing ticket (update/delete/assign/
    /// complete/reject/forward/assignees/attachments):
    /// `manage_unit_tickets` AND the destination unit inside the
    /// accessible scope. Being the creator or the assignee
    /// grants no management right (recorded default).
    pub async fn manage(user: &User, ticket: &Ticket) -> laravel::Result<bool> {
        if !authorization::has_permission(user, "manage_unit_tickets").await? {
            return Ok(false);
        }
        Ok(access::accessible_unit_ids(user).await?.contains(&ticket.unit_id))
    }

    /// Create a ticket to `target`: `create_ticket` AND an
    /// eligible destination (`support::tickets`, the one shared
    /// predicate the picker lists). Creation is cross-unit — the
    /// destination need not be in the creator's scope.
    pub async fn create(user: &User, target: &Unit) -> laravel::Result<bool> {
        if !authorization::has_permission(user, "create_ticket").await? {
            return Ok(false);
        }
        Ok(tickets::is_eligible_target_unit(
            tickets::own_unit_id(user).await?,
            target,
        ))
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
