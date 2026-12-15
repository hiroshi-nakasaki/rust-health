use laravel::model::{BelongsTo, Faker, HasMany, IntoCreate, create, factory, model};
use laravel::time::Timestamp;

use crate::models::{Ticket, User};

/// One comment on a ticket (tickets section, task 1 of 14,
/// migration `000011`), mirroring h-dashboard's `TicketComment`:
/// a reply tree via `parent_id`, system rows for lifecycle events,
/// and column-only soft delete.
///
/// There is deliberately no `body_html` (being removed in
/// h-dashboard, never in the API). Soft delete is the `deleted_at`
/// column only — laravel-rust 0.1.4 has no automatic filtering, so
/// every query (including the `Ticket::comments` relation) must
/// filter `TicketComment::deleted_at.is_null()` explicitly, and
/// "deleting" a comment means setting the column. The parent must
/// belong to the same ticket; that rule is enforced by the comment
/// service in task 8, not by a composite FK.
#[model(table = "ticket_comments")]
pub struct TicketComment {
    pub id: i64,
    pub ticket_id: i64,
    pub user_id: i64,
    pub parent_id: Option<i64>,
    pub body: String,
    /// Database default `false`; `create!` may omit it.
    #[default]
    pub is_system: bool,
    /// `assigned | accepted | completed | reopened | forwarded`
    /// (CHECK) on system rows, NULL on human comments.
    pub system_event: Option<String>,
    pub deleted_at: Option<Timestamp>,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,

    /// The ticket the comment belongs to (cascade on ticket delete).
    #[belongs_to(foreign_key = "ticket_id")]
    pub ticket: BelongsTo<Ticket>,
    /// The author (`ticket_comments.user_id` → `users.id`, RESTRICT).
    #[belongs_to(foreign_key = "user_id")]
    pub user: BelongsTo<User>,
    /// The parent comment in the reply tree (self-reference,
    /// cascade on hard delete).
    #[belongs_to(foreign_key = "parent_id")]
    pub parent: BelongsTo<Option<TicketComment>>,
    /// Direct replies (`ticket_comments.parent_id` → this comment).
    /// Soft-deleted replies are NOT filtered out automatically.
    #[has_many(foreign_key = "parent_id")]
    pub children: HasMany<TicketComment>,
    /// Reactions on this comment
    /// (`ticket_comment_reactions.comment_id` → this comment).
    #[has_many(foreign_key = "comment_id")]
    pub reactions: HasMany<TicketCommentReaction>,
}

#[factory(TicketComment)]
pub struct TicketCommentFactory;

impl TicketCommentFactory {
    fn definition(fake: &mut Faker) -> impl IntoCreate<TicketComment> {
        create!(TicketComment {
            ticket: Ticket::factory(),
            // A standalone factory user has no person row, so the
            // `users.n_code` FK rejects it — callers must supply a
            // real user (`for_(TicketComment::user, &user)`).
            user: User::factory(),
            body: fake.word(),
        })
    }
}

/// One reaction on a ticket comment (tickets section, task 1 of 14),
/// mirroring h-dashboard's `TicketCommentReaction`. The
/// `(comment_id, user_id, reaction)` triple is unique, so the same
/// user cannot stack the same reaction twice; deleting the comment
/// or the account cascades the reaction away.
#[model(table = "ticket_comment_reactions")]
pub struct TicketCommentReaction {
    pub id: i64,
    pub comment_id: i64,
    pub user_id: i64,
    pub reaction: String,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,

    /// The comment reacted to (cascade on comment delete).
    #[belongs_to(foreign_key = "comment_id")]
    pub comment: BelongsTo<TicketComment>,
    /// The reacting user (cascade on account delete).
    #[belongs_to(foreign_key = "user_id")]
    pub user: BelongsTo<User>,
}

#[factory(TicketCommentReaction)]
pub struct TicketCommentReactionFactory;

impl TicketCommentReactionFactory {
    fn definition(_fake: &mut Faker) -> impl IntoCreate<TicketCommentReaction> {
        create!(TicketCommentReaction {
            comment: TicketComment::factory(),
            // A standalone factory user has no person row, so the
            // `users.n_code` FK rejects it — callers must supply a
            // real user (`for_(TicketCommentReaction::user, &user)`).
            user: User::factory(),
            reaction: "👍".to_string(),
        })
    }
}
