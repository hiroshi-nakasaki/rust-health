use laravel::event::{Event, listener};

use crate::events::{ExampleEvent, LoginLockout};

#[listener]
pub async fn handle_example(event: Event<ExampleEvent>) {
    tracing::info!(id = event.id, "Example event received");
}

/// Record a login lockout for monitoring. The event carries no
/// credentials, so this log line can never contain a national code or
/// a password.
#[listener]
pub async fn log_login_lockout(event: Event<LoginLockout>) {
    tracing::warn!(
        ip = %event.ip,
        account_limited = event.account_limited,
        retry_after_secs = event.retry_after_secs,
        "Login locked out by rate limit"
    );
}
