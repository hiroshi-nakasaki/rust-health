//! Issuing and resolving API bearer tokens, plus the request guard
//! (API-first phase, task 3 of 12).
//!
//! Laravel Rust 0.1.4 has no Sanctum — only `RequestGuard` +
//! `Authenticate::via::<G>()` + `request.bearer_token()` — and its
//! authentication guide says to implement the token guard yourself
//! and store only a hash. This module is that implementation, on
//! the `api_tokens` table from task 2. The ability + permission
//! middleware is task 4, login/logout/me is task 5, refresh/reuse
//! is task 6; none of that lives here.
//!
//! How the current token reaches a handler or a later middleware:
//! `RequestGuard::user` returns only the `User`, so the token
//! itself needs another channel. The framework's per-request
//! context is that channel — the guard stores the resolved
//! [`CurrentApiToken`] (id + abilities, never the plaintext or the
//! hash) as a *hidden* context value (`context::add_hidden`, kept
//! out of the logs), and anything running later in the same
//! request reads it back with [`current`]. This is proven end to
//! end by the testing-only `GET /api/v1/_probe/authenticated`
//! route, which echoes the user id and the current token's id and
//! abilities for a real bearer token. The predetermined fallback
//! (a dedicated API middleware resolving the token itself, with
//! `Authenticate::via` only producing the 401) was therefore not
//! needed.
//!
//! One consequence to remember in task 4: `Authenticate::via`
//! skips the guard when a user is already on the request (the
//! testing `acting_as` helper), so on such a request [`current`]
//! is `None`. The ability middleware must fail closed on `None`
//! rather than treating "authenticated, no token" as allowed.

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

/// Plaintext token length. `str::random` draws letters and digits
/// (62 symbols, ≈5.95 bits each) from the OS CSPRNG, so 64
/// characters carry ≈381 bits — comfortably above the 256-bit
/// floor for an opaque bearer token.
const PLAIN_TEXT_LENGTH: usize = 64;

/// Default token lifetime: 24 hours from issue, the h-dashboard
/// rule carried into the API-first plan.
const DEFAULT_LIFETIME_HOURS: i64 = 24;

/// Hidden context key for the current token. Hidden values stay
/// out of log lines, unlike `context::add`.
const CURRENT_TOKEN_KEY: &str = "api.current_token";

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
/// ready-made `abilities` (mapping permissions to abilities is
/// task 4). The plaintext is generated here, returned once in the
/// [`IssuedApiToken`], and never persisted or logged; only its
/// SHA-256 is stored. `expires_at` is 24 hours from now and
/// `family_id` is a fresh uuid — every independent issue starts a
/// new refresh family (rotation in task 6 inherits the family of
/// the token it replaces, through its own path, not this one).
pub async fn issue(user: &User, name: &str, abilities: Vec<String>) -> laravel::Result<IssuedApiToken> {
    let plain_text_token = str::random(PLAIN_TEXT_LENGTH);

    let token = create!(ApiToken {
        user_id: user.id,
        name: name.to_string(),
        token_hash: hash_token(&plain_text_token),
        abilities: Json(abilities),
        family_id: str::uuid(),
        expires_at: laravel::now() + DEFAULT_LIFETIME_HOURS.hours(),
    })
    .await?;

    Ok(IssuedApiToken {
        token,
        plain_text_token,
    })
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
}
