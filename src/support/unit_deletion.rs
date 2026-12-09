//! The deletion impact report for one unit — the equivalent of
//! h-dashboard's `UnitDeletionService::impact()`
//! (`app/Services/UnitDeletionService.php`, issue #949) and its
//! `UnitDeletionImpact` value object.
//!
//! Only what exists in rust-health is counted: child units
//! (`units.parent_id`), personnel (`persons.u_id`) and accounts
//! (`user_units.unit_id`, counting only accounts whose user is not
//! soft-deleted — `users.deleted_at IS NULL`, units plan decision
//! 11). Tickets, disease cases, yearly populations, hardware and
//! todos do not exist in rust-health yet; when those modules land,
//! their counters are added here — one field per table, in the same
//! cascade order PHP uses (`children`, `tickets`,
//! `disease_cases`, `populations`, `persons`, `hardware`, `todos`,
//! `accounts`) — and `describe_impact` picks the label up from the
//! same match. The service is written for that: `blockers()` and
//! the label match are the only two places a new counter touches.
//!
//! An empty `blockers()` is the only statement "this delete is
//! safe": the destroy handler refuses the delete whenever it is
//! non-empty, with the Persian message from `describe_impact`
//! (PHP's `describeImpact()` in `units/index.blade.php`).

use laravel::db::{self, col};

use crate::models::Unit;

/// What deleting one unit would destroy, as counts.
///
/// Like PHP's `UnitDeletionImpact`, this is a value object: it
/// counts, it never queries, and it never renders. The labels live
/// in `describe_impact`, not here, so both surfaces that refuse a
/// delete name the same tables in the same order.
pub struct UnitDeletionImpact {
    /// Child units (`units.parent_id`, RESTRICT).
    pub children: u64,
    /// Personnel (`persons.u_id`, SET NULL).
    pub persons: u64,
    /// Accounts linked via `user_units` (CASCADE).
    pub accounts: u64,
}

impl UnitDeletionImpact {
    /// Every non-zero count, in cascade order, keyed by identity.
    pub fn blockers(&self) -> Vec<(&'static str, u64)> {
        [
            ("children", self.children),
            ("persons", self.persons),
            ("accounts", self.accounts),
        ]
        .into_iter()
        .filter(|(_, count)| *count > 0)
        .collect()
    }

    /// An empty `blockers()` is the only "safe to delete".
    pub fn is_clear(&self) -> bool {
        self.blockers().is_empty()
    }
}

/// Count what deleting the unit would destroy.
///
/// The accounts count joins `users` so soft-deleted accounts do
/// not block the delete (decision 11 — laravel-rust 0.1.4 has no
/// automatic soft-delete filtering, so `deleted_at IS NULL` is
/// explicit, like the personnel destroy path). `user_units` has a
/// unique index on (`user_id`, `unit_id`), so the count is already
/// the number of distinct accounts.
pub async fn impact(unit: &Unit) -> laravel::Result<UnitDeletionImpact> {
    let children = db::table("units").filter(col("parent_id").eq(unit.id)).count().await?;
    let persons = db::table("persons").filter(col("u_id").eq(unit.id)).count().await?;
    let accounts = db::table("user_units")
        .join("users", col("users.id").eq(col("user_units.user_id")))
        .filter(col("user_units.unit_id").eq(unit.id))
        .filter(col("users.deleted_at").is_null())
        .count()
        .await?;

    Ok(UnitDeletionImpact {
        children,
        persons,
        accounts,
    })
}

/// The refusal message, in the Persian the rest of the units pages
/// are written in — the exact wording of PHP's `describeImpact()`,
/// with only the tables that exist here. An unknown key falls back
/// to the key itself, like PHP's `?? $key`.
pub fn describe_impact(impact: &UnitDeletionImpact) -> String {
    let blocking: Vec<String> = impact
        .blockers()
        .into_iter()
        .map(|(key, count)| format!("{count} {}", label(key)))
        .collect();
    format!(
        "امکان حذف این واحد وجود ندارد؛ این واحد هنوز دارد: {}. ابتدا آن‌ها را به واحد دیگری منتقل کنید یا واحد را غیرفعال کنید.",
        blocking.join("، ")
    )
}

fn label(key: &str) -> &str {
    match key {
        "children" => "زیرمجموعه",
        "persons" => "پرسنل",
        "accounts" => "حساب کاربری",
        _ => key,
    }
}
