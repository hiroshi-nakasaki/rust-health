use laravel::db::Json;
use laravel::model::{BelongsTo, Faker, IntoCreate, create, factory, model};
use laravel::str::{self, Uuid};
use laravel::time::{Timestamp, ToSpan};

use crate::models::User;

/// One issued API bearer token (API-first phase, task 2 of 12 —
/// migration `000010`). Laravel Rust 0.1.4 has no Sanctum, so the
/// token system is hand-built: this model is only the data layer.
/// Issuing/resolving and the guard live in
/// `support::api_tokens` (task 3); the ability + permission
/// middleware is task 4, login/logout/me is task 5.
///
/// Only the SHA-256 hash of the opaque token is stored
/// (`token_hash`, unique); the plaintext is shown to the client
/// once at issue time and never persisted — there is no plaintext
/// column, and the hash itself is `#[serde(skip)]` so it cannot
/// leak through serialization either. `abilities` is a jsonb list
/// of strings (the permission projection, incl. tickets:write). `family_id` groups
/// a token with its refresh rotations (task 6 revokes the whole
/// family on reuse). Every token expires (`expires_at`, 24h by
/// plan); `last_used_at` / `rotated_at` / `revoked_at` start NULL
/// and are written by the later lifecycle tasks. Deleting the user
/// cascades to their tokens (FK `at_user_fk`).
#[model(table = "api_tokens")]
pub struct ApiToken {
    pub id: i64,
    pub user_id: i64,
    pub name: String,
    #[serde(skip)]
    pub token_hash: String,
    pub abilities: Json<Vec<String>>,
    pub family_id: Uuid,
    pub expires_at: Timestamp,
    pub last_used_at: Option<Timestamp>,
    pub rotated_at: Option<Timestamp>,
    pub revoked_at: Option<Timestamp>,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,

    /// The user this token was issued to (`api_tokens.user_id` →
    /// `users.id`, cascade on delete).
    #[belongs_to(foreign_key = "user_id")]
    pub user: BelongsTo<User>,
}

#[factory(ApiToken)]
pub struct ApiTokenFactory;

impl ApiTokenFactory {
    fn definition(fake: &mut Faker) -> impl IntoCreate<ApiToken> {
        create!(ApiToken {
            // A standalone factory user has no person row, so the
            // `users.n_code` FK rejects it — callers must supply a
            // real user (`for_(ApiToken::user, &user)` or an
            // override), which skips this default entirely.
            user: User::factory(),
            name: fake.word(),
            // Hash-shaped placeholder (64 chars, unique); real
            // hashes are SHA-256 hex, written by the issuing
            // service in `support::api_tokens`.
            token_hash: fake.unique().alphanumeric(64),
            abilities: Json(vec!["units:read".to_string()]),
            family_id: str::uuid(),
            expires_at: fake.future(1.day()),
        })
    }
}
