use laravel::model::{BelongsTo, Faker, IntoCreate, create, factory, model};
use laravel::time::{Timestamp, ToSpan};

use crate::models::User;

/// One stored `Idempotency-Key` (tickets section, task 1 of 14,
/// migration `000011`).
///
/// Data layer only — the endpoint behaviour (key 8–128 chars,
/// 24-hour retention per `(user, route, key)`, replay of the saved
/// 201, same key with a different body = 409) is task 4 of 14.
/// Only the SHA-256 hex of the request body is stored, never the
/// body itself (same rule as `api_tokens.token_hash`).
/// `response_status` / `response_body` stay NULL while the first
/// request is in flight and are filled when it completes; the
/// unique `(user_id, route, key)` triple is what makes concurrent
/// duplicates collide instead of double-creating.
#[model(table = "idempotency_keys")]
pub struct IdempotencyKey {
    pub id: i64,
    pub user_id: i64,
    /// Route identity, e.g. `POST /api/v1/tickets`.
    pub route: String,
    /// The client-supplied key. The column is named `key` per the
    /// plan; the Rust field is `key_value` so it never shadows the
    /// relation/column helpers.
    #[column("key")]
    pub key_value: String,
    /// SHA-256 hex of the request body (64 chars).
    pub request_hash: String,
    pub response_status: Option<i32>,
    pub response_body: Option<serde_json::Value>,
    pub expires_at: Timestamp,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,

    /// The user the key belongs to (cascade on account delete).
    #[belongs_to(foreign_key = "user_id")]
    pub user: BelongsTo<User>,
}

#[factory(IdempotencyKey)]
pub struct IdempotencyKeyFactory;

impl IdempotencyKeyFactory {
    fn definition(fake: &mut Faker) -> impl IntoCreate<IdempotencyKey> {
        create!(IdempotencyKey {
            // A standalone factory user has no person row, so the
            // `users.n_code` FK rejects it — callers must supply a
            // real user (`for_(IdempotencyKey::user, &user)`).
            user: User::factory(),
            route: "POST /api/v1/tickets".to_string(),
            key_value: fake.unique().alphanumeric(32),
            request_hash: fake.unique().alphanumeric(64),
            expires_at: fake.future(1.day()),
        })
    }
}
