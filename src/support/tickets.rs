//! The ticket destination rule — which units may receive a new
//! ticket (tickets section, task 2 of 14).
//!
//! One shared definition, [`is_eligible_target_unit`], for every
//! caller: the API picker (`GET /api/v1/tickets/target-units`)
//! lists exactly the units it accepts, the create validator
//! (task 4) checks the submitted destination with it, and the
//! web form (task 11) offers the same set — picker and validator
//! can never drift, the `TicketTargetUnit` rule of h-dashboard.
//!
//! A unit is an eligible destination when it can receive tickets
//! (`can_receive_tickets`), is active, and is not the creator's
//! own unit (`persons.u_id`). Creation is cross-unit: the
//! destination does NOT need to be inside the creator's
//! accessible scope. A creator with no person row or no `u_id`
//! has no own unit, so the own-unit exclusion simply does not
//! apply (recorded default) — the flags still must hold.

use crate::models::{Person, Unit, User};

/// The creator's own unit id (`persons.u_id`), or `None` when
/// there is no person row or the person belongs to no unit.
pub async fn own_unit_id(creator: &User) -> laravel::Result<Option<i64>> {
    let person = Person::query()
        .filter(Person::n_code.eq(&creator.n_code))
        .first()
        .await?;
    Ok(person.and_then(|person| person.u_id))
}

/// The one destination predicate: `unit` may receive a ticket
/// from a creator whose own unit is `own_unit_id` (see the
/// module docs). Pure, so the picker, the validator and the web
/// form all decide identically.
pub fn is_eligible_target_unit(own_unit_id: Option<i64>, unit: &Unit) -> bool {
    unit.can_receive_tickets && unit.is_active && Some(unit.id) != own_unit_id
}

/// Whether the unit `unit_id` is an eligible destination for
/// `creator` — the create validator's form of the predicate. A
/// missing unit is not eligible.
pub async fn is_eligible_target(creator: &User, unit_id: i64) -> laravel::Result<bool> {
    let Some(unit) = Unit::query().find(unit_id).await? else {
        return Ok(false);
    };
    Ok(is_eligible_target_unit(own_unit_id(creator).await?, &unit))
}

/// The ids of every eligible destination for `creator` — the
/// picker's form of the predicate. The flag filter in SQL is
/// only a prefilter; [`is_eligible_target_unit`] makes the final
/// decision on each candidate, so this set is by construction
/// exactly the units [`is_eligible_target`] accepts.
pub async fn eligible_target_unit_ids(creator: &User) -> laravel::Result<Vec<i64>> {
    let own = own_unit_id(creator).await?;
    let candidates = Unit::query()
        .filter(Unit::can_receive_tickets.eq(true) & Unit::is_active.eq(true))
        .get()
        .await?;
    Ok(candidates
        .iter()
        .filter(|unit| is_eligible_target_unit(own, unit))
        .map(|unit| unit.id)
        .collect())
}
