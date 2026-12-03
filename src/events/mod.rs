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
