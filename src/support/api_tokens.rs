//! Issuing, resolving and rotating API bearer tokens, the request
//! guard, and the permission -> ability mapping (API-first phase,
//! tasks 3-7 of 12).
//!
//! Laravel Rust 0.1.4 has no Sanctum — only `RequestGuard` +
//! `Authenticate::via::<G>()` + `request.bearer_token()` — and its
//! authentication guide says to implement the token guard yourself
//! and store only a hash. This module is that implementation, on
//! the `api_tokens` table from task 2. The ability + permission
//! gate itself is middleware (`http::middleware::require_api_access`,
//! task 4); the login/logout/me handlers are task 5
//! (`http::handlers::api`) and refresh/reuse is task 6. The token
//! cap, revocation and rotation those handlers need live here.
//!
//! Reuse detection (task 6, the h-dashboard #2176 shape) sits in
//! [`resolve`], i.e. in the guard, so presenting a rotated token
//! to *any* `/api/v1/*` route revokes its whole family. The one
//! exception is the loser of two concurrent refreshes: both pass
//! the guard while the row is still live, [`refresh`] serialises
//! them on the row lock, and the loser — which finds the row
//! already rotated only after taking the lock — gets a plain 401
//! without touching the winner's token. A sequential replay
//! instead meets the rotated row at the guard and is reuse. There
//! is no grace window and no idempotency key for refresh.
//!
//! How the current token reaches a handler or a later middleware:
//! `RequestGuard::user` returns only the `User`, so the token
//! itself needs another channel. The framework's per-request
//! context is that channel — the guard stores the resolved
//! [`CurrentApiToken`] (id + abilities, never the plaintext or the
//! hash) as a *hidden* context value (`context::add_hidden`, kept
//! out of the logs), and anything running later in the same
//! request reads it back with [`current`]. This is proven end to
//! end by `GET /api/v1/me` (task 5), which echoes the current
//! token's abilities for a real bearer token. The predetermined fallback
//! (a dedicated API middleware resolving the token itself, with
//! `Authenticate::via` only producing the 401) was therefore not
//! needed.
//!
//! One consequence: `Authenticate::via` skips the guard when a
//! user is already on the request (the testing `acting_as`
//! helper), so on such a request [`current`] is `None`. The
//! ability gate (task 4) fails closed on `None` rather than
//! treating "authenticated, no token" as allowed.
//!
//! `POST /api/v1/logout` is the one v1 route that also accepts the
//! web session cookie (upstream-sync follow-up, h-dashboard
//! #2448), so it does not sit behind [`ApiTokenGuard`]: the
//! dual-auth middleware in `http::middleware::api_logout` resolves
//! the Bearer token through [`resolve`] here and/or the session
//! user through the session guard, and records which credentials
//! were presented as an [`ApiLogoutContext`] in the same hidden
//! context channel. No other v1 route reads it, and no other v1
//! route becomes cookie-authenticatable.

use laravel::auth::RequestGuard;
use laravel::container::singleton;
use laravel::db::{self, Json, col, values};
use laravel::model::create;
use laravel::prelude::*;
use laravel::str;
use laravel::time::{Timestamp, ToSpan};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::models::{ApiToken, User};
use crate::support::authorization;

/// Plaintext token length. `str::random` draws letters and digits
/// (62 symbols, ≈5.95 bits each) from the OS CSPRNG, so 64
/// characters carry ≈381 bits — comfortably above the 256-bit
/// floor for an opaque bearer token.
const PLAIN_TEXT_LENGTH: usize = 64;

/// Default token lifetime: 24 hours from issue, the h-dashboard
/// rule carried into the API-first plan.
const DEFAULT_LIFETIME_HOURS: i64 = 24;

/// Live-token cap per user (task 5), the h-dashboard rule: issuing
/// beyond it prunes the oldest live tokens. "Live" means not
/// revoked and not expired — revoked/rotated and expired rows do
/// not consume the budget.
pub const MAX_LIVE_TOKENS_PER_USER: usize = 10;

/// Refresh window (task 6): a token may rotate only in the last
/// 60 minutes of its life (`expires_at - 60min ..= expires_at`),
/// the h-dashboard #2138 rule. Earlier is
/// `400 TOKEN_REFRESH_TOO_EARLY` and leaves the token untouched;
/// an expired token cannot refresh at all (the guard's generic
/// 401, like every other token failure).
pub const REFRESH_WINDOW_MINUTES: i64 = 60;

/// Hidden context key for the current token. Hidden values stay
/// out of log lines, unlike `context::add`.
const CURRENT_TOKEN_KEY: &str = "api.current_token";

/// Hidden context key for the logout branch record
/// ([`ApiLogoutContext`]), set only on `POST /api/v1/logout`.
const LOGOUT_CONTEXT_KEY: &str = "api.logout_context";

/// The v1 read ability for the units endpoints (task 8).
pub const UNITS_READ: &str = "units:read";

/// The v1 read ability for the persons endpoints (task 11).
pub const PERSONS_READ: &str = "persons:read";

/// The v1 read ability for the tickets endpoints (tickets task 2).
pub const TICKETS_READ: &str = "tickets:read";

/// The v1 write ability for the tickets endpoints (tickets
/// task 2) — the first write ability; the meta/target-units
/// preparation endpoints already sit behind it, like h-dashboard.
pub const TICKETS_WRITE: &str = "tickets:write";

/// The v1 read ability for the user-management endpoints
/// (user/role management task 2 of 12; handlers land in tasks
/// 4 and 11). Issued only from `manage_users`.
pub const USERS_READ: &str = "users:read";

/// The v1 write ability for the user-management endpoints
/// (user/role management task 2 of 12; handlers land in tasks
/// 5, 6 and 8). Issued only from `manage_users`.
pub const USERS_WRITE: &str = "users:write";

/// The v1 read ability for the role/permission endpoints
/// (user/role management task 2 of 12; handlers land in task
/// 7). Issued only from `manage_roles`.
pub const ROLES_READ: &str = "roles:read";

/// The v1 write ability for the role/permission endpoints
/// (user/role management task 2 of 12; handlers land in task
/// 7). Issued only from `manage_roles`.
pub const ROLES_WRITE: &str = "roles:write";

/// The v1 read ability for the general audit endpoints
/// (Records + Audit task 1 of 12; handler in task 6). Issued
/// only from `view_audit`.
pub const AUDIT_READ: &str = "audit:read";

/// The v1 read ability for the records endpoints (Records +
/// Audit task 1 of 12; handlers in tasks 9-11). Issued only
/// from `manage_records`.
pub const RECORDS_READ: &str = "records:read";

/// The v1 write ability for the records endpoints (Records +
/// Audit task 1 of 12; handlers in tasks 9-10). Issued only
/// from `manage_records`.
pub const RECORDS_WRITE: &str = "records:write";

/// The v1 ownership-transfer ability for records (Records +
/// Audit task 1 of 12; handler in task 10). Issued only from
/// `transfer_record_ownership`, and the transfer operation
/// additionally requires `records:write` + `manage_records`, so
/// this ability alone never reaches a record.
pub const RECORDS_TRANSFER: &str = "records:transfer";

/// The single permission -> ability mapping for v1 tokens: each
/// ability is issued when the user holds ANY of its permissions.
/// Units and persons stay read-only and there is no
/// `notifications:*`; tickets (task 2 of 14) adds the first write
/// ability. `tickets:read` comes from any ticket permission —
/// including `create_ticket` alone, so a plain `user` can see
/// their own tickets (a deliberate deviation from h-dashboard,
/// where that role got write without read) — and `tickets:write`
/// from `create_ticket` or `manage_unit_tickets`. User/role
/// management (task 2 of 12) adds `users:read` + `users:write`
/// from `manage_users` alone and `roles:read` + `roles:write`
/// from `manage_roles` alone: neither permission issues the
/// other pair, so account creation/editing with a role or
/// direct-permission assignment needs both permissions (and
/// both write abilities), exactly like the web panel. Records +
/// Audit (task 1 of 12) appends `audit:read` from `view_audit`
/// alone, `records:read` + `records:write` from
/// `manage_records` alone and `records:transfer` from
/// `transfer_record_ownership` alone: no one of the three new
/// permissions issues another's ability, and ownership transfer
/// is a dual gate (`records:write` + `records:transfer` with
/// `manage_records` + `transfer_record_ownership`), so the
/// special permission never substitutes for record visibility.
/// Tokens
/// issued before this mapping widened do not carry the new
/// abilities until their next login or refresh — refresh
/// rebuilds abilities from current permissions, never copies
/// them, and no token migration is made. An ability only
/// attenuates: every gated endpoint also checks the fresh Spatie
/// permission, so an ability alone opens nothing and there is no
/// wildcard. Login and refresh issue abilities only through
/// [`api_token_abilities`], and the OpenAPI contract test pins
/// this same table; adding a row is how a later phase widens the
/// API, never by issuing an ability ad hoc at a call site.
pub const ABILITY_PERMISSIONS: &[(&str, &[&str])] = &[
    (UNITS_READ, &["organization"]),
    (PERSONS_READ, &["kargozini", "manage_personnel"]),
    (
        TICKETS_READ,
        &[
            "create_ticket",
            "view_assigned_tickets",
            "view_all_tickets",
            "manage_unit_tickets",
        ],
    ),
    (TICKETS_WRITE, &["create_ticket", "manage_unit_tickets"]),
    (USERS_READ, &["manage_users"]),
    (USERS_WRITE, &["manage_users"]),
    (ROLES_READ, &["manage_roles"]),
    (ROLES_WRITE, &["manage_roles"]),
    (AUDIT_READ, &["view_audit"]),
    (RECORDS_READ, &["manage_records"]),
    (RECORDS_WRITE, &["manage_records"]),
    (RECORDS_TRANSFER, &["transfer_record_ownership"]),
];

/// The abilities a fresh v1 token for `user` carries, from
/// [`ABILITY_PERMISSIONS`] in table order: deterministic and
/// duplicate-free (each ability appears once in the table). A
/// user with none of the mapped permissions gets an empty list —
/// their token can still reach the self-scoped routes (me,
/// logout, refresh), which do not use the ability gate.
pub async fn api_token_abilities(user: &User) -> laravel::Result<Vec<String>> {
    let mut abilities = Vec::new();
    for (ability, permissions) in ABILITY_PERMISSIONS {
        for permission in *permissions {
            if authorization::has_permission(user, permission).await? {
                abilities.push((*ability).to_string());
                break;
            }
        }
    }
    Ok(abilities)
}

/// The token that authenticated the current request: its row id
/// and its abilities. Deliberately carries neither the plaintext
/// (never stored anywhere) nor the hash (nothing downstream needs
/// it, and it must not leak through serialization or logs).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CurrentApiToken {
    pub id: i64,
    pub abilities: Vec<String>,
}

/// A freshly issued token. `plain_text_token` is the one and only
/// copy of the plaintext: hand it to the client once (task 5's
/// login response) and drop it. It is never stored or logged —
/// the database holds only its SHA-256 in `token.token_hash` —
/// and `Debug` is implemented by hand so a stray `{:?}` cannot
/// print it either.
pub struct IssuedApiToken {
    pub token: ApiToken,
    pub plain_text_token: String,
}

impl std::fmt::Debug for IssuedApiToken {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("IssuedApiToken")
            .field("token_id", &self.token.id)
            .field("plain_text_token", &"[redacted]")
            .finish()
    }
}

/// A token that resolved successfully: the user it belongs to and
/// the current-token view (id + abilities) for the context.
pub struct ResolvedApiToken {
    pub user: User,
    pub current: CurrentApiToken,
}

/// The SHA-256 hex digest stored in `api_tokens.token_hash` for a
/// plaintext token. Public so tests (and only tests) can pin that
/// what is stored is exactly this digest and never the plaintext.
pub fn hash_token(plain_text_token: &str) -> String {
    hex::encode(Sha256::digest(plain_text_token.as_bytes()))
}

/// Issue a token for `user` with the given device `name` and
/// ready-made `abilities` (callers get them from
/// [`api_token_abilities`], the only mapping). The plaintext is
/// generated here, returned once in the [`IssuedApiToken`], and
/// never persisted or logged; only its SHA-256 is stored.
/// `expires_at` is 24 hours from now and `family_id` is a fresh
/// uuid — every independent issue starts a new refresh family
/// (rotation in task 6 inherits the family of the token it
/// replaces, through its own path, not this one).
///
/// The live-token cap ([`MAX_LIVE_TOKENS_PER_USER`]) is enforced
/// in the same transaction, mint first: the new row is created,
/// then the oldest live tokens beyond the cap are pruned
/// (hard-deleted — they were never rotated, so no reuse trail is
/// lost), so the returned token is never the one removed. The
/// user row is locked first, serializing concurrent logins for
/// the same user so two of them cannot both prune past the cap.
pub async fn issue(user: &User, name: &str, abilities: Vec<String>) -> laravel::Result<IssuedApiToken> {
    let plain_text_token = str::random(PLAIN_TEXT_LENGTH);
    let name = name.to_string();

    let token = db::transaction(async |_| {
        let _locked_user: Option<i64> = db::table("users")
            .filter(col("id").eq(user.id))
            .lock_for_update()
            .value("id")
            .await?;

        let token = create!(ApiToken {
            user_id: user.id,
            name,
            token_hash: hash_token(&plain_text_token),
            abilities: Json(abilities),
            family_id: str::uuid(),
            expires_at: laravel::now() + DEFAULT_LIFETIME_HOURS.hours(),
        })
        .await?;

        prune_beyond_cap(user.id, token.id).await?;

        Ok(token)
    })
    .await?;

    Ok(IssuedApiToken {
        token,
        plain_text_token,
    })
}

/// Delete the oldest live tokens of `user_id` beyond
/// [`MAX_LIVE_TOKENS_PER_USER`], never touching `keep_id` (the
/// token just minted). Runs inside `issue`'s transaction.
async fn prune_beyond_cap(user_id: i64, keep_id: i64) -> laravel::Result<()> {
    let now: Timestamp = laravel::now().into();
    let live_ids: Vec<i64> = ApiToken::query()
        .filter(ApiToken::user_id.eq(user_id) & ApiToken::revoked_at.is_null() & ApiToken::expires_at.gt(now))
        .order_by(ApiToken::created_at.asc())
        .order_by(ApiToken::id.asc())
        .pluck(ApiToken::id)
        .await?;

    let excess = live_ids.len().saturating_sub(MAX_LIVE_TOKENS_PER_USER);
    for id in live_ids.into_iter().take(excess) {
        if id != keep_id {
            db::table("api_tokens").filter(col("id").eq(id)).delete().await?;
        }
    }

    Ok(())
}

/// Revoke one token by id: stamp `revoked_at` on its row, the
/// same marker `resolve` already rejects. The row stays, unlike
/// h-dashboard's hard delete, so the lifecycle tasks keep the
/// trail. Other tokens of the same user are untouched. API
/// logout does not use this — it revokes the whole family
/// ([`revoke_family_on_logout`]).
pub async fn revoke(token_id: i64) -> laravel::Result<()> {
    db::table("api_tokens")
        .filter(col("id").eq(token_id))
        .update(values! { revoked_at: laravel::now() })
        .await?;
    Ok(())
}

/// Revoke the caller's whole token family on API logout
/// (upstream-sync task 1 of 6, h-dashboard PR #2399): stamp
/// `revoked_at` on every still-active row of the current
/// token's `family_id`, not only the current row, so a
/// successor minted by a concurrent refresh in the same family
/// does not survive logout. Other families (other
/// logins/devices) of the same user are untouched, and rows
/// already revoked/rotated keep their original stamps — in
/// particular `rotated_at` is never written here, so a
/// logged-out token replayed later is still plain revocation,
/// not reuse. Returns how many rows were revoked, or `None`
/// when the token does not belong to `user` (fail-closed; the
/// handler answers the generic 401).
///
/// The current row is locked first (`SELECT ... FOR UPDATE`,
/// the same lock [`refresh`] serialises on), inside one
/// transaction, and the family is re-read only after the lock:
/// if a refresh of the current token committed first, its
/// successor already exists when the family update runs and is
/// revoked with the rest; if logout takes the lock first, the
/// waiting refresh finds the row revoked under its own lock
/// and mints nothing. A plain family update without the lock
/// could miss a successor inserted by a refresh still in
/// flight. The identity contract (v0.8 section 6) already
/// requires every credential of the logged-out session to be
/// unusable while other sessions stay untouched; the
/// concurrent-refresh successor case is not spelled out there
/// yet (contracts unchanged since 2026-12-14) — a recorded
/// gap, implemented per upstream #2399.
pub async fn revoke_family_on_logout(user: &User, current_token_id: i64) -> laravel::Result<Option<u64>> {
    db::transaction(async |_| {
        let _locked: Option<i64> = db::table("api_tokens")
            .filter(col("id").eq(current_token_id))
            .lock_for_update()
            .value("id")
            .await?;

        let Some(current) = ApiToken::query()
            .filter(ApiToken::id.eq(current_token_id))
            .first()
            .await?
        else {
            return Ok(None);
        };
        if current.user_id != user.id {
            return Ok(None);
        }

        let revoked: u64 = db::table("api_tokens")
            .filter(col("family_id").eq(current.family_id) & col("user_id").eq(user.id) & col("revoked_at").is_null())
            .update(values! {
                revoked_at: laravel::now(),
                updated_at: laravel::now(),
            })
            .await?;

        Ok(Some(revoked))
    })
    .await
}

/// Delete every API token of `user` (task 7), returning how many
/// rows were removed. Hard delete, like h-dashboard's Sanctum
/// `$user->tokens()->delete()` — not a `revoked_at` stamp — so no
/// token of any family survives, live, revoked or rotated alike.
/// Idempotent: a second call deletes nothing and returns 0.
/// Other users' tokens are untouched.
///
/// Callers: the web password change (`http::handlers::auth`)
/// calls this right after a successful change, so every device
/// must sign in to the API again with the new password. There is
/// no user/role management UI yet; when one arrives, an
/// *effective* access change must call this too — a role or
/// permission grant/revoke that changes what the user may do, or
/// deleting/renaming a permission — while a neutral edit (a role
/// rename, a unit-only change) must not, exactly as in
/// h-dashboard. Abilities are also re-checked against permissions
/// per request (task 4), so this is the belt to that braces: it
/// forces fresh tokens carrying the new projection.
pub async fn revoke_all_for_access_change(user: &User) -> laravel::Result<u64> {
    db::table("api_tokens")
        .filter(col("user_id").eq(user.id))
        .delete()
        .await
}

/// Grace period after expiry before a token row is pruned
/// (task 12): h-dashboard's `sanctum:prune-expired --hours=24`.
/// With the 24-hour lifetime a row is hard-deleted about 48
/// hours after issue.
pub const PRUNE_GRACE_HOURS: i64 = 24;

/// Hard-delete token rows that expired more than
/// [`PRUNE_GRACE_HOURS`] ago, returning how many were removed
/// (task 12, run daily by the scheduler through the
/// `api-tokens:prune-expired` command). Rows that have not
/// expired yet — live, revoked or rotated alike — are never
/// touched, so reuse detection keeps working for the token's
/// whole life plus the grace period. Idempotent: a second run
/// deletes nothing and returns 0. Only the count is logged,
/// never a token, its hash or a national code.
pub async fn prune_expired() -> laravel::Result<u64> {
    let cutoff: Timestamp = (laravel::now() - PRUNE_GRACE_HOURS.hours()).into();
    let pruned: u64 = db::table("api_tokens")
        .filter(col("expires_at").lt(cutoff))
        .delete()
        .await?;
    tracing::info!(event = "api.tokens.pruned", pruned, "Expired API tokens pruned");
    Ok(pruned)
}

/// The outcome of a refresh attempt (task 6). `TooEarly` is the
/// only distinguishable refusal (400 `TOKEN_REFRESH_TOO_EARLY`);
/// every other failure — expired, already rotated by a concurrent
/// refresh, soft-deleted user, a token that is not the caller's —
/// is `Unauthenticated`, rendered as the same generic 401 as
/// every token failure, with no hint which.
pub enum RefreshOutcome {
    Rotated(Box<IssuedApiToken>),
    TooEarly,
    Unauthenticated,
}

/// Rotate the caller's current token (task 6,
/// `POST /api/v1/token/refresh`): mint a replacement in the same
/// `family_id` with the same `name`, abilities rebuilt from the
/// user's *current* permissions ([`api_token_abilities`], never
/// copied from the old row), expiring 24 hours from now, and
/// soft-revoke the old row (`rotated_at` + `revoked_at`, kept so
/// a replay stays recognisable as reuse). The plaintext is
/// returned once, only its SHA-256 is stored, and it is never
/// logged. Rotation replaces one live token with one live token,
/// so the live count and the [`MAX_LIVE_TOKENS_PER_USER`] budget
/// are unchanged and no other token is ever pruned here.
///
/// The whole rotation is one transaction serialised on the
/// current token's row (`SELECT ... FOR UPDATE`, then re-check):
/// two concurrent refreshes of one token cannot both succeed.
/// The loser passed the guard while the row was still live, waits
/// on the lock, finds the row already rotated/revoked, and gets
/// `Unauthenticated` — it is a race loser, not reuse, so the
/// winner's fresh token stays valid (reuse is detected in
/// [`resolve`], at the guard, before a sequential replay can
/// reach this function). The window and expiry are re-checked
/// under the lock too, so the decision uses the locked row, not
/// the guard's earlier read.
///
/// Fail-closed: a token that does not belong to `user`, or a
/// soft-deleted user, never mints. (The guard already refuses
/// both, and `acting_as` never reaches here — the handler has no
/// current token to rotate — but the service does not rely on
/// that.)
pub async fn refresh(user: &User, current_token_id: i64) -> laravel::Result<RefreshOutcome> {
    if user.deleted_at.is_some() {
        return Ok(RefreshOutcome::Unauthenticated);
    }

    let abilities = api_token_abilities(user).await?;
    let plain_text_token = str::random(PLAIN_TEXT_LENGTH);

    let outcome = db::transaction(async |_| {
        let _locked: Option<i64> = db::table("api_tokens")
            .filter(col("id").eq(current_token_id))
            .lock_for_update()
            .value("id")
            .await?;

        let Some(current) = ApiToken::query()
            .filter(ApiToken::id.eq(current_token_id))
            .first()
            .await?
        else {
            return Ok(RefreshOutcome::Unauthenticated);
        };

        if current.user_id != user.id || current.revoked_at.is_some() || current.rotated_at.is_some() {
            return Ok(RefreshOutcome::Unauthenticated);
        }

        let now: Timestamp = laravel::now().into();
        let remaining_secs = current.expires_at.as_second() - now.as_second();
        if remaining_secs <= 0 {
            return Ok(RefreshOutcome::Unauthenticated);
        }
        if remaining_secs > REFRESH_WINDOW_MINUTES * 60 {
            return Ok(RefreshOutcome::TooEarly);
        }

        // Conditional soft-revoke of the locked row first, then
        // mint, all in this transaction: a mint failure rolls the
        // revoke back, so the caller is never left tokenless, and
        // a revoke that changes no row (the row changed despite
        // the lock) mints nothing.
        let revoked: u64 = db::table("api_tokens")
            .filter(col("id").eq(current.id) & col("revoked_at").is_null())
            .update(values! {
                rotated_at: laravel::now(),
                revoked_at: laravel::now(),
                updated_at: laravel::now(),
            })
            .await?;
        if revoked != 1 {
            return Ok(RefreshOutcome::Unauthenticated);
        }

        let token = create!(ApiToken {
            user_id: user.id,
            name: current.name.clone(),
            token_hash: hash_token(&plain_text_token),
            abilities: Json(abilities),
            family_id: current.family_id,
            expires_at: laravel::now() + DEFAULT_LIFETIME_HOURS.hours(),
        })
        .await?;

        Ok(RefreshOutcome::Rotated(Box::new(IssuedApiToken {
            token,
            plain_text_token: plain_text_token.clone(),
        })))
    })
    .await?;

    if let RefreshOutcome::Rotated(issued) = &outcome {
        // Audit after commit, ids only — never the token, its
        // hash, or the national code.
        tracing::info!(
            event = "api.token.rotated",
            token_id = current_token_id,
            new_token_id = issued.token.id,
            user_id = user.id,
            "API token rotated"
        );
    }

    Ok(outcome)
}

/// Revoke every still-active token of `token`'s family (reuse,
/// task 6) and log exactly one structured warning — only
/// `token_id`, `user_id`, `family_id` and `timestamp`, never the
/// presented token, its hash, the `Authorization` header or the
/// national code. The conditional update (`revoked_at IS NULL`)
/// is the idempotency boundary for concurrent replays: only the
/// request that actually revokes a row logs. Other families of
/// the same user are untouched.
async fn revoke_family(token: &ApiToken) -> laravel::Result<()> {
    let active_ids: Vec<i64> = ApiToken::query()
        .filter(ApiToken::family_id.eq(token.family_id) & ApiToken::revoked_at.is_null())
        .pluck(ApiToken::id)
        .await?;
    if active_ids.is_empty() {
        return Ok(());
    }

    let revoked: u64 = db::table("api_tokens")
        .filter(col("id").is_in(&active_ids) & col("revoked_at").is_null())
        .update(values! {
            revoked_at: laravel::now(),
            updated_at: laravel::now(),
        })
        .await?;
    if revoked == 0 {
        return Ok(());
    }

    tracing::warn!(
        event = "api.token.reuse_detected",
        token_id = token.id,
        user_id = token.user_id,
        family_id = %token.family_id,
        timestamp = %laravel::now(),
        "Rotated API token presented again; family revoked"
    );

    Ok(())
}

/// Resolve a presented bearer token to its user, or `None` for
/// every failure — unknown or malformed token, expired
/// (`expires_at` passed), revoked (`revoked_at` set, which also
/// covers rotated tokens), or a soft-deleted user
/// (`users.deleted_at` set; Laravel Rust has no automatic
/// soft-delete filtering, so the check is explicit). The caller
/// cannot tell the causes apart, and neither can the client: the
/// guard turns every `None` into the same 401
/// `AUTH_UNAUTHENTICATED` envelope.
///
/// Reuse (task 6): presenting a token whose row carries
/// `rotated_at` — it was already consumed by a refresh — revokes
/// every still-active token of its family before returning
/// `None`, on any `/api/v1/*` route, because this runs in the
/// guard. Two carve-outs, both from h-dashboard (#2176): an
/// *expired* rotated token is plain expiration and does not
/// revoke the live replacement, and a token that is only revoked
/// (logout, no `rotated_at`) is not reuse and its replay revokes
/// nothing further — logout itself already revoked its whole
/// family ([`revoke_family_on_logout`]).
/// A soft-deleted user's tokens all fail here on every request,
/// so the family is unusable while the account is deleted; the
/// rows themselves are swept by the lifecycle task (7), not here.
///
/// On success `last_used_at` is stamped, as Sanctum does. That is
/// one small write per authenticated API request; it is kept
/// unconditional (no throttling window) because the column is the
/// only "is this token still in use" signal the later lifecycle
/// tasks have, and a failed stamp is a server error, not an auth
/// failure, so it propagates instead of masquerading as a 401.
pub async fn resolve(plain_text_token: &str) -> laravel::Result<Option<ResolvedApiToken>> {
    if plain_text_token.is_empty() {
        return Ok(None);
    }

    let Some(token) = ApiToken::query()
        .filter(ApiToken::token_hash.eq(hash_token(plain_text_token)))
        .first()
        .await?
    else {
        return Ok(None);
    };

    let now: Timestamp = laravel::now().into();
    if token.rotated_at.is_some() {
        // Reuse — unless the rotated row has also expired, which
        // is plain expiration and must not kill its replacement.
        if token.expires_at > now {
            revoke_family(&token).await?;
        }
        return Ok(None);
    }
    if token.expires_at <= now || token.revoked_at.is_some() {
        return Ok(None);
    }

    let Some(user) = User::query()
        .filter(User::id.eq(token.user_id) & User::deleted_at.is_null())
        .first()
        .await?
    else {
        return Ok(None);
    };

    db::table("api_tokens")
        .filter(col("id").eq(token.id))
        .update(values! { last_used_at: laravel::now() })
        .await?;

    Ok(Some(ResolvedApiToken {
        user,
        current: CurrentApiToken {
            id: token.id,
            abilities: token.abilities.0,
        },
    }))
}

/// The token that authenticated the current request, as stored by
/// [`ApiTokenGuard`], or `None` when the request was not
/// authenticated by a token (public route, session auth, or the
/// testing `acting_as` bypass). Readable from handlers and from
/// any middleware running after `Authenticate::via` in the same
/// request. Call only inside a request context.
pub fn current() -> Option<CurrentApiToken> {
    laravel::context::get_hidden(CURRENT_TOKEN_KEY)
}

/// Store the token that authenticated the current request for
/// [`current`]. Called by [`ApiTokenGuard`] and by the logout
/// dual-auth middleware (`http::middleware::api_logout`), which
/// resolves the Bearer half itself instead of running the guard.
pub fn set_current(current: &CurrentApiToken) {
    laravel::context::add_hidden(CURRENT_TOKEN_KEY, current);
}

/// Which credentials authenticated a `POST /api/v1/logout`
/// request (h-dashboard #2448): the Bearer token's user, the web
/// session's user, or both — the two may be different accounts.
/// At least one is set on a request that reaches the handler;
/// both `None` is the testing `acting_as` bypass (a preset user
/// with neither credential), which the handler and the rate
/// limit keep failing closed on, exactly as before the cookie
/// branch existed. Ids only, never a token or a cookie value.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApiLogoutContext {
    pub token_user_id: Option<i64>,
    pub session_user_id: Option<i64>,
}

impl ApiLogoutContext {
    /// The user whose 60-a-minute budget this logout counts
    /// against: the Bearer user when a token was presented (the
    /// Bearer branch keeps counting exactly as before), else the
    /// session user, so a cookie logout shares the same per-user
    /// budget instead of escaping it.
    pub fn rate_limit_user_id(&self) -> Option<i64> {
        self.token_user_id.or(self.session_user_id)
    }
}

/// Record the logout branch for [`logout_context`]. Called only
/// by the logout dual-auth middleware.
pub fn set_logout_context(context: &ApiLogoutContext) {
    laravel::context::add_hidden(LOGOUT_CONTEXT_KEY, context);
}

/// The logout branch recorded for the current request, or `None`
/// on every route except `POST /api/v1/logout` (and there only
/// when the dual-auth middleware ran). Call only inside a
/// request context.
pub fn logout_context() -> Option<ApiLogoutContext> {
    laravel::context::get_hidden(LOGOUT_CONTEXT_KEY)
}

/// The bearer-token request guard for `/api/v1`, mounted with
/// `Authenticate::via::<ApiTokenGuard>()`. A missing, malformed,
/// unknown, expired or revoked token — or one whose user is
/// soft-deleted — returns `None`, which the framework renders as
/// the same 401 for every cause; the ADR-2 envelope rewrite turns
/// it into `{message, code: "AUTH_UNAUTHENTICATED"}`. On success
/// the current token is placed in the hidden request context for
/// [`current`] before the user is returned.
#[singleton]
pub struct ApiTokenGuard;

impl RequestGuard for ApiTokenGuard {
    type User = User;

    async fn user(&self, request: &mut Request) -> laravel::Result<Option<User>> {
        let Some(plain_text_token) = request.bearer_token() else {
            return Ok(None);
        };

        let Some(resolved) = resolve(plain_text_token).await? else {
            return Ok(None);
        };

        set_current(&resolved.current);

        Ok(Some(resolved.user))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hash_token_is_sha256_hex() {
        // The well-known SHA-256 test vector for "abc".
        assert_eq!(
            hash_token("abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(hash_token("abc").len(), 64);
    }

    #[test]
    fn the_mapping_is_exactly_the_v1_abilities() {
        // The exact table the contract invariant relies on.
        assert_eq!(
            ABILITY_PERMISSIONS,
            [
                ("units:read", &["organization"][..]),
                ("persons:read", &["kargozini", "manage_personnel"][..]),
                (
                    "tickets:read",
                    &[
                        "create_ticket",
                        "view_assigned_tickets",
                        "view_all_tickets",
                        "manage_unit_tickets",
                    ][..],
                ),
                ("tickets:write", &["create_ticket", "manage_unit_tickets"][..],),
                ("users:read", &["manage_users"][..]),
                ("users:write", &["manage_users"][..]),
                ("roles:read", &["manage_roles"][..]),
                ("roles:write", &["manage_roles"][..]),
                ("audit:read", &["view_audit"][..]),
                ("records:read", &["manage_records"][..]),
                ("records:write", &["manage_records"][..]),
                ("records:transfer", &["transfer_record_ownership"][..]),
            ]
        );
        for (ability, permissions) in ABILITY_PERMISSIONS {
            assert!(!permissions.is_empty(), "{ability} needs a permission");
            assert!(!ability.starts_with("notifications:"), "{ability}");
            assert_ne!(*ability, "*");
        }
        // Write abilities are exactly the write surfaces;
        // units/persons/audit stay read-only.
        let writes: Vec<&str> = ABILITY_PERMISSIONS
            .iter()
            .map(|(ability, _)| *ability)
            .filter(|ability| ability.ends_with(":write"))
            .collect();
        assert_eq!(writes, ["tickets:write", "users:write", "roles:write", "records:write"]);
        // Neither administration permission issues the other's
        // pair: manage_users never yields a roles:* ability and
        // manage_roles never yields a users:* ability.
        for (ability, permissions) in ABILITY_PERMISSIONS {
            if ability.starts_with("users:") {
                assert_eq!(*permissions, ["manage_users"], "{ability}");
            }
            if ability.starts_with("roles:") {
                assert_eq!(*permissions, ["manage_roles"], "{ability}");
            }
        }
        // Records + Audit: each new permission issues only its
        // own ability/abilities — view_audit never yields a
        // records:* ability, manage_records never yields
        // audit:read or records:transfer, and the special
        // transfer permission yields nothing else.
        for (ability, permissions) in ABILITY_PERMISSIONS {
            match *ability {
                "audit:read" => assert_eq!(*permissions, ["view_audit"], "{ability}"),
                "records:read" | "records:write" => {
                    assert_eq!(*permissions, ["manage_records"], "{ability}")
                }
                "records:transfer" => {
                    assert_eq!(*permissions, ["transfer_record_ownership"], "{ability}")
                }
                _ => {}
            }
        }
    }
}
