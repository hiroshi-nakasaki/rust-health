//! Login with a national code (کد ملی) + password.
//!
//! Mirrors h-dashboard: users sign in with `n_code` + password, the
//! session ID is regenerated on login, and there is no public
//! registration — accounts are created only through the seeder or by an
//! admin (the `/register` route stays commented out in h-dashboard and
//! does not exist here at all).
//!
//! Rate limiting lives in its own task ([rust-health] Rate limiting و
//! امنیت لاگین); this handler only authenticates.

use laravel::auth::Auth;
use laravel::hash::Password;
use laravel::inertia::{self, Page, props};
use laravel::prelude::*;
use laravel::validation::{Field, RuleError, ValidationRule, invalid};

use crate::http::handlers::welcome;
use crate::models::User;
use crate::support::national_code;

/// A national code must be exactly 10 digits with a valid check digit
/// (see `crate::support::national_code`). Persian/Arabic digits are
/// normalized before checking, so `۰۰۱۲۳۴۵۶۷۹` is accepted like
/// `0012345679`.
pub struct NationalCode;

impl ValidationRule for NationalCode {
    async fn validate(&self, field: &Field<'_>) -> Result<(), RuleError> {
        match field.value.and_then(|value| value.as_str()) {
            Some(value) if national_code::is_valid_national_code(value) => Ok(()),
            _ => Err(field.reject("کد ملی باید ۱۰ رقم و معتبر باشد.")),
        }
    }
}

#[laravel::input]
#[validate(anyone)]
pub struct Login {
    #[validate(required, NationalCode)]
    pub n_code: String,
    #[validate(required)]
    pub password: Password,
    #[serde(default)]
    pub remember: bool,
}

/// The login form. Marked as the auth login page so the `Authenticate`
/// middleware redirects guests here.
#[laravel::auth::page(login)]
pub async fn show_login() -> Page {
    inertia::render("auth/Login", props! {})
}

pub async fn login(auth: Auth<User>, Valid(form): Valid<Login>) -> laravel::Result<Redirect> {
    // Normalize Persian/Arabic digits so the lookup uses the ASCII form
    // stored in the database.
    let n_code = national_code::normalize_national_code(&form.n_code);

    // `attempt` would sign a soft-deleted user in: laravel-rust 0.1.4 has
    // no model-level soft-delete scoping, so check the credentials first
    // and reject a deleted account with the same generic error as a
    // wrong password — never reveal whether the account exists.
    let user = auth.validate(&n_code, &form.password).await?;
    let Some(user) = user.filter(|user| user.deleted_at.is_none()) else {
        invalid!(n_code => "نام کاربری یا رمز عبور اشتباه است.");
    };

    // `login` regenerates the session ID (session fixation protection)
    // and, with `remember`, issues the 400-day remember-me cookie.
    auth.login(&user).remember(form.remember).await?;

    // No dashboard exists yet: after login the user lands on `/` until a
    // later task adds one. `intended` sends them back to the page they
    // originally tried to visit when there is one.
    Ok(Redirect::intended(welcome::show, ()))
}
