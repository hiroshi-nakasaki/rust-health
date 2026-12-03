use std::net::IpAddr;

use laravel::event::{Event, listener};
use laravel::model::create;

use crate::events::{ExampleEvent, LoginLockout, PasswordChanged, UserLoggedIn, UserLoggedOut};
use crate::models::ActivityLog;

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

/// Write one audit row, mirroring h-dashboard's
/// `ActivityLogService::write()`: actor, type, description, IP and
/// user agent. Login/logout carry no subject, as in h-dashboard;
/// a password change names the user as its subject. No credentials
/// or national codes are ever written here.
async fn record_activity(
    user_id: i64,
    activity_type: &str,
    subject_type: Option<&str>,
    subject_id: Option<i64>,
    description: &str,
    ip: IpAddr,
    user_agent: Option<String>,
) -> laravel::Result<()> {
    create!(ActivityLog {
        user_id: Some(user_id),
        activity_type: activity_type.to_string(),
        subject_type: subject_type.map(str::to_string),
        subject_id,
        description: description.to_string(),
        ip_address: Some(ip.to_string()),
        user_agent,
    })
    .await?;

    Ok(())
}

/// Audit a successful sign-in (`ActivityLogService::login()`:
/// type `login`, description `ورود به سیستم`).
#[listener]
pub async fn log_user_logged_in(event: Event<UserLoggedIn>) -> laravel::Result<()> {
    record_activity(
        event.user_id,
        "login",
        None,
        None,
        "ورود به سیستم",
        event.ip,
        event.user_agent.clone(),
    )
    .await
}

/// Audit a sign-out (`ActivityLogService::logout()`:
/// type `logout`, description `خروج از سیستم`).
#[listener]
pub async fn log_user_logged_out(event: Event<UserLoggedOut>) -> laravel::Result<()> {
    record_activity(
        event.user_id,
        "logout",
        None,
        None,
        "خروج از سیستم",
        event.ip,
        event.user_agent.clone(),
    )
    .await
}

/// Audit a password change. h-dashboard does not log this; the
/// subject is the user whose password changed.
#[listener]
pub async fn log_password_changed(event: Event<PasswordChanged>) -> laravel::Result<()> {
    record_activity(
        event.user_id,
        "password_change",
        Some("User"),
        Some(event.user_id),
        "تغییر رمز عبور",
        event.ip,
        event.user_agent.clone(),
    )
    .await
}
