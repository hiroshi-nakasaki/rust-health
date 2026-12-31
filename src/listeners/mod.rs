use std::net::IpAddr;

use laravel::event::{Event, listener};
use serde_json::json;

use crate::events::{ExampleEvent, LoginFailed, LoginLockout, PasswordChanged, UserLoggedIn, UserLoggedOut};
use crate::models::User;
use crate::support::audit_writer::{
    AuditAction, AuditActor, AuditEvent, AuditOutcome, AuditSubject, AuthorityContext, write,
};

#[listener]
pub async fn handle_example(event: Event<ExampleEvent>) {
    tracing::info!(id = event.id, "Example event received");
}

/// Record a login lockout for monitoring, and write the DENIED
/// `identity.login_failed` audit row (Records + Audit task 5
/// of 12). Neither the event nor the row carries a national
/// code or a password, so neither can disclose whether the
/// account exists; the row has no actor user and no subject
/// and therefore snapshots `visibility = 'hidden'`
/// fail-closed. A failing write is reported by the dispatching
/// handler and never turns the 429 into a 500.
#[listener]
pub async fn log_login_lockout(event: Event<LoginLockout>) -> laravel::Result<()> {
    tracing::warn!(
        ip = %event.ip,
        account_limited = event.account_limited,
        retry_after_secs = event.retry_after_secs,
        "Login locked out by rate limit"
    );
    record_login_failed("locked_out", event.surface, event.ip, event.user_agent.clone()).await
}

/// Write the DENIED `identity.login_failed` row for a failed
/// credential check (plan gap 2): wrong password, unknown
/// national code and soft-deleted account are the same coarse
/// `invalid_credentials` reason, with no actor user, no
/// subject, no national code and no password anywhere in the
/// row. Ordinary validation failures never reach here.
#[listener]
pub async fn log_login_failed(event: Event<LoginFailed>) -> laravel::Result<()> {
    record_login_failed("invalid_credentials", event.surface, event.ip, event.user_agent.clone()).await
}

/// The one failed-login audit write, shared by the credential
/// failure and the lockout so the two DENIED rows differ only
/// in the coarse reason category. The actor is the internal
/// identity system component, never a user: attributing the
/// attempt to an account would disclose that it exists.
async fn record_login_failed(
    reason_category: &'static str,
    surface: &'static str,
    ip: IpAddr,
    user_agent: Option<String>,
) -> laravel::Result<()> {
    write(
        AuditEvent::new(
            AuditActor::system("identity.login"),
            AuditAction::IdentityLoginFailed,
            AuditOutcome::Denied,
        )
        .changes(
            json!({}),
            json!({ "reason_category": reason_category, "surface": surface }),
        )
        .request_metadata(Some(ip.to_string()), user_agent),
    )
    .await?;
    Ok(())
}

/// Write one auth audit row through the single Audit writer
/// (task 5 migration of h-dashboard's
/// `ActivityLogService::write()`): the event carries only the
/// user id, so the `User` is loaded here — the writer's actor
/// is built from the authenticated model, never from a raw
/// id. Login/logout carry no subject, as in h-dashboard (the
/// visibility snapshot then comes from the actor's units); a
/// password change names the user as its subject. The
/// authority is the identity system rule: being the
/// authenticated account owner is the whole authority for
/// these self-service events. No credentials or national
/// codes are ever written here.
async fn record_activity(
    user_id: i64,
    action: AuditAction,
    subject: Option<AuditSubject>,
    authority_origin: &'static str,
    ip: IpAddr,
    user_agent: Option<String>,
) -> laravel::Result<()> {
    let user = User::query().find_or_fail(user_id).await?;
    let mut event = AuditEvent::new(
        AuditActor::authenticated(&user).with_authority(AuthorityContext::system(authority_origin)),
        action,
        AuditOutcome::Success,
    )
    .request_metadata(Some(ip.to_string()), user_agent);
    if let Some(subject) = subject {
        event = event.subject(subject);
    }
    write(event).await?;
    Ok(())
}

/// Audit a successful sign-in (`ActivityLogService::login()`:
/// type `login`, description `ورود به سیستم`).
#[listener]
pub async fn log_user_logged_in(event: Event<UserLoggedIn>) -> laravel::Result<()> {
    record_activity(
        event.user_id,
        AuditAction::Login,
        None,
        "identity.session",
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
        AuditAction::Logout,
        None,
        "identity.session",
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
        AuditAction::PasswordChange,
        Some(AuditSubject::User(event.user_id)),
        "identity.self_service",
        event.ip,
        event.user_agent.clone(),
    )
    .await
}
