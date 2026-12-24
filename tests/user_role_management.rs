//! User/role management task 3 of 12: the shared service layer
//! (`app::support::user_role_management`) — delegation-ceiling
//! delta, admin reservation, reserved names, self-edit ban,
//! last-active-admin survival, one audit row per mutation in
//! the same transaction, token revocation on effective change
//! only, and `users.must_change_password`. No handler or UI is
//! tested here because none exists yet (tasks 4–8, 10, 11).

use std::collections::BTreeSet;

use app::models::{ActivityLog, ApiToken, Person, Unit, User};
use app::support::user_role_management::{
    self as service, ActorAccess, AuditContext, AuditEvent, BoxFuture, CreateUser, GuardError, PermissionInput,
    RoleInput, StepUpAction, UnitMembership, UnitMembershipRole,
};
use laravel::db::{self, col};
use laravel::model::create;
use laravel::testing::prelude::*;
use spatie_permission::PermissionRegistrar;

/// Box a leaf future before awaiting it, and return boxed
/// futures from the helpers below, for the same reason the
/// service does (see its module docs): unboxed, these futures
/// overflowed the CI test thread's stack in debug builds.
fn boxed<F: IntoFuture>(future: F) -> std::pin::Pin<Box<F::IntoFuture>> {
    Box::pin(future.into_future())
}

fn context() -> AuditContext {
    AuditContext {
        ip_address: Some("127.0.0.1".to_string()),
        user_agent: Some("service-test".to_string()),
    }
}

fn make_user() -> BoxFuture<'static, laravel::Result<User>> {
    Box::pin(make_user_inner())
}

async fn make_user_inner() -> laravel::Result<User> {
    // Two boxed phases, like the service mutations.
    let person = Box::pin(async move { boxed(Person::factory().create()).await }).await?;
    Box::pin(async move {
        boxed(create!(User::factory() {
            n_code: person.n_code,
            password: "password",
        }))
        .await
    })
    .await
}

fn registrar() -> BoxFuture<'static, laravel::Result<laravel::container::Inject<PermissionRegistrar>>> {
    Box::pin(registrar_inner())
}

async fn registrar_inner() -> laravel::Result<laravel::container::Inject<PermissionRegistrar>> {
    boxed(laravel::resolve::<PermissionRegistrar>()).await
}

fn grant_role<'a>(user: &'a User, role_name: &'a str) -> BoxFuture<'a, laravel::Result<()>> {
    Box::pin(grant_role_inner(user, role_name))
}

async fn grant_role_inner(user: &User, role_name: &str) -> laravel::Result<()> {
    let registrar = registrar().await?;
    let role = boxed(registrar.find_role(role_name, "web", None)).await?;
    boxed(registrar.for_model(user)?.assign_role(&role)).await
}

fn grant_permissions<'a>(user: &'a User, names: &'a [&'a str]) -> BoxFuture<'a, laravel::Result<()>> {
    Box::pin(grant_permissions_inner(user, names))
}

async fn grant_permissions_inner(user: &User, names: &[&str]) -> laravel::Result<()> {
    let registrar = registrar().await?;
    let subject = registrar.for_model(user)?;
    for name in names {
        boxed(subject.give_permission_to(*name)).await?;
    }
    Ok(())
}

/// A non-admin manager: both panel permissions plus
/// `create_ticket`, all direct — the ceiling test actor.
fn make_manager() -> BoxFuture<'static, laravel::Result<User>> {
    Box::pin(make_manager_inner())
}

async fn make_manager_inner() -> laravel::Result<User> {
    let manager = make_user().await?;
    grant_permissions(&manager, &["manage_users", "manage_roles", "create_ticket"]).await?;
    Ok(manager)
}

fn make_admin() -> BoxFuture<'static, laravel::Result<User>> {
    Box::pin(make_admin_inner())
}

async fn make_admin_inner() -> laravel::Result<User> {
    let admin = make_user().await?;
    grant_role(&admin, "admin").await?;
    Ok(admin)
}

fn role_id<'a>(name: &'a str) -> BoxFuture<'a, laravel::Result<i64>> {
    Box::pin(role_id_inner(name))
}

async fn role_id_inner(name: &str) -> laravel::Result<i64> {
    Ok(boxed(registrar().await?.find_role(name, "web", None)).await?.id)
}

fn permission_id<'a>(name: &'a str) -> BoxFuture<'a, laravel::Result<i64>> {
    Box::pin(permission_id_inner(name))
}

async fn permission_id_inner(name: &str) -> laravel::Result<i64> {
    Ok(boxed(registrar().await?.find_permission(name, "web")).await?.id)
}

fn role_permission_ids<'a>(role_name: &'a str) -> BoxFuture<'a, laravel::Result<Vec<i64>>> {
    Box::pin(role_permission_ids_inner(role_name))
}

async fn role_permission_ids_inner(role_name: &str) -> laravel::Result<Vec<i64>> {
    let role = boxed(registrar().await?.find_role(role_name, "web", None)).await?;
    let registrar = registrar().await?;
    let subject = boxed(registrar.role(&role)).await?;
    let mut ids: Vec<i64> = boxed(subject.permissions())
        .await?
        .into_iter()
        .map(|permission| permission.id)
        .collect();
    ids.sort_unstable();
    Ok(ids)
}

fn user_role_names<'a>(user: &'a User) -> BoxFuture<'a, laravel::Result<Vec<String>>> {
    Box::pin(user_role_names_inner(user))
}

async fn user_role_names_inner(user: &User) -> laravel::Result<Vec<String>> {
    let mut names = boxed(registrar().await?.for_model(user)?.get_role_names()).await?;
    names.sort();
    Ok(names)
}

fn make_token<'a>(user: &'a User) -> BoxFuture<'a, laravel::Result<()>> {
    Box::pin(make_token_inner(user))
}

async fn make_token_inner(user: &User) -> laravel::Result<()> {
    boxed(ApiToken::factory().for_(ApiToken::user, user).create()).await?;
    Ok(())
}

fn token_count(user_id: i64) -> BoxFuture<'static, laravel::Result<u64>> {
    Box::pin(token_count_inner(user_id))
}

async fn token_count_inner(user_id: i64) -> laravel::Result<u64> {
    boxed(ApiToken::query().filter(ApiToken::user_id.eq(user_id)).count()).await
}

fn audit_rows(event: AuditEvent) -> BoxFuture<'static, laravel::Result<Vec<ActivityLog>>> {
    Box::pin(audit_rows_inner(event))
}

async fn audit_rows_inner(event: AuditEvent) -> laravel::Result<Vec<ActivityLog>> {
    Ok(boxed(ActivityLog::query().get())
        .await?
        .into_iter()
        .filter(|row| row.activity_type == event.as_str())
        .collect())
}

fn guard_error<T>(result: laravel::Result<T>) -> GuardError {
    match result {
        Ok(_) => panic!("expected a guard refusal"),
        Err(error) => error
            .downcast_ref::<GuardError>()
            .cloned()
            .unwrap_or_else(|| panic!("expected GuardError, got: {error}")),
    }
}

#[test]
fn pure_ceiling_and_step_up_decisions() {
    let actor = ActorAccess {
        is_admin: false,
        roles: BTreeSet::from(["expert".to_string()]),
        permissions: BTreeSet::from([
            "create_ticket".to_string(),
            "view_assigned_tickets".to_string(),
            "manage_roles".to_string(),
        ]),
    };

    // Added permission the actor holds passes; one above the
    // ceiling is refused; removals are never in the added set.
    let held = BTreeSet::from(["create_ticket".to_string()]);
    assert!(service::check_permission_ceiling(&actor, &held).is_ok());
    let above = BTreeSet::from(["manage_users".to_string()]);
    assert!(matches!(
        service::check_permission_ceiling(&actor, &above),
        Err(GuardError::CeilingExceeded { .. })
    ));

    // Added role: held role passes, a role whose permissions
    // the actor all holds passes, a role reaching above the
    // actor's permissions is refused, `admin` is reserved even
    // with every permission held directly.
    assert!(service::check_role_ceiling(&actor, "expert", &BTreeSet::new()).is_ok());
    assert!(service::check_role_ceiling(&actor, "custom", &BTreeSet::from(["create_ticket".to_string()]),).is_ok());
    assert!(matches!(
        service::check_role_ceiling(
            &actor,
            "unit_manager",
            &BTreeSet::from(["manage_personnel".to_string()]),
        ),
        Err(GuardError::CeilingExceeded { .. })
    ));
    assert!(matches!(
        service::check_role_ceiling(&actor, "admin", &BTreeSet::new()),
        Err(GuardError::AdminReserved)
    ));

    let admin = ActorAccess {
        is_admin: true,
        ..ActorAccess::default()
    };
    assert!(service::check_permission_ceiling(&admin, &above).is_ok());
    assert!(service::check_role_ceiling(&admin, "admin", &BTreeSet::new()).is_ok());

    // Delta: only additions count.
    let current = BTreeSet::from(["a".to_string(), "b".to_string()]);
    let desired = BTreeSet::from(["b".to_string(), "c".to_string()]);
    assert_eq!(
        service::added_names(&current, &desired),
        BTreeSet::from(["c".to_string()])
    );

    // Step-up: creation, addition, reset and deactivation yes;
    // removal, neutral edit and restore no.
    assert!(service::requires_step_up(StepUpAction::CreateUser));
    assert!(service::requires_step_up(StepUpAction::ResetPassword));
    assert!(service::requires_step_up(StepUpAction::DeactivateUser));
    assert!(service::requires_step_up(StepUpAction::PrivilegeChange { added: true }));
    assert!(!service::requires_step_up(StepUpAction::PrivilegeChange {
        added: false
    }));
    assert!(!service::requires_step_up(StepUpAction::NeutralEdit));
    assert!(!service::requires_step_up(StepUpAction::RestoreUser));
}

#[laravel::test]
async fn must_change_password_defaults_false_and_create_user_sets_it(_app: Application) -> laravel::Result<()> {
    let admin = make_admin().await?;
    assert!(!admin.must_change_password);

    let person = boxed(Person::factory().create()).await?;
    let unit = boxed(Unit::factory().create()).await?;
    let outcome = service::create_user(
        &admin,
        &context(),
        CreateUser {
            person_id: person.id,
            password: "initial-secret".to_string(),
            role_ids: vec![role_id("expert").await?],
            permission_ids: vec![permission_id("calendar").await?],
            unit_memberships: vec![UnitMembership {
                unit_id: unit.id,
                role: UnitMembershipRole::Responsible,
                is_primary: false,
            }],
        },
    )
    .await?;

    let created = outcome.value;
    assert!(outcome.changed);
    assert!(created.must_change_password);
    assert_eq!(user_role_names(&created).await?, ["expert"]);
    assert_eq!(boxed(created.primary_unit()).await?.map(|u| u.id), Some(unit.id));

    // Exactly one audit row, with ids and names only: no
    // password, no national code anywhere in it.
    let rows = audit_rows(AuditEvent::UserCreated).await?;
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].user_id, Some(admin.id));
    assert_eq!(rows[0].subject_type.as_deref(), Some("User"));
    assert_eq!(rows[0].subject_id, Some(created.id));
    assert_eq!(rows[0].ip_address.as_deref(), Some("127.0.0.1"));
    let serialized = format!("{:?} {:?}", rows[0].old_values, rows[0].new_values);
    assert!(!serialized.contains("initial-secret"));
    assert!(!serialized.contains(&person.n_code));

    // A second account for the same person is a conflict.
    let duplicate = service::create_user(
        &admin,
        &context(),
        CreateUser {
            person_id: person.id,
            password: "initial-secret".to_string(),
            role_ids: vec![role_id("user").await?],
            permission_ids: vec![],
            unit_memberships: vec![],
        },
    )
    .await;
    assert!(matches!(guard_error(duplicate), GuardError::Conflict { .. }));
    assert_eq!(audit_rows(AuditEvent::UserCreated).await?.len(), 1);

    Ok(())
}

// The long tests below are split into boxed phase helpers:
// one test-body future/frame for the whole scenario
// overflowed the CI test thread's stack in debug builds.

fn ceiling_role_sync_phase<'a>(manager: &'a User, target: &'a User) -> BoxFuture<'a, laravel::Result<()>> {
    Box::pin(async move {
        // Neutral delta on a higher user: syncing the current set
        // is a no-op, not a ceiling refusal, and writes no audit.
        let outcome =
            service::sync_user_roles(manager, &context(), target.id, vec![role_id("unit_manager").await?]).await?;
        assert!(!outcome.changed);
        assert_eq!(audit_rows(AuditEvent::UserRolesChanged).await?.len(), 0);

        // Removing the higher role (and adding only a role whose
        // permissions the manager holds) is allowed.
        let outcome = service::sync_user_roles(manager, &context(), target.id, vec![role_id("user").await?]).await?;
        assert!(outcome.changed);
        assert_eq!(user_role_names(target).await?, ["user"]);

        // Adding `expert` reaches `view_assigned_tickets`, which
        // the manager does not hold: refused, nothing changes.
        let refused = service::sync_user_roles(
            manager,
            &context(),
            target.id,
            vec![role_id("user").await?, role_id("expert").await?],
        )
        .await;
        assert!(matches!(guard_error(refused), GuardError::CeilingExceeded { .. }));
        assert_eq!(user_role_names(target).await?, ["user"]);

        Ok(())
    })
}

fn ceiling_direct_permissions_phase<'a>(manager: &'a User, target: &'a User) -> BoxFuture<'a, laravel::Result<()>> {
    Box::pin(async move {
        // Direct permissions: held addition passes, above-ceiling
        // addition is refused.
        service::sync_user_permissions(
            manager,
            &context(),
            target.id,
            vec![permission_id("create_ticket").await?],
        )
        .await?;
        let refused = service::sync_user_permissions(
            manager,
            &context(),
            target.id,
            vec![
                permission_id("create_ticket").await?,
                permission_id("manage_personnel").await?,
            ],
        )
        .await;
        assert!(matches!(guard_error(refused), GuardError::CeilingExceeded { .. }));

        Ok(())
    })
}

fn ceiling_role_permissions_phase<'a>(manager: &'a User) -> BoxFuture<'a, laravel::Result<()>> {
    Box::pin(async move {
        // Permissions inside a role: adding above the ceiling is
        // refused; removing from a higher role is allowed.
        let expert_permissions = role_permission_ids("expert").await?;
        let mut with_above = expert_permissions.clone();
        with_above.push(permission_id("manage_personnel").await?);
        let refused = service::update_role(
            manager,
            &context(),
            role_id("expert").await?,
            RoleInput {
                name: "expert".to_string(),
                label: Some("کارشناس واحد".to_string()),
                permission_ids: with_above,
            },
        )
        .await;
        assert!(matches!(guard_error(refused), GuardError::CeilingExceeded { .. }));
        let reduced = vec![permission_id("create_ticket").await?];
        let outcome = service::update_role(
            manager,
            &context(),
            role_id("expert").await?,
            RoleInput {
                name: "expert".to_string(),
                label: Some("کارشناس واحد".to_string()),
                permission_ids: reduced,
            },
        )
        .await?;
        assert!(outcome.changed);
        assert_eq!(
            role_permission_ids("expert").await?,
            vec![permission_id("create_ticket").await?]
        );

        Ok(())
    })
}

#[laravel::test]
async fn ceiling_delta_rejects_additions_above_and_allows_removing(_app: Application) -> laravel::Result<()> {
    let manager = make_manager().await?;
    let target = make_user().await?;
    grant_role(&target, "unit_manager").await?;

    ceiling_role_sync_phase(&manager, &target).await?;

    ceiling_direct_permissions_phase(&manager, &target).await?;

    ceiling_role_permissions_phase(&manager).await?;

    Ok(())
}

#[laravel::test]
async fn admin_reservation_blocks_every_non_admin_path(_app: Application) -> laravel::Result<()> {
    let manager = make_manager().await?;
    let admin = make_admin().await?;
    let target = make_user().await?;
    let admin_role = role_id("admin").await?;

    // Create a role named `admin`.
    let refused = service::create_role(
        &manager,
        &context(),
        RoleInput {
            name: "admin".to_string(),
            label: None,
            permission_ids: vec![],
        },
    )
    .await;
    assert_eq!(guard_error(refused), GuardError::AdminReserved);

    // Edit and delete the `admin` role.
    let refused = service::update_role(
        &manager,
        &context(),
        admin_role,
        RoleInput {
            name: "admin".to_string(),
            label: Some("برچسب تازه".to_string()),
            permission_ids: role_permission_ids("admin").await?,
        },
    )
    .await;
    assert_eq!(guard_error(refused), GuardError::AdminReserved);
    let refused = service::delete_role(&manager, &context(), admin_role).await;
    assert_eq!(guard_error(refused), GuardError::AdminReserved);

    // Assign the `admin` role.
    let refused = service::sync_user_roles(&manager, &context(), target.id, vec![admin_role]).await;
    assert_eq!(guard_error(refused), GuardError::AdminReserved);

    // Edit, reset, deactivate and restore an admin holder.
    let refused = service::update_user(&manager, &context(), admin.id, None).await;
    assert_eq!(guard_error(refused), GuardError::AdminReserved);
    let refused = service::reset_user_password(&manager, &context(), admin.id, "new-password-1").await;
    assert_eq!(guard_error(refused), GuardError::AdminReserved);
    let refused = service::deactivate_user(&manager, &context(), admin.id).await;
    assert_eq!(guard_error(refused), GuardError::AdminReserved);
    let refused = service::restore_user(&manager, &context(), admin.id).await;
    assert_eq!(guard_error(refused), GuardError::AdminReserved);

    Ok(())
}

#[laravel::test]
async fn reserved_names_are_undeletable_and_unrenamable_by_anyone(_app: Application) -> laravel::Result<()> {
    let admin = make_admin().await?;
    let admin_role = role_id("admin").await?;

    let refused = service::delete_role(&admin, &context(), admin_role).await;
    assert!(matches!(guard_error(refused), GuardError::ReservedName { .. }));

    let refused = service::update_role(
        &admin,
        &context(),
        admin_role,
        RoleInput {
            name: "super_admin".to_string(),
            label: Some("مدیر کل".to_string()),
            permission_ids: role_permission_ids("admin").await?,
        },
    )
    .await;
    assert!(matches!(guard_error(refused), GuardError::ReservedName { .. }));

    // Stripping a reserved permission from the `admin` role.
    let mut stripped = role_permission_ids("admin").await?;
    let manage_users = permission_id("manage_users").await?;
    stripped.retain(|id| *id != manage_users);
    let refused = service::update_role(
        &admin,
        &context(),
        admin_role,
        RoleInput {
            name: "admin".to_string(),
            label: Some("مدیر کل".to_string()),
            permission_ids: stripped,
        },
    )
    .await;
    assert!(matches!(guard_error(refused), GuardError::ReservedName { .. }));

    for reserved in ["manage_users", "manage_roles"] {
        let id = permission_id(reserved).await?;
        let refused = service::delete_permission(&admin, &context(), id).await;
        assert!(matches!(guard_error(refused), GuardError::ReservedName { .. }));
        let refused = service::update_permission(
            &admin,
            &context(),
            id,
            PermissionInput {
                name: format!("{reserved}_renamed"),
                label: None,
            },
        )
        .await;
        assert!(matches!(guard_error(refused), GuardError::ReservedName { .. }));
    }

    Ok(())
}

#[laravel::test]
async fn permission_crud_is_admin_only_except_label_edits(_app: Application) -> laravel::Result<()> {
    let manager = make_manager().await?;
    let admin = make_admin().await?;
    let holder = make_user().await?;
    grant_role(&holder, "user").await?;
    make_token(&holder).await?;
    let calendar = permission_id("calendar").await?;

    // Create/delete/rename by a non-admin manager: refused.
    let refused = service::create_permission(
        &manager,
        &context(),
        PermissionInput {
            name: "export_reports".to_string(),
            label: Some("خروجی گزارش".to_string()),
        },
    )
    .await;
    assert_eq!(guard_error(refused), GuardError::PermissionAdminOnly);
    let refused = service::delete_permission(&manager, &context(), calendar).await;
    assert_eq!(guard_error(refused), GuardError::PermissionAdminOnly);
    let refused = service::update_permission(
        &manager,
        &context(),
        calendar,
        PermissionInput {
            name: "calendar_v2".to_string(),
            label: Some("تقویم کارها".to_string()),
        },
    )
    .await;
    assert_eq!(guard_error(refused), GuardError::PermissionAdminOnly);

    // Label edit with `manage_roles` is allowed and neutral:
    // the holder's token survives.
    let outcome = service::update_permission(
        &manager,
        &context(),
        permission_id("create_ticket").await?,
        PermissionInput {
            name: "create_ticket".to_string(),
            label: Some("ثبت تیکت".to_string()),
        },
    )
    .await?;
    assert!(outcome.changed);
    assert_eq!(outcome.tokens_revoked, 0);
    assert_eq!(token_count(holder.id).await?, 1);

    // Admin create, rename (revokes holders) and delete
    // (revokes holders).
    let created = service::create_permission(
        &admin,
        &context(),
        PermissionInput {
            name: "export_reports".to_string(),
            label: Some("خروجی گزارش".to_string()),
        },
    )
    .await?
    .value;
    grant_permissions(&holder, &["export_reports"]).await?;
    let outcome = service::update_permission(
        &admin,
        &context(),
        created.id,
        PermissionInput {
            name: "export_reports_v2".to_string(),
            label: Some("خروجی گزارش".to_string()),
        },
    )
    .await?;
    assert_eq!(outcome.tokens_revoked, 1);
    assert_eq!(token_count(holder.id).await?, 0);

    make_token(&holder).await?;
    let outcome = service::delete_permission(&admin, &context(), created.id).await?;
    assert_eq!(outcome.tokens_revoked, 1);
    assert_eq!(token_count(holder.id).await?, 0);
    assert_eq!(audit_rows(AuditEvent::PermissionCreated).await?.len(), 1);
    assert_eq!(audit_rows(AuditEvent::PermissionDeleted).await?.len(), 1);

    Ok(())
}

#[laravel::test]
async fn self_edit_of_own_access_is_refused_even_for_admin(_app: Application) -> laravel::Result<()> {
    let admin = make_admin().await?;
    let _other_admin = make_admin().await?;
    let unit = boxed(Unit::factory().create()).await?;

    let refused = service::sync_user_roles(
        &admin,
        &context(),
        admin.id,
        vec![role_id("admin").await?, role_id("expert").await?],
    )
    .await;
    assert_eq!(guard_error(refused), GuardError::SelfEdit);

    let refused =
        service::sync_user_permissions(&admin, &context(), admin.id, vec![permission_id("calendar").await?]).await;
    assert_eq!(guard_error(refused), GuardError::SelfEdit);

    let refused = service::sync_user_units(
        &admin,
        &context(),
        admin.id,
        vec![UnitMembership {
            unit_id: unit.id,
            role: UnitMembershipRole::Staff,
            is_primary: true,
        }],
    )
    .await;
    assert_eq!(guard_error(refused), GuardError::SelfEdit);

    let refused = service::deactivate_user(&admin, &context(), admin.id).await;
    assert_eq!(guard_error(refused), GuardError::SelfEdit);

    Ok(())
}

#[laravel::test]
async fn concurrent_deactivation_leaves_one_active_admin(_app: Application) -> laravel::Result<()> {
    // Exactly two active admins, each deactivating the other:
    // the row locks serialize them, one wins, and the loser is
    // refused instead of leaving zero active admins. (A purely
    // sequential last-admin refusal is unreachable by design:
    // a distinct admin actor plus an admin target already means
    // two active admins.)
    let first = make_admin().await?;
    let second = make_admin().await?;

    let ctx = context();
    let (one, two) = tokio::join!(
        service::deactivate_user(&first, &ctx, second.id),
        service::deactivate_user(&second, &ctx, first.id),
    );
    let mut wins = 0;
    let mut refusals = 0;
    for result in [one, two] {
        match result {
            Ok(_) => wins += 1,
            Err(error) => {
                let guard = error.downcast_ref::<GuardError>().expect("typed guard refusal");
                assert!(
                    matches!(guard, GuardError::LastAdmin | GuardError::ActorInactive),
                    "unexpected refusal: {guard:?}"
                );
                refusals += 1;
            }
        }
    }
    assert_eq!(wins, 1);
    assert_eq!(refusals, 1);

    let active_admins: Vec<i64> = boxed(
        db::table("users")
            .filter(col("id").is_in([first.id, second.id]) & col("deleted_at").is_null())
            .pluck("id"),
    )
    .await?;
    assert_eq!(active_admins.len(), 1);
    assert_eq!(audit_rows(AuditEvent::UserDeactivated).await?.len(), 1);

    Ok(())
}

fn neutral_edits_phase<'a>(
    admin: &'a User,
    target: &'a User,
    expert: i64,
    expert_permissions: &'a [i64],
) -> BoxFuture<'a, laravel::Result<()>> {
    Box::pin(async move {
        // Neutral: role label edit and non-reserved role rename.
        let outcome = service::update_role(
            admin,
            &context(),
            expert,
            RoleInput {
                name: "expert".to_string(),
                label: Some("کارشناس".to_string()),
                permission_ids: expert_permissions.to_vec(),
            },
        )
        .await?;
        assert_eq!(outcome.tokens_revoked, 0);
        let outcome = service::update_role(
            admin,
            &context(),
            expert,
            RoleInput {
                name: "unit_expert".to_string(),
                label: Some("کارشناس".to_string()),
                permission_ids: expert_permissions.to_vec(),
            },
        )
        .await?;
        assert_eq!(outcome.tokens_revoked, 0);
        assert_eq!(token_count(target.id).await?, 1);

        Ok(())
    })
}

fn effective_edits_phase<'a>(
    admin: &'a User,
    target: &'a User,
    expert: i64,
    expert_permissions: &'a [i64],
) -> BoxFuture<'a, laravel::Result<()>> {
    Box::pin(async move {
        // Effective: changing the held role's permissions revokes
        // every holder.
        let mut widened = expert_permissions.to_vec();
        widened.push(permission_id("calendar").await?);
        let outcome = service::update_role(
            admin,
            &context(),
            expert,
            RoleInput {
                name: "unit_expert".to_string(),
                label: Some("کارشناس".to_string()),
                permission_ids: widened,
            },
        )
        .await?;
        assert_eq!(outcome.tokens_revoked, 1);
        assert_eq!(token_count(target.id).await?, 0);

        // Effective: the user's own role sync.
        make_token(target).await?;
        let outcome = service::sync_user_roles(admin, &context(), target.id, vec![role_id("user").await?]).await?;
        assert_eq!(outcome.tokens_revoked, 1);
        assert_eq!(token_count(target.id).await?, 0);

        // Effective: deleting a held role.
        make_token(target).await?;
        let outcome = service::delete_role(admin, &context(), role_id("user").await?).await?;
        assert_eq!(outcome.tokens_revoked, 1);
        assert_eq!(token_count(target.id).await?, 0);
        assert_eq!(audit_rows(AuditEvent::RoleDeleted).await?.len(), 1);

        Ok(())
    })
}

#[laravel::test]
async fn effective_changes_revoke_tokens_and_neutral_edits_do_not(_app: Application) -> laravel::Result<()> {
    let admin = make_admin().await?;
    let target = make_user().await?;
    grant_role(&target, "expert").await?;
    make_token(&target).await?;

    let expert = role_id("expert").await?;
    let expert_permissions = role_permission_ids("expert").await?;

    neutral_edits_phase(&admin, &target, expert, &expert_permissions).await?;

    effective_edits_phase(&admin, &target, expert, &expert_permissions).await?;

    Ok(())
}

#[laravel::test]
async fn password_reset_deactivate_and_restore_lifecycle(_app: Application) -> laravel::Result<()> {
    let manager = make_manager().await?;
    let target = make_user().await?;
    grant_role(&target, "user").await?;
    make_token(&target).await?;

    // Short passwords are refused by the service itself.
    let refused = service::reset_user_password(&manager, &context(), target.id, "short").await;
    assert!(matches!(guard_error(refused), GuardError::Validation { .. }));
    assert_eq!(token_count(target.id).await?, 1);

    let outcome = service::reset_user_password(&manager, &context(), target.id, "reset-secret-1").await?;
    assert_eq!(outcome.tokens_revoked, 1);
    assert!(outcome.value.must_change_password);
    assert_eq!(token_count(target.id).await?, 0);
    let rows = audit_rows(AuditEvent::UserPasswordReset).await?;
    assert_eq!(rows.len(), 1);
    let serialized = format!("{:?} {:?}", rows[0].old_values, rows[0].new_values);
    assert!(!serialized.contains("reset-secret-1"));
    assert!(!serialized.contains(&target.n_code));

    // Deactivation revokes; restore never revives — even a
    // stray token row inserted while deactivated is deleted.
    make_token(&target).await?;
    let outcome = service::deactivate_user(&manager, &context(), target.id).await?;
    assert_eq!(outcome.tokens_revoked, 1);
    assert!(outcome.value.deleted_at.is_some());
    let refused = service::deactivate_user(&manager, &context(), target.id).await;
    assert!(matches!(guard_error(refused), GuardError::Conflict { .. }));

    make_token(&target).await?;
    assert_eq!(token_count(target.id).await?, 1);
    let outcome = service::restore_user(&manager, &context(), target.id).await?;
    assert!(outcome.value.deleted_at.is_none());
    assert_eq!(token_count(target.id).await?, 0);
    assert_eq!(audit_rows(AuditEvent::UserDeactivated).await?.len(), 1);
    assert_eq!(audit_rows(AuditEvent::UserRestored).await?.len(), 1);

    Ok(())
}

#[laravel::test]
async fn unit_membership_sync_resolves_primary_and_revokes(_app: Application) -> laravel::Result<()> {
    let manager = make_manager().await?;
    let target = make_user().await?;
    let first = boxed(Unit::factory().create()).await?;
    let second = boxed(Unit::factory().create()).await?;
    make_token(&target).await?;

    // No explicit primary: the first membership becomes it.
    let outcome = service::sync_user_units(
        &manager,
        &context(),
        target.id,
        vec![
            UnitMembership {
                unit_id: first.id,
                role: UnitMembershipRole::Staff,
                is_primary: false,
            },
            UnitMembership {
                unit_id: second.id,
                role: UnitMembershipRole::Responsible,
                is_primary: false,
            },
        ],
    )
    .await?;
    assert!(outcome.changed);
    assert_eq!(outcome.tokens_revoked, 1);
    assert_eq!(boxed(target.primary_unit()).await?.map(|u| u.id), Some(first.id));

    // Same set again: no-op, no second audit row, no revoke.
    make_token(&target).await?;
    let outcome = service::sync_user_units(
        &manager,
        &context(),
        target.id,
        vec![
            UnitMembership {
                unit_id: first.id,
                role: UnitMembershipRole::Staff,
                is_primary: true,
            },
            UnitMembership {
                unit_id: second.id,
                role: UnitMembershipRole::Responsible,
                is_primary: false,
            },
        ],
    )
    .await?;
    assert!(!outcome.changed);
    assert_eq!(token_count(target.id).await?, 1);
    assert_eq!(audit_rows(AuditEvent::UserUnitsChanged).await?.len(), 1);

    // Moving the primary is an effective scope change.
    let outcome = service::sync_user_units(
        &manager,
        &context(),
        target.id,
        vec![
            UnitMembership {
                unit_id: first.id,
                role: UnitMembershipRole::Staff,
                is_primary: false,
            },
            UnitMembership {
                unit_id: second.id,
                role: UnitMembershipRole::Responsible,
                is_primary: true,
            },
        ],
    )
    .await?;
    assert!(outcome.changed);
    assert_eq!(outcome.tokens_revoked, 1);
    assert_eq!(boxed(target.primary_unit()).await?.map(|u| u.id), Some(second.id));

    // Two primaries and unknown units are refused.
    let refused = service::sync_user_units(
        &manager,
        &context(),
        target.id,
        vec![
            UnitMembership {
                unit_id: first.id,
                role: UnitMembershipRole::Staff,
                is_primary: true,
            },
            UnitMembership {
                unit_id: second.id,
                role: UnitMembershipRole::Staff,
                is_primary: true,
            },
        ],
    )
    .await;
    assert!(matches!(guard_error(refused), GuardError::Validation { .. }));
    let refused = service::sync_user_units(
        &manager,
        &context(),
        target.id,
        vec![UnitMembership {
            unit_id: 999_999,
            role: UnitMembershipRole::Staff,
            is_primary: true,
        }],
    )
    .await;
    assert_eq!(guard_error(refused), GuardError::UnitNotFound);

    Ok(())
}

fn audit_rows_phase<'a>(admin: &'a User, target: &'a User) -> BoxFuture<'a, laravel::Result<()>> {
    Box::pin(async move {
        service::sync_user_roles(admin, &context(), target.id, vec![role_id("user").await?]).await?;
        service::sync_user_permissions(admin, &context(), target.id, vec![permission_id("calendar").await?]).await?;
        service::update_user(
            admin,
            &context(),
            target.id,
            Some(serde_json::json!({ "theme": "dark" })),
        )
        .await?;

        for event in [
            AuditEvent::UserRolesChanged,
            AuditEvent::UserPermissionsChanged,
            AuditEvent::UserUpdated,
        ] {
            let rows = audit_rows(event).await?;
            assert_eq!(rows.len(), 1, "exactly one row for {}", event.as_str());
            assert_eq!(rows[0].user_id, Some(admin.id));
            assert_eq!(rows[0].subject_id, Some(target.id));
            assert_eq!(rows[0].user_agent.as_deref(), Some("service-test"));
        }
        // The settings content itself is never audited.
        let rows = audit_rows(AuditEvent::UserUpdated).await?;
        let serialized = format!("{:?} {:?}", rows[0].old_values, rows[0].new_values);
        assert!(!serialized.contains("dark"));

        Ok(())
    })
}

fn audit_refusal_and_rollback_phase<'a>(admin: &'a User, target: &'a User) -> BoxFuture<'a, laravel::Result<()>> {
    Box::pin(async move {
        // A refused mutation writes nothing.
        let manager = make_manager().await?;
        let refused =
            service::sync_user_roles(&manager, &context(), target.id, vec![role_id("unit_manager").await?]).await;
        assert!(refused.is_err());
        assert_eq!(audit_rows(AuditEvent::UserRolesChanged).await?.len(), 1);
        assert_eq!(user_role_names(target).await?, ["user"]);

        // Rollback: a mutation inside an outer transaction that
        // then fails leaves neither the change nor an orphan audit
        // row — mutation, revocation and audit share one
        // transaction.
        make_token(target).await?;
        let expert = role_id("expert").await?;
        let rolled_back: laravel::Result<()> = boxed(db::transaction(async |_| {
            service::sync_user_roles(admin, &context(), target.id, vec![expert]).await?;
            Err(laravel::Error::msg("forced rollback"))
        }))
        .await;
        assert!(rolled_back.is_err());
        assert_eq!(user_role_names(target).await?, ["user"]);
        assert_eq!(token_count(target.id).await?, 1);
        assert_eq!(audit_rows(AuditEvent::UserRolesChanged).await?.len(), 1);

        Ok(())
    })
}

#[laravel::test]
async fn audit_is_one_row_per_mutation_and_rolls_back_with_it(_app: Application) -> laravel::Result<()> {
    let admin = make_admin().await?;
    let target = make_user().await?;

    audit_rows_phase(&admin, &target).await?;

    audit_refusal_and_rollback_phase(&admin, &target).await?;

    Ok(())
}

fn actor_gates_phase<'a>(plain: &'a User, target: &'a User) -> BoxFuture<'a, laravel::Result<()>> {
    Box::pin(async move {
        // No panel permissions at all.
        let refused = service::sync_user_roles(plain, &context(), target.id, vec![role_id("user").await?]).await;
        assert!(matches!(guard_error(refused), GuardError::MissingPermission { .. }));
        let refused = service::deactivate_user(plain, &context(), target.id).await;
        assert!(matches!(guard_error(refused), GuardError::MissingPermission { .. }));

        // `manage_users` without `manage_roles`: lifecycle yes,
        // privilege assignment no (the dual gate).
        let half_manager = make_user().await?;
        grant_permissions(&half_manager, &["manage_users"]).await?;
        let refused =
            service::sync_user_roles(&half_manager, &context(), target.id, vec![role_id("user").await?]).await;
        assert!(matches!(
            guard_error(refused),
            GuardError::MissingPermission {
                permission: "manage_roles"
            }
        ));
        let outcome = service::deactivate_user(&half_manager, &context(), target.id).await?;
        assert!(outcome.changed);

        Ok(())
    })
}

fn actor_ceiling_and_unknown_phase<'a>(target: &'a User) -> BoxFuture<'a, laravel::Result<()>> {
    Box::pin(async move {
        // Role creation above the ceiling is refused even with
        // `manage_roles`; within the ceiling it succeeds.
        let manager = make_manager().await?;
        let refused = service::create_role(
            &manager,
            &context(),
            RoleInput {
                name: "report_viewer".to_string(),
                label: None,
                permission_ids: vec![permission_id("view_all_tickets").await?],
            },
        )
        .await;
        assert!(matches!(guard_error(refused), GuardError::CeilingExceeded { .. }));
        let created = service::create_role(
            &manager,
            &context(),
            RoleInput {
                name: "ticket_creator".to_string(),
                label: Some("ثبت‌کننده تیکت".to_string()),
                permission_ids: vec![permission_id("create_ticket").await?],
            },
        )
        .await?;
        assert!(created.changed);
        assert_eq!(audit_rows(AuditEvent::RoleCreated).await?.len(), 1);

        // Unknown references keep their typed not-found refusals.
        let refused = service::sync_user_roles(&manager, &context(), target.id, vec![999_999]).await;
        assert_eq!(guard_error(refused), GuardError::RoleNotFound);
        let refused = service::sync_user_permissions(&manager, &context(), target.id, vec![999_999]).await;
        assert_eq!(guard_error(refused), GuardError::PermissionNotFound);

        Ok(())
    })
}

#[laravel::test]
async fn actor_permission_gates_are_enforced_by_the_service(_app: Application) -> laravel::Result<()> {
    let plain = make_user().await?;
    let target = make_user().await?;

    actor_gates_phase(&plain, &target).await?;

    actor_ceiling_and_unknown_phase(&target).await?;

    Ok(())
}

// Upstream-sync task 4 of 6 (h-dashboard #2318): permission
// names are reserved as role names, and symmetrically role
// names as permission names, in the shared service — so the
// web panel and the roles API are both covered.

fn cross_reserved_role_create_phase<'a>(manager: &'a User) -> BoxFuture<'a, laravel::Result<()>> {
    Box::pin(async move {
        // A role named like an existing permission is refused,
        // for a plain permission and for a `manage_*` one, and
        // the refusal names the conflicting permission.
        for permission_name in ["organization", "manage_personnel"] {
            let refused = service::create_role(
                manager,
                &context(),
                RoleInput {
                    name: permission_name.to_string(),
                    label: None,
                    permission_ids: vec![],
                },
            )
            .await;
            assert_eq!(
                guard_error(refused),
                GuardError::CrossReservedName {
                    name: permission_name.to_string(),
                    is_permission_name: true,
                },
                "role named {permission_name} refused"
            );
        }
        assert_eq!(audit_rows(AuditEvent::RoleCreated).await?.len(), 0);

        // Case and surrounding-whitespace variants are the same
        // name (the handlers' machine-name rule rejects some of
        // these earlier; the service is the shared backstop).
        for variant in ["Organization", "  organization  ", "MANAGE_PERSONNEL"] {
            let refused = service::create_role(
                manager,
                &context(),
                RoleInput {
                    name: variant.to_string(),
                    label: None,
                    permission_ids: vec![],
                },
            )
            .await;
            assert!(
                matches!(guard_error(refused), GuardError::CrossReservedName { .. }),
                "variant {variant:?} refused"
            );
        }

        // The previously reserved names stay reserved: `admin`
        // for a non-admin, and `manage_users`/`manage_roles` as
        // role names (now via the permission reservation).
        let refused = service::create_role(
            manager,
            &context(),
            RoleInput {
                name: "admin".to_string(),
                label: None,
                permission_ids: vec![],
            },
        )
        .await;
        assert_eq!(guard_error(refused), GuardError::AdminReserved);
        for reserved in ["manage_users", "manage_roles"] {
            let refused = service::create_role(
                manager,
                &context(),
                RoleInput {
                    name: reserved.to_string(),
                    label: None,
                    permission_ids: vec![],
                },
            )
            .await;
            assert_eq!(
                guard_error(refused),
                GuardError::CrossReservedName {
                    name: reserved.to_string(),
                    is_permission_name: true,
                }
            );
        }

        // Merely similar is allowed, and the happy path is
        // unchanged.
        let created = service::create_role(
            manager,
            &context(),
            RoleInput {
                name: "organization_team".to_string(),
                label: Some("تیم ساختار".to_string()),
                permission_ids: vec![],
            },
        )
        .await?;
        assert!(created.changed);
        assert_eq!(audit_rows(AuditEvent::RoleCreated).await?.len(), 1);

        Ok(())
    })
}

fn cross_reserved_role_rename_phase<'a>(manager: &'a User) -> BoxFuture<'a, laravel::Result<()>> {
    Box::pin(async move {
        let team = role_id("organization_team").await?;

        // Renaming into a permission name (exact or case
        // variant) is refused and changes nothing.
        for variant in ["organization", "Organization", " manage_personnel "] {
            let refused = service::update_role(
                manager,
                &context(),
                team,
                RoleInput {
                    name: variant.to_string(),
                    label: Some("تیم ساختار".to_string()),
                    permission_ids: vec![],
                },
            )
            .await;
            assert!(
                matches!(guard_error(refused), GuardError::CrossReservedName { .. }),
                "rename to {variant:?} refused"
            );
        }
        assert_eq!(role_id("organization_team").await?, team);

        // A similar-not-equal rename and a neutral relabel
        // keeping the name both still work.
        let outcome = service::update_role(
            manager,
            &context(),
            team,
            RoleInput {
                name: "organization_unit".to_string(),
                label: Some("واحد ساختار".to_string()),
                permission_ids: vec![],
            },
        )
        .await?;
        assert!(outcome.changed);
        let outcome = service::update_role(
            manager,
            &context(),
            team,
            RoleInput {
                name: "organization_unit".to_string(),
                label: Some("واحد ساختار سازمانی".to_string()),
                permission_ids: vec![],
            },
        )
        .await?;
        assert!(outcome.changed);

        Ok(())
    })
}

fn cross_reserved_permission_phase<'a>(admin: &'a User) -> BoxFuture<'a, laravel::Result<()>> {
    Box::pin(async move {
        // Reverse direction: a permission named like an
        // existing role is refused on create (incl. `admin`
        // and a case variant) ...
        for role_name in ["expert", "admin", "Expert"] {
            let refused = service::create_permission(
                admin,
                &context(),
                PermissionInput {
                    name: role_name.to_string(),
                    label: None,
                },
            )
            .await;
            assert!(
                matches!(
                    guard_error(refused),
                    GuardError::CrossReservedName {
                        is_permission_name: false,
                        ..
                    }
                ),
                "permission named {role_name} refused"
            );
        }
        assert_eq!(audit_rows(AuditEvent::PermissionCreated).await?.len(), 0);

        // ... a similar-not-equal permission is allowed ...
        let created = service::create_permission(
            admin,
            &context(),
            PermissionInput {
                name: "expert_reports".to_string(),
                label: Some("گزارش کارشناس".to_string()),
            },
        )
        .await?;
        assert!(created.changed);

        // ... renaming it into a role name is refused and
        // changes nothing, while a label edit keeping the name
        // still works.
        let refused = service::update_permission(
            admin,
            &context(),
            created.value.id,
            PermissionInput {
                name: "unit_manager".to_string(),
                label: Some("گزارش کارشناس".to_string()),
            },
        )
        .await;
        assert_eq!(
            guard_error(refused),
            GuardError::CrossReservedName {
                name: "unit_manager".to_string(),
                is_permission_name: false,
            }
        );
        let outcome = service::update_permission(
            admin,
            &context(),
            created.value.id,
            PermissionInput {
                name: "expert_reports".to_string(),
                label: Some("گزارش‌های کارشناس".to_string()),
            },
        )
        .await?;
        assert!(outcome.changed);

        Ok(())
    })
}

#[laravel::test]
async fn permission_names_are_reserved_as_role_names_and_vice_versa(_app: Application) -> laravel::Result<()> {
    let manager = make_manager().await?;
    let admin = make_admin().await?;

    cross_reserved_role_create_phase(&manager).await?;
    cross_reserved_role_rename_phase(&manager).await?;
    cross_reserved_permission_phase(&admin).await?;

    Ok(())
}
