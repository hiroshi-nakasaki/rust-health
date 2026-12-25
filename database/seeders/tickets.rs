//! Sample tickets for a demo/dev database (tickets section, task 1
//! of 14). A separate seeder — `laravel db:seed --seeder=sample_tickets`
//! — not part of the default `database` seeder, like
//! `sample_persons`.
//!
//! Re-running is safe: the two sample accounts are found by
//! `n_code`, each ticket by its fixed `ticket_code`, and the sample
//! activity/comment by their ticket + action/body, so a second run
//! changes nothing. Tickets land on seeded units that can receive
//! tickets (`can_receive_tickets = true`, active); the units seeder
//! leaves that flag off everywhere, so when no unit can receive yet
//! this dev-only seeder switches it on for the first three active
//! units — that is the point of sample data, and it never touches a
//! database that already has receiving units. With no units at all
//! there is nowhere for a ticket to go, so the seeder is a no-op
//! (run the units seeder first).

use laravel::db::{self, col, seeder, values};
use laravel::model::create;

use crate::models::{Person, TaskActivity, Ticket, TicketComment, Unit, User};
use crate::support::national_code;

/// One sample ticket: fixed code (the idempotency key), a spread of
/// status/priority, and which of the sample accounts is assignee.
pub struct SampleTicket {
    pub ticket_code: &'static str,
    pub subject: &'static str,
    pub content: &'static str,
    pub priority: &'static str,
    pub status: &'static str,
    pub assigned: bool,
}

/// Five sample tickets: every status once, every priority at least
/// once. Codes keep the real `T-` + 8 shape.
pub const SAMPLE_TICKETS: [SampleTicket; 5] = [
    SampleTicket {
        ticket_code: "T-SAMPLE01",
        subject: "خرابی پرینتر واحد",
        content: "پرینتر واحد از صبح کار نمی‌کند و چراغ خطا روشن است.",
        priority: Ticket::PRIORITY_LOW,
        status: Ticket::STATUS_CREATED,
        assigned: false,
    },
    SampleTicket {
        ticket_code: "T-SAMPLE02",
        subject: "درخواست نصب نرم‌افزار",
        content: "برای سیستم جدید واحد، نصب نرم‌افزارهای اداری لازم است.",
        priority: Ticket::PRIORITY_NORMAL,
        status: Ticket::STATUS_FORWARDED,
        assigned: true,
    },
    SampleTicket {
        ticket_code: "T-SAMPLE03",
        subject: "قطع شبکه داخلی",
        content: "شبکه داخلی ساختمان از ساعت نه قطع شده است.",
        priority: Ticket::PRIORITY_URGENT,
        status: Ticket::STATUS_ACCEPTED,
        assigned: true,
    },
    SampleTicket {
        ticket_code: "T-SAMPLE04",
        subject: "به‌روزرسانی آنتی‌ویروس",
        content: "آنتی‌ویروس سیستم‌های واحد به‌روز شد.",
        priority: Ticket::PRIORITY_NORMAL,
        status: Ticket::STATUS_COMPLETED,
        assigned: true,
    },
    SampleTicket {
        ticket_code: "T-SAMPLE05",
        subject: "درخواست تکراری",
        content: "این درخواست قبلاً با تیکت دیگری ثبت شده بود.",
        priority: Ticket::PRIORITY_LOW,
        status: Ticket::STATUS_REJECTED,
        assigned: false,
    },
];

/// Find-or-create one sample account (person + user) by the nine
/// digits its national code is built from, like `sample_persons`.
async fn sample_user(code_prefix: u32, f_name: &str, l_name: &str) -> laravel::Result<User> {
    let n_code = national_code::with_check_digit(code_prefix);
    Person::first_or_create(
        Person::n_code.eq(n_code.clone()),
        create!(Person {
            n_code: n_code.clone(),
            f_name: f_name.to_string(),
            l_name: l_name.to_string(),
        }),
    )
    .await?;
    User::first_or_create(
        User::n_code.eq(n_code.clone()),
        create!(User::factory() {
            n_code,
            password: "password",
        }),
    )
    .await
}

/// Seed the five `SAMPLE_TICKETS` with a `created` activity each
/// and one sample comment on the first ticket.
///
/// Sample/demo data, so the production guard runs first — before
/// any row or flag is touched — and a production run is refused
/// with an explicit error and creates nothing (upstream sync task
/// 6 of 6, h-dashboard #2353; see
/// `super::ensure_sample_seeding_allowed`). Hiroshi approved this
/// one-line guard in the paused tickets seeder on 2026-12-25; no
/// ticket behavior changes, and tickets stay paused.
#[seeder]
pub async fn sample_tickets() -> laravel::Result<()> {
    super::ensure_sample_seeding_allowed("sample_tickets")?;

    // Destination units: active units that can receive tickets.
    let mut units = Unit::query()
        .filter(Unit::is_active.eq(true) & Unit::can_receive_tickets.eq(true))
        .order_by(Unit::id.asc())
        .limit(3)
        .get()
        .await?;
    if units.is_empty() {
        units = Unit::query()
            .filter(Unit::is_active.eq(true))
            .order_by(Unit::id.asc())
            .limit(3)
            .get()
            .await?;
        for unit in &units {
            db::table("units")
                .filter(col("id").eq(unit.id))
                .update(values! { can_receive_tickets: true })
                .await?;
        }
    }
    if units.is_empty() {
        return Ok(());
    }

    let creator = sample_user(789_012_345, "ثبت‌کننده", "نمونه").await?;
    let assignee = sample_user(890_123_456, "مسئول", "نمونه").await?;

    for (index, sample) in SAMPLE_TICKETS.iter().enumerate() {
        let unit = &units[index % units.len()];
        let now = laravel::now();
        let ticket = Ticket::first_or_create(
            Ticket::ticket_code.eq(sample.ticket_code),
            create!(Ticket {
                ticket_code: sample.ticket_code.to_string(),
                user_id: Some(creator.id),
                unit_id: unit.id,
                subject: sample.subject.to_string(),
                content: sample.content.to_string(),
                priority: sample.priority.to_string(),
                status: sample.status.to_string(),
                current_assignee_id: sample.assigned.then_some(assignee.id),
                accepted_at: matches!(sample.status, Ticket::STATUS_ACCEPTED | Ticket::STATUS_COMPLETED)
                    .then_some(now.clone()),
                completed_at: (sample.status == Ticket::STATUS_COMPLETED).then_some(now),
            }),
        )
        .await?;

        TaskActivity::first_or_create(
            TaskActivity::ticket_id.eq(ticket.id) & TaskActivity::action.eq("created"),
            create!(TaskActivity {
                ticket_id: ticket.id,
                user_id: creator.id,
                action: "created".to_string(),
                description: "تیکت نمونه ثبت شد.".to_string(),
            }),
        )
        .await?;

        if index == 0 {
            TicketComment::first_or_create(
                TicketComment::ticket_id.eq(ticket.id) & TicketComment::body.eq("کامنت نمونه روی تیکت."),
                create!(TicketComment {
                    ticket_id: ticket.id,
                    user_id: assignee.id,
                    body: "کامنت نمونه روی تیکت.".to_string(),
                }),
            )
            .await?;
        }
    }

    Ok(())
}
