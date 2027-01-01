use app::models::{Person, Record, RecordAssignmentHistory, RecordOwnershipHistory, Unit, User};
use laravel::db::{self, col};
use laravel::model::create;
use laravel::testing::prelude::*;

// Records + Audit, task 8 of 12: migration `000015` + the three
// models. Schema only — no handler, route or DTO exists yet
// (create/list/show task 9, writes task 10, history task 11), so
// nothing HTTP-shaped is tested here; PLANNED staying exactly 9
// and the records routes still answering 404 are pinned by the
// contract test. These tests pin the defaults, the CHECK
// vocabularies, the FK delete rules, the archived consistency
// CHECK, the append-only history triggers and the model
// round-trip with relations. The explicit gaps are pinned too:
// the polymorphic owner has no FK (service-layer integrity in
// tasks 9/10), `type` accepts only `general`, and there is no
// Collaborator table in this phase.

async fn make_user() -> laravel::Result<User> {
    let person = Person::factory().create().await?;
    create!(User::factory() {
        n_code: person.n_code,
        password: "password".to_string(),
    })
    .await
}

async fn make_unit(name: &str) -> laravel::Result<Unit> {
    create!(Unit { name: name.to_string() }).await
}

/// A minimal record owned by its creator; callers override the
/// fields a scenario needs by creating their own row instead.
async fn make_record(creator: &User) -> laravel::Result<Record> {
    create!(Record {
        title: "رکورد آزمایشی".to_string(),
        creator_user_id: creator.id,
        owner_type: Record::OWNER_USER.to_string(),
        owner_id: creator.id,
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
async fn defaults_and_relations_round_trip(_app: Application) -> laravel::Result<()> {
    let creator = make_user().await?;
    let assignee = make_user().await?;
    let recording = make_unit("واحد ثبت‌کننده").await?;
    let subject = make_unit("واحد موضوع").await?;

    // Owner, Creator, Recording Unit, Subject Unit and Assignee
    // are five independent values (records v1.1 section 3): the
    // owner here is a unit, the creator a user, and the two
    // units differ from each other and from the owner.
    let record = create!(Record {
        title: "گزارش بازدید".to_string(),
        description: Some("شرح گزارش".to_string()),
        creator_user_id: creator.id,
        owner_type: Record::OWNER_UNIT.to_string(),
        owner_id: recording.id,
        recording_unit_id: Some(recording.id),
        subject_unit_id: Some(subject.id),
        assignee_user_id: Some(assignee.id),
    })
    .await?;

    // Database defaults: the one reference type, active, and
    // version starting at 1 for the task-10 If-Match writes.
    assert_eq!(record.record_type, Record::TYPE_GENERAL);
    assert_eq!(record.status, Record::STATUS_ACTIVE);
    assert_eq!(record.version, 1);
    assert_eq!(record.archived_at, None);
    assert_eq!(record.archived_by, None);
    assert!(!record.is_archived());

    // The initial history rows task 9 will write atomically with
    // creation: ownership from nobody, assignment from nobody.
    let ownership = create!(RecordOwnershipHistory {
        record_id: record.id,
        to_owner_type: Record::OWNER_UNIT.to_string(),
        to_owner_id: recording.id,
        changed_by_user_id: creator.id,
    })
    .await?;
    assert_eq!(ownership.from_owner_type, None);
    assert_eq!(ownership.from_owner_id, None);
    assert_eq!(ownership.reason, None);
    let assignment = create!(RecordAssignmentHistory {
        record_id: record.id,
        to_assignee_user_id: Some(assignee.id),
        changed_by_user_id: creator.id,
    })
    .await?;
    assert_eq!(assignment.from_assignee_user_id, None);

    let loaded = Record::query()
        .with((
            Record::creator,
            Record::recording_unit,
            Record::subject_unit,
            Record::assignee,
            Record::archived_by_user,
            Record::ownership_history,
            Record::assignment_history,
        ))
        .find_or_fail(record.id)
        .await?;
    assert_eq!(loaded.creator.id, creator.id);
    assert_eq!(loaded.recording_unit.as_ref().map(|unit| unit.id), Some(recording.id));
    assert_eq!(loaded.subject_unit.as_ref().map(|unit| unit.id), Some(subject.id));
    assert_eq!(loaded.assignee.as_ref().map(|user| user.id), Some(assignee.id));
    assert!(loaded.archived_by_user.is_none());
    assert_eq!(loaded.ownership_history.len(), 1);
    assert_eq!(loaded.ownership_history[0].id, ownership.id);
    assert_eq!(loaded.assignment_history.len(), 1);
    assert_eq!(loaded.assignment_history[0].id, assignment.id);
    assert_eq!(loaded.title, "گزارش بازدید");
    assert_eq!(loaded.description.as_deref(), Some("شرح گزارش"));

    // History relations load back to the record and the actor.
    let loaded_ownership = RecordOwnershipHistory::query()
        .with((RecordOwnershipHistory::record, RecordOwnershipHistory::changed_by))
        .find_or_fail(ownership.id)
        .await?;
    assert_eq!(loaded_ownership.record.id, record.id);
    assert_eq!(loaded_ownership.changed_by.id, creator.id);
    let loaded_assignment = RecordAssignmentHistory::query()
        .with((
            RecordAssignmentHistory::record,
            RecordAssignmentHistory::from_assignee,
            RecordAssignmentHistory::to_assignee,
            RecordAssignmentHistory::changed_by,
        ))
        .find_or_fail(assignment.id)
        .await?;
    assert_eq!(loaded_assignment.record.id, record.id);
    assert!(loaded_assignment.from_assignee.is_none());
    assert_eq!(
        loaded_assignment.to_assignee.as_ref().map(|user| user.id),
        Some(assignee.id)
    );
    assert_eq!(loaded_assignment.changed_by.id, creator.id);

    // The factory works once a real creator is supplied (a
    // standalone factory user has no person row); the owner pair
    // is the documented placeholder callers override.
    let factory_record = Record::factory().for_(Record::creator, &creator).create().await?;
    assert_eq!(factory_record.record_type, Record::TYPE_GENERAL);
    assert_eq!(factory_record.status, Record::STATUS_ACTIVE);
    assert_eq!(factory_record.version, 1);
    assert_eq!(factory_record.creator_user_id, creator.id);

    Ok(())
}

#[laravel::test]
async fn check_constraints_reject_invalid_values(_app: Application) -> laravel::Result<()> {
    let creator = make_user().await?;
    let record = make_record(&creator).await?;

    // Closed vocabularies are CHECKs, not conventions: only
    // `general` in this phase, active|archived, user|unit owner,
    // version >= 1 — on the record and on both history tables.
    for bad in [
        create!(Record {
            title: "x".to_string(),
            record_type: "ticket".to_string(),
            creator_user_id: creator.id,
            owner_type: Record::OWNER_USER.to_string(),
            owner_id: creator.id,
        })
        .await,
        create!(Record {
            title: "x".to_string(),
            status: "deleted".to_string(),
            creator_user_id: creator.id,
            owner_type: Record::OWNER_USER.to_string(),
            owner_id: creator.id,
        })
        .await,
        create!(Record {
            title: "x".to_string(),
            creator_user_id: creator.id,
            owner_type: "person".to_string(),
            owner_id: creator.id,
        })
        .await,
        create!(Record {
            title: "x".to_string(),
            version: 0,
            creator_user_id: creator.id,
            owner_type: Record::OWNER_USER.to_string(),
            owner_id: creator.id,
        })
        .await,
        create!(Record {
            title: "x".to_string(),
            version: -1,
            creator_user_id: creator.id,
            owner_type: Record::OWNER_USER.to_string(),
            owner_id: creator.id,
        })
        .await,
    ] {
        assert!(bad.is_err(), "invalid record must be rejected");
    }
    assert_eq!(Record::query().get().await?.len(), 1);

    for bad in [
        create!(RecordOwnershipHistory {
            record_id: record.id,
            to_owner_type: "person".to_string(),
            to_owner_id: creator.id,
            changed_by_user_id: creator.id,
        })
        .await
        .map(|_| ()),
        create!(RecordOwnershipHistory {
            record_id: record.id,
            from_owner_type: Some("person".to_string()),
            from_owner_id: Some(creator.id),
            to_owner_type: Record::OWNER_USER.to_string(),
            to_owner_id: creator.id,
            changed_by_user_id: creator.id,
        })
        .await
        .map(|_| ()),
    ] {
        assert!(bad.is_err(), "invalid ownership history must be rejected");
    }
    assert_eq!(RecordOwnershipHistory::query().get().await?.len(), 0);

    Ok(())
}

#[laravel::test]
async fn archived_status_and_archived_at_stay_consistent(_app: Application) -> laravel::Result<()> {
    let creator = make_user().await?;
    let archiver = make_user().await?;
    let seed = make_record(&creator).await?;
    let when = seed.created_at;

    // Archived without a time, and active with a time, both
    // break the consistency CHECK (records v1.1 section 8).
    let archived_no_time = create!(Record {
        title: "x".to_string(),
        status: Record::STATUS_ARCHIVED.to_string(),
        creator_user_id: creator.id,
        owner_type: Record::OWNER_USER.to_string(),
        owner_id: creator.id,
    })
    .await;
    assert!(
        archived_no_time.is_err(),
        "archived without archived_at: {archived_no_time:?}"
    );
    let active_with_time = create!(Record {
        title: "x".to_string(),
        archived_at: Some(when),
        creator_user_id: creator.id,
        owner_type: Record::OWNER_USER.to_string(),
        owner_id: creator.id,
    })
    .await;
    assert!(
        active_with_time.is_err(),
        "active with archived_at: {active_with_time:?}"
    );

    // The consistent pair is accepted and reads back archived,
    // with the archiving user reachable through the relation.
    let archived = create!(Record {
        title: "بایگانی‌شده".to_string(),
        status: Record::STATUS_ARCHIVED.to_string(),
        archived_at: Some(when),
        archived_by: Some(archiver.id),
        creator_user_id: creator.id,
        owner_type: Record::OWNER_USER.to_string(),
        owner_id: creator.id,
    })
    .await?;
    assert!(archived.is_archived());
    let loaded = Record::query()
        .with(Record::archived_by_user)
        .find_or_fail(archived.id)
        .await?;
    assert_eq!(loaded.archived_at, Some(when));
    assert_eq!(loaded.archived_by_user.as_ref().map(|user| user.id), Some(archiver.id));

    Ok(())
}

#[laravel::test]
async fn foreign_keys_reject_invalid_and_restrict_deletes(_app: Application) -> laravel::Result<()> {
    let creator = make_user().await?;
    let other = make_user().await?;
    let recording = make_unit("واحد ثبت").await?;
    let subject = make_unit("واحد موضوع").await?;
    let missing = 999_999;

    // Every real FK rejects a dangling reference.
    for bad in [
        create!(Record {
            title: "x".to_string(),
            creator_user_id: missing,
            owner_type: Record::OWNER_USER.to_string(),
            owner_id: creator.id,
        })
        .await
        .map(|_| ()),
        create!(Record {
            title: "x".to_string(),
            creator_user_id: creator.id,
            owner_type: Record::OWNER_USER.to_string(),
            owner_id: creator.id,
            recording_unit_id: Some(missing),
        })
        .await
        .map(|_| ()),
        create!(Record {
            title: "x".to_string(),
            creator_user_id: creator.id,
            owner_type: Record::OWNER_USER.to_string(),
            owner_id: creator.id,
            subject_unit_id: Some(missing),
        })
        .await
        .map(|_| ()),
        create!(Record {
            title: "x".to_string(),
            creator_user_id: creator.id,
            owner_type: Record::OWNER_USER.to_string(),
            owner_id: creator.id,
            assignee_user_id: Some(missing),
        })
        .await
        .map(|_| ()),
    ] {
        assert!(bad.is_err(), "dangling FK must be rejected");
    }

    // The explicit gap, pinned: the polymorphic owner has no FK,
    // so the database alone accepts a dangling owner id — the
    // service layer of tasks 9/10 validates the reference.
    let dangling_owner = create!(Record {
        title: "مالک ناموجود".to_string(),
        creator_user_id: creator.id,
        owner_type: Record::OWNER_USER.to_string(),
        owner_id: missing,
    })
    .await?;
    assert_eq!(dangling_owner.owner_id, missing);

    let record = create!(Record {
        title: "رکورد اصلی".to_string(),
        creator_user_id: creator.id,
        owner_type: Record::OWNER_UNIT.to_string(),
        owner_id: recording.id,
        recording_unit_id: Some(recording.id),
        subject_unit_id: Some(subject.id),
    })
    .await?;
    let ownership = create!(RecordOwnershipHistory {
        record_id: record.id,
        from_owner_type: Some(Record::OWNER_USER.to_string()),
        from_owner_id: Some(creator.id),
        to_owner_type: Record::OWNER_UNIT.to_string(),
        to_owner_id: recording.id,
        changed_by_user_id: other.id,
        reason: Some("انتقال به واحد".to_string()),
    })
    .await?;
    let assignment = create!(RecordAssignmentHistory {
        record_id: record.id,
        from_assignee_user_id: Some(creator.id),
        to_assignee_user_id: Some(other.id),
        changed_by_user_id: other.id,
        reason: Some("ارجاع".to_string()),
    })
    .await?;

    // History FKs reject dangling references too.
    for bad in [
        create!(RecordOwnershipHistory {
            record_id: missing,
            to_owner_type: Record::OWNER_USER.to_string(),
            to_owner_id: creator.id,
            changed_by_user_id: creator.id,
        })
        .await
        .map(|_| ()),
        create!(RecordAssignmentHistory {
            record_id: record.id,
            to_assignee_user_id: Some(missing),
            changed_by_user_id: creator.id,
        })
        .await
        .map(|_| ()),
        create!(RecordAssignmentHistory {
            record_id: record.id,
            changed_by_user_id: missing,
        })
        .await
        .map(|_| ()),
    ] {
        assert!(bad.is_err(), "dangling history FK must be rejected");
    }

    // RESTRICT: the creator, both units, the history actor and
    // the historical assignees cannot be hard-deleted, and a
    // record with history cannot be hard-deleted either.
    for (table, id) in [
        ("users", creator.id),
        ("users", other.id),
        ("units", recording.id),
        ("units", subject.id),
        ("records", record.id),
    ] {
        let delete = db::table(table).filter(col("id").eq(id)).delete().await;
        assert!(
            delete.is_err(),
            "hard delete of {table} {id} must be restricted: {delete:?}"
        );
    }
    assert!(Record::query().find(record.id).await?.is_some());
    assert!(RecordOwnershipHistory::query().find(ownership.id).await?.is_some());
    assert!(RecordAssignmentHistory::query().find(assignment.id).await?.is_some());

    Ok(())
}

#[laravel::test]
async fn assignee_and_archived_by_set_null_on_account_delete(_app: Application) -> laravel::Result<()> {
    let creator = make_user().await?;
    let assignee = make_user().await?;
    let archiver = make_user().await?;

    let assigned = create!(Record {
        title: "واگذارشده".to_string(),
        creator_user_id: creator.id,
        owner_type: Record::OWNER_USER.to_string(),
        owner_id: creator.id,
        assignee_user_id: Some(assignee.id),
    })
    .await?;
    let seed = make_record(&creator).await?;
    let archived = create!(Record {
        title: "بایگانی".to_string(),
        status: Record::STATUS_ARCHIVED.to_string(),
        archived_at: Some(seed.created_at),
        archived_by: Some(archiver.id),
        creator_user_id: creator.id,
        owner_type: Record::OWNER_USER.to_string(),
        owner_id: creator.id,
    })
    .await?;

    // SET NULL: the record survives the account; an archived
    // record stays archived with no archiver left to name.
    db::table("users").filter(col("id").eq(assignee.id)).delete().await?;
    db::table("users").filter(col("id").eq(archiver.id)).delete().await?;

    let loaded_assigned = Record::query().find_or_fail(assigned.id).await?;
    assert_eq!(loaded_assigned.assignee_user_id, None);
    let loaded_archived = Record::query().find_or_fail(archived.id).await?;
    assert_eq!(loaded_archived.archived_by, None);
    assert!(loaded_archived.is_archived());
    assert!(loaded_archived.archived_at.is_some());

    Ok(())
}

#[laravel::test]
async fn history_tables_are_append_only(_app: Application) -> laravel::Result<()> {
    let creator = make_user().await?;
    let record = make_record(&creator).await?;
    let ownership = create!(RecordOwnershipHistory {
        record_id: record.id,
        to_owner_type: Record::OWNER_USER.to_string(),
        to_owner_id: creator.id,
        changed_by_user_id: creator.id,
        reason: Some("دلیل اولیه".to_string()),
    })
    .await?;
    let assignment = create!(RecordAssignmentHistory {
        record_id: record.id,
        to_assignee_user_id: Some(creator.id),
        changed_by_user_id: creator.id,
        reason: Some("دلیل اولیه".to_string()),
    })
    .await?;

    // The `000014` pattern on both tables: UPDATE and DELETE are
    // rejected by the database trigger, whoever asks.
    for update in [
        raw_sql("UPDATE record_ownership_history SET reason = 'rewritten'").await,
        raw_sql("UPDATE record_assignment_history SET reason = 'rewritten'").await,
    ] {
        assert!(update.is_err(), "history UPDATE must be rejected: {update:?}");
    }
    for (table, id) in [
        ("record_ownership_history", ownership.id),
        ("record_assignment_history", assignment.id),
    ] {
        let delete = db::table(table).filter(col("id").eq(id)).delete().await;
        assert!(
            delete.is_err(),
            "history DELETE on {table} must be rejected: {delete:?}"
        );
    }

    // Nothing moved.
    let loaded_ownership = RecordOwnershipHistory::query().find_or_fail(ownership.id).await?;
    assert_eq!(loaded_ownership.reason.as_deref(), Some("دلیل اولیه"));
    let loaded_assignment = RecordAssignmentHistory::query().find_or_fail(assignment.id).await?;
    assert_eq!(loaded_assignment.reason.as_deref(), Some("دلیل اولیه"));

    Ok(())
}

#[laravel::test]
async fn schema_has_the_record_tables_indexes_and_triggers(_app: Application) -> laravel::Result<()> {
    // PostgreSQL is the only supported database (see Cargo.toml
    // features), so information_schema / pg_catalog are available.
    async fn columns_of(table: &'static str) -> laravel::Result<Vec<(String, String, String, Option<String>)>> {
        let rows = db::query!(
            "SELECT column_name, data_type, is_nullable, column_default \
             FROM information_schema.columns \
             WHERE table_name = {table} \
             ORDER BY ordinal_position"
        )
        .select()
        .await?;
        rows.iter()
            .map(|row| {
                Ok((
                    row.try_get::<String>("column_name")?,
                    row.try_get::<String>("data_type")?,
                    row.try_get::<String>("is_nullable")?,
                    row.try_get::<Option<String>>("column_default")?,
                ))
            })
            .collect()
    }

    let records = columns_of("records").await?;
    let names: Vec<&str> = records.iter().map(|(name, _, _, _)| name.as_str()).collect();
    assert_eq!(
        names,
        vec![
            "id",
            "type",
            "title",
            "description",
            "status",
            "version",
            "creator_user_id",
            "owner_type",
            "owner_id",
            "recording_unit_id",
            "subject_unit_id",
            "assignee_user_id",
            "archived_at",
            "archived_by",
            "created_at",
            "updated_at",
            // Task 10 of 12 (migration `000016`): the last
            // editor, appended by the alter.
            "updated_by_user_id",
        ]
    );
    let by_name = |name: &str| records.iter().find(|(n, _, _, _)| n == name).unwrap();
    for (name, data_type, nullable) in [
        ("type", "character varying", "NO"),
        ("title", "character varying", "NO"),
        ("description", "text", "YES"),
        ("status", "character varying", "NO"),
        ("version", "bigint", "NO"),
        ("creator_user_id", "bigint", "NO"),
        ("owner_type", "character varying", "NO"),
        ("owner_id", "bigint", "NO"),
        ("recording_unit_id", "bigint", "YES"),
        ("subject_unit_id", "bigint", "YES"),
        ("assignee_user_id", "bigint", "YES"),
        ("archived_at", "timestamp without time zone", "YES"),
        ("archived_by", "bigint", "YES"),
        ("updated_by_user_id", "bigint", "YES"),
    ] {
        assert_eq!(by_name(name).1, data_type, "{name} type");
        assert_eq!(by_name(name).2, nullable, "{name} nullability");
    }
    assert!(by_name("type").3.as_deref().unwrap().contains("'general'"));
    assert!(by_name("status").3.as_deref().unwrap().contains("'active'"));
    assert!(by_name("version").3.as_deref().unwrap().contains('1'));

    // History tables carry `created_at` only — no `updated_at`,
    // a history row is never rewritten.
    for (table, expected) in [
        (
            "record_ownership_history",
            vec![
                "id",
                "record_id",
                "from_owner_type",
                "from_owner_id",
                "to_owner_type",
                "to_owner_id",
                "changed_by_user_id",
                "reason",
                "created_at",
            ],
        ),
        (
            "record_assignment_history",
            vec![
                "id",
                "record_id",
                "from_assignee_user_id",
                "to_assignee_user_id",
                "changed_by_user_id",
                "reason",
                "created_at",
            ],
        ),
    ] {
        let columns = columns_of(table).await?;
        let names: Vec<&str> = columns.iter().map(|(name, _, _, _)| name.as_str()).collect();
        assert_eq!(names, expected, "{table} columns");
    }

    // No Collaborator table in this phase (explicit deferral).
    let collaborator_rows = db::query!(
        "SELECT table_name FROM information_schema.tables \
         WHERE table_name LIKE '%collaborator%'"
    )
    .select()
    .await?;
    assert!(collaborator_rows.is_empty(), "no collaborator table yet");

    // FK delete rules: r = RESTRICT, n = SET NULL. The owner
    // pair has no FK at all (polymorphic, explicit gap).
    let fk_rows = db::query!(
        "SELECT conname, confdeltype::text AS deltype FROM pg_constraint \
         WHERE contype = 'f' AND conrelid IN \
           ('records'::regclass, 'record_ownership_history'::regclass, \
            'record_assignment_history'::regclass)"
    )
    .select()
    .await?;
    let fks: Vec<(String, String)> = fk_rows
        .iter()
        .map(|row| Ok((row.try_get::<String>("conname")?, row.try_get::<String>("deltype")?)))
        .collect::<laravel::Result<Vec<_>>>()?;
    for (name, deltype) in [
        ("records_creator_fk", "r"),
        ("records_recording_unit_fk", "r"),
        ("records_subject_unit_fk", "r"),
        ("records_assignee_fk", "n"),
        ("records_archived_by_fk", "n"),
        ("records_updated_by_fk", "n"),
        ("roh_record_fk", "r"),
        ("roh_changed_by_fk", "r"),
        ("rah_record_fk", "r"),
        ("rah_from_assignee_fk", "r"),
        ("rah_to_assignee_fk", "r"),
        ("rah_changed_by_fk", "r"),
    ] {
        assert!(
            fks.iter().any(|(n, d)| n == name && d == deltype),
            "missing FK {name} with delete rule {deltype}: {fks:?}"
        );
    }
    assert_eq!(fks.len(), 12, "exactly the twelve planned FKs, none on the owner pair");

    // CHECK vocabularies and the archived consistency rule.
    let check_rows = db::query!(
        "SELECT pg_get_constraintdef(oid) AS def FROM pg_constraint \
         WHERE contype = 'c' AND conrelid IN \
           ('records'::regclass, 'record_ownership_history'::regclass, \
            'record_assignment_history'::regclass)"
    )
    .select()
    .await?;
    let defs: Vec<String> = check_rows
        .iter()
        .map(|row| row.try_get::<String>("def"))
        .collect::<laravel::Result<Vec<_>>>()?;
    for needle in [
        "'general'",
        "'active'",
        "'archived'",
        "'user'",
        "'unit'",
        "version >= 1",
        "archived_at IS NOT NULL",
    ] {
        assert!(
            defs.iter().any(|d| d.contains(needle)),
            "missing CHECK containing {needle}: {defs:?}"
        );
    }

    // Scope indexes.
    let index_rows = db::query!(
        "SELECT indexdef FROM pg_indexes \
         WHERE tablename IN ('records', 'record_ownership_history', 'record_assignment_history')"
    )
    .select()
    .await?;
    let index_defs: Vec<String> = index_rows
        .iter()
        .map(|row| row.try_get::<String>("indexdef"))
        .collect::<laravel::Result<Vec<_>>>()?;
    for columns in [
        "ON public.records USING btree (recording_unit_id)",
        "ON public.records USING btree (subject_unit_id)",
        "ON public.records USING btree (owner_type, owner_id)",
        "ON public.records USING btree (creator_user_id)",
        "ON public.records USING btree (assignee_user_id)",
        "ON public.records USING btree (status, created_at)",
        "ON public.records USING btree (updated_by_user_id)",
        "ON public.record_ownership_history USING btree (record_id, created_at)",
        "ON public.record_assignment_history USING btree (record_id, created_at)",
    ] {
        assert!(
            index_defs.iter().any(|d| d.contains(columns)),
            "missing index {columns}: {index_defs:?}"
        );
    }

    // Append-only triggers on both history tables, none on the
    // record itself.
    for (table, expected) in [
        ("record_ownership_history", vec!["record_ownership_history_append_only"]),
        (
            "record_assignment_history",
            vec!["record_assignment_history_append_only"],
        ),
        ("records", vec![]),
    ] {
        let trigger_rows = db::query!(
            "SELECT tgname FROM pg_trigger \
             WHERE tgrelid = {table}::regclass AND NOT tgisinternal"
        )
        .select()
        .await?;
        let triggers: Vec<String> = trigger_rows
            .iter()
            .map(|row| row.try_get::<String>("tgname"))
            .collect::<laravel::Result<Vec<_>>>()?;
        assert_eq!(triggers, expected, "{table} triggers");
    }

    Ok(())
}
