//! `must_change_password` enforcement (user/role management
//! task 9 of 12).
//!
//! An account an admin created or reset by hand carries
//! `users.must_change_password = true` (task 3): the handed-over
//! password must not become permanent. Until the user changes
//! it, both surfaces are restricted to the change itself:
//!
//! - API: [`require_password_changed`] answers `403` in the
//!   ADR-2 envelope with code `PASSWORD_CHANGE_REQUIRED`. It is
//!   mounted inside the token guard and the general rate limit,
//!   before the ability gate — auth -> rate limit ->
//!   must-change -> ability — on every authenticated v1 route
//!   except the exempt self-scoped trio (`GET /me`,
//!   `POST /auth/password/change`, `POST /logout`), which sit
//!   outside it in `src/routes/api.rs`. Token refresh is inside
//!   it, so a restricted token cannot be rotated into a fresh
//!   one; login stays public and still mints the restricted
//!   token, and health is untouched.
//! - Web: [`redirect_if_password_change_required`] redirects a
//!   signed-in flagged user to `/change-password` from every
//!   authenticated page except `GET`/`POST /change-password`
//!   and `POST /logout`, which sit outside it in
//!   `src/routes/web.rs` — so there is no redirect loop and
//!   signing out always works. Assets are not behind
//!   `Authenticate` and are unaffected.
//!
//! The flag is read fresh from the database on every request —
//! never from the token (tokens do not carry it) and never from
//! a session snapshot — so clearing it (either surface) or
//! setting it (an admin reset) takes effect on the very next
//! request. The shared contracts are silent on this flag and
//! on `PASSWORD_CHANGE_REQUIRED`; both are a deliberate
//! rust-health local deviation, recorded in the OpenAPI intro.
//!
//! A request with no current token — the testing `acting_as`
//! bypass, which skips the guard — passes the API middleware
//! untouched, exactly like the rate limit, so the ability gate
//! and the self-scoped handlers keep failing closed on it
//! (403 `AUTH_FORBIDDEN` / 401 `AUTH_UNAUTHENTICATED`) instead
//! of the answer changing to `PASSWORD_CHANGE_REQUIRED`.

use laravel::auth::Auth;
use laravel::db::{self, col};
use laravel::http::{Next, middleware};
use laravel::prelude::*;

use crate::models::User;
use crate::support::api_error::ApiError;
use crate::support::api_tokens;

/// The flag, fresh from the `users` row. A missing row reads
/// as unflagged: the guard/session already authenticated the
/// user, and a vanished account is refused by those layers,
/// not invented here.
async fn must_change_password(user_id: i64) -> laravel::Result<bool> {
    let flag: Option<bool> = db::table("users")
        .filter(col("id").eq(user_id))
        .value("must_change_password")
        .await?;
    Ok(flag.unwrap_or(false))
}

/// API enforcement: a flagged caller's token reaches only the
/// exempt self-scoped routes mounted outside this middleware;
/// everything inside it — refresh and every gated route — is
/// `403 PASSWORD_CHANGE_REQUIRED`, whatever abilities or
/// permissions the caller holds.
#[middleware]
pub async fn require_password_changed(auth: Auth<User>, request: Request, next: Next) -> laravel::Result<Response> {
    if api_tokens::current().is_none() {
        return Ok(next.run(request).await);
    }
    let Some(user) = auth.user().await? else {
        return Ok(next.run(request).await);
    };
    if must_change_password(user.id).await? {
        return Err(ApiError::password_change_required().into_error());
    }
    Ok(next.run(request).await)
}

/// Web enforcement: a flagged signed-in user is redirected to
/// the change-password form from every authenticated page
/// mounted inside this middleware. The form itself and logout
/// sit outside it, so the redirect cannot loop.
#[middleware]
pub async fn redirect_if_password_change_required(
    auth: Auth<User>,
    request: Request,
    next: Next,
) -> laravel::Result<Response> {
    let Some(user) = auth.user().await? else {
        return Ok(next.run(request).await);
    };
    if must_change_password(user.id).await? {
        return Ok(Response::new(Redirect::to("/change-password")));
    }
    Ok(next.run(request).await)
}
