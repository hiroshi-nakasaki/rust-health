use laravel::model::{BelongsTo, Faker, HasMany, IntoCreate, create, factory, model};
use laravel::time::Timestamp;

use crate::models::{Attachment, Ticket, Unit, User};

/// One history row of a ticket (tickets section, task 1 of 14,
/// migration `000011`), mirroring h-dashboard's `TaskActivity`:
/// who did what, the human description, the forward target unit
/// when there is one, and whether the row is internal-only.
///
/// `action` deliberately has no CHECK: h-dashboard's vocabulary is
/// open (`created`/`assigned`/`accepted`/`completed`/`rejected`/
/// `forwarded` and more), so the transition service (tasks 6–7)
/// owns it instead of the schema inventing a closed list.
/// Attachments uploaded with a transition point at that transition's
/// activity row, not at `activity_id = NULL`.
#[model(table = "task_activities")]
pub struct TaskActivity {
    pub id: i64,
    pub ticket_id: i64,
    pub user_id: i64,
    pub action: String,
    pub description: String,
    pub to_unit_id: Option<i64>,
    /// Database default `false`; `create!` may omit it.
    #[default]
    pub is_internal: bool,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,

    /// The ticket this row belongs to (cascade on ticket delete).
    #[belongs_to(foreign_key = "ticket_id")]
    pub ticket: BelongsTo<Ticket>,
    /// The actor (`task_activities.user_id` → `users.id`, RESTRICT:
    /// history keeps its actor).
    #[belongs_to(foreign_key = "user_id")]
    pub user: BelongsTo<User>,
    /// The forward target unit, when the action forwarded the
    /// ticket (`task_activities.to_unit_id` → `units.id`, SET NULL).
    #[belongs_to(foreign_key = "to_unit_id")]
    pub to_unit: BelongsTo<Option<Unit>>,
    /// Files uploaded with this activity
    /// (`attachments.activity_id` → this row, SET NULL on delete).
    #[has_many(foreign_key = "activity_id")]
    pub attachments: HasMany<Attachment>,
}

#[factory(TaskActivity)]
pub struct TaskActivityFactory;

impl TaskActivityFactory {
    fn definition(fake: &mut Faker) -> impl IntoCreate<TaskActivity> {
        create!(TaskActivity {
            ticket: Ticket::factory(),
            // A standalone factory user has no person row, so the
            // `users.n_code` FK rejects it — callers must supply a
            // real user (`for_(TaskActivity::user, &user)`).
            user: User::factory(),
            action: "created".to_string(),
            description: fake.word(),
        })
    }
}
