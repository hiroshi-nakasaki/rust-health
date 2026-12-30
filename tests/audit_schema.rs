use app::models::{ActivityLog, Person, User};
use laravel::db::{self, Json, col};
use laravel::model::create;
use laravel::testing::prelude::*;
use serde_json::json;

// Records + Audit, task 2 of 12: migration `000014` evolves
// `activity_logs` in place into the general Audit table — new
// columns with database defaults, backfill, indexes and the
// append-only trigger. Schema only: no handler, the DTO and the
// current writers are unchanged (PLANNED stays 11, pinned by the
// contract test). The upgrade-on-existing-data backfill itself
// is proven against a pre-`000014` database outside this suite
// (a test database here always starts fully migrated); these
// tests pin the resulting schema, the legacy-shape defaults the
// current writers rely on until task 5, the typed round-trip of
// the new fields and the append-only guarantee.

async fn make_user() -> laravel::Result<User> {
    let person = Person::factory().create().await?;
    create!(User::factory() {
        n_code: person.n_code,
        password: "password".to_string(),
    })
    .await
}

/// Insert exactly like the current writers do (auth listeners,
/// user/role service): none of the new columns is named.
async fn insert_legacy_shape(actor_id: i64) -> laravel::Result<ActivityLog> {
    create!(ActivityLog {
        user_id: Some(actor_id),
        activity_type: "login".to_string(),
        subject_type: None,
        subject_id: None,
        description: "ورود به سیستم".to_string(),
        ip_address: Some("127.0.0.1".to_string()),
        user_agent: Some("test".to_string()),
    })
    .await
}

async fn raw_sql(sql: &'static str) -> laravel::Result<()> {
    db::transaction(async move |tx| {
        tx.query(sql).statement().await?;
        Ok::<(), laravel::Error>(())
    })
    .await
}

#[laravel::test]
async fn legacy_shape_insert_gets_the_audit_defaults(_app: Application) -> laravel::Result<()> {
    let actor = make_user().await?;

    let row = insert_legacy_shape(actor.id).await?;

    // The recorded temporary approximation: until the writers
    // migrate (task 5), a legacy-shape row is a successful human
    // action with no request/authority context, no normalized
    // changes and a fail-closed `hidden` visibility snapshot.
    assert_eq!(row.actor_type, "user");
    assert_eq!(row.outcome, "SUCCESS");
    assert_eq!(row.request_id, None);
    assert_eq!(row.authority_context, None);
    assert_eq!(row.changes, json!([]));
    assert_eq!(row.visibility, "hidden");
    assert_eq!(row.visibility_unit_ids.0, Vec::<i64>::new());
    assert_eq!(row.occurred_at, row.recorded_at);

    let loaded = ActivityLog::query().find_or_fail(row.id).await?;
    assert_eq!(loaded.actor_type, "user");
    assert_eq!(loaded.visibility, "hidden");
    assert_eq!(loaded.occurred_at, row.occurred_at);

    Ok(())
}

#[laravel::test]
async fn audit_fields_round_trip_typed_and_checks_reject_bad_values(_app: Application) -> laravel::Result<()> {
    let actor = make_user().await?;

    let row = create!(ActivityLog {
        user_id: Some(actor.id),
        actor_type: "system".to_string(),
        activity_type: "identity.login_failed".to_string(),
        subject_type: Some("User".to_string()),
        subject_id: Some(actor.id),
        outcome: "DENIED".to_string(),
        description: "ورود ناموفق".to_string(),
        changes: json!([{ "field": "active", "before": true, "after": false }]),
        request_id: Some("req-test-1".to_string()),
        authority_context: Some(json!({ "type": "role", "reference": "admin" })),
        visibility: "units".to_string(),
        visibility_unit_ids: Json(vec![3, 7]),
    })
    .await?;

    let loaded = ActivityLog::query().find_or_fail(row.id).await?;
    assert_eq!(loaded.actor_type, "system");
    assert_eq!(loaded.outcome, "DENIED");
    assert_eq!(loaded.request_id.as_deref(), Some("req-test-1"));
    assert_eq!(
        loaded.authority_context,
        Some(json!({ "type": "role", "reference": "admin" }))
    );
    assert_eq!(
        loaded.changes,
        json!([{ "field": "active", "before": true, "after": false }])
    );
    assert_eq!(loaded.visibility, "units");
    assert_eq!(loaded.visibility_unit_ids.0, vec![3, 7]);

    // Closed vocabularies and jsonb-array shapes are CHECKs, not
    // conventions.
    for bad in [
        create!(ActivityLog {
            activity_type: "login".to_string(),
            description: "x".to_string(),
            actor_type: "robot".to_string(),
        })
        .await,
        create!(ActivityLog {
            activity_type: "login".to_string(),
            description: "x".to_string(),
            outcome: "OK".to_string(),
        })
        .await,
        create!(ActivityLog {
            activity_type: "login".to_string(),
            description: "x".to_string(),
            visibility: "public".to_string(),
        })
        .await,
        create!(ActivityLog {
            activity_type: "login".to_string(),
            description: "x".to_string(),
            changes: json!({ "field": "active" }),
        })
        .await,
    ] {
        assert!(bad.is_err(), "invalid audit row must be rejected");
    }
    assert_eq!(ActivityLog::query().get().await?.len(), 1);

    Ok(())
}

#[laravel::test]
async fn append_only_trigger_rejects_update_delete_and_actor_hard_delete(_app: Application) -> laravel::Result<()> {
    let actor = make_user().await?;
    let row = insert_legacy_shape(actor.id).await?;

    // UPDATE and DELETE on the audit row itself.
    let update = raw_sql("UPDATE activity_logs SET description = 'rewritten'").await;
    assert!(update.is_err(), "UPDATE must be rejected: {update:?}");
    let delete = db::table("activity_logs").filter(col("id").eq(row.id)).delete().await;
    assert!(delete.is_err(), "DELETE must be rejected: {delete:?}");

    // The `user_id` FK is ON DELETE SET NULL, which would update
    // the audit row — the trigger blocks that too, so the actor
    // cannot be hard-deleted while their trail exists. Recorded
    // decision: the FK is not changed to work around append-only.
    let actor_delete = db::table("users").filter(col("id").eq(actor.id)).delete().await;
    assert!(
        actor_delete.is_err(),
        "hard-deleting an actor with audit rows must be rejected: {actor_delete:?}"
    );

    // Nothing moved.
    let loaded = ActivityLog::query().find_or_fail(row.id).await?;
    assert_eq!(loaded.description, "ورود به سیستم");
    assert_eq!(loaded.user_id, Some(actor.id));
    assert!(User::query().find(actor.id).await?.is_some());

    Ok(())
}

#[laravel::test]
async fn schema_has_the_audit_columns_indexes_and_trigger(_app: Application) -> laravel::Result<()> {
    // PostgreSQL is the only supported database (see Cargo.toml
    // features), so information_schema / pg_catalog are available.
    let rows = db::query!(
        "SELECT column_name, data_type, is_nullable, column_default \
         FROM information_schema.columns \
         WHERE table_name = 'activity_logs' \
         ORDER BY ordinal_position"
    )
    .select()
    .await?;
    let columns: Vec<(String, String, String, Option<String>)> = rows
        .iter()
        .map(|row| {
            Ok((
                row.try_get::<String>("column_name")?,
                row.try_get::<String>("data_type")?,
                row.try_get::<String>("is_nullable")?,
                row.try_get::<Option<String>>("column_default")?,
            ))
        })
        .collect::<laravel::Result<Vec<_>>>()?;

    let names: Vec<&str> = columns.iter().map(|(name, _, _, _)| name.as_str()).collect();
    assert_eq!(
        names,
        vec![
            "id",
            "user_id",
            "type",
            "subject_type",
            "subject_id",
            "description",
            "old_values",
            "new_values",
            "ip_address",
            "user_agent",
            "created_at",
            "updated_at",
            "actor_type",
            "outcome",
            "request_id",
            "authority_context",
            "changes",
            "occurred_at",
            "recorded_at",
            "visibility",
            "visibility_unit_ids",
        ]
    );

    let by_name = |name: &str| columns.iter().find(|(n, _, _, _)| n == name).unwrap();
    for (name, data_type, nullable) in [
        ("actor_type", "text", "NO"),
        ("outcome", "text", "NO"),
        ("request_id", "text", "YES"),
        ("authority_context", "jsonb", "YES"),
        ("changes", "jsonb", "NO"),
        ("occurred_at", "timestamp with time zone", "NO"),
        ("recorded_at", "timestamp with time zone", "NO"),
        ("visibility", "text", "NO"),
        ("visibility_unit_ids", "jsonb", "NO"),
    ] {
        assert_eq!(by_name(name).1, data_type, "{name} type");
        assert_eq!(by_name(name).2, nullable, "{name} nullability");
    }
    assert!(by_name("actor_type").3.as_deref().unwrap().contains("'user'"));
    assert!(by_name("outcome").3.as_deref().unwrap().contains("'SUCCESS'"));
    assert!(by_name("visibility").3.as_deref().unwrap().contains("'hidden'"));
    assert!(by_name("occurred_at").3.as_deref().unwrap().contains("now()"));

    let index_rows = db::query!("SELECT indexdef FROM pg_indexes WHERE tablename = 'activity_logs'")
        .select()
        .await?;
    let defs: Vec<String> = index_rows
        .iter()
        .map(|row| row.try_get::<String>("indexdef"))
        .collect::<laravel::Result<Vec<_>>>()?;
    for columns in [
        "(user_id, created_at)",
        // The plan's `(action, created_at)`: the column is `type`
        // and is not renamed.
        "(type, created_at)",
        "(subject_type, subject_id, created_at)",
        "(request_id)",
        "(outcome, created_at)",
    ] {
        assert!(
            defs.iter().any(|d| d.contains(columns)),
            "missing index on {columns}: {defs:?}"
        );
    }

    let trigger_rows = db::query!(
        "SELECT tgname FROM pg_trigger \
         WHERE tgrelid = 'activity_logs'::regclass AND NOT tgisinternal"
    )
    .select()
    .await?;
    let triggers: Vec<String> = trigger_rows
        .iter()
        .map(|row| row.try_get::<String>("tgname"))
        .collect::<laravel::Result<Vec<_>>>()?;
    assert_eq!(triggers, vec!["activity_logs_append_only".to_string()]);

    Ok(())
}
