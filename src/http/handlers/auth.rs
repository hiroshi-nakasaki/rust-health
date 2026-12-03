//! Login with a national code (کد ملی) + password.
//!
//! Mirrors h-dashboard: users sign in with `n_code` + password, the
//! session ID is regenerated on login, and there is no public
//! registration — accounts are created only through the seeder or by an
//! admin (the `/register` route stays commented out in h-dashboard and
//! does not exist here at all).
//!
//! Rate limiting mirrors h-dashboard's `api-login` limiter (#1666):
//! five failed attempts a minute, counted separately per client IP and
//! per submitted account, so rotating source IPs cannot reset an
//! account's budget and one host cannot spray many accounts. Only
//! failed attempts count; a successful login clears the account's
//! budget.

use std::net::IpAddr;

use laravel::auth::Auth;
use laravel::hash::Password;
use laravel::inertia::{self, Page, props};
use laravel::prelude::*;
use laravel::rate_limit::{self, Limit};
use laravel::validation::{Field, RuleError, ValidRequest, ValidationRule, invalid};

use crate::events::LoginLockout;
use crate::http::handlers::welcome;
use crate::models::User;
use crate::support::national_code;

/// Five failed logins a minute, per IP and per account.
const LOGIN_LIMIT: Limit = Limit::per_minute(5);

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

pub async fn login(auth: Auth<User>, form: ValidRequest<Login>) -> laravel::Result<Redirect> {
    // Normalize Persian/Arabic digits so the lookup uses the ASCII form
    // stored in the database.
    let n_code = national_code::normalize_national_code(&form.n_code);
    let ip = form.request().ip();

    // Two independent budgets: one per client address, one per
    // submitted account. The limiter SHA-256-hashes each key before it
    // reaches the cache (laravel-rust-cache), so the raw national code
    // is never stored.
    let ip_key = format!("login:ip:{ip}");
    let account_key = format!("login:account:{n_code}");

    check_login_limit(&ip_key, ip, false).await?;
    check_login_limit(&account_key, ip, true).await?;

    // `attempt` would sign a soft-deleted user in: laravel-rust 0.1.4 has
    // no model-level soft-delete scoping, so check the credentials first
    // and reject a deleted account with the same generic error as a
    // wrong password — never reveal whether the account exists.
    let user = auth.validate(&n_code, &form.password).await?;
    let Some(user) = user.filter(|user| user.deleted_at.is_none()) else {
        rate_limit::hit(&ip_key, LOGIN_LIMIT).await?;
        rate_limit::hit(&account_key, LOGIN_LIMIT).await?;
        invalid!(n_code => "نام کاربری یا رمز عبور اشتباه است.");
    };

    // A successful login clears the account's budget. The per-IP budget
    // is shared by everyone behind one address, so one user's success
    // must not reset it — it refills on its own, one attempt per 12s.
    rate_limit::clear(&account_key).await?;

    // `login` regenerates the session ID (session fixation protection)
    // and, with `remember`, issues the 400-day remember-me cookie.
    auth.login(&user).remember(form.remember).await?;

    // No dashboard exists yet: after login the user lands on `/` until a
    // later task adds one. `intended` sends them back to the page they
    // originally tried to visit when there is one.
    Ok(Redirect::intended(welcome::show, ()))
}

/// Refuse the attempt with a 429 when a login budget is exhausted, and
/// fire the lockout event first. A failing listener must not turn the
/// lockout into a 500, so its error is reported, not propagated.
async fn check_login_limit(key: &str, ip: IpAddr, account_limited: bool) -> laravel::Result<()> {
    match rate_limit::check(key, LOGIN_LIMIT).await? {
        Ok(_) => Ok(()),
        Err(too_many) => {
            let event = LoginLockout {
                ip,
                account_limited,
                retry_after_secs: too_many.retry_after().as_secs(),
            };
            if let Err(error) = event.dispatch().await {
                laravel::report(error);
            }
            Err(too_many.into())
        }
    }
}
