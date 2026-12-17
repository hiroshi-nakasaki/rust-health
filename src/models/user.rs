use laravel::auth::{Authenticatable, RememberToken, policy};
use laravel::db::{self, col};
use laravel::hash::PasswordHash;
use laravel::model::{BelongsTo, BelongsToMany, Faker, HasMany, IntoCreate, create, factory, join_row, joined, model};
use laravel::time::Timestamp;

use crate::models::{
    ApiToken, Attachment, IdempotencyKey, NotificationOutbox, Person, TaskActivity, Ticket, TicketComment,
    TicketCommentReaction, Unit,
};
use crate::support::authorization;
use crate::support::national_code;

#[model(table = "users", morph = "App\\Models\\User")]
#[derive(Authenticatable)]
pub struct User {
    pub id: i64,
    /// Login name: the 10-digit Iranian national code (کد ملی).
    /// No email column exists in rust-health, unlike the Laravel PHP
    /// default — this mirrors h-dashboard, where users log in with
    /// `n_code` + password.
    #[auth(username)]
    pub n_code: String,
    #[serde(skip)]
    pub password: PasswordHash,
    /// Free-form per-user preferences (h-dashboard casts this to array).
    /// Stored as `jsonb`; `None` means "no preferences saved yet".
    pub settings: Option<serde_json::Value>,
    /// Set when an admin created the account or reset the password
    /// by hand (user/role management task 3 of 12): the handed-over
    /// password must not become permanent. The service layer sets
    /// it; enforcement (task 9 of 12) restricts a flagged account
    /// to the password change itself — web redirect to
    /// `/change-password`, API 403 `PASSWORD_CHANGE_REQUIRED`
    /// outside me/change-password/logout — reading the flag fresh
    /// from this row per request, and a successful self-service
    /// change on either surface clears it. Database default
    /// `false`; `create!` may omit it, and the factory leaves it
    /// `false`.
    #[default]
    pub must_change_password: bool,
    #[serde(skip)]
    pub remember_token: Option<RememberToken>,
    /// Soft delete, as in h-dashboard. laravel-rust 0.1.4 has no
    /// model-level soft-delete scoping: queries must filter
    /// `User::deleted_at.is_null()` themselves, and "deleting" a user
    /// means setting this column, never a hard `DELETE`. The login task
    /// must verify a soft-deleted user cannot authenticate.
    pub deleted_at: Option<Timestamp>,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,

    /// The person this account belongs to, joined on the national code
    /// (not on `id`): `users.n_code` references `persons.n_code`.
    /// Non-optional on purpose — the database foreign key guarantees
    /// the person row exists, so a missing person is an error, not a
    /// user without a name.
    #[belongs_to(foreign_key = "n_code", owner_key = "n_code")]
    pub person: BelongsTo<Person>,

    /// The units this user belongs to, through `user_units` — the
    /// pivot holds `role` and `is_primary` (see `UserUnit` below).
    /// Mirrors h-dashboard's `User::units()` (`BelongsToMany` with
    /// `withPivot('role', 'is_primary')` and `withTimestamps`).
    ///
    /// There is deliberately no legacy `unit()` `BelongsTo` here:
    /// h-dashboard keeps one, but the `users` table has no `unit_id`
    /// column and must not gain one — the real user↔unit links are
    /// `persons.u_id` and this pivot (units plan, task 7).
    #[belongs_to_many]
    pub units: BelongsToMany<Unit, UserUnit>,

    /// The API bearer tokens issued to this user (`api_tokens`,
    /// API-first task 2). Deleting the user cascades to them.
    #[has_many(foreign_key = "user_id")]
    pub api_tokens: HasMany<ApiToken>,

    /// Tickets this user created (`tickets.user_id`, tickets task 1;
    /// SET NULL on account deletion).
    #[has_many(foreign_key = "user_id")]
    pub created_tickets: HasMany<Ticket>,
    /// Tickets currently assigned to this user
    /// (`tickets.current_assignee_id`; SET NULL on deletion).
    #[has_many(foreign_key = "current_assignee_id")]
    pub assigned_tickets: HasMany<Ticket>,
    /// Ticket history rows this user acted in
    /// (`task_activities.user_id`, RESTRICT on deletion).
    #[has_many(foreign_key = "user_id")]
    pub task_activities: HasMany<TaskActivity>,
    /// Files this user uploaded (`attachments.user_id`, RESTRICT).
    #[has_many(foreign_key = "user_id")]
    pub attachments: HasMany<Attachment>,
    /// Comments this user wrote (`ticket_comments.user_id`,
    /// RESTRICT; soft-deleted rows are not filtered automatically).
    #[has_many(foreign_key = "user_id")]
    pub ticket_comments: HasMany<TicketComment>,
    /// Reactions this user left (`ticket_comment_reactions.user_id`,
    /// cascade on deletion).
    #[has_many(foreign_key = "user_id")]
    pub ticket_comment_reactions: HasMany<TicketCommentReaction>,
    /// Queued notifications for this user
    /// (`notification_outbox.recipient_user_id`, cascade).
    #[has_many(foreign_key = "recipient_user_id")]
    pub notification_outbox: HasMany<NotificationOutbox>,
    /// Stored idempotency keys of this user
    /// (`idempotency_keys.user_id`, cascade).
    #[has_many(foreign_key = "user_id")]
    pub idempotency_keys: HasMany<IdempotencyKey>,
}

impl User {
    /// Display name, mirroring h-dashboard's `User::name` accessor
    /// (`Person` first + last name, `'کاربر بدون پروفایل'` fallback).
    /// Requires the person to be eager-loaded (`.with(User::person)`);
    /// h-dashboard cached the name in the session after login, which
    /// handlers here can do the same way if they need it repeatedly.
    pub fn display_name(&self) -> String {
        self.person
            .try_loaded()
            .map(|person| person.full_name())
            .unwrap_or_else(|| "کاربر بدون پروفایل".to_string())
    }

    /// The user's one primary unit — the linked unit whose pivot row
    /// has `is_primary = true` — if any. Mirrors h-dashboard's
    /// `User::primaryUnit()`.
    pub async fn primary_unit(&self) -> laravel::Result<Option<Unit>> {
        self.units().query().filter(UserUnit::is_primary.eq(true)).first().await
    }

    /// Make the given unit the user's one primary unit (#1803).
    ///
    /// This is the only sanctioned writer of
    /// `user_units.is_primary`: the partial unique index
    /// `user_units_one_primary_per_user` allows at most one primary
    /// row per user, so the old primary MUST be cleared before the
    /// new one is set. The existing pivot `role` is preserved and a
    /// missing pivot row is attached as `staff`.
    ///
    /// #2052: the read-then-write is serialized per user, so two
    /// concurrent switches (two admins, an import sync, a transfer)
    /// cannot both read the same old primary and have the loser's set
    /// hit the unique index. Mirrors h-dashboard's
    /// `User::setPrimaryUnit()`, including its bounded retry — a
    /// backstop for a writer that does not take the lock and for a
    /// concurrent attach of the same brand-new pivot row.
    pub async fn set_primary_unit(&self, unit_id: i64) -> laravel::Result<()> {
        let mut attempt = 0;
        loop {
            attempt += 1;
            match self.set_primary_unit_once(unit_id).await {
                Ok(()) => return Ok(()),
                Err(error) if db::is_unique_violation(&error) && attempt < 2 => continue,
                Err(error) => return Err(error),
            }
        }
    }

    async fn set_primary_unit_once(&self, unit_id: i64) -> laravel::Result<()> {
        db::transaction(async |_| {
            // The users-row lock serializes every writer for this user,
            // including the first switch on a user with no pivot rows.
            let _locked_user: Option<i64> = db::table("users")
                .filter(col("id").eq(self.id))
                .lock_for_update()
                .value("id")
                .await?;

            // Deliberately predicate-free: under READ COMMITTED a
            // `where is_primary = true` re-evaluates against the row
            // the competing transaction committed and can lock nothing,
            // which would leave the race intact. Lock in id order.
            let _locked_rows: Vec<i64> = db::table("user_units")
                .filter(col("user_id").eq(self.id))
                .order_by("id")
                .lock_for_update()
                .pluck("id")
                .await?;

            let current: Vec<i64> = self
                .units()
                .query()
                .filter(UserUnit::is_primary.eq(true))
                .pluck(Unit::id)
                .await?;
            if !current.is_empty() {
                for id in current {
                    self.units()
                        .update_join_row(id, joined!(UserUnit { is_primary: false }))
                        .await?;
                }
            }

            if !self.units().query().filter(Unit::id.eq(unit_id)).exists().await? {
                self.units()
                    .attach((
                        unit_id,
                        joined!(UserUnit {
                            role: "staff",
                            is_primary: false
                        }),
                    ))
                    .await?;
            }

            self.units()
                .update_join_row(unit_id, joined!(UserUnit { is_primary: true }))
                .await?;

            Ok(())
        })
        .await
    }
}

/// One row of the `user_units` pivot: which units a user belongs to
/// and which one is primary. Mirrors h-dashboard's pivot columns
/// (`role`, `is_primary`, timestamps); `role` is `responsible |
/// staff` with a database default of `staff`, and `is_primary`
/// defaults to `false` — only `User::set_primary_unit` may set it
/// to `true`.
#[join_row(table = "user_units")]
pub struct UserUnit {
    pub role: String,
    #[default]
    pub is_primary: bool,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

#[factory(User)]
pub struct UserFactory;

impl UserFactory {
    fn definition(fake: &mut Faker) -> impl IntoCreate<User> {
        create!(User {
            // Same rule as PersonFactory: a valid check digit, so the
            // code passes `national_code::is_valid_national_code`.
            // Tests that need a matching person row must create the
            // Person first and override `n_code` with its code.
            n_code: national_code::with_check_digit(fake.number(100_000_000..1_000_000_000) as u32),
            password: "password",
        })
    }
}

/// Authorization for user and role administration, backed by Spatie
/// permissions.
///
/// h-dashboard gates its user/role administration behind `manage_users`
/// and `manage_roles`; these abilities check the same grants in Rust.
/// There is deliberately no super-admin bypass here: the permission
/// middleware and the policies both fail closed, and an unknown
/// permission denies instead of erroring (see
/// `crate::support::authorization`).
pub struct UserPolicy;

#[policy]
impl UserPolicy {
    pub async fn manage_users(user: &User) -> laravel::Result<bool> {
        authorization::has_permission(user, "manage_users").await
    }

    pub async fn manage_roles(user: &User) -> laravel::Result<bool> {
        authorization::has_permission(user, "manage_roles").await
    }
}
