use std::net::IpAddr;

use laravel::event::Event;

#[derive(Event)]
pub struct ExampleEvent {
    pub id: u64,
}

/// Fired when a login attempt is refused because the per-IP or
/// per-account budget is exhausted — the Laravel PHP `Lockout` event.
/// Carries no national code and no password, only the client address,
/// which limit tripped, and how long to wait. Since Records +
/// Audit task 5 of 12 the listener also writes the DENIED
/// `identity.login_failed` audit row (reason `locked_out`), so
/// the event carries the request metadata that row records:
/// user agent and surface (`web` or `api`).
#[derive(Event)]
pub struct LoginLockout {
    pub ip: IpAddr,
    pub account_limited: bool,
    pub retry_after_secs: u64,
    pub user_agent: Option<String>,
    pub surface: &'static str,
}

/// Fired when a login attempt fails credential checking (wrong
/// password, unknown national code, or a soft-deleted account —
/// deliberately indistinguishable, Records + Audit task 5 of
/// 12, plan gap 2). Carries no national code, no password and
/// no user id: the listener writes one DENIED
/// `identity.login_failed` audit row with no actor user and no
/// subject, so neither the response nor the stored row can
/// disclose whether the account exists. `reason` is the coarse
/// category only (`invalid_credentials`); lockouts travel
/// through [`LoginLockout`] with reason `locked_out`. Ordinary
/// validation failures (422) never fire this event.
#[derive(Event)]
pub struct LoginFailed {
    pub ip: IpAddr,
    pub user_agent: Option<String>,
    pub surface: &'static str,
}

/// Fired after a user signs in with n_code + password, mirroring
/// h-dashboard's `ActivityLogService::login()`.
#[derive(Event)]
pub struct UserLoggedIn {
    pub user_id: i64,
    pub ip: IpAddr,
    pub user_agent: Option<String>,
}

/// Fired before a signed-in user is logged out, mirroring
/// h-dashboard's `ActivityLogService::logout()`. Dispatched before
/// the session is cleared, while the user is still known.
#[derive(Event)]
pub struct UserLoggedOut {
    pub user_id: i64,
    pub ip: IpAddr,
    pub user_agent: Option<String>,
}

/// Fired after the signed-in user changes their password. h-dashboard
/// does not log password changes; this is an addition for rust-health
/// so a takeover attempt leaves a trail.
#[derive(Event)]
pub struct PasswordChanged {
    pub user_id: i64,
    pub ip: IpAddr,
    pub user_agent: Option<String>,
}
