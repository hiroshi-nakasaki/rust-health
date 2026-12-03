use std::net::IpAddr;

use laravel::event::Event;

#[derive(Event)]
pub struct ExampleEvent {
    pub id: u64,
}

/// Fired when a login attempt is refused because the per-IP or
/// per-account budget is exhausted — the Laravel PHP `Lockout` event.
/// Carries no national code and no password, only the client address,
/// which limit tripped, and how long to wait.
#[derive(Event)]
pub struct LoginLockout {
    pub ip: IpAddr,
    pub account_limited: bool,
    pub retry_after_secs: u64,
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
