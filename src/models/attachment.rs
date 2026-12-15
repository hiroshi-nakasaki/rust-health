use laravel::model::{BelongsTo, Faker, IntoCreate, create, factory, model};
use laravel::time::Timestamp;

use crate::models::{TaskActivity, Ticket, User};

/// One file attached to a ticket (tickets section, task 1 of 14,
/// migration `000011`), mirroring h-dashboard's `Attachment`.
///
/// Data layer only: upload handling, file-name normalization, the
/// 5-files / 5 MB caps and the private-disk download are task 10 of
/// 14. Deleting the ticket cascades to its attachment rows (the
/// files themselves are removed after commit by task 5/10); the
/// uploader is RESTRICT so a file keeps its owner.
#[model(table = "attachments")]
pub struct Attachment {
    pub id: i64,
    pub ticket_id: i64,
    pub user_id: i64,
    pub file_path: String,
    pub file_name: String,
    pub file_size: i64,
    pub activity_id: Option<i64>,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,

    /// The ticket the file belongs to (cascade on ticket delete).
    #[belongs_to(foreign_key = "ticket_id")]
    pub ticket: BelongsTo<Ticket>,
    /// The uploader (`attachments.user_id` → `users.id`, RESTRICT).
    #[belongs_to(foreign_key = "user_id")]
    pub user: BelongsTo<User>,
    /// The activity the upload belonged to, when there is one
    /// (`attachments.activity_id` → `task_activities.id`, SET NULL).
    #[belongs_to(foreign_key = "activity_id")]
    pub activity: BelongsTo<Option<TaskActivity>>,
}

#[factory(Attachment)]
pub struct AttachmentFactory;

impl AttachmentFactory {
    fn definition(fake: &mut Faker) -> impl IntoCreate<Attachment> {
        let name = format!("{}.pdf", fake.word());
        create!(Attachment {
            ticket: Ticket::factory(),
            // A standalone factory user has no person row, so the
            // `users.n_code` FK rejects it — callers must supply a
            // real user (`for_(Attachment::user, &user)`).
            user: User::factory(),
            file_path: format!("attachments/{name}"),
            file_name: name,
            file_size: 1024,
        })
    }
}
