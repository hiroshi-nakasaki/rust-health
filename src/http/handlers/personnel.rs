//! Personnel section handlers.
//!
//! Step 5 of 10 fills in `index` — the personnel list with search,
//! filters, allowlisted sorting and pagination. Step 6 fills in
//! `create`/`store`/`edit`/`update` — the create/edit form with
//! validation mirroring `PersonRules::webRules` in h-dashboard. Step 7
//! fills in `destroy` — hard delete with the `manage_personnel` gate
//! and the FK-restrict guard for accounts. Step 8 adds the account-link
//! indicator — whether each person has an active login account — to the
//! list and, read-only, to the edit form. Units section, step 7 of 11:
//! after `store`/`update`, the person's unit becomes the primary unit
//! of their login account (`sync_primary_unit` below). Units section,
//! step 8 of 11: the organizational scope (`crate::support::access`)
//! — the list shows only persons whose unit is in the caller's
//! accessible set (h-dashboard's `->accessible('u_id')`), the unit
//! picker only offers accessible units, and the form refuses a
//! stored or submitted unit outside that set with 403.
//!
//! Upstream-sync task 3 of 6 (h-dashboard #2400, web equivalent):
//! the three writes (`store`/`update`/`destroy`) each run in one
//! locked transaction (`lock_personnel_write` below) and re-judge
//! the permission gate, the scope and the mutable-state
//! validation on fresh rows inside it, so a concurrent change —
//! person moved, membership removed, unit reparented, reference
//! deleted, national code registered — cannot let a write land
//! outside the actor's current scope or past validation. The
//! personnel API is read-only today; a future personnel write API
//! must carry this same pattern from day one.

use laravel::auth::Authenticated;
use laravel::db::{self, Order, col};
use laravel::inertia::{self, Page, props};
use laravel::model::{create, update};
use laravel::prelude::*;
use laravel::time::civil::Date;
use laravel::validation::invalid;
use serde::Serialize;

use crate::http::handlers::auth::NationalCode;
use crate::models::{Estekhdam, Person, PersonPolicy, Radif, Semat, Tahsil, Unit, User};
use crate::support::access;
use crate::support::national_code;

/// Query-string filters for the personnel list.
///
/// Every field has a fallback, so a bad or blank parameter (a stale
/// bookmark, an empty search form) falls back cleanly instead of
/// failing the page — `#[laravel::query]` leniency.
#[laravel::query]
#[derive(Serialize)]
pub struct PersonFilters {
    /// Free-text search: every word must match `n_code`, `f_name` or
    /// `l_name` (LIKE). Persian/Arabic digits are normalized to ASCII
    /// before matching, so a national-code search works either way.
    #[validate(max_length(100))]
    pub search: Option<String>,
    /// Exact-match filters on the four reference tables.
    pub filter_t_id: Option<i64>,
    pub filter_e_id: Option<i64>,
    pub filter_s_id: Option<i64>,
    pub filter_r_id: Option<i64>,
    /// Exact-match filter on the unit (`persons.u_id`).
    pub filter_u_id: Option<i64>,
    /// Sort column — the h-dashboard allowlist (issue #914),
    /// including `unit_name` since the units section added it.
    /// Anything else falls back to `id`.
    #[validate(one_of([
        "id",
        "n_code",
        "f_name",
        "l_name",
        "tahsil_name",
        "estekhdam_name",
        "semat_name",
        "radif_name",
        "unit_name",
    ]))]
    pub sort: Option<String>,
    #[validate(one_of(["asc", "desc"]))]
    pub direction: Option<String>,
    /// Page size; only 10 / 20 / 50 are honored, anything else is 20.
    pub per_page: Option<u64>,
}

/// One row of the personnel list, as the Inertia page receives it.
/// `n_code` stays a string so leading zeros survive the round trip
/// (h-dashboard issue #936). `has_account` is true only for an *active*
/// account — a soft-deleted one (`deleted_at` set) does not count, and
/// the `user` relation itself has no automatic soft-delete filtering
/// (laravel-rust 0.1.4), so the check is explicit, like the login
/// handler (`auth.rs`) and `destroy` below.
#[derive(Serialize)]
pub struct PersonRow {
    pub id: i64,
    pub n_code: String,
    pub f_name: String,
    pub l_name: String,
    pub tahsil_name: Option<String>,
    pub estekhdam_name: Option<String>,
    pub semat_name: Option<String>,
    pub radif_name: Option<String>,
    pub unit_name: Option<String>,
    pub has_account: bool,
}

/// One option of a reference filter dropdown.
#[derive(db::FromRow, Serialize)]
pub struct ReferenceOption {
    pub id: i64,
    pub name: String,
}

/// The filters as the page receives them — resolved defaults included,
/// so the form and the sort headers always reflect the effective state.
#[derive(Serialize)]
pub struct AppliedFilters {
    pub search: Option<String>,
    pub filter_t_id: Option<i64>,
    pub filter_e_id: Option<i64>,
    pub filter_s_id: Option<i64>,
    pub filter_r_id: Option<i64>,
    pub filter_u_id: Option<i64>,
    pub sort: String,
    pub direction: String,
    pub per_page: u64,
}

/// The personnel list (step 5 of 10).
///
/// Search, the reference filters, the unit filter, allowlisted
/// sorting and pagination all run in the database; the page gets one
/// page of rows plus the reference values for the filter dropdowns
/// and the unit tree for its picker. The unit column, filter and
/// search come from the units section (step 3 of 11): the search
/// matches the unit name too (`exists_where`, the framework's
/// `orWhereHas`), and sorting by `unit_name` uses the same
/// correlated-subquery pattern as the other reference names.
///
/// Units section, step 8 of 11: the list is scoped to the caller's
/// accessible units — h-dashboard's `->accessible('u_id')`, a
/// `whereIn` on `u_id` — so search, filters and pagination all run
/// on that set. A person with no unit (`u_id` null) never matches
/// a `whereIn`, so they are not listed, exactly like PHP; the unit
/// picker is scoped the same way.
pub async fn index(
    Authenticated(user): Authenticated<User>,
    Query(filters): Query<PersonFilters>,
) -> laravel::Result<Page> {
    let per_page = match filters.per_page {
        Some(10) | Some(50) => filters.per_page.unwrap(),
        _ => 20,
    };
    let sort = filters.sort.as_deref().unwrap_or("id");
    let descending = filters.direction.as_deref() == Some("desc");

    let normalized_search = filters.search.as_deref().map(national_code::normalize_national_code);
    let words: Vec<&str> = normalized_search
        .as_deref()
        .unwrap_or_default()
        .split_whitespace()
        .collect();

    let accessible_ids = access::accessible_unit_ids(&user).await?;
    let mut query = Person::query()
        .with((
            Person::tahsil,
            Person::estekhdam,
            Person::semat,
            Person::radif,
            Person::unit,
            Person::user,
        ))
        .filter(Person::u_id.is_in(accessible_ids.clone()))
        .filter(filters.filter_t_id.map(|id| Person::t_id.eq(id)))
        .filter(filters.filter_e_id.map(|id| Person::e_id.eq(id)))
        .filter(filters.filter_s_id.map(|id| Person::s_id.eq(id)))
        .filter(filters.filter_r_id.map(|id| Person::r_id.eq(id)))
        .filter(filters.filter_u_id.map(|id| Person::u_id.eq(id)));

    if !words.is_empty() {
        query = query.filter(db::all(words.into_iter().map(|word| {
            db::any([
                Person::n_code.contains(word),
                Person::f_name.contains(word),
                Person::l_name.contains(word),
                // The unit name matches too — the framework's
                // `orWhereHas` on the `unit` relation.
                Person::unit.exists_where(Unit::name.contains(word)),
            ])
        })));
    }

    query = query.order_by(sort_order(sort, descending));
    if sort != "id" {
        // Deterministic pages: the sort column alone may tie.
        query = query.order_by(Person::id.asc());
    }

    let persons = query
        .paginate(per_page)
        .await?
        .appends(&filters)
        .map(|person| PersonRow {
            id: person.id,
            n_code: person.n_code,
            f_name: person.f_name,
            l_name: person.l_name,
            tahsil_name: person.tahsil.as_ref().map(|tahsil| tahsil.name.clone()),
            estekhdam_name: person.estekhdam.as_ref().map(|estekhdam| estekhdam.name.clone()),
            semat_name: person.semat.as_ref().map(|semat| semat.name.clone()),
            radif_name: person.radif.as_ref().map(|radif| radif.name.clone()),
            unit_name: person.unit.as_ref().map(|unit| unit.name.clone()),
            // Eager-loaded above, so one query serves the whole page —
            // no N+1 — and the explicit `deleted_at` check keeps a
            // soft-deleted account from showing as "has account".
            has_account: person.user.as_ref().is_some_and(|user| user.deleted_at.is_none()),
        });

    let tahsils = reference_options("tahsils").await?;
    let estekhdams = reference_options("estekhdams").await?;
    let semats = reference_options("semats").await?;
    let radifs = reference_options("radifs").await?;
    let units = Unit::tree_options_in(&accessible_ids).await?;

    Ok(inertia::render(
        "personnel/Index",
        props! {
            persons,
            filters => AppliedFilters {
                search: filters.search,
                filter_t_id: filters.filter_t_id,
                filter_e_id: filters.filter_e_id,
                filter_s_id: filters.filter_s_id,
                filter_r_id: filters.filter_r_id,
                filter_u_id: filters.filter_u_id,
                sort: sort.to_string(),
                direction: if descending { "desc".to_string() } else { "asc".to_string() },
                per_page,
            },
            tahsils,
            estekhdams,
            semats,
            radifs,
            units,
        },
    ))
}

/// The ordering for a sort key. User input never reaches SQL here: the
/// key comes from the allowlisted `sort` field and each branch builds a
/// fixed expression.
fn sort_order(sort: &str, descending: bool) -> Order {
    match sort {
        "n_code" => {
            if descending {
                Person::n_code.desc()
            } else {
                Person::n_code.asc()
            }
        }
        "f_name" => {
            if descending {
                Person::f_name.desc()
            } else {
                Person::f_name.asc()
            }
        }
        "l_name" => {
            if descending {
                Person::l_name.desc()
            } else {
                Person::l_name.asc()
            }
        }
        "tahsil_name" => reference_name_order("tahsils", "t_id", descending),
        "estekhdam_name" => reference_name_order("estekhdams", "e_id", descending),
        "semat_name" => reference_name_order("semats", "s_id", descending),
        "radif_name" => reference_name_order("radifs", "r_id", descending),
        "unit_name" => reference_name_order("units", "u_id", descending),
        _ => {
            if descending {
                Person::id.desc()
            } else {
                Person::id.asc()
            }
        }
    }
}

/// Order by a reference table's `name` for the persons whose foreign key
/// points at it, via a correlated subquery — no join, so the model query
/// still selects only `persons.*`.
fn reference_name_order(table: &str, foreign_key: &str, descending: bool) -> Order {
    let name = db::table(table)
        .select([col("name")])
        .filter(col(format!("{table}.id")).eq(col(format!("persons.{foreign_key}"))));
    if descending { name.desc() } else { name.asc() }
}

/// The reference values for one filter dropdown, ordered by name.
async fn reference_options(table: &str) -> laravel::Result<Vec<ReferenceOption>> {
    db::table(table).order_by("name").get().await
}

/// The create-person form (step 6 of 10).
///
/// Validation mirrors `PersonRules::webRules` in h-dashboard (see the
/// personnel plan): `n_code` exactly 10 characters and unique, `f_name`
/// / `l_name` required, the four reference IDs required and existing,
/// `phone` at most 20 characters, `birth_date` / `hire_date` valid
/// dates, `status` one of `active | inactive | retired`. Two deliberate
/// deviations from PHP, both recorded in the plan: the check digit of
/// the national code IS validated (`NationalCode`), so a person is
/// never registered with a code whose owner could never log in; and
/// `birth_date` / `hire_date` / `status` are in the form, where
/// h-dashboard leaves the dates out of its form. A third comes from
/// the units plan (decision 3): `u_id` is nullable here, where PHP
/// requires it — people seeded without a unit must stay editable.
#[laravel::input(fills = Person)]
#[validate(authenticated)]
pub struct StorePerson {
    #[validate(required, min_length(10), max_length(10), NationalCode)]
    pub n_code: String,
    #[validate(required, max_length(255))]
    pub f_name: String,
    #[validate(required, max_length(255))]
    pub l_name: String,
    #[validate(required, exists(Tahsil::id))]
    pub t_id: i64,
    #[validate(required, exists(Estekhdam::id))]
    pub e_id: i64,
    #[validate(required, exists(Semat::id))]
    pub s_id: i64,
    #[validate(required, exists(Radif::id))]
    pub r_id: i64,
    /// Nullable, and existing when given — the units plan's deliberate
    /// deviation from PHP's `required` (decision 3). A missing or
    /// blank value is skipped by the rule, like the other nullable
    /// fields.
    #[validate(exists(Unit::id))]
    pub u_id: Option<i64>,
    #[validate(max_length(20))]
    pub phone: Option<String>,
    #[validate(date)]
    pub birth_date: Option<Date>,
    #[validate(date)]
    pub hire_date: Option<Date>,
    #[validate(required, one_of(["active", "inactive", "retired"]))]
    pub status: String,
}

/// The edit-person form: the same rules as `StorePerson`, minus
/// `n_code` — the national code is immutable, so a submitted value is
/// ignored rather than written (h-dashboard issue #936: edit by numeric
/// `id`, never by `n_code`).
#[laravel::input(fills = Person)]
#[validate(authenticated)]
pub struct UpdatePerson {
    #[validate(required, max_length(255))]
    pub f_name: String,
    #[validate(required, max_length(255))]
    pub l_name: String,
    #[validate(required, exists(Tahsil::id))]
    pub t_id: i64,
    #[validate(required, exists(Estekhdam::id))]
    pub e_id: i64,
    #[validate(required, exists(Semat::id))]
    pub s_id: i64,
    #[validate(required, exists(Radif::id))]
    pub r_id: i64,
    #[validate(exists(Unit::id))]
    pub u_id: Option<i64>,
    #[validate(max_length(20))]
    pub phone: Option<String>,
    #[validate(date)]
    pub birth_date: Option<Date>,
    #[validate(date)]
    pub hire_date: Option<Date>,
    #[validate(required, one_of(["active", "inactive", "retired"]))]
    pub status: String,
}

/// One person as the edit form receives it. Dates travel as ISO
/// strings (`YYYY-MM-DD`) for `<input type="date">`, and `n_code`
/// stays a string so leading zeros survive.
#[derive(Serialize)]
pub struct PersonFormData {
    pub id: i64,
    pub n_code: String,
    pub f_name: String,
    pub l_name: String,
    pub t_id: Option<i64>,
    pub e_id: Option<i64>,
    pub s_id: Option<i64>,
    pub r_id: Option<i64>,
    pub u_id: Option<i64>,
    pub phone: Option<String>,
    pub birth_date: Option<String>,
    pub hire_date: Option<String>,
    pub status: String,
}

impl From<&Person> for PersonFormData {
    fn from(person: &Person) -> Self {
        Self {
            id: person.id,
            n_code: person.n_code.clone(),
            f_name: person.f_name.clone(),
            l_name: person.l_name.clone(),
            t_id: person.t_id,
            e_id: person.e_id,
            s_id: person.s_id,
            r_id: person.r_id,
            u_id: person.u_id,
            phone: person.phone.clone(),
            birth_date: person.birth_date.map(|date| date.to_string()),
            hire_date: person.hire_date.map(|date| date.to_string()),
            status: person.status.clone(),
        }
    }
}

/// The create-person form (step 6 of 10). Units section, step 8
/// of 11: the unit picker only offers units inside the caller's
/// accessible set, like h-dashboard's scoped picker.
pub async fn create(Authenticated(user): Authenticated<User>) -> laravel::Result<Page> {
    let accessible_ids = access::accessible_unit_ids(&user).await?;
    let tahsils = reference_options("tahsils").await?;
    let estekhdams = reference_options("estekhdams").await?;
    let semats = reference_options("semats").await?;
    let radifs = reference_options("radifs").await?;
    let units = Unit::tree_options_in(&accessible_ids).await?;

    Ok(inertia::render(
        "personnel/Create",
        props! {
            tahsils,
            estekhdams,
            semats,
            radifs,
            units,
        },
    ))
}

/// Take every lock a personnel web write needs, in one fixed
/// order (upstream-sync task 3 of 6, h-dashboard #2400's web
/// equivalent — not yet in the contracts, which are unchanged
/// since 2026-12-14; implemented per upstream behaviour, gap
/// recorded in the task output). Must run inside
/// `db::transaction`; every lock is released by commit/rollback.
///
/// Order: (1) the hierarchy advisory lock, (2) the actor's
/// `users` row, (3) the actor's `user_units` rows in id order —
/// steps 1–3 are `access::lock_scope_write`, the same start as
/// the unit web writes (task 2 of 6), because personnel scope
/// reads the hierarchy: a concurrent unit reparent, deactivate
/// or delete, or a membership removal, waits instead of landing
/// between the scope re-check and the commit — then (4) the
/// person row `FOR UPDATE` when there is one (`update`/`destroy`;
/// `store` has no person row yet, so it locks what exists: the
/// actor and their memberships). The submitted unit and
/// reference rows are then pinned with `lock_submitted_references`
/// before scope is judged. Same order in all three writes, and
/// `User::set_primary_unit` (users row, then `user_units` in id
/// order, never the advisory lock) runs after commit, so no
/// deadlock cycle forms with it or with the unit writes.
async fn lock_personnel_write(user: &User, person_id: Option<i64>) -> laravel::Result<()> {
    access::lock_scope_write(user).await?;
    if let Some(person_id) = person_id {
        let _locked_person: Option<i64> = db::table("persons")
            .filter(col("id").eq(person_id))
            .lock_for_update()
            .value("id")
            .await?;
    }
    Ok(())
}

/// Re-check the write gate on fresh state inside the locked
/// transaction. The route middleware already checked
/// `manage_personnel` for this request; this narrows the window
/// in which a revocation could land between that check and the
/// write. (The Spatie pivot rows themselves are not locked — no
/// existing write path locks them.)
async fn require_manage_personnel(user: &User) -> laravel::Result<()> {
    if !PersonPolicy::manage_personnel(user).await? {
        laravel::abort!(403, "شما مجوز مدیریت پرسنل را ندارید.");
    }
    Ok(())
}

/// Pin the submitted foreign keys inside the transaction: each
/// reference row (and the submitted unit, when given) is locked
/// `FOR SHARE` in a fixed table order, so a concurrent delete
/// cannot turn the form's `exists` validation into a foreign-key
/// 500 — or, for `u_id` (`ON DELETE SET NULL`), silently store
/// the person unit-less. A row already gone is the same field
/// validation error the form would have produced. The shared
/// locks are taken after the person row (see
/// `lock_personnel_write`) and released at commit; reference
/// deletes wait, then the restrict FK refuses them.
async fn lock_submitted_references(
    t_id: i64,
    e_id: i64,
    s_id: i64,
    r_id: i64,
    u_id: Option<i64>,
) -> laravel::Result<()> {
    if !lock_reference_row("tahsils", t_id).await? {
        invalid!(t_id => "مقدار انتخاب‌شده معتبر نیست.");
    }
    if !lock_reference_row("estekhdams", e_id).await? {
        invalid!(e_id => "مقدار انتخاب‌شده معتبر نیست.");
    }
    if !lock_reference_row("semats", s_id).await? {
        invalid!(s_id => "مقدار انتخاب‌شده معتبر نیست.");
    }
    if !lock_reference_row("radifs", r_id).await? {
        invalid!(r_id => "مقدار انتخاب‌شده معتبر نیست.");
    }
    if let Some(u_id) = u_id
        && !lock_reference_row("units", u_id).await?
    {
        invalid!(u_id => "مقدار انتخاب‌شده معتبر نیست.");
    }
    Ok(())
}

/// Lock one reference row `FOR SHARE`; `false` when it no longer
/// exists. Must run inside `db::transaction`.
async fn lock_reference_row(table: &str, id: i64) -> laravel::Result<bool> {
    let locked: Option<i64> = db::table(table)
        .filter(col("id").eq(id))
        .shared_lock()
        .value("id")
        .await?;
    Ok(locked.is_some())
}

/// Store a new person (step 6 of 10). Units section, step 7 of 11:
/// after the save, the person's unit becomes the primary unit of
/// their login account (see `sync_primary_unit`). Units section,
/// step 8 of 11: the submitted unit must sit inside the caller's
/// accessible set (h-dashboard's create check in `savePerson()`) —
/// outside it, a 403, not a validation error. No unit (`None`) is
/// allowed — `u_id` is nullable here, unlike PHP.
///
/// Upstream-sync task 3 of 6: uniqueness, the submitted references
/// and the scope are all re-judged inside one locked transaction
/// (see `lock_personnel_write`), and a unique/foreign-key
/// violation from a writer that raced past those checks maps to
/// the same field validation error, never a 500.
pub async fn store(
    Authenticated(user): Authenticated<User>,
    Valid(mut form): Valid<StorePerson>,
) -> laravel::Result<Redirect> {
    // Normalize Persian/Arabic digits before the uniqueness check and
    // the insert, so `۰۰۱۲۳۴۵۶۷۹` and `0012345679` are the same code.
    // The `unique` rule cannot do this — it queries with the raw
    // submitted value — so uniqueness is checked here, after
    // normalization, and a duplicate is a validation error, not a 500
    // from the database's unique index.
    form.n_code = national_code::normalize_national_code(&form.n_code);

    let created = db::transaction(async |_| {
        lock_personnel_write(&user, None).await?;
        require_manage_personnel(&user).await?;

        if Person::query()
            .filter(Person::n_code.eq(form.n_code.clone()))
            .first()
            .await?
            .is_some()
        {
            invalid!(n_code => "این کد ملی قبلاً ثبت شده است.");
        }
        lock_submitted_references(form.t_id, form.e_id, form.s_id, form.r_id, form.u_id).await?;
        access::require_optional_unit_in_scope(&user, form.u_id, "شما مجاز به ثبت پرسنل در این واحد نیستید.").await?;

        let person = create!(Person { ..form }).await?;
        Ok((person.n_code, person.u_id))
    })
    .await;

    let (n_code, unit_id) = match created {
        Ok(created) => created,
        // A concurrent registration of the same code committed
        // between the in-transaction uniqueness check and the
        // insert: the unique index is the backstop, and the
        // answer is the same validation error as the check.
        Err(error) if db::is_unique_violation(&error) => {
            invalid!(n_code => "این کد ملی قبلاً ثبت شده است.");
        }
        Err(error) if db::is_foreign_key_violation(&error) => {
            invalid!(form => "مقدار انتخاب‌شده معتبر نیست.");
        }
        Err(error) => return Err(error),
    };
    sync_primary_unit(&n_code, unit_id).await?;

    inertia::flash("status", "شخص جدید با موفقیت ایجاد شد.")?;
    Ok(Redirect::to("/kargozini/persons"))
}

/// The edit-person form (step 6 of 10). Step 8 adds the account-link
/// status as a read-only prop: creating accounts is not done from this
/// page — user administration is a separate admin phase — so the form
/// only shows whether an active account exists for this `n_code`.
/// Units section, step 8 of 11: the stored unit must sit inside the
/// caller's accessible set (h-dashboard's `editPerson()` check) —
/// outside it, the form never loads, with a 403; a person with no
/// unit loads fine. The unit picker is scoped the same way.
pub async fn edit(Params(id): Params<i64>, Authenticated(user): Authenticated<User>) -> laravel::Result<Page> {
    let person = Person::query().with(Person::user).find_or_fail(id).await?;
    access::require_optional_unit_in_scope(&user, person.u_id, "شما مجاز به ویرایش این پرسنل نیستید.").await?;
    let accessible_ids = access::accessible_unit_ids(&user).await?;
    let has_account = person.user.as_ref().is_some_and(|user| user.deleted_at.is_none());
    let tahsils = reference_options("tahsils").await?;
    let estekhdams = reference_options("estekhdams").await?;
    let semats = reference_options("semats").await?;
    let radifs = reference_options("radifs").await?;
    let units = Unit::tree_options_in(&accessible_ids).await?;

    Ok(inertia::render(
        "personnel/Edit",
        props! {
            person => PersonFormData::from(&person),
            has_account,
            tahsils,
            estekhdams,
            semats,
            radifs,
            units,
        },
    ))
}

/// Update a person (step 6 of 10). `n_code` is not part of
/// `UpdatePerson`, so even a submitted value is ignored — the national
/// code never changes on edit. Units section, step 7 of 11: after the
/// save, the person's unit becomes the primary unit of their login
/// account (see `sync_primary_unit`). Units section, step 8 of 11:
/// both the stored unit and the submitted unit must sit inside the
/// caller's accessible set (h-dashboard's update checks in
/// `savePerson()`, issue #805) — either one outside it is a 403
/// with the transfer message. `None` on either side is allowed:
/// a person with no unit stays editable, and clearing the unit is
/// not a transfer to a unit outside the set.
///
/// Upstream-sync task 3 of 6: the person is re-read fresh under
/// the row lock and both scope checks judge that row and the
/// memberships/hierarchy as they are at write time (see
/// `lock_personnel_write`) — a person moved out of scope, or a
/// membership removed, since the form was rendered refuses the
/// whole update, with no partial change. `n_code` immutability
/// is structural (not a form field) and the fresh row's code is
/// what `sync_primary_unit` keys on, never a submitted value.
pub async fn update(
    Params(id): Params<i64>,
    Authenticated(user): Authenticated<User>,
    Valid(form): Valid<UpdatePerson>,
) -> laravel::Result<Redirect> {
    let updated = db::transaction(async |_| {
        lock_personnel_write(&user, Some(id)).await?;

        let mut person = Person::query().find_or_fail(id).await?;
        require_manage_personnel(&user).await?;
        lock_submitted_references(form.t_id, form.e_id, form.s_id, form.r_id, form.u_id).await?;
        access::require_optional_unit_in_scope(&user, person.u_id, "شما مجاز به انتقال این پرسنل به این واحد نیستید.")
            .await?;
        access::require_optional_unit_in_scope(&user, form.u_id, "شما مجاز به انتقال این پرسنل به این واحد نیستید.")
            .await?;
        // `update!` moves the form, so read the unit first.
        let unit_id = form.u_id;
        update!(person { ..form }).await?;
        Ok((person.n_code, unit_id))
    })
    .await;

    let (n_code, unit_id) = match updated {
        Ok(updated) => updated,
        // Backstop only: the shared reference locks make a
        // foreign-key violation unreachable through the web
        // paths, but a lock-free writer must still not turn it
        // into a 500.
        Err(error) if db::is_foreign_key_violation(&error) => {
            invalid!(form => "مقدار انتخاب‌شده معتبر نیست.");
        }
        Err(error) => return Err(error),
    };
    sync_primary_unit(&n_code, unit_id).await?;

    inertia::flash("status", "تغییرات شخص با موفقیت ذخیره شد.")?;
    Ok(Redirect::to("/kargozini/persons"))
}

/// After a person is saved with a unit (`u_id`), make that unit the
/// primary unit of the person's login account — the equivalent of
/// h-dashboard's `$user->setPrimaryUnit((int) $this->u_id)` after
/// create/update in the personnel form.
///
/// Only when the person has a unit: a person with no `u_id` leaves
/// the account's units untouched. A person with no account yet (no
/// user row for the national code) gets nothing and no error, and a
/// soft-deleted account is not touched either — login already rejects
/// it, so it must not gain a primary unit.
///
/// Upstream-sync task 3 of 6: this runs *after* the personnel
/// write transaction commits, deliberately. Scope was already
/// judged and committed inside that transaction;
/// `set_primary_unit` opens its own transaction with a bounded
/// retry on unique violation (its sole-writer guarantee for
/// `is_primary`), and nesting that retry inside the outer
/// transaction would retry against a state the outer transaction
/// has not committed. After commit there is no lock overlap at
/// all: the personnel locks are released, then
/// `set_primary_unit` takes its own (users row, then
/// `user_units` in id order).
async fn sync_primary_unit(n_code: &str, unit_id: Option<i64>) -> laravel::Result<()> {
    let Some(unit_id) = unit_id else {
        return Ok(());
    };
    let Some(user) = User::query()
        .filter(User::n_code.eq(n_code.to_string()))
        .filter(User::deleted_at.is_null())
        .first()
        .await?
    else {
        return Ok(());
    };
    user.set_primary_unit(unit_id).await
}

/// Delete a person (step 7 of 10). Hard delete — `persons` has no soft
/// delete in either app — by numeric `id`, never by `n_code`
/// (h-dashboard issue #936). The route already gates on
/// `manage_personnel` (like `store`/`update`); a `kargozini`-only user
/// never reaches here.
///
/// Upstream-sync task 3 of 6: the delete runs in the same locked
/// transaction as the other personnel writes (see
/// `lock_personnel_write`) and the stored unit is scope-checked
/// on the fresh row — destroy previously had no scope check at
/// all, so a person moved out of the actor's scope (or a
/// membership removed) since the list was rendered could still
/// be deleted; now that is a 403 and nothing is deleted. A
/// person with no unit (`None`) stays deletable, the same rule
/// as `edit`/`update`. The account check, the soft-deleted
/// account cleanup and the delete itself are atomic under the
/// person and account row locks; the outcome travels out of the
/// transaction so the flash is set after commit, and a
/// foreign-key violation rolls everything back and maps to the
/// same friendly error as before.
pub async fn destroy(Params(id): Params<i64>, Authenticated(user): Authenticated<User>) -> laravel::Result<Redirect> {
    enum DestroyOutcome {
        Deleted(String),
        Refused(String),
    }

    let outcome = db::transaction(async |_| {
        lock_personnel_write(&user, Some(id)).await?;

        let person = Person::query().find_or_fail(id).await?;
        require_manage_personnel(&user).await?;
        access::require_optional_unit_in_scope(&user, person.u_id, "شما مجاز به حذف این پرسنل نیستید.").await?;

        // Pin the account rows for this national code (id order,
        // after the person row) so an account created or
        // restored concurrently cannot slip between the check
        // below and the delete.
        let _locked_accounts: Vec<i64> = db::table("users")
            .filter(col("n_code").eq(person.n_code.clone()))
            .order_by("id")
            .lock_for_update()
            .pluck("id")
            .await?;

        // A person with an active login account cannot be deleted: FK
        // `users.n_code` is `restrict` (h-dashboard issue #959). The check
        // must be explicit about `deleted_at IS NULL` — laravel-rust 0.1.4
        // has no automatic soft-delete filtering, so a soft-deleted account
        // must not block the delete (the login handler already checks the
        // same way, `auth.rs`).
        let has_active_account = User::query()
            .filter(User::n_code.eq(person.n_code.clone()))
            .filter(User::deleted_at.is_null())
            .first()
            .await?
            .is_some();
        if has_active_account {
            return Ok(DestroyOutcome::Refused(
                "امکان حذف وجود ندارد زیرا این شخص حساب کاربری دارد.".to_string(),
            ));
        }

        // A soft-deleted account is already gone from the app's point of
        // view (login rejects it), but its row still references the person,
        // so the FK would block the delete anyway. Remove those rows first
        // — the audit trail survives (`activity_logs.user_id` is ON DELETE
        // SET NULL) — so a soft-deleted account never blocks the delete.
        User::query()
            .filter(User::n_code.eq(person.n_code.clone()))
            .filter(User::deleted_at.is_not_null())
            .delete()
            .await?;

        let name = person.full_name();
        person.delete().await?;
        Ok(DestroyOutcome::Deleted(name))
    })
    .await;

    // The FK is the backstop for any other table referencing the
    // person (and for a lock-free writer): a violation surfaces
    // as a friendly error, not a 500, mirroring h-dashboard's
    // catch-all in `Person::delete()`. The transaction has
    // already rolled back, so a refused delete changes nothing —
    // including the soft-deleted account cleanup above.
    let outcome = match outcome {
        Ok(outcome) => outcome,
        Err(error) if db::is_foreign_key_violation(&error) => {
            DestroyOutcome::Refused("امکان حذف وجود ندارد زیرا در جدول دیگری استفاده شده است.".to_string())
        }
        Err(error) => return Err(error),
    };

    match outcome {
        DestroyOutcome::Deleted(name) => {
            inertia::flash("status", format!("{name} حذف شد."))?;
        }
        DestroyOutcome::Refused(message) => {
            inertia::flash("error", message)?;
        }
    }
    Ok(Redirect::to("/kargozini/persons"))
}
