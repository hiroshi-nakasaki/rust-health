//! Issuing and resolving API bearer tokens, the request guard, and
//! the permission -> ability mapping (API-first phase, tasks 3-5
//! of 12).
//!
//! Laravel Rust 0.1.4 has no Sanctum — only `RequestGuard` +
//! `Authenticate::via::<G>()` + `request.bearer_token()` — and its
//! authentication guide says to implement the token guard yourself
//! and store only a hash. This module is that implementation, on
//! the `api_tokens` table from task 2. The ability + permission
//! gate itself is middleware (`http::middleware::require_api_access`,
//! task 4); the login/logout/me handlers are task 5
//! (`http::handlers::api`) and refresh/reuse is task 6. The token
//! cap and revocation those handlers need live here.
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

/// Hidden context key for the current token. Hidden values stay
/// out of log lines, unlike `context::add`.
const CURRENT_TOKEN_KEY: &str = "api.current_token";

/// The v1 read ability for the units endpoints (task 8).
pub const UNITS_READ: &str = "units:read";

/// The v1 read ability for the persons endpoints (task 11).
pub const PERSONS_READ: &str = "persons:read";

/// The single permission -> ability mapping for v1 tokens: each
/// ability is issued when the user holds ANY of its permissions.
/// Only read abilities are issued in v1 — no `units:write`, no
/// `persons:write`, no `notifications:*` — so a leaked v1 token
/// can never write, whatever permissions its user holds. Login
/// (task 5) issues abilities only through [`api_token_abilities`],
/// and the OpenAPI contract test (task 9) pins this same table;
/// adding a row is how a later phase widens the API, never by
/// issuing an ability ad hoc at a call site.
pub const ABILITY_PERMISSIONS: &[(&str, &[&str])] = &[
    (UNITS_READ, &["organization"]),
    (PERSONS_READ, &["kargozini", "manage_personnel"]),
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

/// Revoke one token by id (logout, task 5): stamp `revoked_at` on
/// its row, the same marker `resolve` already rejects. The row
/// stays, unlike h-dashboard's hard delete, so the lifecycle
/// tasks keep the trail. Other tokens of the same user are
/// untouched.
pub async fn revoke(token_id: i64) -> laravel::Result<()> {
    db::table("api_tokens")
        .filter(col("id").eq(token_id))
        .update(values! { revoked_at: laravel::now() })
        .await?;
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

    async fn user(&self, request: &Request) -> laravel::Result<Option<User>> {
        let Some(plain_text_token) = request.bearer_token() else {
            return Ok(None);
        };

        let Some(resolved) = resolve(plain_text_token).await? else {
            return Ok(None);
        };

        laravel::context::add_hidden(CURRENT_TOKEN_KEY, &resolved.current);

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
    fn the_mapping_issues_only_the_two_v1_read_abilities() {
        // The exact table task 9's contract invariant relies on.
        assert_eq!(
            ABILITY_PERMISSIONS,
            [
                ("units:read", &["organization"][..]),
                ("persons:read", &["kargozini", "manage_personnel"][..]),
            ]
        );
        for (ability, _) in ABILITY_PERMISSIONS {
            assert!(ability.ends_with(":read"), "{ability} must be read-only");
            assert!(!ability.starts_with("notifications:"), "{ability}");
            assert_ne!(*ability, "*");
        }
    }
}
