use app::models::{
    Attachment, IdempotencyKey, NotificationOutbox, Person, TaskActivity, Ticket, TicketComment, TicketCommentReaction,
    Unit, User,
};
use app::seeders::sample_tickets;
use laravel::db::{self, Json};
use laravel::model::create;
use laravel::testing::prelude::*;
use laravel::time::ToSpan;

// Tickets section, task 1 of 14: migration `000011` + the seven
// models. Data layer only — no endpoint, policy, ability or state
// machine exists yet, so none is tested here.

async fn make_user() -> laravel::Result<User> {
    let person = Person::factory().create().await?;
    create!(User::factory() {
        n_code: person.n_code,
        password: "password",
    })
    .await
}

async fn make_unit() -> laravel::Result<Unit> {
    create!(Unit {
        name: "واحد مقصد".to_string(),
        can_receive_tickets: true,
    })
    .await
}

async fn make_ticket(creator: &User, unit: &Unit, code: &str) -> laravel::Result<Ticket> {
    create!(Ticket {
        ticket_code: code.to_string(),
        user_id: Some(creator.id),
        unit_id: unit.id,
        subject: "موضوع تیکت".to_string(),
        content: "متن تیکت".to_string(),
    })
    .await
}

#[laravel::test]
async fn factory_defaults_and_code_shape(_app: Application) -> laravel::Result<()> {
    let ticket = Ticket::factory().create().await?;

    assert_eq!(ticket.status, Ticket::STATUS_CREATED);
    assert_eq!(ticket.priority, Ticket::PRIORITY_NORMAL);
    assert_eq!(ticket.version, 1);
    assert_eq!(ticket.user_id, None);
    assert_eq!(ticket.current_assignee_id, None);
    assert!(ticket.is_open());
    assert!(!ticket.is_closed());

    // `T-` + 8 uppercase alphanumerics, from the factory and from
    // the generator the create endpoint will use.
    for code in std::iter::once(ticket.ticket_code.clone()).chain((0..100).map(|_| Ticket::generate_code())) {
        assert_eq!(code.len(), 10, "bad code {code}");
        assert!(code.starts_with("T-"), "bad code {code}");
        assert!(
            code[2..].chars().all(|c| c.is_ascii_uppercase() || c.is_ascii_digit()),
            "bad code {code}"
        );
    }

    // The bounded-retry generator never returns a taken code.
    let generated = Ticket::generate_unique_code().await?;
    assert!(generated.is_some_and(|code| code != ticket.ticket_code));

    Ok(())
}

#[laravel::test]
async fn relations_round_trip(_app: Application) -> laravel::Result<()> {
    let creator = make_user().await?;
    let assignee = make_user().await?;
    let unit = make_unit().await?;

    let ticket = create!(Ticket {
        ticket_code: "T-RELATE01".to_string(),
        user_id: Some(creator.id),
        unit_id: unit.id,
        subject: "ارتباط‌ها".to_string(),
        content: "متن".to_string(),
        priority: Ticket::PRIORITY_URGENT.to_string(),
        status: Ticket::STATUS_FORWARDED.to_string(),
        current_assignee_id: Some(assignee.id),
    })
    .await?;

    let activity = create!(TaskActivity {
        ticket_id: ticket.id,
        user_id: creator.id,
        action: "created".to_string(),
        description: "تیکت ثبت شد.".to_string(),
    })
    .await?;
    create!(Attachment {
        ticket_id: ticket.id,
        user_id: creator.id,
        file_path: "attachments/report.pdf".to_string(),
        file_name: "report.pdf".to_string(),
        file_size: 2048,
        activity_id: Some(activity.id),
    })
    .await?;
    create!(TicketComment {
        ticket_id: ticket.id,
        user_id: assignee.id,
        body: "در حال بررسی است.".to_string(),
    })
    .await?;

    let loaded = Ticket::query()
        .with((
            Ticket::creator,
            Ticket::unit,
            Ticket::current_assignee,
            Ticket::activities,
            Ticket::attachments,
            Ticket::comments,
        ))
        .find_or_fail(ticket.id)
        .await?;
    assert_eq!(loaded.creator.as_ref().map(|user| user.id), Some(creator.id));
    assert_eq!(loaded.unit.id, unit.id);
    assert_eq!(loaded.current_assignee.as_ref().map(|user| user.id), Some(assignee.id));
    assert_eq!(loaded.activities.len(), 1);
    assert_eq!(loaded.activities[0].id, activity.id);
    assert_eq!(loaded.attachments.len(), 1);
    assert_eq!(loaded.attachments[0].activity_id, Some(activity.id));
    assert_eq!(loaded.comments.len(), 1);

    // Reverse relations on User and Unit see the same rows.
    assert_eq!(creator.created_tickets().get().await?.len(), 1);
    assert_eq!(assignee.assigned_tickets().get().await?.len(), 1);
    assert_eq!(unit.tickets().get().await?.len(), 1);
    assert_eq!(creator.task_activities().get().await?.len(), 1);
    assert_eq!(creator.attachments().get().await?.len(), 1);
    assert_eq!(assignee.ticket_comments().get().await?.len(), 1);

    Ok(())
}

#[laravel::test]
async fn ticket_code_is_unique(_app: Application) -> laravel::Result<()> {
    let creator = make_user().await?;
    let unit = make_unit().await?;
    make_ticket(&creator, &unit, "T-DUPCODE1").await?;

    let duplicate = make_ticket(&creator, &unit, "T-DUPCODE1").await;
    assert!(duplicate.is_err());
    assert_eq!(Ticket::query().get().await?.len(), 1);

    Ok(())
}

#[laravel::test]
async fn check_constraints_reject_invalid_values(_app: Application) -> laravel::Result<()> {
    let creator = make_user().await?;
    let unit = make_unit().await?;

    // The legacy priority vocabulary (`medium`/`high`) is rejected:
    // only low|normal|urgent exist.
    for priority in ["high", "medium", ""] {
        let bad = create!(Ticket {
            ticket_code: "T-BADPRIO1".to_string(),
            user_id: Some(creator.id),
            unit_id: unit.id,
            subject: "x".to_string(),
            content: "x".to_string(),
            priority: priority.to_string(),
        })
        .await;
        assert!(bad.is_err(), "priority {priority:?} must be rejected");
    }

    let bad_status = create!(Ticket {
        ticket_code: "T-BADSTAT1".to_string(),
        user_id: Some(creator.id),
        unit_id: unit.id,
        subject: "x".to_string(),
        content: "x".to_string(),
        status: "open".to_string(),
    })
    .await;
    assert!(bad_status.is_err());

    // version starts at 1 and can never drop below it.
    let bad_version = create!(Ticket {
        ticket_code: "T-BADVER01".to_string(),
        user_id: Some(creator.id),
        unit_id: unit.id,
        subject: "x".to_string(),
        content: "x".to_string(),
        version: 0,
    })
    .await;
    assert!(bad_version.is_err());

    let ticket = make_ticket(&creator, &unit, "T-CHECK001").await?;
    let bad_event = create!(TicketComment {
        ticket_id: ticket.id,
        user_id: creator.id,
        body: "x".to_string(),
        is_system: true,
        system_event: Some("closed".to_string()),
    })
    .await;
    assert!(bad_event.is_err());

    let bad_outbox = create!(NotificationOutbox {
        event: "ping".to_string(),
        recipient_user_id: creator.id,
        payload: Json(serde_json::json!({})),
    })
    .await;
    assert!(bad_outbox.is_err());

    assert_eq!(Ticket::query().get().await?.len(), 1);
    Ok(())
}

#[laravel::test]
async fn foreign_key_behaviour(_app: Application) -> laravel::Result<()> {
    let creator = make_user().await?;
    let assignee = make_user().await?;
    let unit = make_unit().await?;

    let ticket = create!(Ticket {
        ticket_code: "T-FKTEST01".to_string(),
        user_id: Some(creator.id),
        unit_id: unit.id,
        subject: "FK".to_string(),
        content: "متن".to_string(),
        current_assignee_id: Some(assignee.id),
    })
    .await?;

    // A unit holding tickets cannot be hard-deleted (RESTRICT).
    assert!(unit.clone().delete().await.is_err());
    assert!(Unit::query().find(unit.id).await?.is_some());

    // Deleting the assignee account nulls the assignment, the
    // ticket itself survives.
    assignee.delete().await?;
    let reloaded = Ticket::query().find_or_fail(ticket.id).await?;
    assert_eq!(reloaded.current_assignee_id, None);
    assert_eq!(reloaded.user_id, Some(creator.id));

    // Same for the creator (no activity/comment rows reference this
    // creator, so nothing RESTRICTs the delete).
    creator.delete().await?;
    let reloaded = Ticket::query().find_or_fail(ticket.id).await?;
    assert_eq!(reloaded.user_id, None);

    Ok(())
}

#[laravel::test]
async fn deleting_a_ticket_cascades_to_dependents(_app: Application) -> laravel::Result<()> {
    let creator = make_user().await?;
    let unit = make_unit().await?;
    let ticket = make_ticket(&creator, &unit, "T-CASCADE1").await?;

    let activity = create!(TaskActivity {
        ticket_id: ticket.id,
        user_id: creator.id,
        action: "created".to_string(),
        description: "ثبت شد.".to_string(),
    })
    .await?;
    let attachment = create!(Attachment {
        ticket_id: ticket.id,
        user_id: creator.id,
        file_path: "attachments/a.pdf".to_string(),
        file_name: "a.pdf".to_string(),
        file_size: 10,
        activity_id: Some(activity.id),
    })
    .await?;
    let comment = create!(TicketComment {
        ticket_id: ticket.id,
        user_id: creator.id,
        body: "کامنت".to_string(),
    })
    .await?;
    let reaction = create!(TicketCommentReaction {
        comment_id: comment.id,
        user_id: creator.id,
        reaction: "👍".to_string(),
    })
    .await?;

    ticket.delete().await?;

    assert!(TaskActivity::query().find(activity.id).await?.is_none());
    assert!(Attachment::query().find(attachment.id).await?.is_none());
    assert!(TicketComment::query().find(comment.id).await?.is_none());
    assert!(TicketCommentReaction::query().find(reaction.id).await?.is_none());

    Ok(())
}

#[laravel::test]
async fn comment_tree_soft_delete_and_reaction_uniqueness(_app: Application) -> laravel::Result<()> {
    let creator = make_user().await?;
    let unit = make_unit().await?;
    let ticket = make_ticket(&creator, &unit, "T-COMMENT1").await?;

    let parent = create!(TicketComment {
        ticket_id: ticket.id,
        user_id: creator.id,
        body: "پرسش".to_string(),
    })
    .await?;
    let reply = create!(TicketComment {
        ticket_id: ticket.id,
        user_id: creator.id,
        parent_id: Some(parent.id),
        body: "پاسخ".to_string(),
    })
    .await?;
    let deleted = create!(TicketComment {
        ticket_id: ticket.id,
        user_id: creator.id,
        body: "حذف‌شده".to_string(),
        deleted_at: Some(laravel::now()),
    })
    .await?;

    let loaded_parent = TicketComment::query()
        .with(TicketComment::children)
        .find_or_fail(parent.id)
        .await?;
    assert_eq!(loaded_parent.children.len(), 1);
    assert_eq!(loaded_parent.children[0].id, reply.id);

    // Soft delete is column-only: the row is still there, and only
    // an explicit `deleted_at IS NULL` filter hides it.
    assert_eq!(TicketComment::query().get().await?.len(), 3);
    let visible = TicketComment::query()
        .filter(TicketComment::deleted_at.is_null())
        .get()
        .await?;
    assert_eq!(visible.len(), 2);
    assert!(visible.iter().all(|comment| comment.id != deleted.id));

    // One user, one identical reaction per comment.
    create!(TicketCommentReaction {
        comment_id: parent.id,
        user_id: creator.id,
        reaction: "👍".to_string(),
    })
    .await?;
    let duplicate = create!(TicketCommentReaction {
        comment_id: parent.id,
        user_id: creator.id,
        reaction: "👍".to_string(),
    })
    .await;
    assert!(duplicate.is_err());
    // A different reaction from the same user is fine.
    create!(TicketCommentReaction {
        comment_id: parent.id,
        user_id: creator.id,
        reaction: "❤️".to_string(),
    })
    .await?;

    Ok(())
}

#[laravel::test]
async fn outbox_defaults_and_idempotency_uniqueness(_app: Application) -> laravel::Result<()> {
    let user = make_user().await?;

    let outbox = create!(NotificationOutbox {
        event: "created".to_string(),
        recipient_user_id: user.id,
        payload: Json(serde_json::json!({ "ticket_id": 1 })),
    })
    .await?;
    assert_eq!(outbox.status, NotificationOutbox::STATUS_PENDING);
    assert_eq!(outbox.attempts, 0);
    assert_eq!(outbox.sent_at, None);
    assert_eq!(outbox.recipient_user_id, user.id);
    assert_eq!(user.notification_outbox().get().await?.len(), 1);

    let key = create!(IdempotencyKey {
        user_id: user.id,
        route: "POST /api/v1/tickets".to_string(),
        key_value: "client-key-123".to_string(),
        request_hash: "a".repeat(64),
        expires_at: laravel::now() + 24.hours(),
    })
    .await?;
    assert_eq!(key.response_status, None);
    assert_eq!(key.response_body, None);

    // Same (user, route, key) collides even with another body hash.
    let duplicate = create!(IdempotencyKey {
        user_id: user.id,
        route: "POST /api/v1/tickets".to_string(),
        key_value: "client-key-123".to_string(),
        request_hash: "b".repeat(64),
        expires_at: laravel::now() + 24.hours(),
    })
    .await;
    assert!(duplicate.is_err());

    // The same key on another route is a different row.
    create!(IdempotencyKey {
        user_id: user.id,
        route: "POST /api/v1/tickets/1/comments".to_string(),
        key_value: "client-key-123".to_string(),
        request_hash: "a".repeat(64),
        expires_at: laravel::now() + 24.hours(),
    })
    .await?;
    assert_eq!(user.idempotency_keys().get().await?.len(), 2);

    Ok(())
}

#[laravel::test]
async fn open_and_closed_predicates(_app: Application) -> laravel::Result<()> {
    let creator = make_user().await?;
    let unit = make_unit().await?;

    for (index, status) in Ticket::STATUSES.iter().enumerate() {
        let ticket = create!(Ticket {
            ticket_code: format!("T-PRED{index:04}"),
            user_id: Some(creator.id),
            unit_id: unit.id,
            subject: "x".to_string(),
            content: "x".to_string(),
            status: status.to_string(),
        })
        .await?;
        let expect_open = Ticket::OPEN_STATUSES.contains(status);
        assert_eq!(ticket.is_open(), expect_open, "status {status}");
        assert_eq!(ticket.is_closed(), !expect_open, "status {status}");
    }

    // Archived is closed even though archiving keeps the status —
    // including on an otherwise-open status.
    let archived = create!(Ticket {
        ticket_code: "T-ARCHIVED".to_string(),
        user_id: Some(creator.id),
        unit_id: unit.id,
        subject: "x".to_string(),
        content: "x".to_string(),
        status: Ticket::STATUS_COMPLETED.to_string(),
        archived_at: Some(laravel::now()),
    })
    .await?;
    assert!(archived.is_closed());
    assert!(!archived.is_open());

    Ok(())
}

#[laravel::test]
async fn schema_has_exactly_the_planned_columns_and_indexes(_app: Application) -> laravel::Result<()> {
    // PostgreSQL is the only supported database (see Cargo.toml
    // features), so information_schema / pg_indexes are available.
    let rows = db::query!(
        "SELECT table_name, column_name
         FROM information_schema.columns
         WHERE table_name IN ('tickets', 'task_activities', 'attachments',
                              'ticket_comments', 'ticket_comment_reactions',
                              'notification_outbox', 'idempotency_keys')
         ORDER BY table_name, ordinal_position"
    )
    .select()
    .await?;

    let mut columns: std::collections::HashMap<String, Vec<String>> = Default::default();
    for row in &rows {
        columns
            .entry(row.try_get::<String>("table_name")?)
            .or_default()
            .push(row.try_get::<String>("column_name")?);
    }

    let expect = |table: &str, names: &[&str]| {
        assert_eq!(
            columns
                .get(table)
                .map(|cols| { cols.iter().map(String::as_str).collect::<Vec<_>>() }),
            Some(names.to_vec()),
            "columns of {table}"
        );
    };
    // No task_id/schedule_id (todos section) and no body_html.
    expect(
        "tickets",
        &[
            "id",
            "ticket_code",
            "user_id",
            "unit_id",
            "subject",
            "content",
            "priority",
            "status",
            "current_assignee_id",
            "deadline",
            "accepted_at",
            "completed_at",
            "archived_at",
            "version",
            "created_at",
            "updated_at",
        ],
    );
    expect(
        "task_activities",
        &[
            "id",
            "ticket_id",
            "user_id",
            "action",
            "description",
            "to_unit_id",
            "is_internal",
            "created_at",
            "updated_at",
        ],
    );
    expect(
        "attachments",
        &[
            "id",
            "ticket_id",
            "user_id",
            "file_path",
            "file_name",
            "file_size",
            "activity_id",
            "created_at",
            "updated_at",
        ],
    );
    expect(
        "ticket_comments",
        &[
            "id",
            "ticket_id",
            "user_id",
            "parent_id",
            "body",
            "is_system",
            "system_event",
            "deleted_at",
            "created_at",
            "updated_at",
        ],
    );
    expect(
        "ticket_comment_reactions",
        &["id", "comment_id", "user_id", "reaction", "created_at", "updated_at"],
    );
    expect(
        "notification_outbox",
        &[
            "id",
            "event",
            "recipient_user_id",
            "payload",
            "status",
            "attempts",
            "next_attempt_at",
            "sent_at",
            "last_error",
            "created_at",
            "updated_at",
        ],
    );
    expect(
        "idempotency_keys",
        &[
            "id",
            "user_id",
            "route",
            "key",
            "request_hash",
            "response_status",
            "response_body",
            "expires_at",
            "created_at",
            "updated_at",
        ],
    );

    let index_rows = db::query!(
        "SELECT indexdef FROM pg_indexes
         WHERE tablename IN ('tickets', 'task_activities', 'attachments',
                             'ticket_comments', 'ticket_comment_reactions',
                             'notification_outbox', 'idempotency_keys')"
    )
    .select()
    .await?;
    let defs: Vec<String> = index_rows
        .iter()
        .map(|row| row.try_get::<String>("indexdef"))
        .collect::<laravel::Result<Vec<_>>>()?;
    let has = |needle: &str| defs.iter().any(|def| def.contains(needle));

    // The plan's required indexes.
    assert!(has("(unit_id, status)"), "missing tickets unit/status: {defs:?}");
    assert!(
        has("(current_assignee_id, status)"),
        "missing tickets assignee/status: {defs:?}"
    );
    assert!(
        has("(ticket_id, parent_id, created_at)"),
        "missing comments tree index: {defs:?}"
    );
    // Uniqueness: ticket_code, reaction triple, idempotency triple.
    assert!(
        defs.iter()
            .any(|def| def.contains("UNIQUE") && def.contains("(ticket_code)")),
        "missing unique ticket_code: {defs:?}"
    );
    assert!(
        defs.iter()
            .any(|def| def.contains("UNIQUE") && def.contains("(comment_id, user_id, reaction)")),
        "missing unique reaction triple: {defs:?}"
    );
    assert!(
        defs.iter()
            .any(|def| def.contains("UNIQUE") && def.contains("(user_id, route, key)")),
        "missing unique idempotency triple: {defs:?}"
    );
    // Expiry sweep + outbox worker scan.
    assert!(has("(expires_at)"), "missing expires_at index: {defs:?}");
    assert!(has("(status, next_attempt_at)"), "missing outbox scan index: {defs:?}");

    Ok(())
}

#[laravel::test]
async fn sample_tickets_seeder_is_idempotent(_app: Application) -> laravel::Result<()> {
    make_unit().await?;

    sample_tickets().await?;
    sample_tickets().await?;

    let tickets = Ticket::query().get().await?;
    assert_eq!(tickets.len(), 5);
    let mut statuses: Vec<&str> = tickets.iter().map(|ticket| ticket.status.as_str()).collect();
    statuses.sort_unstable();
    let mut expected: Vec<&str> = Ticket::STATUSES.to_vec();
    expected.sort_unstable();
    assert_eq!(statuses, expected);
    for priority in Ticket::PRIORITIES {
        assert!(
            tickets.iter().any(|ticket| ticket.priority == priority),
            "no sample ticket with priority {priority}"
        );
    }
    assert_eq!(TaskActivity::query().get().await?.len(), 5);
    assert_eq!(TicketComment::query().get().await?.len(), 1);

    Ok(())
}
