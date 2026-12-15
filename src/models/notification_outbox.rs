use laravel::db::Json;
use laravel::model::{BelongsTo, Faker, IntoCreate, create, factory, model};
use laravel::time::Timestamp;

use crate::models::User;

/// One queued notification event (tickets section, task 1 of 14,
/// migration `000011`).
///
/// rust-health has no notification delivery yet, so transitions
/// (tasks 4 and 6–9) write the event here inside the same
/// transaction as the state change: a committed transition always
/// leaves its event behind, and a rollback sends nothing. Real
/// delivery (in-app/push) is a later section and owns the
/// `pending → sent | failed` lifecycle, `attempts`,
/// `next_attempt_at` and `last_error`. Deleting the recipient
/// cascades their pending rows away.
#[model(table = "notification_outbox")]
pub struct NotificationOutbox {
    pub id: i64,
    /// `created | assigned | accepted | completed | rejected |
    /// forwarded | comment | mention | reaction` (CHECK).
    pub event: String,
    pub recipient_user_id: i64,
    pub payload: Json<serde_json::Value>,
    /// `pending | sent | failed` (CHECK); database default `pending`.
    #[default]
    pub status: String,
    /// Delivery attempts so far; database default 0.
    #[default]
    pub attempts: i32,
    pub next_attempt_at: Option<Timestamp>,
    pub sent_at: Option<Timestamp>,
    pub last_error: Option<String>,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,

    /// Who the notification is for
    /// (`notification_outbox.recipient_user_id` → `users.id`,
    /// cascade on delete).
    #[belongs_to(foreign_key = "recipient_user_id")]
    pub recipient: BelongsTo<User>,
}

impl NotificationOutbox {
    /// The whole event vocabulary, in lifecycle order.
    pub const EVENTS: [&'static str; 9] = [
        "created",
        "assigned",
        "accepted",
        "completed",
        "rejected",
        "forwarded",
        "comment",
        "mention",
        "reaction",
    ];

    pub const STATUS_PENDING: &'static str = "pending";
    pub const STATUS_SENT: &'static str = "sent";
    pub const STATUS_FAILED: &'static str = "failed";
}

#[factory(NotificationOutbox)]
pub struct NotificationOutboxFactory;

impl NotificationOutboxFactory {
    fn definition(_fake: &mut Faker) -> impl IntoCreate<NotificationOutbox> {
        create!(NotificationOutbox {
            event: "created".to_string(),
            // A standalone factory user has no person row, so the
            // `users.n_code` FK rejects it — callers must supply a
            // real user (`for_(NotificationOutbox::recipient, &user)`).
            recipient: User::factory(),
            payload: Json(serde_json::json!({})),
        })
    }
}
