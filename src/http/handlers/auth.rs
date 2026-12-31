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

use laravel::auth::{Auth, Authenticated};
use laravel::db::{self, col, values};
use laravel::hash::{self, Password};
use laravel::inertia::{self, Inertia, Page, props};
use laravel::prelude::*;
use laravel::rate_limit::{self, Limit};
use laravel::time::ToSpan;
use laravel::validation::{Field, RuleError, ValidRequest, ValidationRule, invalid};

use crate::events::{LoginFailed, LoginLockout, PasswordChanged, UserLoggedIn, UserLoggedOut};
use crate::http::handlers::welcome;
use crate::models::User;
use crate::support::{api_tokens, national_code};

/// Five failed logins a minute, per IP and per account.
const LOGIN_LIMIT: Limit = Limit::per_minute(5);

/// A bcrypt hash (cost 12, the configured default) of a password
/// nobody knows, checked when the submitted national code has no
/// account, so an unknown account takes as long to refuse as a
/// wrong password and response time does not reveal whether the
/// account exists. It is not a credential and unlocks nothing:
/// the check result is always discarded. Shared with the API
/// login (`handlers::api`), which checks credentials the same
/// manual way.
pub(crate) const DUMMY_PASSWORD_HASH: &str = "$2y$12$L6Bc/AlTQHyd9liGgGEZyOFLPHNgyxeEPfgYfBCVxJ7JIlwxyVU3u";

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

    // Two independent budgets: one per client network (the IPv4
    // address, or the IPv6 /64 network since Laravel Rust 0.5), one
    // per submitted account. The limiter SHA-256-hashes each key
    // before it reaches the cache (laravel-rust-cache), so the raw
    // national code is never stored.
    let ip_key = format!("login:ip:{}", form.request().ip_network());
    let account_key = format!("login:account:{n_code}");

    let user_agent = form.request().header("user-agent").map(str::to_string);
    check_login_limit(&ip_key, ip, false, user_agent.clone()).await?;
    check_login_limit(&account_key, ip, true, user_agent.clone()).await?;

    // Credentials are checked manually, exactly like the API login
    // (`handlers::api::login`), not with `Auth::validate`/`attempt`:
    // since Laravel Rust 0.6 those throttle by default (five
    // attempts a minute per login + client network, counted before
    // the password check) and `validate` has no way to configure
    // or disable that limit, so calling it would double-throttle
    // beside the two budgets above and could answer with the
    // framework's own 429 message instead of this handler's. The
    // budgets above stay the only login limiter, unchanged.
    //
    // `attempt` would also sign a soft-deleted user in: there is no
    // model-level soft-delete scoping, so check the credentials
    // first and reject a deleted account with the same generic
    // error as a wrong password — never reveal whether the account
    // exists. An unknown national code still pays a bcrypt check
    // against the dummy hash, so timing does not distinguish them
    // either.
    let user = User::query().filter(User::n_code.eq(&n_code)).first().await?;
    let password_matches = match &user {
        Some(user) => hash::check(&form.password, &user.password).await,
        None => {
            let _ = hash::check(&form.password, DUMMY_PASSWORD_HASH).await;
            false
        }
    };
    let Some(user) = user.filter(|user| password_matches && user.deleted_at.is_none()) else {
        rate_limit::hit(&ip_key, LOGIN_LIMIT).await?;
        rate_limit::hit(&account_key, LOGIN_LIMIT).await?;
        // One DENIED `identity.login_failed` audit row (task 5,
        // plan gap 2), with no national code, no password and
        // no account attribution. A failing listener is
        // reported, never propagated: the generic error below
        // is identical for a wrong password, an unknown code
        // and a soft-deleted account, audit failure or not.
        let failed = LoginFailed {
            ip,
            user_agent,
            surface: "web",
        };
        if let Err(error) = failed.dispatch().await {
            laravel::report(error);
        }
        invalid!(n_code => "نام کاربری یا رمز عبور اشتباه است.");
    };

    // Parity with the old `Auth::validate` (and the API login): if
    // the configured bcrypt cost rose since this hash was made,
    // upgrade it now while the plaintext is at hand.
    if hash::needs_rehash(&user.password) {
        let rehashed = hash::make(&form.password).await?;
        db::table("users")
            .filter(col("id").eq(user.id))
            .update(values! { password: String::from(rehashed) })
            .await?;
    }

    // A successful login clears the account's budget. The per-IP budget
    // is shared by everyone behind one address, so one user's success
    // must not reset it — it refills on its own, one attempt per 12s.
    rate_limit::clear(&account_key).await?;

    // `login` regenerates the session ID (session fixation protection)
    // and, with `remember`, issues the 400-day remember-me cookie.
    auth.login(&user).remember(form.remember).await?;

    // Record the sign-in, mirroring h-dashboard's
    // `ActivityLogService::login()`. A failing listener must not turn
    // a successful login into a 500, so its error is reported, not
    // propagated.
    let logged_in = UserLoggedIn {
        user_id: user.id,
        ip,
        user_agent: form.request().header("user-agent").map(str::to_string),
    };
    if let Err(error) = logged_in.dispatch().await {
        laravel::report(error);
    }

    // No dashboard exists yet: after login the user lands on `/` until a
    // later task adds one. `intended` sends them back to the page they
    // originally tried to visit when there is one.
    Ok(Redirect::intended(welcome::show, ()))
}

/// Sign the user out, mirroring h-dashboard's `POST /logout` route:
/// the activity is logged first (`ActivityLogService::logout()`),
/// then `auth.logout()` clears the session, regenerates the session
/// ID and CSRF token, and invalidates the remember-me cookies on
/// every device. Clearing the Inertia history keeps the back button
/// from showing pages the user saw while signed in.
///
/// The shared props carry no user name (see
/// `HandleInertiaRequests`), so ending the session is what clears
/// the displayed name — there is no cached `user_*_display_name`
/// session key to forget, unlike h-dashboard.
pub async fn logout(
    Authenticated(user): Authenticated<User>,
    auth: Auth<User>,
    inertia: Inertia,
    request: Request,
) -> laravel::Result<Redirect> {
    let logged_out = UserLoggedOut {
        user_id: user.id,
        ip: request.ip(),
        user_agent: request.header("user-agent").map(str::to_string),
    };
    if let Err(error) = logged_out.dispatch().await {
        laravel::report(error);
    }

    auth.logout().await?;
    inertia.clear_history();

    Ok(Redirect::to("/"))
}

/// Five wrong current-password guesses in 15 minutes, per account —
/// h-dashboard's change-password throttle (#1719). The API
/// self-service change (user/role management task 9 of 12)
/// shares this exact budget and key, so guesses cannot be
/// doubled by alternating surfaces.
pub(crate) fn change_password_limit() -> Limit {
    Limit::per(5, 15.minutes())
}

/// The one per-account change-password throttle key, shared by
/// the web form and `POST /api/v1/auth/password/change`.
pub(crate) fn change_password_throttle_key(user_id: i64) -> String {
    format!("change-password:account:{user_id}")
}

#[laravel::input]
#[validate(authenticated)]
pub struct ChangePassword {
    #[validate(required)]
    pub current_password: Password,
    /// h-dashboard: at least 8 characters, different from the
    /// current password, confirmed. The `password` rule already
    /// requires 8 characters by default; `min = 8` states it.
    #[validate(required, password(min = 8), confirmed, different(current_password))]
    pub password: Password,
}

/// The change-password form.
pub async fn show_change_password() -> Page {
    inertia::render("auth/ChangePassword", props! {})
}

/// Change the signed-in user's password, mirroring h-dashboard's
/// change-password flow: verify the current password under a
/// per-account throttle, then `update_password` stores the new hash,
/// keeps this device signed in with a fresh session ID, and ends
/// every other session and remember-me cookie — the database and
/// memory session drivers delete the user's other stored sessions,
/// and any surviving session fails the password-fingerprint check on
/// its next request. Every API token of the user is then deleted
/// (API-first task 7), mirroring h-dashboard's
/// `$user->tokens()->delete()`, so API devices must sign in again
/// with the new password; a failed change (wrong current password
/// or a validation error) deletes nothing, and the web session
/// itself is untouched beyond `update_password`'s own rotation.
/// A successful change also clears `must_change_password`
/// (task 9 of 12), lifting the redirect-to-here enforcement;
/// the existing `PasswordChanged` audit row is kept as the
/// one audit record of the change on this surface.
pub async fn change_password(
    Authenticated(user): Authenticated<User>,
    auth: Auth<User>,
    form: ValidRequest<ChangePassword>,
) -> laravel::Result<Redirect> {
    let limit = change_password_limit();
    let key = change_password_throttle_key(user.id);
    let ip = form.request().ip();

    // The per-account budget is checked before the current password,
    // so a locked-out account cannot burn guesses probing it.
    if let Err(too_many) = rate_limit::check(&key, limit).await? {
        let minutes = too_many.retry_after().as_secs().div_ceil(60).max(1);
        let message = format!("تلاش‌های زیادی برای تغییر رمز انجام شده است. لطفاً {minutes} دقیقه دیگر دوباره تلاش کنید.");
        invalid!(current_password => message);
    }

    // `current_password` is deliberately NOT a validation rule here:
    // a failed guess must burn the budget above, and validation runs
    // before this handler. `check_password` verifies it instead.
    if !auth.check_password(&form.current_password).await? {
        rate_limit::hit(&key, limit).await?;
        invalid!(current_password => "رمز فعلی اشتباه است.");
    }

    // A successful change clears the account's budget (#1719).
    rate_limit::clear(&key).await?;

    auth.update_password(&form.password).await?;

    // Clear the forced-change flag (task 9 of 12) immediately
    // after the password update, in the same small window as
    // the token revocation below: `update_password` exposes no
    // transaction hook to join, and propagating an error here
    // keeps a still-flagged account visible instead of silent.
    db::table("users")
        .filter(col("id").eq(user.id))
        .update(values! { must_change_password: false })
        .await?;

    // Delete all of the user's API tokens (task 7), immediately
    // after the password update and before anything else.
    // `update_password` is one framework operation bundling the
    // hash store with the session-fingerprint refresh and the
    // other-session teardown, and it exposes no transaction hook
    // to join, so the delete cannot share its transaction;
    // running it next, and propagating its error, keeps the
    // window between the two writes as small as the framework
    // allows.
    api_tokens::revoke_all_for_access_change(&user).await?;

    let changed = PasswordChanged {
        user_id: user.id,
        ip,
        user_agent: form.request().header("user-agent").map(str::to_string),
    };
    if let Err(error) = changed.dispatch().await {
        laravel::report(error);
    }

    inertia::flash("status", "رمز عبور با موفقیت تغییر کرد.")?;
    Ok(Redirect::back())
}

/// Refuse the attempt with a 429 when a login budget is exhausted, and
/// fire the lockout event first (its listener writes the DENIED
/// `identity.login_failed` row, reason `locked_out`). A failing
/// listener must not turn the lockout into a 500, so its error is
/// reported, not propagated.
async fn check_login_limit(
    key: &str,
    ip: IpAddr,
    account_limited: bool,
    user_agent: Option<String>,
) -> laravel::Result<()> {
    match rate_limit::check(key, LOGIN_LIMIT).await? {
        Ok(_) => Ok(()),
        Err(too_many) => {
            let event = LoginLockout {
                ip,
                account_limited,
                retry_after_secs: too_many.retry_after().as_secs(),
                user_agent,
                surface: "web",
            };
            if let Err(error) = event.dispatch().await {
                laravel::report(error);
            }
            Err(too_many.into())
        }
    }
}
