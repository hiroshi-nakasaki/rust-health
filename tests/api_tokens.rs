use app::models::{ApiToken, Person, User};
use laravel::db::{self, Json};
use laravel::model::create;
use laravel::str;
use laravel::testing::prelude::*;
use laravel::time::ToSpan;

// API-first phase, task 2 of 12: the `api_tokens` table and the
// `ApiToken` model — data layer only. No issuing/resolving (task 3),
// no middleware (task 4), no endpoint (task 5) is tested here because
// none exists yet.

async fn make_user() -> laravel::Result<User> {
    let person = Person::factory().create().await?;
    create!(User::factory() {
        n_code: person.n_code,
        password: "password",
    })
    .await
}

#[laravel::test]
async fn factory_creates_token_for_a_supplied_user(_app: Application) -> laravel::Result<()> {
    let user = make_user().await?;

    let token = ApiToken::factory().for_(ApiToken::user, &user).create().await?;

    assert_eq!(token.user_id, user.id);
    assert!(!token.name.is_empty());
    assert_eq!(token.token_hash.len(), 64);
    assert_eq!(token.abilities.0, vec!["units:read".to_string()]);
    assert!(token.expires_at > token.created_at);
    assert_eq!(token.last_used_at, None);
    assert_eq!(token.rotated_at, None);
    assert_eq!(token.revoked_at, None);

    Ok(())
}

#[laravel::test]
async fn token_round_trips_abilities_family_and_user(_app: Application) -> laravel::Result<()> {
    let user = make_user().await?;
    let family_id = str::uuid();
    let expires_at: laravel::time::Timestamp = (laravel::now() + 24.hours()).into();

    let token = create!(ApiToken {
        user_id: user.id,
        name: "flutter".to_string(),
        token_hash: "a".repeat(64),
        abilities: Json(vec!["units:read".to_string(), "persons:read".to_string()]),
        family_id,
        expires_at,
    })
    .await?;

    let loaded = ApiToken::query().with(ApiToken::user).find_or_fail(token.id).await?;
    assert_eq!(
        loaded.abilities.0,
        vec!["units:read".to_string(), "persons:read".to_string()]
    );
    assert_eq!(loaded.family_id, family_id);
    // Stored at the connection's time precision (microseconds), so
    // compare against the value `create!` returned, not the input.
    assert_eq!(loaded.expires_at, token.expires_at);
    assert_eq!(loaded.user.n_code, user.n_code);

    // The reverse relation sees the same row.
    let owned = user.api_tokens().get().await?;
    assert_eq!(owned.len(), 1);
    assert_eq!(owned[0].id, token.id);

    Ok(())
}

#[laravel::test]
async fn token_hash_is_unique(_app: Application) -> laravel::Result<()> {
    let user = make_user().await?;
    let hash = "b".repeat(64);

    create!(ApiToken {
        user_id: user.id,
        name: "first".to_string(),
        token_hash: hash.clone(),
        abilities: Json(Vec::<String>::new()),
        family_id: str::uuid(),
        expires_at: laravel::now() + 24.hours(),
    })
    .await?;

    let duplicate = create!(ApiToken {
        user_id: user.id,
        name: "second".to_string(),
        token_hash: hash,
        abilities: Json(Vec::<String>::new()),
        family_id: str::uuid(),
        expires_at: laravel::now() + 24.hours(),
    })
    .await;

    assert!(duplicate.is_err());
    assert_eq!(ApiToken::query().get().await?.len(), 1);

    Ok(())
}

#[laravel::test]
async fn deleting_the_user_cascades_to_tokens(_app: Application) -> laravel::Result<()> {
    let user = make_user().await?;
    let other = make_user().await?;

    let token = ApiToken::factory().for_(ApiToken::user, &user).create().await?;
    let kept = ApiToken::factory().for_(ApiToken::user, &other).create().await?;

    // Hard delete: the FK cascade, not soft delete, is what this
    // pins. (Normal account removal stays a soft delete; the token
    // guard in task 3 rejects soft-deleted users explicitly.)
    user.delete().await?;

    assert!(ApiToken::query().find(token.id).await?.is_none());
    assert!(ApiToken::query().find(kept.id).await?.is_some());

    Ok(())
}

#[laravel::test]
async fn schema_has_exactly_the_planned_columns_and_no_plaintext(_app: Application) -> laravel::Result<()> {
    // PostgreSQL is the only supported database (see Cargo.toml
    // features), so information_schema is available.
    let rows = db::query!(
        "SELECT column_name, data_type, is_nullable
         FROM information_schema.columns
         WHERE table_name = 'api_tokens'
         ORDER BY ordinal_position"
    )
    .select()
    .await?;

    let columns: Vec<(String, String, String)> = rows
        .iter()
        .map(|row| {
            Ok((
                row.try_get::<String>("column_name")?,
                row.try_get::<String>("data_type")?,
                row.try_get::<String>("is_nullable")?,
            ))
        })
        .collect::<laravel::Result<Vec<_>>>()?;

    let names: Vec<&str> = columns.iter().map(|(name, _, _)| name.as_str()).collect();
    assert_eq!(
        names,
        vec![
            "id",
            "user_id",
            "name",
            "token_hash",
            "abilities",
            "family_id",
            "expires_at",
            "last_used_at",
            "rotated_at",
            "revoked_at",
            "created_at",
            "updated_at",
        ]
    );
    // No plaintext token column under any plausible name.
    for forbidden in ["token", "plaintext", "plain_text_token", "secret"] {
        assert!(!names.contains(&forbidden), "unexpected column {forbidden}");
    }

    let by_name = |name: &str| columns.iter().find(|(n, _, _)| n == name).unwrap();
    assert_eq!(by_name("abilities").1, "jsonb");
    assert_eq!(by_name("family_id").1, "uuid");
    assert_eq!(by_name("expires_at").2, "NO");
    assert_eq!(by_name("last_used_at").2, "YES");
    assert_eq!(by_name("rotated_at").2, "YES");
    assert_eq!(by_name("revoked_at").2, "YES");

    // Indexes: unique on token_hash, plain on user_id and family_id.
    let index_rows = db::query!("SELECT indexdef FROM pg_indexes WHERE tablename = 'api_tokens'")
        .select()
        .await?;
    let defs: Vec<String> = index_rows
        .iter()
        .map(|row| row.try_get::<String>("indexdef"))
        .collect::<laravel::Result<Vec<_>>>()?;
    assert!(
        defs.iter().any(|d| d.contains("UNIQUE") && d.contains("(token_hash)")),
        "missing unique token_hash index: {defs:?}"
    );
    assert!(
        defs.iter().any(|d| d.contains("(user_id)")),
        "missing user_id index: {defs:?}"
    );
    assert!(
        defs.iter().any(|d| d.contains("(family_id)")),
        "missing family_id index: {defs:?}"
    );

    Ok(())
}
