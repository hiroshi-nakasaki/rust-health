use std::sync::atomic::{AtomicU32, Ordering};

use app::models::{ActivityLog, Person, Unit, UnitType, User, UserUnit};
use app::support::audit_writer::{
    AuditAction, AuditActor, AuditEvent, AuditOutcome, AuditSubject, AuditWriteError, AuthorityContext, write,
};
use app::support::national_code;
use laravel::db::{self, col, values};
use laravel::model::{create, joined};
use laravel::testing::prelude::*;
use serde_json::json;

// Records + Audit, task 3 of 12: the single Audit writer
// (`src/support/audit_writer.rs`) — typed Action registry,
// actor from the authenticated context only, typed outcome,
// allowlisted + deep-redacted changes, write-time visibility
// snapshot, atomic in the caller's transaction and
// fail-closed. No handler/endpoint, the current writers are
// not migrated yet (task 5), DTO/read paths untouched,
// PLANNED stays exactly 11 (pinned by the contract test).
// Pure registry/redaction rules are unit-tested in the
// module; these tests pin the stored rows.

async fn make_person(u_id: Option<i64>) -> laravel::Result<Person> {
    static NEXT: AtomicU32 = AtomicU32::new(700_000_000);
    let prefix = NEXT.fetch_add(1, Ordering::SeqCst);
    create!(Person {
        n_code: national_code::with_check_digit(prefix),
        f_name: "test".to_string(),
        l_name: "user".to_string(),
        u_id,
        status: "active".to_string(),
    })
    .await
}

async fn make_user(u_id: Option<i64>) -> laravel::Result<User> {
    let person = make_person(u_id).await?;
    create!(User::factory() {
        n_code: person.n_code.clone(),
        password: "secret-password".to_string(),
    })
    .await
}

async fn make_unit(name: &str) -> laravel::Result<Unit> {
    create!(Unit {
        name: name.to_string(),
        unit_type: UnitType::factory(),
    })
    .await
}

async fn attach_to(user: &User, unit_id: i64) -> laravel::Result<()> {
    user.units()
        .attach((
            unit_id,
            joined!(UserUnit {
                role: "staff",
                is_primary: false
            }),
        ))
        .await?;
    Ok(())
}

async fn audit_count() -> laravel::Result<usize> {
    Ok(ActivityLog::query().get().await?.len())
}

#[laravel::test]
async fn writer_stores_typed_event_with_sanitized_changes(_app: Application) -> laravel::Result<()> {
    let unit = make_unit("writer-unit").await?;
    let actor = make_user(Some(unit.id)).await?;
    let subject = make_user(Some(unit.id)).await?;

    let row = write(
        AuditEvent::new(
            AuditActor::authenticated(&actor).with_authority(AuthorityContext::permission("manage_users").unwrap()),
            AuditAction::UserRolesChanged,
            AuditOutcome::Success,
        )
        .subject(AuditSubject::User(subject.id))
        .changes(
            json!({
                "role_ids": [1],
                "roles": ["user"],
                "password": "old-secret",
                "unit_memberships": [{
                    "unit_id": unit.id, "role": "staff", "is_primary": true,
                    "token": "nested-token", "n_code": "0012345678",
                }],
            }),
            json!({
                "role_ids": [1, 2],
                "roles": ["user", "expert"],
                "api_token": "new-token",
                "email": "a@example.com",
                "must_change_password": true,
            }),
        )
        .request_id(Some("req-writer-1".to_string()))
        .request_metadata(Some("127.0.0.1".to_string()), Some("test".to_string())),
    )
    .await?;

    assert_eq!(row.user_id, Some(actor.id));
    assert_eq!(row.actor_type, "user");
    assert_eq!(row.activity_type, "user.roles_changed");
    assert_eq!(row.subject_type.as_deref(), Some("User"));
    assert_eq!(row.subject_id, Some(subject.id));
    assert_eq!(row.outcome, "SUCCESS");
    assert_eq!(row.description, "تغییر نقش‌های کاربر");
    assert_eq!(row.request_id.as_deref(), Some("req-writer-1"));
    assert_eq!(
        row.authority_context,
        Some(json!({ "type": "permission", "reference": "manage_users" }))
    );
    assert_eq!(row.visibility, "units");
    assert_eq!(row.visibility_unit_ids.0, vec![unit.id]);
    assert!(row.occurred_at <= row.recorded_at);

    // changes normalized + sanitized; old/new carry the same
    // sanitized data for DTO compatibility. No sensitive key
    // or value persists anywhere in the stored JSON.
    let stored = json!({
        "old": row.old_values, "new": row.new_values, "changes": row.changes,
        "authority": row.authority_context,
    })
    .to_string();
    for leaked in [
        "old-secret",
        "nested-token",
        "new-token",
        "0012345678",
        "a@example.com",
        "\"password\"",
        "token",
        "n_code",
        "email",
    ] {
        assert!(!stored.contains(leaked), "leaked {leaked}: {stored}");
    }
    let fields: Vec<&str> = row
        .changes
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["field"].as_str().unwrap())
        .collect();
    assert_eq!(
        fields,
        ["must_change_password", "role_ids", "roles", "unit_memberships"]
    );
    assert_eq!(
        row.old_values,
        Some(json!({
            "role_ids": [1],
            "roles": ["user"],
            "unit_memberships": [{
                "unit_id": unit.id, "role": "staff", "is_primary": true,
            }],
        }))
    );
    assert_eq!(
        row.new_values,
        Some(json!({
            "role_ids": [1, 2],
            "roles": ["user", "expert"],
            "must_change_password": true,
        }))
    );

    Ok(())
}

#[laravel::test]
async fn visibility_snapshot_cases_and_immutability(_app: Application) -> laravel::Result<()> {
    let unit_a = make_unit("snapshot-a").await?;
    let unit_b = make_unit("snapshot-b").await?;
    let actor = make_user(Some(unit_a.id)).await?;
    // Subject: person u_id = A, pivot B and A again (dedup).
    let subject = make_user(Some(unit_a.id)).await?;
    attach_to(&subject, unit_b.id).await?;
    attach_to(&subject, unit_a.id).await?;
    let unitless = make_user(None).await?;

    let event = |subject: Option<AuditSubject>| {
        let mut event = AuditEvent::new(
            AuditActor::authenticated(&actor),
            AuditAction::UserUpdated,
            AuditOutcome::Success,
        );
        if let Some(subject) = subject {
            event = event.subject(subject);
        }
        event
    };

    // Global subjects.
    for subject in [AuditSubject::Role(10), AuditSubject::Permission(11)] {
        let row = write(event(Some(subject))).await?;
        assert_eq!(row.visibility, "global");
        assert_eq!(row.visibility_unit_ids.0, Vec::<i64>::new());
    }
    // User subject with units: u_id union pivot, sorted.
    let user_row = write(event(Some(AuditSubject::User(subject.id)))).await?;
    assert_eq!(user_row.visibility, "units");
    let mut expected = vec![unit_a.id, unit_b.id];
    expected.sort_unstable();
    assert_eq!(user_row.visibility_unit_ids.0, expected);
    // No subject: the actor's units (login/logout rule).
    let actor_row = write(event(None)).await?;
    assert_eq!(actor_row.visibility, "units");
    assert_eq!(actor_row.visibility_unit_ids.0, vec![unit_a.id]);
    // Fail-closed hidden: unknown subject, record subject
    // (rule lands in tasks 8-11), unit-less user, missing
    // user, and a system actor with no subject.
    for subject in [
        AuditSubject::Other("Widget", 99),
        AuditSubject::Record(5),
        AuditSubject::User(unitless.id),
        AuditSubject::User(999_999),
    ] {
        let row = write(event(Some(subject))).await?;
        assert_eq!(row.visibility, "hidden", "{subject:?}");
        assert_eq!(row.visibility_unit_ids.0, Vec::<i64>::new());
    }
    let system_row = write(AuditEvent::new(
        AuditActor::system("scheduler.test"),
        AuditAction::AuditRead,
        AuditOutcome::Success,
    ))
    .await?;
    assert_eq!(system_row.visibility, "hidden");
    assert_eq!(system_row.user_id, None);
    assert_eq!(system_row.actor_type, "system");

    // The stored snapshot does not move when the subject
    // later changes units or is soft-deleted; a fresh write
    // after the change snapshots the new state (soft-deleted
    // subjects included, like the read rule).
    db::table("persons")
        .filter(col("n_code").eq(subject.n_code.clone()))
        .update(values! { u_id: unit_b.id })
        .await?;
    db::table("user_units")
        .filter(col("user_id").eq(subject.id))
        .delete()
        .await?;
    db::table("users")
        .filter(col("id").eq(subject.id))
        .update(values! { deleted_at: laravel::now() })
        .await?;

    let stored = ActivityLog::query().find_or_fail(user_row.id).await?;
    assert_eq!(stored.visibility, "units");
    assert_eq!(stored.visibility_unit_ids.0, expected);

    let after = write(event(Some(AuditSubject::User(subject.id)))).await?;
    assert_eq!(after.visibility, "units");
    assert_eq!(after.visibility_unit_ids.0, vec![unit_b.id]);

    Ok(())
}

#[laravel::test]
async fn denied_and_failure_outcomes_are_written(_app: Application) -> laravel::Result<()> {
    // A failed login has no authenticated actor and must not
    // name an account: system actor, no subject, DENIED,
    // hidden until task 5 decides its subject rule.
    let denied = write(
        AuditEvent::new(
            AuditActor::system("auth.login"),
            AuditAction::IdentityLoginFailed,
            AuditOutcome::Denied,
        )
        .request_metadata(Some("127.0.0.1".to_string()), None),
    )
    .await?;
    assert_eq!(denied.activity_type, "identity.login_failed");
    assert_eq!(denied.outcome, "DENIED");
    assert_eq!(denied.actor_type, "system");
    assert_eq!(denied.user_id, None);
    assert_eq!(denied.subject_type, None);
    assert_eq!(
        denied.authority_context,
        Some(json!({ "type": "system", "reference": "auth.login" }))
    );
    assert_eq!(denied.visibility, "hidden");

    let actor = make_user(None).await?;
    let failure = write(AuditEvent::new(
        AuditActor::authenticated(&actor),
        AuditAction::RecordCreated,
        AuditOutcome::Failure,
    ))
    .await?;
    assert_eq!(failure.outcome, "FAILURE");
    assert_eq!(failure.user_id, Some(actor.id));

    Ok(())
}

#[laravel::test]
async fn caller_rollback_and_writer_failure_fail_closed(_app: Application) -> laravel::Result<()> {
    let actor = make_user(None).await?;
    assert_eq!(audit_count().await?, 0);

    // Unknown action: rejected at parse time, nothing written.
    assert_eq!(
        AuditAction::from_code("user.exploded"),
        Err(AuditWriteError::UnknownAction)
    );
    assert_eq!(audit_count().await?, 0);

    // Caller rollback removes the audit row with the
    // operation: the writer has no commit of its own.
    let rolled_back: laravel::Result<()> = db::transaction(async |_| {
        write(AuditEvent::new(
            AuditActor::authenticated(&actor),
            AuditAction::Login,
            AuditOutcome::Success,
        ))
        .await?;
        Err(laravel::Error::msg("forced rollback"))
    })
    .await;
    assert!(rolled_back.is_err());
    assert_eq!(audit_count().await?, 0);

    // Writer failure inside the caller's transaction
    // propagates and rolls the operation back with it: the
    // sensitive operation cannot succeed without its trail.
    let person = make_person(None).await?;
    let failed: laravel::Result<()> = db::transaction(async |_| {
        db::table("persons")
            .filter(col("id").eq(person.id))
            .update(values! { f_name: "changed".to_string() })
            .await?;
        write(
            AuditEvent::new(
                AuditActor::authenticated(&actor),
                AuditAction::UserUpdated,
                AuditOutcome::Success,
            )
            .request_id(Some("bad request id!".to_string())),
        )
        .await?;
        Ok(())
    })
    .await;
    let error = failed.expect_err("writer failure must propagate");
    assert_eq!(
        error.downcast_ref::<AuditWriteError>(),
        Some(&AuditWriteError::InvalidRequestId)
    );
    assert_eq!(audit_count().await?, 0);
    let reloaded = Person::query().find_or_fail(person.id).await?;
    assert_eq!(reloaded.f_name, "test");

    // A committed caller transaction keeps exactly one row.
    db::transaction(async |_| {
        write(AuditEvent::new(
            AuditActor::authenticated(&actor),
            AuditAction::Login,
            AuditOutcome::Success,
        ))
        .await?;
        Ok::<(), laravel::Error>(())
    })
    .await?;
    assert_eq!(audit_count().await?, 1);

    Ok(())
}

#[laravel::test]
async fn actor_identity_comes_from_the_authenticated_user(_app: Application) -> laravel::Result<()> {
    // There is no constructor from a raw id or request data
    // (API design, module docs): the stored actor is the
    // authenticated model the caller holds, and a
    // system/service actor stores no user id at all.
    let actor = make_user(None).await?;
    let subject = make_user(None).await?;

    let row = write(
        AuditEvent::new(
            AuditActor::authenticated(&actor).with_authority(AuthorityContext::role("admin").unwrap()),
            AuditAction::UserDeactivated,
            AuditOutcome::Success,
        )
        .subject(AuditSubject::User(subject.id)),
    )
    .await?;
    assert_eq!(row.user_id, Some(actor.id));
    assert_eq!(row.actor_type, "user");
    assert_eq!(
        row.authority_context,
        Some(json!({ "type": "role", "reference": "admin" }))
    );

    let service = write(AuditEvent::new(
        AuditActor::service("integration.import"),
        AuditAction::AuditRead,
        AuditOutcome::Success,
    ))
    .await?;
    assert_eq!(service.user_id, None);
    assert_eq!(service.actor_type, "service");
    assert_eq!(
        service.authority_context,
        Some(json!({ "type": "system", "reference": "integration.import" }))
    );

    Ok(())
}
