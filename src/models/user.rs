use laravel::auth::{Authenticatable, RememberToken, policy};
use laravel::hash::PasswordHash;
use laravel::model::{BelongsTo, Faker, IntoCreate, create, factory, model};
use laravel::time::Timestamp;

use crate::models::Person;
use crate::support::authorization;
use crate::support::national_code;

#[model(table = "users", morph = "App\\Models\\User")]
#[derive(Authenticatable)]
pub struct User {
    pub id: i64,
    /// Login name: the 10-digit Iranian national code (کد ملی).
    /// No email column exists in rust-health, unlike the Laravel PHP
    /// default — this mirrors h-dashboard, where users log in with
    /// `n_code` + password.
    #[auth(username)]
    pub n_code: String,
    #[serde(skip)]
    pub password: PasswordHash,
    /// Free-form per-user preferences (h-dashboard casts this to array).
    /// Stored as `jsonb`; `None` means "no preferences saved yet".
    pub settings: Option<serde_json::Value>,
    #[serde(skip)]
    pub remember_token: Option<RememberToken>,
    /// Soft delete, as in h-dashboard. laravel-rust 0.1.4 has no
    /// model-level soft-delete scoping: queries must filter
    /// `User::deleted_at.is_null()` themselves, and "deleting" a user
    /// means setting this column, never a hard `DELETE`. The login task
    /// must verify a soft-deleted user cannot authenticate.
    pub deleted_at: Option<Timestamp>,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,

    /// The person this account belongs to, joined on the national code
    /// (not on `id`): `users.n_code` references `persons.n_code`.
    /// Non-optional on purpose — the database foreign key guarantees
    /// the person row exists, so a missing person is an error, not a
    /// user without a name.
    #[belongs_to(foreign_key = "n_code", owner_key = "n_code")]
    pub person: BelongsTo<Person>,
}

impl User {
    /// Display name, mirroring h-dashboard's `User::name` accessor
    /// (`Person` first + last name, `'کاربر بدون پروفایل'` fallback).
    /// Requires the person to be eager-loaded (`.with(User::person)`);
    /// h-dashboard cached the name in the session after login, which
    /// handlers here can do the same way if they need it repeatedly.
    pub fn display_name(&self) -> String {
        self.person
            .try_loaded()
            .map(|person| person.full_name())
            .unwrap_or_else(|| "کاربر بدون پروفایل".to_string())
    }
}

#[factory(User)]
pub struct UserFactory;

impl UserFactory {
    fn definition(fake: &mut Faker) -> impl IntoCreate<User> {
        create!(User {
            // Same rule as PersonFactory: a valid check digit, so the
            // code passes `national_code::is_valid_national_code`.
            // Tests that need a matching person row must create the
            // Person first and override `n_code` with its code.
            n_code: national_code::with_check_digit(fake.number(100_000_000..1_000_000_000) as u32),
            password: "password",
        })
    }
}

/// Authorization for user and role administration, backed by Spatie
/// permissions.
///
/// h-dashboard gates its user/role administration behind `manage_users`
/// and `manage_roles`; these abilities check the same grants in Rust.
/// There is deliberately no super-admin bypass here: the permission
/// middleware and the policies both fail closed, and an unknown
/// permission denies instead of erroring (see
/// `crate::support::authorization`).
pub struct UserPolicy;

#[policy]
impl UserPolicy {
    pub async fn manage_users(user: &User) -> laravel::Result<bool> {
        authorization::has_permission(user, "manage_users").await
    }

    pub async fn manage_roles(user: &User) -> laravel::Result<bool> {
        authorization::has_permission(user, "manage_roles").await
    }
}
