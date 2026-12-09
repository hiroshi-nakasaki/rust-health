use laravel::auth::policy;
use laravel::model::{BelongsTo, Faker, HasOne, IntoCreate, create, factory, model};
use laravel::time::{Timestamp, ToSpan, civil::Date};

use crate::models::{Estekhdam, Radif, Semat, Tahsil, Unit, User};
use crate::support::{authorization, national_code};

/// The table is `persons`, as in h-dashboard — the default plural of
/// `Person` would be `people`, which does not exist.
#[model(table = "persons")]
pub struct Person {
    pub id: i64,
    pub n_code: String,
    pub f_name: String,
    pub l_name: String,
    /// Reference foreign keys. NULLABLE for now: the step-2 migration
    /// kept them nullable because the model/factory did not set them
    /// yet; a follow-up migration tightens them to NOT NULL like
    /// h-dashboard.
    pub t_id: Option<i64>,
    pub e_id: Option<i64>,
    pub s_id: Option<i64>,
    pub r_id: Option<i64>,
    /// Organizational unit (`persons.u_id` → `units.id`). Nullable
    /// with `ON DELETE SET NULL`: a person may belong to no unit yet,
    /// and deleting a unit orphans its people instead of blocking
    /// the delete (units plan, decision 2).
    pub u_id: Option<i64>,
    /// Free-form phone number, max 20 chars (h-dashboard issue #738);
    /// no format validation, like PHP.
    pub phone: Option<String>,
    /// h-dashboard casts these to `date`; `civil::Date` is the Rust
    /// equivalent — a calendar date, never a timestamp or a string.
    pub birth_date: Option<Date>,
    pub hire_date: Option<Date>,
    /// `active | inactive | retired`; the database default is `active`
    /// (h-dashboard issue #223), so `create!` may omit it.
    #[default]
    pub status: String,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,

    /// Education level (`persons.t_id` → `tahsils.id`).
    #[belongs_to(foreign_key = "t_id")]
    pub tahsil: BelongsTo<Option<Tahsil>>,
    /// Employment type (`persons.e_id` → `estekhdams.id`).
    #[belongs_to(foreign_key = "e_id")]
    pub estekhdam: BelongsTo<Option<Estekhdam>>,
    /// Position (`persons.s_id` → `semats.id`).
    #[belongs_to(foreign_key = "s_id")]
    pub semat: BelongsTo<Option<Semat>>,
    /// Organizational row (`persons.r_id` → `radifs.id`).
    #[belongs_to(foreign_key = "r_id")]
    pub radif: BelongsTo<Option<Radif>>,
    /// Organizational unit (`persons.u_id` → `units.id`).
    #[belongs_to(foreign_key = "u_id")]
    pub unit: BelongsTo<Option<Unit>>,

    /// The login account for this person, joined on the national code
    /// (not on `id`): `users.n_code` references `persons.n_code`.
    /// Mirrors h-dashboard's `Person::user()` hasOne.
    ///
    /// Soft-delete caveat: `users.deleted_at` has no automatic
    /// filtering in laravel-rust 0.1.4, so this relation also returns a
    /// soft-deleted account. Callers asking "does this person have an
    /// account" must check `deleted_at.is_null()` explicitly, as the
    /// login handler does (`auth.rs`).
    #[has_one(foreign_key = "n_code", local_key = "n_code")]
    pub user: HasOne<Option<User>>,
}

impl Person {
    /// Display name, exactly as h-dashboard builds it: first + last name.
    pub fn full_name(&self) -> String {
        format!("{} {}", self.f_name, self.l_name)
    }
}

/// Authorization for the personnel section, backed by Spatie permissions.
///
/// h-dashboard gates reading the personnel list on
/// `role_or_permission:kargozini|manage_personnel` and writing
/// (create/edit/delete) on `manage_personnel` — the gate is read-only, so
/// writes are checked separately inside the component (issue #805).
/// These abilities check the same grants in Rust. Fail-closed, like
/// `UserPolicy`: no permission, no access. The organizational scope
/// is enforced in the handlers (`crate::support::access`, units
/// section step 8): the list shows only persons whose unit is in
/// the caller's accessible set, and the form refuses a stored or
/// submitted unit outside that set with 403.
pub struct PersonPolicy;

#[policy]
impl PersonPolicy {
    /// Read personnel (list / show): `kargozini` or `manage_personnel`.
    pub async fn view_personnel(user: &User) -> laravel::Result<bool> {
        Ok(authorization::has_permission(user, "kargozini").await?
            || authorization::has_permission(user, "manage_personnel").await?)
    }

    /// Write personnel (create / edit / delete): `manage_personnel` only.
    pub async fn manage_personnel(user: &User) -> laravel::Result<bool> {
        authorization::has_permission(user, "manage_personnel").await
    }
}

#[factory(Person)]
pub struct PersonFactory;

impl PersonFactory {
    fn definition(fake: &mut Faker) -> impl IntoCreate<Person> {
        create!(Person {
            // A factory national code must pass the check-digit rule, so
            // the check digit is computed from nine random digits.
            n_code: national_code::with_check_digit(fake.number(100_000_000..1_000_000_000) as u32),
            f_name: fake.first_name(),
            l_name: fake.last_name(),
            // Each person gets its own reference rows, like factory
            // parents; callers can reuse existing rows with `for_` or
            // by overriding the relationship with an existing model.
            tahsil: Tahsil::factory(),
            estekhdam: Estekhdam::factory(),
            semat: Semat::factory(),
            radif: Radif::factory(),
            unit: Unit::factory(),
            // An 11-digit mobile. `fake.phone_number()` can exceed the
            // 20-char column, so the value is built from digits.
            phone: format!("09{:09}", fake.number(0..1_000_000_000) as u32),
            birth_date: fake.past_date(65.years()),
            hire_date: fake.past_date(10.years()),
            status: "active".to_string(),
        })
    }
}
