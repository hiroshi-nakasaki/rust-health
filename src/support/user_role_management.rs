//! The shared user/role management service (user/role management
//! task 3 of 12) — the one mutation path the web panel (tasks 10
//! and 11) and the `/api/v1` handlers (tasks 5–8) both call, so
//! the guards cannot diverge between surfaces. No handler, route
//! or UI lives here; this module is the RoleGuard port plus the
//! audit and token-revocation wiring every mutation needs. Task 9
//! of 12 adds the self-service password change
//! ([`change_own_password`]) — the one mutation whose actor and
//! target are the same user, clearing `must_change_password`.
//!
//! Guards, all enforced inside the mutation's transaction on
//! `FOR UPDATE` locked rows, never from a stale handler snapshot:
//!
//! - **Delegation ceiling (delta).** A non-admin may only *add*
//!   privilege they currently hold: a direct permission or a
//!   permission inside a role must be in the actor's effective
//!   permission set, and an added role must be one the actor
//!   holds or whose permissions the actor all holds. The check is
//!   on the delta against the current state, so a neutral or
//!   privilege-removing edit of a user/role above the actor's
//!   ceiling stays possible; any addition above the ceiling is
//!   refused. Admins are exempt from the ceiling.
//! - **Admin reservation.** A non-admin cannot create a role named
//!   `admin`, edit/delete/assign the `admin` role, or edit,
//!   deactivate, restore or reset the password of a user holding
//!   it.
//! - **Reserved names.** The `admin` role and the `manage_users` /
//!   `manage_roles` permissions are undeletable and unrenamable by
//!   anyone, admins included — deleting either permission would
//!   lock the panel. The `admin` role must also keep both
//!   permissions. Permission create/delete/rename is admin-role
//!   only (a new permission is a new privilege definition); a
//!   Persian label edit needs only `manage_roles`. Since
//!   upstream-sync task 4 of 6 (h-dashboard #2318) the two name
//!   spaces are also reserved against each other: a role may not
//!   be created or renamed to an existing permission's name, and
//!   symmetrically a permission may not be created or renamed to
//!   an existing role's name (trimmed, case-insensitive, judged
//!   against the live table inside the mutation transaction
//!   under a shared advisory lock, so a concurrent role-create
//!   and permission-create cannot both slip through). A neutral
//!   edit that keeps a legacy colliding name is grandfathered;
//!   only creating or renaming *into* a collision is refused.
//! - **No self-edit of own access.** Nobody — admin included —
//!   changes their own roles, direct permissions or unit
//!   memberships, or deactivates themselves; nor the permission
//!   set of a role they hold, nor deletes a role they hold
//!   (task 11 of 12: an effective change through a held role is
//!   still editing one's own access, while a neutral rename or
//!   relabel of a held role is not). Access changes are always
//!   made by someone else.
//! - **Last active admin survives.** The last active holder of
//!   the `admin` role is not deactivated and does not lose the
//!   role. The check runs in the transaction after locking the
//!   `admin` role row, its assignment rows and the holder user
//!   rows, so two concurrent removals serialize on those locks
//!   and the loser re-reads the committed state.
//!
//! Every mutation writes exactly one `activity_logs` row in the
//! same transaction, through the single Audit writer
//! (`support::audit_writer`, Records + Audit task 5 of 12 —
//! this module inserts into `activity_logs` nowhere else), so
//! each row carries the normalized actor/outcome/authority/
//! changes, the request id from the task-4 context and the
//! real write-time visibility snapshot instead of the old
//! database-default `hidden`. Append-only: this module exposes
//! no update or delete for the trail, and no log reading —
//! that is task 11. Old/new values carry only ids, role/
//! permission names and boolean flags — never a password,
//! never a full national code, never settings or label
//! content. A no-op sync (desired state already current) is
//! not a mutation: it writes no audit row and revokes
//! nothing, and reports `changed: false`.
//!
//! Effective access changes call
//! [`api_tokens::revoke_all_for_access_change`] for every
//! affected user inside the same transaction: a user's role,
//! direct-permission or unit-membership change, a permission
//! change on a held role, deletion of a held role/permission, a
//! permission rename, a password reset and a deactivation.
//! Neutral edits — a role/permission label, a non-reserved role
//! rename, user settings — revoke nothing. Restore never revives
//! tokens: deactivation already deleted them, and restore
//! deletes any stray rows instead of resurrecting them.
//!
//! Refusals are typed [`GuardError`]s carried inside
//! `laravel::Error` (the transaction API only returns that type),
//! each with the ADR-2 code handlers map it to — guard refusals
//! are 403 `AUTH_FORBIDDEN` unless the variant says otherwise.
//! Organizational scope is *not* checked here: handlers resolve
//! scope first (out-of-scope target is the identical 404), then
//! call this service. Step-up is likewise the handler's job;
//! [`requires_step_up`] is the shared decision it consults before
//! calling a mutation.
//!
//! Every mutation and every internal helper returns a boxed
//! future ([`BoxFuture`]), every leaf future (a query, a
//! registrar call, a model write) is boxed before it is
//! awaited, each mutation's transaction future is
//! `Box::pin`ned, and each mutation body runs as two boxed
//! phases inside its transaction — guards first, then writes
//! — so no single poll frame carries a whole mutation: these
//! futures and their debug-build poll frames are large, and a
//! caller that itself runs inside a transaction (or a handler
//! future) must not carry one on its stack — unboxed, the
//! nested-transaction rollback test overflowed the CI test
//! thread's stack. The public functions keep their names and
//! arguments and are awaited exactly like `async fn`s; only
//! the return type is the boxed future instead of an opaque
//! one.

use std::collections::BTreeSet;
use std::fmt;
use std::future::Future;
use std::pin::Pin;

use laravel::db::{self, col, values};
use laravel::model::create;
use serde_json::{Value, json};
use spatie_permission::{Permission, PermissionRegistrar, Role};

use crate::models::{Person, User};
use crate::support::api_error::ApiErrorCode;
use crate::support::api_tokens;
use crate::support::audit_writer::{AuditAction, AuditActor, AuditOutcome, AuditSubject, AuthorityContext};
use crate::support::authorization::{GUARD, USER_MORPH};

/// The boxed future every mutation and helper in this module
/// returns, so no caller carries a mutation future — or the
/// helper futures nested inside it — on its own stack. See the
/// module docs.
pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// Box a leaf future (a query, a registrar call, a model
/// write) before awaiting it, for the same reason: the
/// containing mutation/helper future then holds a pointer at
/// that await point instead of the leaf future itself.
fn boxed<F: IntoFuture>(future: F) -> Pin<Box<F::IntoFuture>> {
    Box::pin(future.into_future())
}

/// The reserved role name. Non-admins may not create, edit,
/// delete or assign it; nobody may delete or rename it.
pub const ADMIN_ROLE: &str = "admin";
/// Reserved permissions: undeletable and unrenamable by anyone.
pub const RESERVED_PERMISSIONS: [&str; 2] = ["manage_users", "manage_roles"];

/// Request metadata recorded on the audit row. Handlers fill it
/// from the request; the service never invents it.
#[derive(Debug, Clone, Default)]
pub struct AuditContext {
    pub ip_address: Option<String>,
    pub user_agent: Option<String>,
}

/// One audit event of this section. The string form is the
/// `activity_logs.type` value.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AuditEvent {
    UserCreated,
    UserUpdated,
    UserPasswordReset,
    UserDeactivated,
    UserRestored,
    UserRolesChanged,
    UserPermissionsChanged,
    UserUnitsChanged,
    RoleCreated,
    RoleUpdated,
    RoleDeleted,
    RoleAssignmentCreated,
    RoleAssignmentEnded,
    PermissionGrantCreated,
    PermissionGrantEnded,
    PermissionCreated,
    PermissionUpdated,
    PermissionDeleted,
    /// The self-service password change (task 9 of 12). The
    /// string form deliberately reuses the web flow's existing
    /// `password_change` activity type (the `PasswordChanged`
    /// listener), so both surfaces share one audit type instead
    /// of splitting the trail by surface; the payload here
    /// additionally carries the `must_change_password`
    /// transition as booleans.
    PasswordChanged,
}

impl AuditEvent {
    pub const fn as_str(self) -> &'static str {
        self.action().as_str()
    }

    /// The typed registry action this event writes through
    /// the single Audit writer (task 5). The stored `type`
    /// string and the Persian `description` both come from
    /// the registry, exactly as before.
    const fn action(self) -> AuditAction {
        match self {
            Self::UserCreated => AuditAction::UserCreated,
            Self::UserUpdated => AuditAction::UserUpdated,
            Self::UserPasswordReset => AuditAction::UserPasswordReset,
            Self::UserDeactivated => AuditAction::UserDeactivated,
            Self::UserRestored => AuditAction::UserRestored,
            Self::UserRolesChanged => AuditAction::UserRolesChanged,
            Self::UserPermissionsChanged => AuditAction::UserPermissionsChanged,
            Self::UserUnitsChanged => AuditAction::UserUnitsChanged,
            Self::RoleCreated => AuditAction::RoleCreated,
            Self::RoleUpdated => AuditAction::RoleUpdated,
            Self::RoleDeleted => AuditAction::RoleDeleted,
            Self::RoleAssignmentCreated => AuditAction::UserRoleAssignmentCreated,
            Self::RoleAssignmentEnded => AuditAction::UserRoleAssignmentEnded,
            Self::PermissionGrantCreated => AuditAction::UserPermissionGrantCreated,
            Self::PermissionGrantEnded => AuditAction::UserPermissionGrantEnded,
            Self::PermissionCreated => AuditAction::PermissionCreated,
            Self::PermissionUpdated => AuditAction::PermissionUpdated,
            Self::PermissionDeleted => AuditAction::PermissionDeleted,
            Self::PasswordChanged => AuditAction::PasswordChange,
        }
    }

    /// The authority recorded on the row: the permission that
    /// gates the mutation's domain (`manage_users` for
    /// `user.*`, `manage_roles` for `role.*`/`permission.*`).
    /// Dual-gate mutations (create, full-sync edit,
    /// assignment/grant) record the `user.*` half; the other
    /// half is the same on every such row and the outcome plus
    /// action already name the operation. The self-service
    /// password change has no panel permission — its authority
    /// is the identity system rule, like the web listener's
    /// row for the same action.
    fn authority(self) -> AuthorityContext {
        match self {
            Self::PasswordChanged => AuthorityContext::system("identity.self_service"),
            Self::RoleCreated
            | Self::RoleUpdated
            | Self::RoleDeleted
            | Self::PermissionCreated
            | Self::PermissionUpdated
            | Self::PermissionDeleted => {
                AuthorityContext::permission("manage_roles").expect("static permission name is valid")
            }
            _ => AuthorityContext::permission("manage_users").expect("static permission name is valid"),
        }
    }
}

/// A typed refusal from this service. Carried inside
/// `laravel::Error` so it can cross `db::transaction`; handlers
/// recover it with `error.downcast_ref::<GuardError>()` and map
/// [`GuardError::api_code`] onto the ADR-2 envelope (web renders
/// the Persian message with the same status).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GuardError {
    /// The actor lacks a permission this mutation needs, or the
    /// actor account itself is deactivated.
    MissingPermission {
        permission: &'static str,
    },
    /// The actor account is deactivated (or gone): a stale
    /// session/token identity must not mutate access.
    ActorInactive,
    /// An added privilege is above the actor's ceiling. Carries
    /// the role/permission name, never a national code.
    CeilingExceeded {
        privilege: String,
    },
    /// A non-admin touched the `admin` role or an admin holder.
    AdminReserved,
    /// Delete/rename of the `admin` role or a reserved
    /// permission, or stripping a reserved permission from the
    /// `admin` role.
    ReservedName {
        name: String,
    },
    /// Creating or renaming into the other name space
    /// (upstream-sync task 4 of 6, h-dashboard #2318): a role
    /// named like an existing permission, or a permission named
    /// like an existing role. `name` is the conflicting existing
    /// name as stored; `is_permission_name` says which space it
    /// belongs to. A validation refusal (422), not a guard 403:
    /// the name itself is not acceptable input.
    CrossReservedName {
        name: String,
        is_permission_name: bool,
    },
    /// Permission create/delete/rename by a non-admin.
    PermissionAdminOnly,
    /// Editing one's own access (roles, direct permissions,
    /// unit memberships, deactivation).
    SelfEdit,
    /// The mutation would leave no active admin.
    LastAdmin,
    UserNotFound,
    PersonNotFound,
    RoleNotFound,
    PermissionNotFound,
    UnitNotFound,
    /// Duplicate active role assignment, or ending an ended
    /// one (access-control v1.0 section 10).
    RoleAssignmentConflict,
    /// State conflict: duplicate name, person already has an
    /// account, deactivate of an already deactivated user.
    /// (Restoring an already active user is a no-op success,
    /// per the contract, not a conflict.)
    Conflict {
        message: &'static str,
    },
    /// Input the handler validation should have caught; the
    /// service re-checks so no caller can bypass it.
    Validation {
        message: &'static str,
    },
    /// The caller's current password did not match the locked
    /// fresh row (self-service change, task 9 of 12; identity
    /// v0.8 section 13).
    CurrentPasswordInvalid,
    /// The new password does not meet the current policy —
    /// 8–1024 characters and different from the current one,
    /// the web form's rule (task 9 of 12; identity v0.8
    /// section 13).
    PasswordPolicyFailed,
}

impl GuardError {
    /// The ADR-2 code for this refusal. Guard refusals are 403
    /// `AUTH_FORBIDDEN`; a missing referenced role/permission
    /// keeps its contract code, a missing user/person/unit is
    /// the identical `RESOURCE_NOT_FOUND`.
    pub const fn api_code(&self) -> ApiErrorCode {
        match self {
            Self::MissingPermission { .. }
            | Self::ActorInactive
            | Self::CeilingExceeded { .. }
            | Self::AdminReserved
            | Self::ReservedName { .. }
            | Self::PermissionAdminOnly
            | Self::SelfEdit
            | Self::LastAdmin => ApiErrorCode::AuthForbidden,
            Self::UserNotFound | Self::PersonNotFound | Self::UnitNotFound => ApiErrorCode::ResourceNotFound,
            Self::RoleNotFound => ApiErrorCode::RoleNotFound,
            Self::PermissionNotFound => ApiErrorCode::PermissionNotFound,
            Self::RoleAssignmentConflict => ApiErrorCode::RoleAssignmentConflict,
            Self::Conflict { .. } => ApiErrorCode::Conflict,
            Self::Validation { .. } | Self::CrossReservedName { .. } => ApiErrorCode::ValidationFailed,
            Self::CurrentPasswordInvalid => ApiErrorCode::CurrentPasswordInvalid,
            Self::PasswordPolicyFailed => ApiErrorCode::PasswordPolicyFailed,
        }
    }

    fn message(&self) -> String {
        match self {
            Self::MissingPermission { .. } | Self::ActorInactive => "شما مجوز انجام این عملیات را ندارید.".to_string(),
            Self::CeilingExceeded { .. } => "نمی‌توانید امتیازی بالاتر از دسترسی خودتان اعطا کنید.".to_string(),
            Self::AdminReserved => "این عملیات روی نقش مدیر کل فقط برای مدیر کل مجاز است.".to_string(),
            Self::ReservedName { .. } => "این نام رزرو شده و حذف یا تغییرنام آن مجاز نیست.".to_string(),
            Self::CrossReservedName {
                name,
                is_permission_name: true,
            } => format!("نام «{name}» نام یک مجوز موجود است و نمی‌توان نقشی با این نام ساخت."),
            Self::CrossReservedName {
                name,
                is_permission_name: false,
            } => format!("نام «{name}» نام یک نقش موجود است و نمی‌توان مجوزی با این نام ساخت."),
            Self::PermissionAdminOnly => "ساخت، حذف یا تغییرنام مجوز فقط برای مدیر کل مجاز است.".to_string(),
            Self::SelfEdit => "نمی‌توانید دسترسی خودتان را ویرایش کنید.".to_string(),
            Self::LastAdmin => "آخرین مدیر کل فعال باید باقی بماند.".to_string(),
            Self::UserNotFound | Self::PersonNotFound | Self::UnitNotFound => "مورد درخواستی یافت نشد.".to_string(),
            Self::RoleNotFound => "نقش درخواستی یافت نشد.".to_string(),
            Self::PermissionNotFound => "مجوز درخواستی یافت نشد.".to_string(),
            Self::RoleAssignmentConflict => "این انتساب نقش با وضعیت فعلی تداخل دارد.".to_string(),
            Self::Conflict { message } | Self::Validation { message } => (*message).to_string(),
            Self::CurrentPasswordInvalid => "رمز عبور فعلی اشتباه است.".to_string(),
            Self::PasswordPolicyFailed => "رمز عبور جدید باید دست‌کم ۸ نویسه و متفاوت از رمز فعلی باشد.".to_string(),
        }
    }

    /// Wrap for return through `db::transaction`, keeping the
    /// typed variant recoverable by downcast.
    fn into_error(self) -> laravel::Error {
        let status = self.api_code().status();
        laravel::Error::new(status, self)
    }
}

impl fmt::Display for GuardError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message())
    }
}

impl std::error::Error for GuardError {}

type GuardResult<T> = Result<T, GuardError>;

fn refuse<T>(error: GuardError) -> laravel::Result<T> {
    Err(error.into_error())
}

/// What a mutation did, for the handler's response and tests.
pub struct MutationOutcome<T> {
    pub value: T,
    /// `false` for a no-op sync: no audit row, no revocation.
    pub changed: bool,
    /// API token rows deleted by the revocation wiring.
    pub tokens_revoked: u64,
    /// The audit event written, `None` exactly when unchanged.
    pub audit_event: Option<AuditEvent>,
}

impl<T> MutationOutcome<T> {
    fn unchanged(value: T) -> Self {
        Self {
            value,
            changed: false,
            tokens_revoked: 0,
            audit_event: None,
        }
    }
}

/// The actor's current authority, re-read inside the transaction.
#[derive(Debug, Clone, Default)]
pub struct ActorAccess {
    pub is_admin: bool,
    pub roles: BTreeSet<String>,
    /// Effective permissions: direct plus via roles.
    pub permissions: BTreeSet<String>,
}

impl ActorAccess {
    fn holds(&self, permission: &str) -> bool {
        self.permissions.contains(permission)
    }

    fn require(&self, permission: &'static str) -> GuardResult<()> {
        if self.holds(permission) {
            Ok(())
        } else {
            Err(GuardError::MissingPermission { permission })
        }
    }
}

/// Pure delegation-ceiling check for added permission names
/// (direct grants, or permissions added inside a role): every
/// added name must already be in the actor's effective set.
/// Removals and unchanged names are not in `added`, so they are
/// never checked — that is the delta rule.
pub fn check_permission_ceiling(actor: &ActorAccess, added: &BTreeSet<String>) -> GuardResult<()> {
    if actor.is_admin {
        return Ok(());
    }
    for privilege in added {
        if !actor.holds(privilege) {
            return Err(GuardError::CeilingExceeded {
                privilege: privilege.clone(),
            });
        }
    }
    Ok(())
}

/// Pure delegation-ceiling check for one added role: the actor
/// must hold the role itself or every permission inside it, so
/// the grant can never exceed the actor's own authority. The
/// `admin` role is reserved separately and never passes here
/// for a non-admin, even with every permission held directly.
pub fn check_role_ceiling(
    actor: &ActorAccess,
    role_name: &str,
    role_permissions: &BTreeSet<String>,
) -> GuardResult<()> {
    if actor.is_admin {
        return Ok(());
    }
    if role_name == ADMIN_ROLE {
        return Err(GuardError::AdminReserved);
    }
    if actor.roles.contains(role_name) || role_permissions.is_subset(&actor.permissions) {
        return Ok(());
    }
    Err(GuardError::CeilingExceeded {
        privilege: role_name.to_string(),
    })
}

/// Names in `desired` that are not in `current` — the delta the
/// ceiling and step-up decisions are made on.
pub fn added_names(current: &BTreeSet<String>, desired: &BTreeSet<String>) -> BTreeSet<String> {
    desired.difference(current).cloned().collect()
}

/// The step-up decision handlers consult before a mutation
/// (plan section 3.6): account creation, any privilege
/// addition, password reset and deactivation need the actor's
/// current password in the same request; removals, neutral
/// edits and restore do not. The service itself never verifies
/// a password — that stays with the handler and its throttle.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StepUpAction {
    CreateUser,
    ResetPassword,
    DeactivateUser,
    /// `added` is whether the delta adds any privilege (role,
    /// direct permission, or permission inside a role).
    PrivilegeChange {
        added: bool,
    },
    NeutralEdit,
    RestoreUser,
}

pub const fn requires_step_up(action: StepUpAction) -> bool {
    match action {
        StepUpAction::CreateUser | StepUpAction::ResetPassword | StepUpAction::DeactivateUser => true,
        StepUpAction::PrivilegeChange { added } => added,
        StepUpAction::NeutralEdit | StepUpAction::RestoreUser => false,
    }
}

// ---------------------------------------------------------------------
// Internal state loading. Every helper assumes the caller already
// holds the row locks noted on the public functions; reads here
// are the authoritative in-transaction state the guards judge.
// ---------------------------------------------------------------------

fn sorted_unique(ids: &[i64]) -> Vec<i64> {
    let mut ids = ids.to_vec();
    ids.sort_unstable();
    ids.dedup();
    ids
}

fn lock_rows<'a>(table: &'a str, ids: &'a [i64]) -> BoxFuture<'a, laravel::Result<Vec<i64>>> {
    Box::pin(lock_rows_inner(table, ids))
}

async fn lock_rows_inner(table: &str, ids: &[i64]) -> laravel::Result<Vec<i64>> {
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    boxed(
        db::table(table)
            .filter(col("id").is_in(ids))
            .order_by("id")
            .lock_for_update()
            .pluck("id"),
    )
    .await
}

fn load_user(user_id: i64) -> BoxFuture<'static, laravel::Result<Option<User>>> {
    Box::pin(load_user_inner(user_id))
}

async fn load_user_inner(user_id: i64) -> laravel::Result<Option<User>> {
    boxed(User::query().find(user_id)).await
}

fn role_ids_of_user(user_id: i64) -> BoxFuture<'static, laravel::Result<Vec<i64>>> {
    Box::pin(role_ids_of_user_inner(user_id))
}

async fn role_ids_of_user_inner(user_id: i64) -> laravel::Result<Vec<i64>> {
    let mut ids: Vec<i64> = boxed(
        db::table("model_has_roles")
            .filter(col("model_type").eq(USER_MORPH) & col("model_id").eq(user_id))
            .pluck("role_id"),
    )
    .await?;
    ids.sort_unstable();
    ids.dedup();
    Ok(ids)
}

fn direct_permission_ids_of_user(user_id: i64) -> BoxFuture<'static, laravel::Result<Vec<i64>>> {
    Box::pin(direct_permission_ids_of_user_inner(user_id))
}

async fn direct_permission_ids_of_user_inner(user_id: i64) -> laravel::Result<Vec<i64>> {
    let mut ids: Vec<i64> = boxed(
        db::table("model_has_permissions")
            .filter(col("model_type").eq(USER_MORPH) & col("model_id").eq(user_id))
            .pluck("permission_id"),
    )
    .await?;
    ids.sort_unstable();
    ids.dedup();
    Ok(ids)
}

fn permission_ids_of_role(role_id: i64) -> BoxFuture<'static, laravel::Result<Vec<i64>>> {
    Box::pin(permission_ids_of_role_inner(role_id))
}

async fn permission_ids_of_role_inner(role_id: i64) -> laravel::Result<Vec<i64>> {
    let mut ids: Vec<i64> = boxed(
        db::table("role_has_permissions")
            .filter(col("role_id").eq(role_id))
            .pluck("permission_id"),
    )
    .await?;
    ids.sort_unstable();
    ids.dedup();
    Ok(ids)
}

/// Names for ids in `table` (`roles`/`permissions`), guard
/// `web` only. A missing id is the caller's typed not-found.
fn names_of<'a>(table: &'a str, ids: &'a [i64]) -> BoxFuture<'a, laravel::Result<Vec<(i64, String)>>> {
    Box::pin(names_of_inner(table, ids))
}

async fn names_of_inner(table: &str, ids: &[i64]) -> laravel::Result<Vec<(i64, String)>> {
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    let found_ids: Vec<i64> = boxed(
        db::table(table)
            .filter(col("id").is_in(ids) & col("guard_name").eq(GUARD))
            .order_by("id")
            .pluck("id"),
    )
    .await?;
    let names: Vec<String> = boxed(
        db::table(table)
            .filter(col("id").is_in(ids) & col("guard_name").eq(GUARD))
            .order_by("id")
            .pluck("name"),
    )
    .await?;
    Ok(found_ids.into_iter().zip(names).collect())
}

fn role_permissions(role_id: i64) -> BoxFuture<'static, laravel::Result<BTreeSet<String>>> {
    Box::pin(role_permissions_inner(role_id))
}

async fn role_permissions_inner(role_id: i64) -> laravel::Result<BTreeSet<String>> {
    let ids = permission_ids_of_role(role_id).await?;
    Ok(names_of("permissions", &ids)
        .await?
        .into_iter()
        .map(|(_, name)| name)
        .collect())
}

/// A resolved role: id, name and its permission names.
type ResolvedRole = (i64, String, BTreeSet<String>);

/// Resolve desired role ids to (id, name, permission names),
/// locking the role rows first so a concurrent rename/delete
/// cannot change what the ceiling check judged.
fn resolve_roles<'a>(ids: &'a [i64]) -> BoxFuture<'a, laravel::Result<Vec<ResolvedRole>>> {
    Box::pin(resolve_roles_inner(ids))
}

async fn resolve_roles_inner(ids: &[i64]) -> laravel::Result<Vec<ResolvedRole>> {
    let ids = sorted_unique(ids);
    lock_rows("roles", &ids).await?;
    let named = names_of("roles", &ids).await?;
    if named.len() != ids.len() {
        return refuse(GuardError::RoleNotFound);
    }
    let mut resolved = Vec::new();
    for (id, name) in named {
        let permissions = role_permissions(id).await?;
        resolved.push((id, name, permissions));
    }
    Ok(resolved)
}

fn resolve_permissions<'a>(ids: &'a [i64]) -> BoxFuture<'a, laravel::Result<Vec<(i64, String)>>> {
    Box::pin(resolve_permissions_inner(ids))
}

async fn resolve_permissions_inner(ids: &[i64]) -> laravel::Result<Vec<(i64, String)>> {
    let ids = sorted_unique(ids);
    lock_rows("permissions", &ids).await?;
    let named = names_of("permissions", &ids).await?;
    if named.len() != ids.len() {
        return refuse(GuardError::PermissionNotFound);
    }
    Ok(named)
}

/// The actor's authority right now. The actor row must already
/// be locked by the caller; a deactivated actor is refused
/// before any other guard, so a just-deactivated admin loses
/// the race in [`deactivate_user`] instead of acting stale.
fn actor_access(actor_id: i64) -> BoxFuture<'static, laravel::Result<(User, ActorAccess)>> {
    Box::pin(actor_access_inner(actor_id))
}

async fn actor_access_inner(actor_id: i64) -> laravel::Result<(User, ActorAccess)> {
    // Two boxed phases, like the mutations: see module docs.
    let (actor, role_ids, roles) = Box::pin(async move {
        let Some(actor) = load_user(actor_id).await? else {
            return refuse(GuardError::ActorInactive);
        };
        if actor.deleted_at.is_some() {
            return refuse(GuardError::ActorInactive);
        }
        let role_ids = role_ids_of_user(actor_id).await?;
        let roles: BTreeSet<String> = names_of("roles", &role_ids)
            .await?
            .into_iter()
            .map(|(_, name)| name)
            .collect();
        Ok::<_, laravel::Error>((actor, role_ids, roles))
    })
    .await?;
    Box::pin(async move {
        let mut permission_ids = direct_permission_ids_of_user(actor_id).await?;
        for role_id in &role_ids {
            permission_ids.extend(permission_ids_of_role(*role_id).await?);
        }
        let permissions: BTreeSet<String> = names_of("permissions", &sorted_unique(&permission_ids))
            .await?
            .into_iter()
            .map(|(_, name)| name)
            .collect();
        let is_admin = roles.contains(ADMIN_ROLE);
        Ok((
            actor,
            ActorAccess {
                is_admin,
                roles,
                permissions,
            },
        ))
    })
    .await
}

fn user_holds_admin(user_id: i64) -> BoxFuture<'static, laravel::Result<bool>> {
    Box::pin(user_holds_admin_inner(user_id))
}

async fn user_holds_admin_inner(user_id: i64) -> laravel::Result<bool> {
    let role_ids = role_ids_of_user(user_id).await?;
    Ok(names_of("roles", &role_ids)
        .await?
        .iter()
        .any(|(_, name)| name == ADMIN_ROLE))
}

/// Admin reservation on a target user: a non-admin may not edit
/// (in any of this module's senses) a holder of `admin`.
fn guard_target_not_admin<'a>(access: &'a ActorAccess, target_id: i64) -> BoxFuture<'a, laravel::Result<()>> {
    Box::pin(guard_target_not_admin_inner(access, target_id))
}

async fn guard_target_not_admin_inner(access: &ActorAccess, target_id: i64) -> laravel::Result<()> {
    if !access.is_admin && user_holds_admin(target_id).await? {
        return refuse(GuardError::AdminReserved);
    }
    Ok(())
}

/// Last-active-admin survival, judged on locked rows: the
/// `admin` role row, its assignment rows and every holder's
/// user row are locked `FOR UPDATE` in id order before the
/// count, so a concurrent deactivation/role-removal of another
/// admin serializes here and the loser re-reads the winner's
/// committed state under READ COMMITTED.
fn ensure_last_admin_survives(target_id: i64) -> BoxFuture<'static, laravel::Result<()>> {
    Box::pin(ensure_last_admin_survives_inner(target_id))
}

async fn ensure_last_admin_survives_inner(target_id: i64) -> laravel::Result<()> {
    let admin_role_id: Option<i64> = boxed(
        db::table("roles")
            .filter(col("name").eq(ADMIN_ROLE) & col("guard_name").eq(GUARD))
            .order_by("id")
            .lock_for_update()
            .value("id"),
    )
    .await?;
    let Some(admin_role_id) = admin_role_id else {
        return Ok(());
    };
    let holder_ids: Vec<i64> = boxed(
        db::table("model_has_roles")
            .filter(col("role_id").eq(admin_role_id) & col("model_type").eq(USER_MORPH))
            .order_by("model_id")
            .lock_for_update()
            .pluck("model_id"),
    )
    .await?;
    let holder_ids = sorted_unique(&holder_ids);
    lock_rows("users", &holder_ids).await?;
    if holder_ids.is_empty() {
        return Ok(());
    }
    let active_holders: Vec<i64> = boxed(
        db::table("users")
            .filter(col("id").is_in(&holder_ids) & col("deleted_at").is_null())
            .pluck("id"),
    )
    .await?;
    if active_holders == [target_id] {
        return refuse(GuardError::LastAdmin);
    }
    Ok(())
}

/// Write the one audit row for a mutation, in its transaction,
/// through the single Audit writer (Records + Audit task 5 of
/// 12). The actor `User` is loaded inside the transaction —
/// the writer builds the actor from the authenticated model,
/// never from the raw id the mutations carry — and the
/// subject string the callers pass becomes the typed subject.
/// `old_values`/`new_values` are built by callers from ids,
/// role/permission names and booleans only; the writer
/// sanitizes and normalizes them into `changes` and snapshots
/// visibility from the subject as it is at write time. A
/// writer failure propagates, so the mutation rolls back with
/// it (fail-closed, exactly like the old direct insert).
#[allow(clippy::too_many_arguments)]
fn record_audit<'a>(
    actor_id: i64,
    event: AuditEvent,
    subject_type: &'static str,
    subject_id: i64,
    old_values: Value,
    new_values: Value,
    context: &'a AuditContext,
) -> BoxFuture<'a, laravel::Result<()>> {
    Box::pin(record_audit_inner(
        actor_id,
        event,
        subject_type,
        subject_id,
        old_values,
        new_values,
        context,
    ))
}

#[allow(clippy::too_many_arguments)]
async fn record_audit_inner(
    actor_id: i64,
    event: AuditEvent,
    subject_type: &'static str,
    subject_id: i64,
    old_values: Value,
    new_values: Value,
    context: &AuditContext,
) -> laravel::Result<()> {
    let actor = boxed(User::query().find_or_fail(actor_id)).await?;
    let subject = match subject_type {
        "User" => AuditSubject::User(subject_id),
        "Role" => AuditSubject::Role(subject_id),
        "Permission" => AuditSubject::Permission(subject_id),
        // No caller passes another subject type today; a future
        // one snapshots `hidden` fail-closed through `Other`
        // rather than leaking under a guessed rule. The stored
        // type string is the caller's, as before.
        _ => AuditSubject::Other(subject_type, subject_id),
    };
    boxed(crate::support::audit_writer::write(
        crate::support::audit_writer::AuditEvent::new(
            AuditActor::authenticated(&actor).with_authority(event.authority()),
            event.action(),
            AuditOutcome::Success,
        )
        .subject(subject)
        .changes(old_values, new_values)
        .request_metadata(context.ip_address.clone(), context.user_agent.clone()),
    ))
    .await?;
    Ok(())
}

/// Revoke every API token of each affected user, in the
/// mutation's transaction, through the one existing helper.
fn revoke_tokens_of<'a>(user_ids: &'a [i64]) -> BoxFuture<'a, laravel::Result<u64>> {
    Box::pin(revoke_tokens_of_inner(user_ids))
}

async fn revoke_tokens_of_inner(user_ids: &[i64]) -> laravel::Result<u64> {
    let user_ids = sorted_unique(user_ids);
    if user_ids.is_empty() {
        return Ok(0);
    }
    let users = boxed(User::query().filter(User::id.is_in(user_ids)).get()).await?;
    let mut revoked = 0;
    for user in &users {
        revoked += boxed(api_tokens::revoke_all_for_access_change(user)).await?;
    }
    Ok(revoked)
}

/// Holders of a role (any account state: a deactivated holder's
/// stray tokens are revoked too).
fn role_holder_ids(role_id: i64) -> BoxFuture<'static, laravel::Result<Vec<i64>>> {
    Box::pin(role_holder_ids_inner(role_id))
}

async fn role_holder_ids_inner(role_id: i64) -> laravel::Result<Vec<i64>> {
    let ids: Vec<i64> = boxed(
        db::table("model_has_roles")
            .filter(col("role_id").eq(role_id) & col("model_type").eq(USER_MORPH))
            .pluck("model_id"),
    )
    .await?;
    Ok(sorted_unique(&ids))
}

/// Everyone holding a permission, directly or through a role.
fn permission_holder_ids(permission_id: i64) -> BoxFuture<'static, laravel::Result<Vec<i64>>> {
    Box::pin(permission_holder_ids_inner(permission_id))
}

async fn permission_holder_ids_inner(permission_id: i64) -> laravel::Result<Vec<i64>> {
    let mut ids: Vec<i64> = boxed(
        db::table("model_has_permissions")
            .filter(col("permission_id").eq(permission_id) & col("model_type").eq(USER_MORPH))
            .pluck("model_id"),
    )
    .await?;
    let role_ids: Vec<i64> = boxed(
        db::table("role_has_permissions")
            .filter(col("permission_id").eq(permission_id))
            .pluck("role_id"),
    )
    .await?;
    for role_id in role_ids {
        ids.extend(role_holder_ids(role_id).await?);
    }
    Ok(sorted_unique(&ids))
}

fn validate_name(name: &str) -> GuardResult<String> {
    let name = name.trim();
    let valid = !name.is_empty()
        && name.len() <= 100
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'));
    if valid {
        Ok(name.to_string())
    } else {
        Err(GuardError::Validation {
            message: "نام باید فقط شامل حروف و اعداد انگلیسی و _ یا - باشد.",
        })
    }
}

fn normalize_label(label: Option<String>) -> Option<String> {
    label
        .map(|label| label.trim().to_string())
        .filter(|label| !label.is_empty())
}

fn validate_password(password: &str) -> GuardResult<()> {
    if password.chars().count() >= 8 {
        Ok(())
    } else {
        Err(GuardError::Validation {
            message: "رمز عبور باید دست‌کم ۸ نویسه باشد.",
        })
    }
}

/// The self-service new-password policy (task 9 of 12): the
/// create/reset bounds — 8–1024 characters — plus the web
/// form's different-from-current rule, so a handed-over
/// password can never be "changed" into itself and clear
/// `must_change_password`. Judged before the current password
/// is verified, mirroring the web flow, where form validation
/// runs before the throttle and the current-password check: a
/// policy refusal therefore burns no throttle budget and
/// reveals nothing about the current password. The API
/// handler consults this before its throttle check (the web
/// order: validation, then throttle, then verification);
/// [`change_own_password`] re-checks it so no caller can
/// bypass the policy.
pub fn validate_new_password(current_password: &str, new_password: &str) -> GuardResult<()> {
    if (8..=1024).contains(&new_password.chars().count()) && new_password != current_password {
        Ok(())
    } else {
        Err(GuardError::PasswordPolicyFailed)
    }
}

fn ids_and_names(named: &[(i64, String)]) -> (Vec<i64>, Vec<String>) {
    (
        named.iter().map(|(id, _)| *id).collect(),
        named.iter().map(|(_, name)| name.clone()).collect(),
    )
}

// ---------------------------------------------------------------------
// Assignment/grant event records (task 7 of 12). The Spatie
// pivots stay the authorization truth; `role_assignments` /
// `permission_grants` (migration 000013) are the grant history
// beside them, written in the same transaction as every pivot
// change this module makes — create, the syncs, role/permission
// deletion and the assignment/grant operations below — so an
// active record and a pivot row always agree. Name/label are
// snapshotted so history survives deletion; a rename refreshes
// the snapshots. `reason` lives on the record (the DTO returns
// it); the audit payload carries ids, names and
// `reason_present` only, never the free text.
// ---------------------------------------------------------------------

/// Start an active record for (user, role) unless one is
/// already active (the sync paths: the pivot diff is the
/// change, a pre-existing active record is left as the
/// original grant). Returns the active record's id.
fn start_role_assignment_record<'a>(
    actor_id: i64,
    user_id: i64,
    role_id: i64,
    reason: Option<&'a str>,
) -> BoxFuture<'a, laravel::Result<i64>> {
    Box::pin(start_role_assignment_record_inner(actor_id, user_id, role_id, reason))
}

async fn start_role_assignment_record_inner(
    actor_id: i64,
    user_id: i64,
    role_id: i64,
    reason: Option<&str>,
) -> laravel::Result<i64> {
    let existing: Option<i64> = boxed(
        db::table("role_assignments")
            .filter(col("user_id").eq(user_id) & col("role_id").eq(role_id) & col("ended_at").is_null())
            .value("id"),
    )
    .await?;
    if let Some(id) = existing {
        return Ok(id);
    }
    let (name, label) = named_row_state("roles", role_id).await?.unwrap_or_default();
    let id: i64 = boxed(db::table("role_assignments").insert_get_id(
        values! {
            user_id: user_id,
            role_id: role_id,
            role_name: name,
            role_label: label,
            granted_by_user_id: actor_id,
            reason: reason.map(str::to_string),
            created_at: laravel::now(),
            updated_at: laravel::now(),
        },
        "id",
    ))
    .await?;
    Ok(id)
}

/// End the active record for (user, role), if any.
fn end_role_assignment_record(
    actor_id: i64,
    user_id: i64,
    role_id: i64,
    reason: Option<String>,
) -> BoxFuture<'static, laravel::Result<()>> {
    Box::pin(end_role_assignment_record_inner(actor_id, user_id, role_id, reason))
}

async fn end_role_assignment_record_inner(
    actor_id: i64,
    user_id: i64,
    role_id: i64,
    reason: Option<String>,
) -> laravel::Result<()> {
    // An end reason replaces the grant reason on the record
    // only when supplied; the grant reason otherwise stays.
    if let Some(reason) = reason {
        boxed(
            db::table("role_assignments")
                .filter(col("user_id").eq(user_id) & col("role_id").eq(role_id) & col("ended_at").is_null())
                .update(values! {
                    ended_at: laravel::now(),
                    ended_by_user_id: actor_id,
                    reason: reason,
                    updated_at: laravel::now(),
                }),
        )
        .await?;
    } else {
        boxed(
            db::table("role_assignments")
                .filter(col("user_id").eq(user_id) & col("role_id").eq(role_id) & col("ended_at").is_null())
                .update(values! {
                    ended_at: laravel::now(),
                    ended_by_user_id: actor_id,
                    updated_at: laravel::now(),
                }),
        )
        .await?;
    }
    Ok(())
}

/// Start an active record for (user, permission) unless one
/// is already active. Returns the active record's id.
fn start_permission_grant_record<'a>(
    actor_id: i64,
    user_id: i64,
    permission_id: i64,
    reason: Option<&'a str>,
) -> BoxFuture<'a, laravel::Result<i64>> {
    Box::pin(start_permission_grant_record_inner(
        actor_id,
        user_id,
        permission_id,
        reason,
    ))
}

async fn start_permission_grant_record_inner(
    actor_id: i64,
    user_id: i64,
    permission_id: i64,
    reason: Option<&str>,
) -> laravel::Result<i64> {
    let existing: Option<i64> = boxed(
        db::table("permission_grants")
            .filter(col("user_id").eq(user_id) & col("permission_id").eq(permission_id) & col("ended_at").is_null())
            .value("id"),
    )
    .await?;
    if let Some(id) = existing {
        return Ok(id);
    }
    let (name, label) = named_row_state("permissions", permission_id).await?.unwrap_or_default();
    let id: i64 = boxed(db::table("permission_grants").insert_get_id(
        values! {
            user_id: user_id,
            permission_id: permission_id,
            permission_name: name,
            permission_label: label,
            granted_by_user_id: actor_id,
            reason: reason.map(str::to_string),
            created_at: laravel::now(),
            updated_at: laravel::now(),
        },
        "id",
    ))
    .await?;
    Ok(id)
}

/// End the active record for (user, permission), if any.
fn end_permission_grant_record(
    actor_id: i64,
    user_id: i64,
    permission_id: i64,
    reason: Option<String>,
) -> BoxFuture<'static, laravel::Result<()>> {
    Box::pin(end_permission_grant_record_inner(
        actor_id,
        user_id,
        permission_id,
        reason,
    ))
}

async fn end_permission_grant_record_inner(
    actor_id: i64,
    user_id: i64,
    permission_id: i64,
    reason: Option<String>,
) -> laravel::Result<()> {
    if let Some(reason) = reason {
        boxed(
            db::table("permission_grants")
                .filter(col("user_id").eq(user_id) & col("permission_id").eq(permission_id) & col("ended_at").is_null())
                .update(values! {
                    ended_at: laravel::now(),
                    ended_by_user_id: actor_id,
                    reason: reason,
                    updated_at: laravel::now(),
                }),
        )
        .await?;
    } else {
        boxed(
            db::table("permission_grants")
                .filter(col("user_id").eq(user_id) & col("permission_id").eq(permission_id) & col("ended_at").is_null())
                .update(values! {
                    ended_at: laravel::now(),
                    ended_by_user_id: actor_id,
                    updated_at: laravel::now(),
                }),
        )
        .await?;
    }
    Ok(())
}

/// Bring the assignment records along with a role sync diff:
/// removed roles' records end, added roles' records start.
fn sync_role_assignment_records<'a>(
    actor_id: i64,
    user_id: i64,
    current_ids: &'a [i64],
    desired_ids: &'a [i64],
) -> BoxFuture<'a, laravel::Result<()>> {
    Box::pin(sync_role_assignment_records_inner(
        actor_id,
        user_id,
        current_ids,
        desired_ids,
    ))
}

async fn sync_role_assignment_records_inner(
    actor_id: i64,
    user_id: i64,
    current_ids: &[i64],
    desired_ids: &[i64],
) -> laravel::Result<()> {
    for role_id in current_ids {
        if !desired_ids.contains(role_id) {
            end_role_assignment_record(actor_id, user_id, *role_id, None).await?;
        }
    }
    for role_id in desired_ids {
        if !current_ids.contains(role_id) {
            start_role_assignment_record(actor_id, user_id, *role_id, None).await?;
        }
    }
    Ok(())
}

/// Bring the grant records along with a direct-permission
/// sync diff.
fn sync_permission_grant_records<'a>(
    actor_id: i64,
    user_id: i64,
    current_ids: &'a [i64],
    desired_ids: &'a [i64],
) -> BoxFuture<'a, laravel::Result<()>> {
    Box::pin(sync_permission_grant_records_inner(
        actor_id,
        user_id,
        current_ids,
        desired_ids,
    ))
}

async fn sync_permission_grant_records_inner(
    actor_id: i64,
    user_id: i64,
    current_ids: &[i64],
    desired_ids: &[i64],
) -> laravel::Result<()> {
    for permission_id in current_ids {
        if !desired_ids.contains(permission_id) {
            end_permission_grant_record(actor_id, user_id, *permission_id, None).await?;
        }
    }
    for permission_id in desired_ids {
        if !current_ids.contains(permission_id) {
            start_permission_grant_record(actor_id, user_id, *permission_id, None).await?;
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------
// User mutations. Organizational scope is the handler's check
// before calling; everything about privilege is judged here.
// ---------------------------------------------------------------------

/// One `user_units` membership in a desired set. `role` is the
/// organizational `responsible | staff` marker — it grants no
/// permission by itself (contracts, access-control principle 3).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnitMembershipRole {
    Responsible,
    Staff,
}

impl UnitMembershipRole {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Responsible => "responsible",
            Self::Staff => "staff",
        }
    }

    pub fn parse(value: &str) -> GuardResult<Self> {
        match value {
            "responsible" => Ok(Self::Responsible),
            "staff" => Ok(Self::Staff),
            _ => Err(GuardError::Validation {
                message: "نقش عضویت واحد باید responsible یا staff باشد.",
            }),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UnitMembership {
    pub unit_id: i64,
    pub role: UnitMembershipRole,
    pub is_primary: bool,
}

/// Validate a desired membership set and resolve its primary:
/// the explicit primary, else the current primary when it stays
/// a member, else the first membership (the h-dashboard rule
/// the plan keeps). `None` only for an empty set.
fn resolve_memberships(desired: &[UnitMembership], current_primary: Option<i64>) -> GuardResult<Vec<UnitMembership>> {
    let mut seen = BTreeSet::new();
    for membership in desired {
        if !seen.insert(membership.unit_id) {
            return Err(GuardError::Validation {
                message: "هر واحد فقط یک بار می‌تواند در عضویت‌ها باشد.",
            });
        }
    }
    let explicit: Vec<i64> = desired
        .iter()
        .filter(|membership| membership.is_primary)
        .map(|membership| membership.unit_id)
        .collect();
    if explicit.len() > 1 {
        return Err(GuardError::Validation {
            message: "فقط یک واحد می‌تواند واحد اصلی باشد.",
        });
    }
    let primary = explicit
        .first()
        .copied()
        .or_else(|| current_primary.filter(|unit_id| seen.contains(unit_id)))
        .or_else(|| desired.first().map(|membership| membership.unit_id));
    Ok(desired
        .iter()
        .map(|membership| UnitMembership {
            is_primary: Some(membership.unit_id) == primary,
            ..*membership
        })
        .collect())
}

fn ensure_units_exist<'a>(memberships: &'a [UnitMembership]) -> BoxFuture<'a, laravel::Result<()>> {
    Box::pin(ensure_units_exist_inner(memberships))
}

async fn ensure_units_exist_inner(memberships: &[UnitMembership]) -> laravel::Result<()> {
    let unit_ids: Vec<i64> = memberships.iter().map(|m| m.unit_id).collect();
    if unit_ids.is_empty() {
        return Ok(());
    }
    let found: Vec<i64> = boxed(db::table("units").filter(col("id").is_in(&unit_ids)).pluck("id")).await?;
    if sorted_unique(&found).len() != unit_ids.len() {
        return refuse(GuardError::UnitNotFound);
    }
    Ok(())
}

/// Write a resolved membership set as a diff (removed rows
/// deleted, role changes updated, new rows inserted), then set
/// the primary through `User::set_primary_unit`, its one
/// sanctioned writer. Caller holds the user row lock.
fn write_memberships<'a>(
    user: &'a User,
    current: &'a [UnitMembership],
    desired: &'a [UnitMembership],
) -> BoxFuture<'a, laravel::Result<()>> {
    Box::pin(write_memberships_inner(user, current, desired))
}

async fn write_memberships_inner(
    user: &User,
    current: &[UnitMembership],
    desired: &[UnitMembership],
) -> laravel::Result<()> {
    for membership in current {
        if !desired.iter().any(|m| m.unit_id == membership.unit_id) {
            boxed(
                db::table("user_units")
                    .filter(col("user_id").eq(user.id) & col("unit_id").eq(membership.unit_id))
                    .delete(),
            )
            .await?;
        }
    }
    for membership in desired {
        match current.iter().find(|m| m.unit_id == membership.unit_id) {
            Some(existing) if existing.role != membership.role => {
                boxed(
                    db::table("user_units")
                        .filter(col("user_id").eq(user.id) & col("unit_id").eq(membership.unit_id))
                        .update(values! {
                            role: membership.role.as_str(),
                            updated_at: laravel::now(),
                        }),
                )
                .await?;
            }
            Some(_) => {}
            None => {
                boxed(db::table("user_units").insert(values! {
                    user_id: user.id,
                    unit_id: membership.unit_id,
                    role: membership.role.as_str(),
                    is_primary: false,
                    created_at: laravel::now(),
                    updated_at: laravel::now(),
                }))
                .await?;
            }
        }
    }
    if let Some(primary) = desired.iter().find(|m| m.is_primary) {
        boxed(user.set_primary_unit(primary.unit_id)).await?;
    }
    Ok(())
}

fn current_memberships(user_id: i64) -> BoxFuture<'static, laravel::Result<Vec<UnitMembership>>> {
    Box::pin(current_memberships_inner(user_id))
}

async fn current_memberships_inner(user_id: i64) -> laravel::Result<Vec<UnitMembership>> {
    let unit_ids: Vec<i64> = boxed(
        db::table("user_units")
            .filter(col("user_id").eq(user_id))
            .order_by("unit_id")
            .pluck("unit_id"),
    )
    .await?;
    let roles: Vec<String> = boxed(
        db::table("user_units")
            .filter(col("user_id").eq(user_id))
            .order_by("unit_id")
            .pluck("role"),
    )
    .await?;
    let primaries: Vec<bool> = boxed(
        db::table("user_units")
            .filter(col("user_id").eq(user_id))
            .order_by("unit_id")
            .pluck("is_primary"),
    )
    .await?;
    Ok(unit_ids
        .into_iter()
        .zip(roles)
        .zip(primaries)
        .map(|((unit_id, role), is_primary)| UnitMembership {
            unit_id,
            role: if role == "responsible" {
                UnitMembershipRole::Responsible
            } else {
                UnitMembershipRole::Staff
            },
            is_primary,
        })
        .collect())
}

fn memberships_json(memberships: &[UnitMembership]) -> Value {
    json!(
        memberships
            .iter()
            .map(|m| json!({
                "unit_id": m.unit_id,
                "role": m.role.as_str(),
                "is_primary": m.is_primary,
            }))
            .collect::<Vec<_>>()
    )
}

/// Account creation input. The password is the admin-chosen
/// initial password (min 8, handed over out of band); it is
/// hashed here and never stored, logged or returned.
pub struct CreateUser {
    pub person_id: i64,
    pub password: String,
    pub role_ids: Vec<i64>,
    pub permission_ids: Vec<i64>,
    pub unit_memberships: Vec<UnitMembership>,
}

/// Create an account for an existing person, with roles, direct
/// permissions and unit memberships, in one transaction with
/// one `user.created` audit row. `must_change_password` starts
/// `true`. Needs `manage_users` plus `manage_roles` (privilege
/// assignment is the dual gate); the ceiling judges every added
/// role/permission against the actor. At least one role is
/// required, and a person who already has an account — active
/// or deactivated — is a conflict (restore, don't recreate).
pub fn create_user<'a>(
    actor: &'a User,
    context: &'a AuditContext,
    input: CreateUser,
) -> BoxFuture<'a, laravel::Result<MutationOutcome<User>>> {
    Box::pin(create_user_inner(actor, context, input))
}

async fn create_user_inner(
    actor: &User,
    context: &AuditContext,
    input: CreateUser,
) -> laravel::Result<MutationOutcome<User>> {
    if let Err(error) = validate_password(&input.password) {
        return refuse(error);
    }
    if input.role_ids.is_empty() {
        return refuse(GuardError::Validation {
            message: "برای ساخت حساب دست‌کم یک نقش لازم است.",
        });
    }
    // Hash before the transaction: bcrypt must not run under
    // the row locks.
    let password_hash = boxed(laravel::hash::make(&input.password)).await?;
    let actor_id = actor.id;
    let context = context.clone();

    let user = Box::pin(db::transaction(async move |_| {
        // Two boxed phases (guards, then writes) so neither
        // phase's frame carries the whole mutation body;
        // see the module docs. Early `return`s in either
        // phase return from this transaction closure.
        let (person, roles, permissions, memberships) = Box::pin(async move {
            lock_rows("users", &[actor_id]).await?;
            let (_actor, access) = actor_access(actor_id).await?;
            if let Err(error) = access
                .require("manage_users")
                .and_then(|()| access.require("manage_roles"))
            {
                return refuse(error);
            }

            // Lock the person row so two concurrent creations for
            // the same person serialize; the unique `users.n_code`
            // is the backstop.
            let locked_person: Vec<i64> = boxed(
                db::table("persons")
                    .filter(col("id").eq(input.person_id))
                    .lock_for_update()
                    .pluck("id"),
            )
            .await?;
            if locked_person.is_empty() {
                return refuse(GuardError::PersonNotFound);
            }
            let person = boxed(Person::query().find_or_fail(input.person_id)).await?;
            let existing: Option<i64> = boxed(
                db::table("users")
                    .filter(col("n_code").eq(person.n_code.clone()))
                    .value("id"),
            )
            .await?;
            if existing.is_some() {
                return refuse(GuardError::Conflict {
                    message: "برای این شخص از قبل حساب کاربری وجود دارد.",
                });
            }

            let roles = resolve_roles(&input.role_ids).await?;
            for (_, name, permissions) in &roles {
                if let Err(error) = check_role_ceiling(&access, name, permissions) {
                    return refuse(error);
                }
            }
            let permissions = resolve_permissions(&input.permission_ids).await?;
            let added: BTreeSet<String> = permissions.iter().map(|(_, name)| name.clone()).collect();
            if let Err(error) = check_permission_ceiling(&access, &added) {
                return refuse(error);
            }
            let memberships = match resolve_memberships(&input.unit_memberships, None) {
                Ok(memberships) => memberships,
                Err(error) => return refuse(error),
            };
            ensure_units_exist(&memberships).await?;

            Ok::<_, laravel::Error>((person, roles, permissions, memberships))
        })
        .await?;
        Box::pin(async move {
            let user = boxed(create!(User {
                n_code: person.n_code,
                password: password_hash,
                must_change_password: true,
            }))
            .await?;

            let registrar = boxed(laravel::resolve::<PermissionRegistrar>()).await?;
            let subject = registrar.for_model(&user)?;
            boxed(subject.sync_roles(roles.iter().map(|(id, _, _)| *id).collect::<Vec<_>>())).await?;
            if !permissions.is_empty() {
                boxed(subject.sync_permissions(permissions.iter().map(|(id, _)| *id).collect::<Vec<_>>())).await?;
            }
            for (role_id, _, _) in &roles {
                start_role_assignment_record(actor_id, user.id, *role_id, None).await?;
            }
            for (permission_id, _) in &permissions {
                start_permission_grant_record(actor_id, user.id, *permission_id, None).await?;
            }
            write_memberships(&user, &[], &memberships).await?;

            let (role_ids, role_names) = ids_and_names(
                &roles
                    .iter()
                    .map(|(id, name, _)| (*id, name.clone()))
                    .collect::<Vec<_>>(),
            );
            let (permission_ids, permission_names) = ids_and_names(&permissions);
            record_audit(
                actor_id,
                AuditEvent::UserCreated,
                "User",
                user.id,
                json!({}),
                json!({
                    "user_id": user.id,
                    "role_ids": role_ids,
                    "roles": role_names,
                    "permission_ids": permission_ids,
                    "permissions": permission_names,
                    "unit_memberships": memberships_json(&memberships),
                    "must_change_password": true,
                }),
                &context,
            )
            .await?;

            Ok(user)
        })
        .await
    }))
    .await?;

    Ok(MutationOutcome {
        value: user,
        changed: true,
        tokens_revoked: 0,
        audit_event: Some(AuditEvent::UserCreated),
    })
}

/// Neutral user edit: the free-form `settings` only. No token
/// revocation, and the audit row records presence, never the
/// settings content. Self-edit is allowed here — settings are
/// not access — but a non-admin still may not edit an admin
/// holder.
pub fn update_user<'a>(
    actor: &'a User,
    context: &'a AuditContext,
    user_id: i64,
    settings: Option<Value>,
) -> BoxFuture<'a, laravel::Result<MutationOutcome<User>>> {
    Box::pin(update_user_inner(actor, context, user_id, settings))
}

async fn update_user_inner(
    actor: &User,
    context: &AuditContext,
    user_id: i64,
    settings: Option<Value>,
) -> laravel::Result<MutationOutcome<User>> {
    let actor_id = actor.id;
    let context = context.clone();
    Box::pin(db::transaction(async move |_| {
        // Two boxed phases (guards, then writes) so neither
        // phase's frame carries the whole mutation body;
        // see the module docs. Early `return`s in either
        // phase return from this transaction closure.
        let (mut target, settings, unchanged) = Box::pin(async move {
            lock_rows("users", &sorted_unique(&[actor_id, user_id])).await?;
            let (_actor, access) = actor_access(actor_id).await?;
            if let Err(error) = access.require("manage_users") {
                return refuse(error);
            }
            guard_target_not_admin(&access, user_id).await?;
            let Some(target) = load_user(user_id).await? else {
                return refuse(GuardError::UserNotFound);
            };
            let unchanged = target.settings == settings;
            Ok::<_, laravel::Error>((target, settings, unchanged))
        })
        .await?;
        Box::pin(async move {
            if unchanged {
                return Ok(MutationOutcome::unchanged(target));
            }
            let had_settings = target.settings.is_some();
            boxed(laravel::model::update!(target { settings })).await?;
            let has_settings = target.settings.is_some();
            record_audit(
                actor_id,
                AuditEvent::UserUpdated,
                "User",
                user_id,
                json!({ "user_id": user_id, "settings_present": had_settings }),
                json!({ "user_id": user_id, "settings_present": has_settings }),
                &context,
            )
            .await?;
            Ok(MutationOutcome {
                value: target,
                changed: true,
                tokens_revoked: 0,
                audit_event: Some(AuditEvent::UserUpdated),
            })
        })
        .await
    }))
    .await
}

/// Shared prologue for target-user access mutations: lock actor
/// and target in id order, re-read the actor's authority, apply
/// the permission gate, the self-edit ban and the admin
/// reservation, and load the target.
fn access_mutation_prologue<'a>(
    actor_id: i64,
    user_id: i64,
    required: &'a [&'static str],
) -> BoxFuture<'a, laravel::Result<(ActorAccess, User)>> {
    Box::pin(access_mutation_prologue_inner(actor_id, user_id, required))
}

async fn access_mutation_prologue_inner(
    actor_id: i64,
    user_id: i64,
    required: &[&'static str],
) -> laravel::Result<(ActorAccess, User)> {
    // Two boxed phases, like the mutations: see module docs.
    let access = Box::pin(async move {
        lock_rows("users", &sorted_unique(&[actor_id, user_id])).await?;
        let (_actor, access) = actor_access(actor_id).await?;
        for permission in required {
            if let Err(error) = access.require(permission) {
                return refuse(error);
            }
        }
        if actor_id == user_id {
            return refuse(GuardError::SelfEdit);
        }
        Ok::<_, laravel::Error>(access)
    })
    .await?;
    Box::pin(async move {
        guard_target_not_admin(&access, user_id).await?;
        let Some(target) = load_user(user_id).await? else {
            return refuse(GuardError::UserNotFound);
        };
        Ok((access, target))
    })
    .await
}

/// Replace a user's roles (full-sync). Added roles pass the
/// ceiling delta; removing `admin` from the last active admin
/// is refused. An effective change revokes the target's tokens
/// and writes one `user.roles_changed` row.
pub fn sync_user_roles<'a>(
    actor: &'a User,
    context: &'a AuditContext,
    user_id: i64,
    role_ids: Vec<i64>,
) -> BoxFuture<'a, laravel::Result<MutationOutcome<User>>> {
    Box::pin(sync_user_roles_inner(actor, context, user_id, role_ids))
}

async fn sync_user_roles_inner(
    actor: &User,
    context: &AuditContext,
    user_id: i64,
    role_ids: Vec<i64>,
) -> laravel::Result<MutationOutcome<User>> {
    let actor_id = actor.id;
    let context = context.clone();
    Box::pin(db::transaction(async move |_| {
        // Two boxed phases (guards, then writes) so neither
        // phase's frame carries the whole mutation body;
        // see the module docs. Early `return`s in either
        // phase return from this transaction closure.
        let (target, desired, current, current_ids, desired_ids, unchanged) = Box::pin(async move {
            let (access, target) =
                access_mutation_prologue(actor_id, user_id, &["manage_users", "manage_roles"]).await?;
            let desired = resolve_roles(&role_ids).await?;
            let current_ids = role_ids_of_user(user_id).await?;
            let current = names_of("roles", &current_ids).await?;
            let desired_ids: Vec<i64> = desired.iter().map(|(id, _, _)| *id).collect();
            let unchanged = desired_ids == current_ids;
            for (id, name, permissions) in &desired {
                if !current_ids.contains(id)
                    && let Err(error) = check_role_ceiling(&access, name, permissions)
                {
                    return refuse(error);
                }
            }
            let removes_admin = current.iter().any(|(_, name)| name == ADMIN_ROLE)
                && !desired.iter().any(|(_, name, _)| name == ADMIN_ROLE);
            if removes_admin && target.deleted_at.is_none() {
                ensure_last_admin_survives(user_id).await?;
            }

            Ok::<_, laravel::Error>((target, desired, current, current_ids, desired_ids, unchanged))
        })
        .await?;
        Box::pin(async move {
            if unchanged {
                return Ok(MutationOutcome::unchanged(target));
            }
            let registrar = boxed(laravel::resolve::<PermissionRegistrar>()).await?;
            boxed(registrar.for_model(&target)?.sync_roles(desired_ids.clone())).await?;
            sync_role_assignment_records(actor_id, user_id, &current_ids, &desired_ids).await?;
            let tokens_revoked = revoke_tokens_of(&[user_id]).await?;
            let (old_ids, old_names) = ids_and_names(&current);
            let (new_ids, new_names) = ids_and_names(
                &desired
                    .iter()
                    .map(|(id, name, _)| (*id, name.clone()))
                    .collect::<Vec<_>>(),
            );
            record_audit(
                actor_id,
                AuditEvent::UserRolesChanged,
                "User",
                user_id,
                json!({ "role_ids": old_ids, "roles": old_names }),
                json!({ "role_ids": new_ids, "roles": new_names }),
                &context,
            )
            .await?;
            Ok(MutationOutcome {
                value: target,
                changed: true,
                tokens_revoked,
                audit_event: Some(AuditEvent::UserRolesChanged),
            })
        })
        .await
    }))
    .await
}

/// Replace a user's direct permissions (full-sync; role
/// inheritance is untouched). Added permissions pass the
/// ceiling delta. An effective change revokes the target's
/// tokens and writes one `user.permissions_changed` row.
pub fn sync_user_permissions<'a>(
    actor: &'a User,
    context: &'a AuditContext,
    user_id: i64,
    permission_ids: Vec<i64>,
) -> BoxFuture<'a, laravel::Result<MutationOutcome<User>>> {
    Box::pin(sync_user_permissions_inner(actor, context, user_id, permission_ids))
}

async fn sync_user_permissions_inner(
    actor: &User,
    context: &AuditContext,
    user_id: i64,
    permission_ids: Vec<i64>,
) -> laravel::Result<MutationOutcome<User>> {
    let actor_id = actor.id;
    let context = context.clone();
    Box::pin(db::transaction(async move |_| {
        // Two boxed phases (guards, then writes) so neither
        // phase's frame carries the whole mutation body;
        // see the module docs. Early `return`s in either
        // phase return from this transaction closure.
        let (target, desired, current, current_ids, desired_ids, unchanged) = Box::pin(async move {
            let (access, target) =
                access_mutation_prologue(actor_id, user_id, &["manage_users", "manage_roles"]).await?;
            let desired = resolve_permissions(&permission_ids).await?;
            let current_ids = direct_permission_ids_of_user(user_id).await?;
            let current = names_of("permissions", &current_ids).await?;
            let desired_ids: Vec<i64> = desired.iter().map(|(id, _)| *id).collect();
            let unchanged = desired_ids == current_ids;
            let added: BTreeSet<String> = desired
                .iter()
                .filter(|(id, _)| !current_ids.contains(id))
                .map(|(_, name)| name.clone())
                .collect();
            if let Err(error) = check_permission_ceiling(&access, &added) {
                return refuse(error);
            }

            Ok::<_, laravel::Error>((target, desired, current, current_ids, desired_ids, unchanged))
        })
        .await?;
        Box::pin(async move {
            if unchanged {
                return Ok(MutationOutcome::unchanged(target));
            }
            let registrar = boxed(laravel::resolve::<PermissionRegistrar>()).await?;
            boxed(registrar.for_model(&target)?.sync_permissions(desired_ids.clone())).await?;
            sync_permission_grant_records(actor_id, user_id, &current_ids, &desired_ids).await?;
            let tokens_revoked = revoke_tokens_of(&[user_id]).await?;
            let (old_ids, old_names) = ids_and_names(&current);
            let (new_ids, new_names) = ids_and_names(&desired);
            record_audit(
                actor_id,
                AuditEvent::UserPermissionsChanged,
                "User",
                user_id,
                json!({ "permission_ids": old_ids, "permissions": old_names }),
                json!({ "permission_ids": new_ids, "permissions": new_names }),
                &context,
            )
            .await?;
            Ok(MutationOutcome {
                value: target,
                changed: true,
                tokens_revoked,
                audit_event: Some(AuditEvent::UserPermissionsChanged),
            })
        })
        .await
    }))
    .await
}

/// Replace a user's unit memberships (full-sync with explicit
/// `responsible | staff` and primary). Membership is scope, so
/// an effective change revokes the target's tokens and writes
/// one `user.units_changed` row.
pub fn sync_user_units<'a>(
    actor: &'a User,
    context: &'a AuditContext,
    user_id: i64,
    memberships: Vec<UnitMembership>,
) -> BoxFuture<'a, laravel::Result<MutationOutcome<User>>> {
    Box::pin(sync_user_units_inner(actor, context, user_id, memberships))
}

async fn sync_user_units_inner(
    actor: &User,
    context: &AuditContext,
    user_id: i64,
    memberships: Vec<UnitMembership>,
) -> laravel::Result<MutationOutcome<User>> {
    let actor_id = actor.id;
    let context = context.clone();
    Box::pin(db::transaction(async move |_| {
        // Two boxed phases (guards, then writes) so neither
        // phase's frame carries the whole mutation body;
        // see the module docs. Early `return`s in either
        // phase return from this transaction closure.
        let (target, current, desired, current_sorted, desired_sorted, unchanged) = Box::pin(async move {
            let (_access, target) = access_mutation_prologue(actor_id, user_id, &["manage_users"]).await?;
            let current = current_memberships(user_id).await?;
            let current_primary = current.iter().find(|m| m.is_primary).map(|m| m.unit_id);
            let desired = match resolve_memberships(&memberships, current_primary) {
                Ok(desired) => desired,
                Err(error) => return refuse(error),
            };
            ensure_units_exist(&desired).await?;
            let mut current_sorted = current.clone();
            let mut desired_sorted = desired.clone();
            current_sorted.sort_by_key(|m| m.unit_id);
            desired_sorted.sort_by_key(|m| m.unit_id);
            let unchanged = current_sorted == desired_sorted;
            Ok::<_, laravel::Error>((target, current, desired, current_sorted, desired_sorted, unchanged))
        })
        .await?;
        Box::pin(async move {
            if unchanged {
                return Ok(MutationOutcome::unchanged(target));
            }
            write_memberships(&target, &current, &desired).await?;
            // The change is effective: the ETag validator
            // (`updated_at`) moves with it, like
            // `sync_user_access`; a no-op above returns
            // before this and keeps the ETag.
            boxed(db::table("users").filter(col("id").eq(user_id)).update(values! {
                updated_at: laravel::now(),
            }))
            .await?;
            let tokens_revoked = revoke_tokens_of(&[user_id]).await?;
            record_audit(
                actor_id,
                AuditEvent::UserUnitsChanged,
                "User",
                user_id,
                json!({ "unit_memberships": memberships_json(&current_sorted) }),
                json!({ "unit_memberships": memberships_json(&desired_sorted) }),
                &context,
            )
            .await?;
            let target = load_user(user_id).await?.unwrap_or(target);
            Ok(MutationOutcome {
                value: target,
                changed: true,
                tokens_revoked,
                audit_event: Some(AuditEvent::UserUnitsChanged),
            })
        })
        .await
    }))
    .await
}

/// The full desired access state of one user for
/// [`sync_user_access`]: complete role, direct-permission and
/// unit-membership sets (full-sync, never a patch).
pub struct UserAccessSync {
    pub role_ids: Vec<i64>,
    pub permission_ids: Vec<i64>,
    pub unit_memberships: Vec<UnitMembership>,
}

/// What [`sync_user_access`] did. Unlike [`MutationOutcome`]
/// it can carry several audit events — one per aspect that
/// actually changed — while still revoking tokens once.
pub struct UserAccessSyncOutcome {
    pub value: User,
    /// `false` for a fully neutral edit: no audit row, no
    /// revocation, `updated_at` untouched.
    pub changed: bool,
    /// API token rows deleted by the revocation wiring.
    pub tokens_revoked: u64,
    /// The audit events written, in role/permission/unit
    /// order; empty exactly when unchanged.
    pub audit_events: Vec<AuditEvent>,
}

/// The judged plan of a [`sync_user_access`], boxed across
/// the two transaction phases so neither phase's frame
/// carries the whole state (see the module docs).
struct AccessSyncPlan {
    target: User,
    desired_roles: Vec<ResolvedRole>,
    current_roles: Vec<(i64, String)>,
    desired_role_ids: Vec<i64>,
    roles_unchanged: bool,
    desired_permissions: Vec<(i64, String)>,
    current_permissions: Vec<(i64, String)>,
    desired_permission_ids: Vec<i64>,
    permissions_unchanged: bool,
    current_memberships: Vec<UnitMembership>,
    desired_memberships: Vec<UnitMembership>,
    current_memberships_sorted: Vec<UnitMembership>,
    desired_memberships_sorted: Vec<UnitMembership>,
    units_unchanged: bool,
}

/// Replace a user's roles, direct permissions and unit
/// memberships together (the `PUT /users/{id}` full-sync,
/// task 6 of 12) in ONE transaction: every guard of the
/// three single-aspect syncs is judged first — dual gate,
/// self-edit ban, admin reservation, ceiling delta on added
/// roles/permissions, last-admin survival, unit existence —
/// and only then is anything written, so a refusal on any
/// aspect leaves all three untouched (calling the three
/// syncs in sequence could apply the first and refuse the
/// second). Each aspect that effectively changes writes its
/// own audit row (`user.roles_changed` /
/// `user.permissions_changed` / `user.units_changed`, the
/// same payloads as the single-aspect syncs); an unchanged
/// aspect writes none. Any effective change revokes the
/// target's tokens once and bumps `users.updated_at` (the
/// ETag validator moves with the edit); a fully neutral
/// edit changes nothing at all. At least one role is
/// required, like creation.
pub fn sync_user_access<'a>(
    actor: &'a User,
    context: &'a AuditContext,
    user_id: i64,
    input: UserAccessSync,
) -> BoxFuture<'a, laravel::Result<UserAccessSyncOutcome>> {
    Box::pin(sync_user_access_inner(actor, context, user_id, input))
}

async fn sync_user_access_inner(
    actor: &User,
    context: &AuditContext,
    user_id: i64,
    input: UserAccessSync,
) -> laravel::Result<UserAccessSyncOutcome> {
    if input.role_ids.is_empty() {
        return refuse(GuardError::Validation {
            message: "برای ویرایش حساب دست‌کم یک نقش لازم است.",
        });
    }
    let actor_id = actor.id;
    let context = context.clone();
    Box::pin(db::transaction(async move |_| {
        // Two boxed phases (guards, then writes) so neither
        // phase's frame carries the whole mutation body;
        // see the module docs. Early `return`s in either
        // phase return from this transaction closure.
        let plan = Box::pin(async move {
            let (access, target) =
                access_mutation_prologue(actor_id, user_id, &["manage_users", "manage_roles"]).await?;

            let desired_roles = resolve_roles(&input.role_ids).await?;
            let current_role_ids = role_ids_of_user(user_id).await?;
            let current_roles = names_of("roles", &current_role_ids).await?;
            let desired_role_ids: Vec<i64> = desired_roles.iter().map(|(id, _, _)| *id).collect();
            let roles_unchanged = desired_role_ids == current_role_ids;
            for (id, name, permissions) in &desired_roles {
                if !current_role_ids.contains(id)
                    && let Err(error) = check_role_ceiling(&access, name, permissions)
                {
                    return refuse(error);
                }
            }
            let removes_admin = current_roles.iter().any(|(_, name)| name == ADMIN_ROLE)
                && !desired_roles.iter().any(|(_, name, _)| name == ADMIN_ROLE);
            if removes_admin && target.deleted_at.is_none() {
                ensure_last_admin_survives(user_id).await?;
            }

            let desired_permissions = resolve_permissions(&input.permission_ids).await?;
            let current_permission_ids = direct_permission_ids_of_user(user_id).await?;
            let current_permissions = names_of("permissions", &current_permission_ids).await?;
            let desired_permission_ids: Vec<i64> = desired_permissions.iter().map(|(id, _)| *id).collect();
            let permissions_unchanged = desired_permission_ids == current_permission_ids;
            let added: BTreeSet<String> = desired_permissions
                .iter()
                .filter(|(id, _)| !current_permission_ids.contains(id))
                .map(|(_, name)| name.clone())
                .collect();
            if let Err(error) = check_permission_ceiling(&access, &added) {
                return refuse(error);
            }

            let current_memberships = current_memberships(user_id).await?;
            let current_primary = current_memberships.iter().find(|m| m.is_primary).map(|m| m.unit_id);
            let desired_memberships = match resolve_memberships(&input.unit_memberships, current_primary) {
                Ok(desired) => desired,
                Err(error) => return refuse(error),
            };
            ensure_units_exist(&desired_memberships).await?;
            let mut current_memberships_sorted = current_memberships.clone();
            let mut desired_memberships_sorted = desired_memberships.clone();
            current_memberships_sorted.sort_by_key(|m| m.unit_id);
            desired_memberships_sorted.sort_by_key(|m| m.unit_id);
            let units_unchanged = current_memberships_sorted == desired_memberships_sorted;

            Ok::<_, laravel::Error>(Box::new(AccessSyncPlan {
                target,
                desired_roles,
                current_roles,
                desired_role_ids,
                roles_unchanged,
                desired_permissions,
                current_permissions,
                desired_permission_ids,
                permissions_unchanged,
                current_memberships,
                desired_memberships,
                current_memberships_sorted,
                desired_memberships_sorted,
                units_unchanged,
            }))
        })
        .await?;
        Box::pin(async move {
            if plan.roles_unchanged && plan.permissions_unchanged && plan.units_unchanged {
                return Ok(UserAccessSyncOutcome {
                    value: plan.target,
                    changed: false,
                    tokens_revoked: 0,
                    audit_events: Vec::new(),
                });
            }
            let registrar = boxed(laravel::resolve::<PermissionRegistrar>()).await?;
            if !plan.roles_unchanged {
                boxed(
                    registrar
                        .for_model(&plan.target)?
                        .sync_roles(plan.desired_role_ids.clone()),
                )
                .await?;
            }
            if !plan.permissions_unchanged {
                boxed(
                    registrar
                        .for_model(&plan.target)?
                        .sync_permissions(plan.desired_permission_ids.clone()),
                )
                .await?;
            }
            if !plan.roles_unchanged {
                let current_ids: Vec<i64> = plan.current_roles.iter().map(|(id, _)| *id).collect();
                sync_role_assignment_records(actor_id, user_id, &current_ids, &plan.desired_role_ids).await?;
            }
            if !plan.permissions_unchanged {
                let current_ids: Vec<i64> = plan.current_permissions.iter().map(|(id, _)| *id).collect();
                sync_permission_grant_records(actor_id, user_id, &current_ids, &plan.desired_permission_ids).await?;
            }
            if !plan.units_unchanged {
                write_memberships(&plan.target, &plan.current_memberships, &plan.desired_memberships).await?;
            }
            // The edit is effective: the ETag validator
            // (`updated_at`) moves with it, unlike the
            // single-aspect syncs which leave the row alone.
            boxed(db::table("users").filter(col("id").eq(user_id)).update(values! {
                updated_at: laravel::now(),
            }))
            .await?;
            let tokens_revoked = revoke_tokens_of(&[user_id]).await?;

            let mut audit_events = Vec::new();
            if !plan.roles_unchanged {
                let (old_ids, old_names) = ids_and_names(&plan.current_roles);
                let (new_ids, new_names) = ids_and_names(
                    &plan
                        .desired_roles
                        .iter()
                        .map(|(id, name, _)| (*id, name.clone()))
                        .collect::<Vec<_>>(),
                );
                record_audit(
                    actor_id,
                    AuditEvent::UserRolesChanged,
                    "User",
                    user_id,
                    json!({ "role_ids": old_ids, "roles": old_names }),
                    json!({ "role_ids": new_ids, "roles": new_names }),
                    &context,
                )
                .await?;
                audit_events.push(AuditEvent::UserRolesChanged);
            }
            if !plan.permissions_unchanged {
                let (old_ids, old_names) = ids_and_names(&plan.current_permissions);
                let (new_ids, new_names) = ids_and_names(&plan.desired_permissions);
                record_audit(
                    actor_id,
                    AuditEvent::UserPermissionsChanged,
                    "User",
                    user_id,
                    json!({ "permission_ids": old_ids, "permissions": old_names }),
                    json!({ "permission_ids": new_ids, "permissions": new_names }),
                    &context,
                )
                .await?;
                audit_events.push(AuditEvent::UserPermissionsChanged);
            }
            if !plan.units_unchanged {
                record_audit(
                    actor_id,
                    AuditEvent::UserUnitsChanged,
                    "User",
                    user_id,
                    json!({ "unit_memberships": memberships_json(&plan.current_memberships_sorted) }),
                    json!({ "unit_memberships": memberships_json(&plan.desired_memberships_sorted) }),
                    &context,
                )
                .await?;
                audit_events.push(AuditEvent::UserUnitsChanged);
            }

            let target = load_user(user_id).await?.unwrap_or(plan.target);
            Ok(UserAccessSyncOutcome {
                value: target,
                changed: true,
                tokens_revoked,
                audit_events,
            })
        })
        .await
    }))
    .await
}

/// Admin password reset: new hand-set password (min 8),
/// `must_change_password` set, every API token revoked, one
/// `user.password_reset` row with no password material. Reset
/// of one's own password is not access self-edit and stays
/// possible for an admin; the self-service change flow is
/// separate.
pub fn reset_user_password<'a>(
    actor: &'a User,
    context: &'a AuditContext,
    user_id: i64,
    new_password: &'a str,
) -> BoxFuture<'a, laravel::Result<MutationOutcome<User>>> {
    Box::pin(reset_user_password_inner(actor, context, user_id, new_password))
}

async fn reset_user_password_inner(
    actor: &User,
    context: &AuditContext,
    user_id: i64,
    new_password: &str,
) -> laravel::Result<MutationOutcome<User>> {
    if let Err(error) = validate_password(new_password) {
        return refuse(error);
    }
    let password_hash = boxed(laravel::hash::make(new_password)).await?;
    let actor_id = actor.id;
    let context = context.clone();
    Box::pin(db::transaction(async move |_| {
        // Two boxed phases (guards, then writes) so neither
        // phase's frame carries the whole mutation body;
        // see the module docs. Early `return`s in either
        // phase return from this transaction closure.
        let target = Box::pin(async move {
            lock_rows("users", &sorted_unique(&[actor_id, user_id])).await?;
            let (_actor, access) = actor_access(actor_id).await?;
            if let Err(error) = access.require("manage_users") {
                return refuse(error);
            }
            guard_target_not_admin(&access, user_id).await?;
            let Some(target) = load_user(user_id).await? else {
                return refuse(GuardError::UserNotFound);
            };
            Ok::<_, laravel::Error>(target)
        })
        .await?;
        Box::pin(async move {
            let had_flag = target.must_change_password;
            boxed(db::table("users").filter(col("id").eq(user_id)).update(values! {
                password: String::from(password_hash),
                must_change_password: true,
                updated_at: laravel::now(),
            }))
            .await?;
            let tokens_revoked = revoke_tokens_of(&[user_id]).await?;
            record_audit(
                actor_id,
                AuditEvent::UserPasswordReset,
                "User",
                user_id,
                json!({ "user_id": user_id, "must_change_password": had_flag }),
                json!({ "user_id": user_id, "must_change_password": true }),
                &context,
            )
            .await?;
            let target = load_user(user_id).await?.unwrap_or(target);
            Ok(MutationOutcome {
                value: target,
                changed: true,
                tokens_revoked,
                audit_event: Some(AuditEvent::UserPasswordReset),
            })
        })
        .await
    }))
    .await
}

/// Self-service password change (task 9 of 12): the caller
/// proves the current password and sets a new one, clearing
/// `must_change_password`. One transaction: the user row is
/// locked, the current password is verified against that
/// locked fresh row (never a handler snapshot), the new hash
/// (bcrypt cost 12, `hash::make` as everywhere else) and the
/// cleared flag are written, every API token of the user —
/// the caller's current one included — is revoked, and one
/// audit row is written. The audit type reuses the web flow's
/// `password_change` (see [`AuditEvent::PasswordChanged`]);
/// old/new carry the user id and the flag transition as
/// booleans only — never a password. A deactivated (or gone)
/// account is refused like a wrong current password, so the
/// answer never distinguishes them. The throttle is the
/// handler's, like step-up: it checks the shared per-account
/// budget before calling and burns it on
/// [`GuardError::CurrentPasswordInvalid`].
pub fn change_own_password<'a>(
    actor: &'a User,
    context: &'a AuditContext,
    current_password: &'a str,
    new_password: &'a str,
) -> BoxFuture<'a, laravel::Result<MutationOutcome<User>>> {
    Box::pin(change_own_password_inner(
        actor,
        context,
        current_password,
        new_password,
    ))
}

async fn change_own_password_inner(
    actor: &User,
    context: &AuditContext,
    current_password: &str,
    new_password: &str,
) -> laravel::Result<MutationOutcome<User>> {
    if let Err(error) = validate_new_password(current_password, new_password) {
        return refuse(error);
    }
    // Hash before the transaction so the row lock is not held
    // for the new hash; the current-password verification
    // itself runs inside, against the locked row.
    let password_hash = boxed(laravel::hash::make(new_password)).await?;
    let actor_id = actor.id;
    let current_password = current_password.to_string();
    let context = context.clone();
    Box::pin(db::transaction(async move |_| {
        // Two boxed phases (guards, then writes) so neither
        // phase's frame carries the whole mutation body;
        // see the module docs. Early `return`s in either
        // phase return from this transaction closure.
        let target = Box::pin(async move {
            lock_rows("users", &[actor_id]).await?;
            let Some(target) = load_user(actor_id).await? else {
                return refuse(GuardError::CurrentPasswordInvalid);
            };
            if target.deleted_at.is_some() || !boxed(laravel::hash::check(&current_password, &target.password)).await {
                return refuse(GuardError::CurrentPasswordInvalid);
            }
            Ok::<_, laravel::Error>(target)
        })
        .await?;
        Box::pin(async move {
            let had_flag = target.must_change_password;
            boxed(db::table("users").filter(col("id").eq(actor_id)).update(values! {
                password: String::from(password_hash),
                must_change_password: false,
                updated_at: laravel::now(),
            }))
            .await?;
            let tokens_revoked = revoke_tokens_of(&[actor_id]).await?;
            record_audit(
                actor_id,
                AuditEvent::PasswordChanged,
                "User",
                actor_id,
                json!({ "user_id": actor_id, "must_change_password": had_flag }),
                json!({ "user_id": actor_id, "must_change_password": false }),
                &context,
            )
            .await?;
            let target = load_user(actor_id).await?.unwrap_or(target);
            Ok(MutationOutcome {
                value: target,
                changed: true,
                tokens_revoked,
                audit_event: Some(AuditEvent::PasswordChanged),
            })
        })
        .await
    }))
    .await
}

/// Deactivate (soft-delete) a user: login and token resolution
/// already refuse soft-deleted accounts; every API token is
/// deleted here too, in the same transaction, with one
/// `user.deactivated` row. Self-deactivation and deactivating
/// the last active admin are refused.
pub fn deactivate_user<'a>(
    actor: &'a User,
    context: &'a AuditContext,
    user_id: i64,
) -> BoxFuture<'a, laravel::Result<MutationOutcome<User>>> {
    Box::pin(deactivate_user_inner(actor, context, user_id))
}

async fn deactivate_user_inner(
    actor: &User,
    context: &AuditContext,
    user_id: i64,
) -> laravel::Result<MutationOutcome<User>> {
    let actor_id = actor.id;
    let context = context.clone();
    Box::pin(db::transaction(async move |_| {
        // Two boxed phases (guards, then writes) so neither
        // phase's frame carries the whole mutation body;
        // see the module docs. Early `return`s in either
        // phase return from this transaction closure.
        let target = Box::pin(async move {
            let (_access, target) = access_mutation_prologue(actor_id, user_id, &["manage_users"]).await?;
            if target.deleted_at.is_some() {
                return refuse(GuardError::Conflict {
                    message: "این حساب از قبل غیرفعال است.",
                });
            }
            if user_holds_admin(user_id).await? {
                ensure_last_admin_survives(user_id).await?;
            }
            Ok::<_, laravel::Error>(target)
        })
        .await?;
        Box::pin(async move {
            boxed(db::table("users").filter(col("id").eq(user_id)).update(values! {
                deleted_at: laravel::now(),
                updated_at: laravel::now(),
            }))
            .await?;
            let tokens_revoked = revoke_tokens_of(&[user_id]).await?;
            record_audit(
                actor_id,
                AuditEvent::UserDeactivated,
                "User",
                user_id,
                json!({ "user_id": user_id, "active": true }),
                json!({ "user_id": user_id, "active": false }),
                &context,
            )
            .await?;
            let target = load_user(user_id).await?.unwrap_or(target);
            Ok(MutationOutcome {
                value: target,
                changed: true,
                tokens_revoked,
                audit_event: Some(AuditEvent::UserDeactivated),
            })
        })
        .await
    }))
    .await
}

/// Restore a deactivated user. Tokens are never revived:
/// deactivation deleted them, and any stray token rows are
/// deleted here instead of becoming usable again. One
/// `user.restored` row. Restoring an already active user is
/// a no-op success (the contract): `changed: false`, no
/// audit row, no revocation — the admin reservation still
/// applies first, so a non-admin cannot use the no-op to
/// touch an admin holder.
pub fn restore_user<'a>(
    actor: &'a User,
    context: &'a AuditContext,
    user_id: i64,
) -> BoxFuture<'a, laravel::Result<MutationOutcome<User>>> {
    Box::pin(restore_user_inner(actor, context, user_id))
}

async fn restore_user_inner(
    actor: &User,
    context: &AuditContext,
    user_id: i64,
) -> laravel::Result<MutationOutcome<User>> {
    let actor_id = actor.id;
    let context = context.clone();
    Box::pin(db::transaction(async move |_| {
        // Two boxed phases (guards, then writes) so neither
        // phase's frame carries the whole mutation body;
        // see the module docs. Early `return`s in either
        // phase return from this transaction closure.
        let (target, already_active) = Box::pin(async move {
            lock_rows("users", &sorted_unique(&[actor_id, user_id])).await?;
            let (_actor, access) = actor_access(actor_id).await?;
            if let Err(error) = access.require("manage_users") {
                return refuse(error);
            }
            guard_target_not_admin(&access, user_id).await?;
            let Some(target) = load_user(user_id).await? else {
                return refuse(GuardError::UserNotFound);
            };
            let already_active = target.deleted_at.is_none();
            Ok::<_, laravel::Error>((target, already_active))
        })
        .await?;
        Box::pin(async move {
            if already_active {
                return Ok(MutationOutcome::unchanged(target));
            }
            boxed(db::table("users").filter(col("id").eq(user_id)).update(values! {
                deleted_at: Option::<laravel::time::Timestamp>::None,
                updated_at: laravel::now(),
            }))
            .await?;
            let tokens_revoked = revoke_tokens_of(&[user_id]).await?;
            record_audit(
                actor_id,
                AuditEvent::UserRestored,
                "User",
                user_id,
                json!({ "user_id": user_id, "active": false }),
                json!({ "user_id": user_id, "active": true }),
                &context,
            )
            .await?;
            let target = load_user(user_id).await?.unwrap_or(target);
            Ok(MutationOutcome {
                value: target,
                changed: true,
                tokens_revoked,
                audit_event: Some(AuditEvent::UserRestored),
            })
        })
        .await
    }))
    .await
}

// ---------------------------------------------------------------------
// Role and permission mutations. Roles/permissions are global
// (no unit scope); the `manage_roles` gate, the ceiling delta
// and the reservations are the whole guard set.
// ---------------------------------------------------------------------

/// Full desired role state for create/update: name, Persian
/// label and the complete permission set.
pub struct RoleInput {
    pub name: String,
    pub label: Option<String>,
    pub permission_ids: Vec<i64>,
}

/// Full desired permission state for create/update.
pub struct PermissionInput {
    pub name: String,
    pub label: Option<String>,
}

/// A role/permission row's name and label, `None` when the
/// row is missing or under another guard.
type NamedRowState = Option<(String, Option<String>)>;

fn named_row_state<'a>(table: &'a str, id: i64) -> BoxFuture<'a, laravel::Result<NamedRowState>> {
    Box::pin(named_row_state_inner(table, id))
}

async fn named_row_state_inner(table: &str, id: i64) -> laravel::Result<NamedRowState> {
    let guard: Option<String> = boxed(db::table(table).filter(col("id").eq(id)).value("guard_name")).await?;
    if guard.as_deref() != Some(GUARD) {
        return Ok(None);
    }
    let name: Option<String> = boxed(db::table(table).filter(col("id").eq(id)).value("name")).await?;
    let label: Option<String> = boxed(db::table(table).filter(col("id").eq(id)).value("label")).await?;
    Ok(name.map(|name| (name, label)))
}

fn name_taken<'a>(table: &'a str, name: &'a str, except_id: Option<i64>) -> BoxFuture<'a, laravel::Result<bool>> {
    Box::pin(name_taken_inner(table, name, except_id))
}

async fn name_taken_inner(table: &str, name: &str, except_id: Option<i64>) -> laravel::Result<bool> {
    let ids: Vec<i64> = boxed(
        db::table(table)
            .filter(col("name").eq(name.to_string()) & col("guard_name").eq(GUARD))
            .pluck("id"),
    )
    .await?;
    Ok(ids.iter().any(|id| Some(*id) != except_id))
}

/// Advisory-lock key serializing role/permission name writes
/// (upstream-sync task 4 of 6). Arbitrary and fixed, distinct
/// from the unit-hierarchy key in `support::access`: the
/// cross-name check below reads the *other* table, so row locks
/// on the edited row cannot stop a concurrent role-create and
/// permission-create with the same new name from both passing;
/// serializing the four name mutations (rare admin operations)
/// makes check-then-write atomic.
const NAME_NAMESPACE_LOCK_KEY: i64 = 8_229_238_597;

/// Take the name-namespace advisory lock. Must run inside
/// `db::transaction`, first, before any row lock, in all four
/// name mutations, so their lock order cannot cycle.
fn lock_name_namespace() -> BoxFuture<'static, laravel::Result<()>> {
    Box::pin(lock_name_namespace_inner())
}

async fn lock_name_namespace_inner() -> laravel::Result<()> {
    let key = NAME_NAMESPACE_LOCK_KEY;
    boxed(db::query!("SELECT pg_advisory_xact_lock({key}) AS locked").select()).await?;
    Ok(())
}

/// Refuse `name` when the other name space already uses it
/// (upstream-sync task 4 of 6, h-dashboard #2318): creating or
/// renaming a role to an existing permission's name
/// (`other_table = "permissions"`), or a permission to an
/// existing role's name (`other_table = "roles"`). Compared
/// trimmed and case-insensitively against the live table —
/// `Organization` as a role name is the same confusion as
/// `organization` — while a merely similar name stays allowed.
/// Caller must hold the name-namespace lock inside the
/// mutation transaction.
fn ensure_name_not_cross_reserved<'a>(other_table: &'a str, name: &'a str) -> BoxFuture<'a, laravel::Result<()>> {
    Box::pin(ensure_name_not_cross_reserved_inner(other_table, name))
}

async fn ensure_name_not_cross_reserved_inner(other_table: &str, name: &str) -> laravel::Result<()> {
    let existing: Vec<String> = boxed(db::table(other_table).filter(col("guard_name").eq(GUARD)).pluck("name")).await?;
    let candidate = name.trim();
    if let Some(conflict) = existing
        .iter()
        .find(|existing| existing.trim().eq_ignore_ascii_case(candidate))
    {
        return refuse(GuardError::CrossReservedName {
            name: conflict.clone(),
            is_permission_name: other_table == "permissions",
        });
    }
    Ok(())
}

/// Create a role with its permission set. Needs `manage_roles`;
/// a non-admin may not use the name `admin`, nobody may use an
/// existing permission's name (#2318), and every included
/// permission must pass the ceiling (all of them are additions
/// against an empty current set). One `role.created` row; no
/// holders exist yet, so nothing is revoked.
pub fn create_role<'a>(
    actor: &'a User,
    context: &'a AuditContext,
    input: RoleInput,
) -> BoxFuture<'a, laravel::Result<MutationOutcome<Role>>> {
    Box::pin(create_role_inner(actor, context, input))
}

async fn create_role_inner(
    actor: &User,
    context: &AuditContext,
    input: RoleInput,
) -> laravel::Result<MutationOutcome<Role>> {
    let actor_id = actor.id;
    let context = context.clone();
    Box::pin(db::transaction(async move |_| {
        // Two boxed phases (guards, then writes) so neither
        // phase's frame carries the whole mutation body;
        // see the module docs. Early `return`s in either
        // phase return from this transaction closure.
        let (name, label, permissions) = Box::pin(async move {
            lock_name_namespace().await?;
            lock_rows("users", &[actor_id]).await?;
            let (_actor, access) = actor_access(actor_id).await?;
            if let Err(error) = access.require("manage_roles") {
                return refuse(error);
            }
            let name = match validate_name(&input.name) {
                Ok(name) => name,
                Err(error) => return refuse(error),
            };
            if name == ADMIN_ROLE && !access.is_admin {
                return refuse(GuardError::AdminReserved);
            }
            if name_taken("roles", &name, None).await? {
                return refuse(GuardError::Conflict {
                    message: "نقشی با این نام از قبل وجود دارد.",
                });
            }
            ensure_name_not_cross_reserved("permissions", &name).await?;
            let permissions = resolve_permissions(&input.permission_ids).await?;
            let added: BTreeSet<String> = permissions.iter().map(|(_, name)| name.clone()).collect();
            if let Err(error) = check_permission_ceiling(&access, &added) {
                return refuse(error);
            }
            let label = normalize_label(input.label);

            Ok::<_, laravel::Error>((name, label, permissions))
        })
        .await?;
        Box::pin(async move {
            let registrar = boxed(laravel::resolve::<PermissionRegistrar>()).await?;
            let role = boxed(registrar.create_role(&name, GUARD, None)).await?;
            boxed(
                db::table("roles")
                    .filter(col("id").eq(role.id))
                    .update(values! { label: label.clone() }),
            )
            .await?;
            if !permissions.is_empty() {
                boxed(
                    boxed(registrar.role(&role))
                        .await?
                        .sync_permissions(permissions.iter().map(|(id, _)| *id).collect::<Vec<_>>()),
                )
                .await?;
            }
            let (permission_ids, permission_names) = ids_and_names(&permissions);
            record_audit(
                actor_id,
                AuditEvent::RoleCreated,
                "Role",
                role.id,
                json!({}),
                json!({
                    "role_id": role.id,
                    "name": name,
                    "label_present": label.is_some(),
                    "permission_ids": permission_ids,
                    "permissions": permission_names,
                }),
                &context,
            )
            .await?;
            Ok(MutationOutcome {
                value: role,
                changed: true,
                tokens_revoked: 0,
                audit_event: Some(AuditEvent::RoleCreated),
            })
        })
        .await
    }))
    .await
}

/// Replace a role's name, label and permission set (full-sync).
/// A non-admin may not edit the `admin` role at all; nobody may
/// rename it or strip `manage_users`/`manage_roles` from it,
/// and renaming into an existing permission's name is refused
/// (#2318; keeping the current name is grandfathered).
/// Added permissions pass the ceiling delta, so removing or
/// keeping permissions above the actor's ceiling is allowed.
/// Only a permission-set change revokes holders' tokens; a
/// rename/label edit is neutral. One `role.updated` row.
pub fn update_role<'a>(
    actor: &'a User,
    context: &'a AuditContext,
    role_id: i64,
    input: RoleInput,
) -> BoxFuture<'a, laravel::Result<MutationOutcome<Role>>> {
    Box::pin(update_role_inner(actor, context, role_id, input))
}

async fn update_role_inner(
    actor: &User,
    context: &AuditContext,
    role_id: i64,
    input: RoleInput,
) -> laravel::Result<MutationOutcome<Role>> {
    let actor_id = actor.id;
    let context = context.clone();
    Box::pin(db::transaction(async move |_| {
        // Two boxed phases (guards, then writes) so neither
        // phase's frame carries the whole mutation body;
        // see the module docs. Early `return`s in either
        // phase return from this transaction closure.
        let (
            current_name,
            current_label,
            name,
            label,
            desired_permissions,
            current_permissions,
            desired_permission_ids,
            permissions_changed,
        ) = Box::pin(async move {
            lock_name_namespace().await?;
            lock_rows("users", &[actor_id]).await?;
            lock_rows("roles", &[role_id]).await?;
            let (_actor, access) = actor_access(actor_id).await?;
            if let Err(error) = access.require("manage_roles") {
                return refuse(error);
            }
            let Some((current_name, current_label)) = named_row_state("roles", role_id).await? else {
                return refuse(GuardError::RoleNotFound);
            };
            if current_name == ADMIN_ROLE && !access.is_admin {
                return refuse(GuardError::AdminReserved);
            }
            let name = match validate_name(&input.name) {
                Ok(name) => name,
                Err(error) => return refuse(error),
            };
            if current_name == ADMIN_ROLE && name != ADMIN_ROLE {
                return refuse(GuardError::ReservedName { name: current_name });
            }
            if name == ADMIN_ROLE && current_name != ADMIN_ROLE {
                return refuse(if access.is_admin {
                    GuardError::ReservedName { name }
                } else {
                    GuardError::AdminReserved
                });
            }
            if name_taken("roles", &name, Some(role_id)).await? {
                return refuse(GuardError::Conflict {
                    message: "نقشی با این نام از قبل وجود دارد.",
                });
            }
            if name != current_name {
                // #2318: renaming into a permission's name is
                // refused; keeping the current name (a neutral
                // label/permission edit of a legacy colliding
                // role) is grandfathered.
                ensure_name_not_cross_reserved("permissions", &name).await?;
            }
            let label = normalize_label(input.label);
            if current_name == ADMIN_ROLE && label != current_label {
                // Contract (task 7): the admin role can be
                // neither renamed nor relabelled by anyone.
                return refuse(GuardError::ReservedName {
                    name: current_name.clone(),
                });
            }
            let desired_permissions = resolve_permissions(&input.permission_ids).await?;
            let current_permission_ids = permission_ids_of_role(role_id).await?;
            let current_permissions = names_of("permissions", &current_permission_ids).await?;
            let desired_permission_ids: Vec<i64> = desired_permissions.iter().map(|(id, _)| *id).collect();
            let permissions_changed = desired_permission_ids != current_permission_ids;
            if permissions_changed {
                let added: BTreeSet<String> = desired_permissions
                    .iter()
                    .filter(|(id, _)| !current_permission_ids.contains(id))
                    .map(|(_, name)| name.clone())
                    .collect();
                if let Err(error) = check_permission_ceiling(&access, &added) {
                    return refuse(error);
                }
                if current_name == ADMIN_ROLE {
                    // Contract (task 7): the admin role's
                    // permission set cannot be changed at all,
                    // by anyone — the reserved-permission check
                    // below stays as the narrower refusal.
                    return refuse(GuardError::ReservedName {
                        name: current_name.clone(),
                    });
                }
                if role_holder_ids(role_id).await?.contains(&actor_id) {
                    // Task 11 of 12: changing the permission
                    // set of a role the actor holds edits the
                    // actor's own effective access.
                    return refuse(GuardError::SelfEdit);
                }
                if current_name == ADMIN_ROLE {
                    for reserved in RESERVED_PERMISSIONS {
                        if !desired_permissions.iter().any(|(_, name)| name == reserved) {
                            return refuse(GuardError::ReservedName {
                                name: reserved.to_string(),
                            });
                        }
                    }
                }
            }

            Ok::<_, laravel::Error>((
                current_name,
                current_label,
                name,
                label,
                desired_permissions,
                current_permissions,
                desired_permission_ids,
                permissions_changed,
            ))
        })
        .await?;
        Box::pin(async move {
            let registrar = boxed(laravel::resolve::<PermissionRegistrar>()).await?;
            let role = boxed(registrar.find_role(role_id, GUARD, None)).await?;
            if name == current_name && label == current_label && !permissions_changed {
                return Ok(MutationOutcome::unchanged(role));
            }

            if name != current_name || label != current_label {
                boxed(db::table("roles").filter(col("id").eq(role_id)).update(values! {
                    name: name.clone(),
                    label: label.clone(),
                    updated_at: laravel::now(),
                }))
                .await?;
                boxed(
                    db::table("role_assignments")
                        .filter(col("role_id").eq(role_id))
                        .update(values! {
                            role_name: name.clone(),
                            role_label: label.clone(),
                            updated_at: laravel::now(),
                        }),
                )
                .await?;
            }
            let mut tokens_revoked = 0;
            if permissions_changed {
                // The ETag validator moves with an effective
                // permission change too, not only rename/relabel.
                boxed(
                    db::table("roles")
                        .filter(col("id").eq(role_id))
                        .update(values! { updated_at: laravel::now() }),
                )
                .await?;
                let holders = role_holder_ids(role_id).await?;
                boxed(
                    boxed(registrar.role(&role))
                        .await?
                        .sync_permissions(desired_permission_ids.clone()),
                )
                .await?;
                tokens_revoked = revoke_tokens_of(&holders).await?;
            }
            let (old_ids, old_names) = ids_and_names(&current_permissions);
            let (new_ids, new_names) = ids_and_names(&desired_permissions);
            record_audit(
                actor_id,
                AuditEvent::RoleUpdated,
                "Role",
                role_id,
                json!({
                    "role_id": role_id,
                    "name": current_name,
                    "label_present": current_label.is_some(),
                    "permission_ids": old_ids,
                    "permissions": old_names,
                }),
                json!({
                    "role_id": role_id,
                    "name": name,
                    "label_present": label.is_some(),
                    "permission_ids": new_ids,
                    "permissions": new_names,
                }),
                &context,
            )
            .await?;
            let role = boxed(registrar.find_role(role_id, GUARD, None)).await?;
            Ok(MutationOutcome {
                value: role,
                changed: true,
                tokens_revoked,
                audit_event: Some(AuditEvent::RoleUpdated),
            })
        })
        .await
    }))
    .await
}

/// Delete a role. The `admin` role is undeletable by anyone
/// (a non-admin is refused by the reservation first). Holders
/// lose the role's permissions, so their tokens are revoked in
/// the same transaction. One `role.deleted` row.
pub fn delete_role<'a>(
    actor: &'a User,
    context: &'a AuditContext,
    role_id: i64,
) -> BoxFuture<'a, laravel::Result<MutationOutcome<()>>> {
    Box::pin(delete_role_inner(actor, context, role_id))
}

async fn delete_role_inner(actor: &User, context: &AuditContext, role_id: i64) -> laravel::Result<MutationOutcome<()>> {
    let actor_id = actor.id;
    let context = context.clone();
    Box::pin(db::transaction(async move |_| {
        // Two boxed phases (guards, then writes) so neither
        // phase's frame carries the whole mutation body;
        // see the module docs. Early `return`s in either
        // phase return from this transaction closure.
        let (name, label, permissions, holders) = Box::pin(async move {
            lock_rows("users", &[actor_id]).await?;
            lock_rows("roles", &[role_id]).await?;
            let (_actor, access) = actor_access(actor_id).await?;
            if let Err(error) = access.require("manage_roles") {
                return refuse(error);
            }
            let Some((name, label)) = named_row_state("roles", role_id).await? else {
                return refuse(GuardError::RoleNotFound);
            };
            if name == ADMIN_ROLE {
                return refuse(if access.is_admin {
                    GuardError::ReservedName { name }
                } else {
                    GuardError::AdminReserved
                });
            }
            let permission_ids = permission_ids_of_role(role_id).await?;
            let permissions = names_of("permissions", &permission_ids).await?;
            // Contract (task 7): a non-admin cannot delete a
            // role carrying a privilege they do not hold.
            let carried: BTreeSet<String> = permissions.iter().map(|(_, name)| name.clone()).collect();
            if let Err(error) = check_permission_ceiling(&access, &carried) {
                return refuse(error);
            }
            let holders = role_holder_ids(role_id).await?;
            if holders.contains(&actor_id) {
                // Task 11 of 12: deleting a held role removes
                // the actor's own access.
                return refuse(GuardError::SelfEdit);
            }

            Ok::<_, laravel::Error>((name, label, permissions, holders))
        })
        .await?;
        Box::pin(async move {
            let registrar = boxed(laravel::resolve::<PermissionRegistrar>()).await?;
            let role = boxed(registrar.find_role(role_id, GUARD, None)).await?;
            boxed(registrar.delete_role(&role)).await?;
            // Deleting ends every assignment; the records stay
            // as history with their name/label snapshots.
            boxed(
                db::table("role_assignments")
                    .filter(col("role_id").eq(role_id) & col("ended_at").is_null())
                    .update(values! {
                        ended_at: laravel::now(),
                        ended_by_user_id: actor_id,
                        updated_at: laravel::now(),
                    }),
            )
            .await?;
            let tokens_revoked = revoke_tokens_of(&holders).await?;
            let (permission_ids, permission_names) = ids_and_names(&permissions);
            record_audit(
                actor_id,
                AuditEvent::RoleDeleted,
                "Role",
                role_id,
                json!({
                    "role_id": role_id,
                    "name": name,
                    "label_present": label.is_some(),
                    "permission_ids": permission_ids,
                    "permissions": permission_names,
                    "holder_user_ids": holders,
                }),
                json!({}),
                &context,
            )
            .await?;
            Ok(MutationOutcome {
                value: (),
                changed: true,
                tokens_revoked,
                audit_event: Some(AuditEvent::RoleDeleted),
            })
        })
        .await
    }))
    .await
}

/// Create a permission. Admin-role only: a new permission is a
/// new privilege definition, so `manage_roles` alone is not
/// enough; an existing role's name is refused (#2318,
/// symmetric). One `permission.created` row; nobody holds it
/// yet.
pub fn create_permission<'a>(
    actor: &'a User,
    context: &'a AuditContext,
    input: PermissionInput,
) -> BoxFuture<'a, laravel::Result<MutationOutcome<Permission>>> {
    Box::pin(create_permission_inner(actor, context, input))
}

async fn create_permission_inner(
    actor: &User,
    context: &AuditContext,
    input: PermissionInput,
) -> laravel::Result<MutationOutcome<Permission>> {
    let actor_id = actor.id;
    let context = context.clone();
    Box::pin(db::transaction(async move |_| {
        // Two boxed phases (guards, then writes) so neither
        // phase's frame carries the whole mutation body;
        // see the module docs. Early `return`s in either
        // phase return from this transaction closure.
        let (name, label) = Box::pin(async move {
            lock_name_namespace().await?;
            lock_rows("users", &[actor_id]).await?;
            let (_actor, access) = actor_access(actor_id).await?;
            if !access.is_admin {
                return refuse(GuardError::PermissionAdminOnly);
            }
            let name = match validate_name(&input.name) {
                Ok(name) => name,
                Err(error) => return refuse(error),
            };
            if name_taken("permissions", &name, None).await? {
                return refuse(GuardError::Conflict {
                    message: "مجوزی با این نام از قبل وجود دارد.",
                });
            }
            ensure_name_not_cross_reserved("roles", &name).await?;
            let label = normalize_label(input.label);

            Ok::<_, laravel::Error>((name, label))
        })
        .await?;
        Box::pin(async move {
            let registrar = boxed(laravel::resolve::<PermissionRegistrar>()).await?;
            let permission = boxed(registrar.create_permission(&name, GUARD)).await?;
            boxed(
                db::table("permissions")
                    .filter(col("id").eq(permission.id))
                    .update(values! { label: label.clone() }),
            )
            .await?;
            record_audit(
                actor_id,
                AuditEvent::PermissionCreated,
                "Permission",
                permission.id,
                json!({}),
                json!({
                    "permission_id": permission.id,
                    "name": name,
                    "label_present": label.is_some(),
                }),
                &context,
            )
            .await?;
            Ok(MutationOutcome {
                value: permission,
                changed: true,
                tokens_revoked: 0,
                audit_event: Some(AuditEvent::PermissionCreated),
            })
        })
        .await
    }))
    .await
}

/// Replace a permission's name and label. A rename is
/// admin-role only and revokes every holder's tokens (the
/// ability projection names permissions); a label-only edit
/// needs `manage_roles` and revokes nothing. Reserved
/// permissions are unrenamable by anyone, and renaming into
/// an existing role's name is refused (#2318, symmetric; a
/// label-only edit keeping the name is grandfathered). One
/// `permission.updated` row.
pub fn update_permission<'a>(
    actor: &'a User,
    context: &'a AuditContext,
    permission_id: i64,
    input: PermissionInput,
) -> BoxFuture<'a, laravel::Result<MutationOutcome<Permission>>> {
    Box::pin(update_permission_inner(actor, context, permission_id, input))
}

async fn update_permission_inner(
    actor: &User,
    context: &AuditContext,
    permission_id: i64,
    input: PermissionInput,
) -> laravel::Result<MutationOutcome<Permission>> {
    let actor_id = actor.id;
    let context = context.clone();
    Box::pin(db::transaction(async move |_| {
        // Two boxed phases (guards, then writes) so neither
        // phase's frame carries the whole mutation body;
        // see the module docs. Early `return`s in either
        // phase return from this transaction closure.
        let (current_name, current_label, name, label, renamed) = Box::pin(async move {
            lock_name_namespace().await?;
            lock_rows("users", &[actor_id]).await?;
            lock_rows("permissions", &[permission_id]).await?;
            let (_actor, access) = actor_access(actor_id).await?;
            let Some((current_name, current_label)) = named_row_state("permissions", permission_id).await? else {
                return refuse(GuardError::PermissionNotFound);
            };
            let name = match validate_name(&input.name) {
                Ok(name) => name,
                Err(error) => return refuse(error),
            };
            let label = normalize_label(input.label);
            let renamed = name != current_name;
            if renamed {
                if RESERVED_PERMISSIONS.contains(&current_name.as_str())
                    || RESERVED_PERMISSIONS.contains(&name.as_str())
                {
                    return refuse(GuardError::ReservedName { name: current_name });
                }
                if !access.is_admin {
                    return refuse(GuardError::PermissionAdminOnly);
                }
                if name_taken("permissions", &name, Some(permission_id)).await? {
                    return refuse(GuardError::Conflict {
                        message: "مجوزی با این نام از قبل وجود دارد.",
                    });
                }
                ensure_name_not_cross_reserved("roles", &name).await?;
            } else if let Err(error) = access.require("manage_roles") {
                return refuse(error);
            }

            Ok::<_, laravel::Error>((current_name, current_label, name, label, renamed))
        })
        .await?;
        Box::pin(async move {
            let registrar = boxed(laravel::resolve::<PermissionRegistrar>()).await?;
            let permission = boxed(registrar.find_permission(permission_id, GUARD)).await?;
            if !renamed && label == current_label {
                return Ok(MutationOutcome::unchanged(permission));
            }

            let holders = if renamed {
                permission_holder_ids(permission_id).await?
            } else {
                Vec::new()
            };
            boxed(
                db::table("permissions")
                    .filter(col("id").eq(permission_id))
                    .update(values! {
                        name: name.clone(),
                        label: label.clone(),
                        updated_at: laravel::now(),
                    }),
            )
            .await?;
            boxed(
                db::table("permission_grants")
                    .filter(col("permission_id").eq(permission_id))
                    .update(values! {
                        permission_name: name.clone(),
                        permission_label: label.clone(),
                        updated_at: laravel::now(),
                    }),
            )
            .await?;
            let tokens_revoked = revoke_tokens_of(&holders).await?;
            record_audit(
                actor_id,
                AuditEvent::PermissionUpdated,
                "Permission",
                permission_id,
                json!({
                    "permission_id": permission_id,
                    "name": current_name,
                    "label_present": current_label.is_some(),
                }),
                json!({
                    "permission_id": permission_id,
                    "name": name,
                    "label_present": label.is_some(),
                }),
                &context,
            )
            .await?;
            let permission = boxed(registrar.find_permission(permission_id, GUARD)).await?;
            Ok(MutationOutcome {
                value: permission,
                changed: true,
                tokens_revoked,
                audit_event: Some(AuditEvent::PermissionUpdated),
            })
        })
        .await
    }))
    .await
}

/// Delete a permission. Admin-role only, and the reserved
/// permissions are undeletable by anyone. Every holder —
/// direct or through a role — has their tokens revoked in the
/// same transaction. One `permission.deleted` row.
pub fn delete_permission<'a>(
    actor: &'a User,
    context: &'a AuditContext,
    permission_id: i64,
) -> BoxFuture<'a, laravel::Result<MutationOutcome<()>>> {
    Box::pin(delete_permission_inner(actor, context, permission_id))
}

async fn delete_permission_inner(
    actor: &User,
    context: &AuditContext,
    permission_id: i64,
) -> laravel::Result<MutationOutcome<()>> {
    let actor_id = actor.id;
    let context = context.clone();
    Box::pin(db::transaction(async move |_| {
        // Two boxed phases (guards, then writes) so neither
        // phase's frame carries the whole mutation body;
        // see the module docs. Early `return`s in either
        // phase return from this transaction closure.
        let (name, label, holders) = Box::pin(async move {
            lock_rows("users", &[actor_id]).await?;
            lock_rows("permissions", &[permission_id]).await?;
            let (_actor, access) = actor_access(actor_id).await?;
            let Some((name, label)) = named_row_state("permissions", permission_id).await? else {
                return refuse(GuardError::PermissionNotFound);
            };
            if RESERVED_PERMISSIONS.contains(&name.as_str()) {
                return refuse(GuardError::ReservedName { name });
            }
            if !access.is_admin {
                return refuse(GuardError::PermissionAdminOnly);
            }
            let holders = permission_holder_ids(permission_id).await?;

            Ok::<_, laravel::Error>((name, label, holders))
        })
        .await?;
        Box::pin(async move {
            let registrar = boxed(laravel::resolve::<PermissionRegistrar>()).await?;
            let permission = boxed(registrar.find_permission(permission_id, GUARD)).await?;
            boxed(registrar.delete_permission(&permission)).await?;
            boxed(
                db::table("permission_grants")
                    .filter(col("permission_id").eq(permission_id) & col("ended_at").is_null())
                    .update(values! {
                        ended_at: laravel::now(),
                        ended_by_user_id: actor_id,
                        updated_at: laravel::now(),
                    }),
            )
            .await?;
            let tokens_revoked = revoke_tokens_of(&holders).await?;
            record_audit(
                actor_id,
                AuditEvent::PermissionDeleted,
                "Permission",
                permission_id,
                json!({
                    "permission_id": permission_id,
                    "name": name,
                    "label_present": label.is_some(),
                    "holder_user_ids": holders,
                }),
                json!({}),
                &context,
            )
            .await?;
            Ok(MutationOutcome {
                value: (),
                changed: true,
                tokens_revoked,
                audit_event: Some(AuditEvent::PermissionDeleted),
            })
        })
        .await
    }))
    .await
}

// ---------------------------------------------------------------------
// Event-sourced assignment/grant operations (task 7 of 12).
// Organizational scope is the handler's check before calling
// (out-of-scope target is the identical 404); step-up is the
// handler's too (creating needs it, ending does not). Every
// guard below is judged in the transaction on locked rows,
// the pivot and the event record change together, the
// target's tokens are revoked (effective change), and one
// audit row is written — any refusal rolls all of it back.
// ---------------------------------------------------------------------

/// Assign one role to a user as an event record. Dual gate
/// (`manage_users` + `manage_roles`), no self-assignment, a
/// non-admin assigns neither `admin` nor a role above their
/// ceiling, and an already-held role (pivot or active record)
/// is `ROLE_ASSIGNMENT_CONFLICT`. Returns the assignment id.
pub fn create_role_assignment<'a>(
    actor: &'a User,
    context: &'a AuditContext,
    user_id: i64,
    role_id: i64,
    reason: Option<String>,
) -> BoxFuture<'a, laravel::Result<MutationOutcome<i64>>> {
    Box::pin(create_role_assignment_inner(actor, context, user_id, role_id, reason))
}

async fn create_role_assignment_inner(
    actor: &User,
    context: &AuditContext,
    user_id: i64,
    role_id: i64,
    reason: Option<String>,
) -> laravel::Result<MutationOutcome<i64>> {
    let actor_id = actor.id;
    let context = context.clone();
    Box::pin(db::transaction(async move |_| {
        let (target, role_name) = Box::pin(async move {
            let (access, target) =
                access_mutation_prologue(actor_id, user_id, &["manage_users", "manage_roles"]).await?;
            if target.deleted_at.is_some() {
                return refuse(GuardError::UserNotFound);
            }
            let roles = resolve_roles(&[role_id]).await?;
            let (_, role_name, role_permissions) = &roles[0];
            if let Err(error) = check_role_ceiling(&access, role_name, role_permissions) {
                return refuse(error);
            }
            if role_ids_of_user(user_id).await?.contains(&role_id) {
                return refuse(GuardError::RoleAssignmentConflict);
            }
            let active: Option<i64> = boxed(
                db::table("role_assignments")
                    .filter(col("user_id").eq(user_id) & col("role_id").eq(role_id) & col("ended_at").is_null())
                    .lock_for_update()
                    .value("id"),
            )
            .await?;
            if active.is_some() {
                return refuse(GuardError::RoleAssignmentConflict);
            }
            Ok::<_, laravel::Error>((target, role_name.clone()))
        })
        .await?;
        Box::pin(async move {
            let registrar = boxed(laravel::resolve::<PermissionRegistrar>()).await?;
            boxed(registrar.for_model(&target)?.assign_role(role_id)).await?;
            let assignment_id = start_role_assignment_record(actor_id, user_id, role_id, reason.as_deref()).await?;
            let tokens_revoked = revoke_tokens_of(&[user_id]).await?;
            record_audit(
                actor_id,
                AuditEvent::RoleAssignmentCreated,
                "User",
                user_id,
                json!({}),
                json!({
                    "user_id": user_id,
                    "assignment_id": assignment_id,
                    "role_id": role_id,
                    "role": role_name,
                    "reason_present": reason.is_some(),
                }),
                &context,
            )
            .await?;
            Ok(MutationOutcome {
                value: assignment_id,
                changed: true,
                tokens_revoked,
                audit_event: Some(AuditEvent::RoleAssignmentCreated),
            })
        })
        .await
    }))
    .await
}

/// End one role assignment: the record stays with `ended_at`
/// and who ended it, the pivot row goes, tokens are revoked.
/// Dual gate, nobody ends their own assignment, a non-admin
/// does not end an admin holder's assignment, the last active
/// admin's `admin` assignment cannot end, and ending an
/// already-ended assignment is `ROLE_ASSIGNMENT_CONFLICT`.
/// A missing assignment is `UserNotFound` (the handler's
/// identical 404 — scope was already judged there).
/// Returns `(user_id, assignment_id)`.
pub fn end_role_assignment<'a>(
    actor: &'a User,
    context: &'a AuditContext,
    assignment_id: i64,
    reason: Option<String>,
) -> BoxFuture<'a, laravel::Result<MutationOutcome<(i64, i64)>>> {
    Box::pin(end_role_assignment_inner(actor, context, assignment_id, reason))
}

async fn end_role_assignment_inner(
    actor: &User,
    context: &AuditContext,
    assignment_id: i64,
    reason: Option<String>,
) -> laravel::Result<MutationOutcome<(i64, i64)>> {
    let actor_id = actor.id;
    let context = context.clone();
    Box::pin(db::transaction(async move |_| {
        let (target, user_id, role_id, role_name) = Box::pin(async move {
            lock_rows("role_assignments", &[assignment_id]).await?;
            let user_id: Option<i64> = boxed(
                db::table("role_assignments")
                    .filter(col("id").eq(assignment_id))
                    .value("user_id"),
            )
            .await?;
            let Some(user_id) = user_id else {
                return refuse(GuardError::UserNotFound);
            };
            let role_id: i64 = boxed(
                db::table("role_assignments")
                    .filter(col("id").eq(assignment_id))
                    .value("role_id"),
            )
            .await?
            .unwrap_or(0);
            let role_name: String = boxed(
                db::table("role_assignments")
                    .filter(col("id").eq(assignment_id))
                    .value("role_name"),
            )
            .await?
            .unwrap_or_default();
            let ended: Option<laravel::time::Timestamp> = boxed(
                db::table("role_assignments")
                    .filter(col("id").eq(assignment_id))
                    .value("ended_at"),
            )
            .await?;
            let (access, target) =
                access_mutation_prologue(actor_id, user_id, &["manage_users", "manage_roles"]).await?;
            let _ = access;
            if ended.is_some() {
                return refuse(GuardError::RoleAssignmentConflict);
            }
            if role_name == ADMIN_ROLE && target.deleted_at.is_none() {
                ensure_last_admin_survives(user_id).await?;
            }
            Ok::<_, laravel::Error>((target, user_id, role_id, role_name))
        })
        .await?;
        Box::pin(async move {
            let registrar = boxed(laravel::resolve::<PermissionRegistrar>()).await?;
            // The role may already be deleted (its assignments
            // were ended then, so this is unreachable for a
            // live record); removing a missing pivot is a
            // no-op either way.
            let _ = boxed(registrar.for_model(&target)?.remove_role(role_id)).await;
            end_role_assignment_record(actor_id, user_id, role_id, reason.clone()).await?;
            let tokens_revoked = revoke_tokens_of(&[user_id]).await?;
            record_audit(
                actor_id,
                AuditEvent::RoleAssignmentEnded,
                "User",
                user_id,
                json!({
                    "user_id": user_id,
                    "assignment_id": assignment_id,
                    "role_id": role_id,
                    "role": role_name,
                }),
                json!({
                    "user_id": user_id,
                    "assignment_id": assignment_id,
                    "role_id": role_id,
                    "role": role_name,
                    "reason_present": reason.is_some(),
                }),
                &context,
            )
            .await?;
            Ok(MutationOutcome {
                value: (user_id, assignment_id),
                changed: true,
                tokens_revoked,
                audit_event: Some(AuditEvent::RoleAssignmentEnded),
            })
        })
        .await
    }))
    .await
}

/// Grant one direct permission to a user as an event record.
/// Dual gate, no self-grant, the ceiling judges the added
/// permission, an already-held permission is `CONFLICT`, an
/// unknown one `PERMISSION_NOT_FOUND`. Returns the grant id.
pub fn create_permission_grant<'a>(
    actor: &'a User,
    context: &'a AuditContext,
    user_id: i64,
    permission_id: i64,
    reason: Option<String>,
) -> BoxFuture<'a, laravel::Result<MutationOutcome<i64>>> {
    Box::pin(create_permission_grant_inner(
        actor,
        context,
        user_id,
        permission_id,
        reason,
    ))
}

async fn create_permission_grant_inner(
    actor: &User,
    context: &AuditContext,
    user_id: i64,
    permission_id: i64,
    reason: Option<String>,
) -> laravel::Result<MutationOutcome<i64>> {
    let actor_id = actor.id;
    let context = context.clone();
    Box::pin(db::transaction(async move |_| {
        let (target, permission_name) = Box::pin(async move {
            let (access, target) =
                access_mutation_prologue(actor_id, user_id, &["manage_users", "manage_roles"]).await?;
            if target.deleted_at.is_some() {
                return refuse(GuardError::UserNotFound);
            }
            let permissions = resolve_permissions(&[permission_id]).await?;
            let permission_name = permissions[0].1.clone();
            let added: BTreeSet<String> = [permission_name.clone()].into_iter().collect();
            if let Err(error) = check_permission_ceiling(&access, &added) {
                return refuse(error);
            }
            if direct_permission_ids_of_user(user_id).await?.contains(&permission_id) {
                return refuse(GuardError::Conflict {
                    message: "این مجوز مستقیم از قبل برای کاربر فعال است.",
                });
            }
            let active: Option<i64> = boxed(
                db::table("permission_grants")
                    .filter(
                        col("user_id").eq(user_id) & col("permission_id").eq(permission_id) & col("ended_at").is_null(),
                    )
                    .lock_for_update()
                    .value("id"),
            )
            .await?;
            if active.is_some() {
                return refuse(GuardError::Conflict {
                    message: "این مجوز مستقیم از قبل برای کاربر فعال است.",
                });
            }
            Ok::<_, laravel::Error>((target, permission_name))
        })
        .await?;
        Box::pin(async move {
            let registrar = boxed(laravel::resolve::<PermissionRegistrar>()).await?;
            boxed(registrar.for_model(&target)?.give_permission_to(permission_id)).await?;
            let grant_id = start_permission_grant_record(actor_id, user_id, permission_id, reason.as_deref()).await?;
            let tokens_revoked = revoke_tokens_of(&[user_id]).await?;
            record_audit(
                actor_id,
                AuditEvent::PermissionGrantCreated,
                "User",
                user_id,
                json!({}),
                json!({
                    "user_id": user_id,
                    "grant_id": grant_id,
                    "permission_id": permission_id,
                    "permission": permission_name,
                    "reason_present": reason.is_some(),
                }),
                &context,
            )
            .await?;
            Ok(MutationOutcome {
                value: grant_id,
                changed: true,
                tokens_revoked,
                audit_event: Some(AuditEvent::PermissionGrantCreated),
            })
        })
        .await
    }))
    .await
}

/// End one direct permission grant, mirroring
/// [`end_role_assignment`]: ending an already-ended grant is
/// `CONFLICT`. Returns `(user_id, grant_id)`.
pub fn end_permission_grant<'a>(
    actor: &'a User,
    context: &'a AuditContext,
    grant_id: i64,
    reason: Option<String>,
) -> BoxFuture<'a, laravel::Result<MutationOutcome<(i64, i64)>>> {
    Box::pin(end_permission_grant_inner(actor, context, grant_id, reason))
}

async fn end_permission_grant_inner(
    actor: &User,
    context: &AuditContext,
    grant_id: i64,
    reason: Option<String>,
) -> laravel::Result<MutationOutcome<(i64, i64)>> {
    let actor_id = actor.id;
    let context = context.clone();
    Box::pin(db::transaction(async move |_| {
        let (target, user_id, permission_id, permission_name) = Box::pin(async move {
            lock_rows("permission_grants", &[grant_id]).await?;
            let user_id: Option<i64> = boxed(
                db::table("permission_grants")
                    .filter(col("id").eq(grant_id))
                    .value("user_id"),
            )
            .await?;
            let Some(user_id) = user_id else {
                return refuse(GuardError::UserNotFound);
            };
            let permission_id: i64 = boxed(
                db::table("permission_grants")
                    .filter(col("id").eq(grant_id))
                    .value("permission_id"),
            )
            .await?
            .unwrap_or(0);
            let permission_name: String = boxed(
                db::table("permission_grants")
                    .filter(col("id").eq(grant_id))
                    .value("permission_name"),
            )
            .await?
            .unwrap_or_default();
            let ended: Option<laravel::time::Timestamp> = boxed(
                db::table("permission_grants")
                    .filter(col("id").eq(grant_id))
                    .value("ended_at"),
            )
            .await?;
            let (_access, target) =
                access_mutation_prologue(actor_id, user_id, &["manage_users", "manage_roles"]).await?;
            if ended.is_some() {
                return refuse(GuardError::Conflict {
                    message: "این اعطای مجوز قبلاً پایان یافته است.",
                });
            }
            Ok::<_, laravel::Error>((target, user_id, permission_id, permission_name))
        })
        .await?;
        Box::pin(async move {
            let registrar = boxed(laravel::resolve::<PermissionRegistrar>()).await?;
            let _ = boxed(registrar.for_model(&target)?.revoke_permission_to(permission_id)).await;
            end_permission_grant_record(actor_id, user_id, permission_id, reason.clone()).await?;
            let tokens_revoked = revoke_tokens_of(&[user_id]).await?;
            record_audit(
                actor_id,
                AuditEvent::PermissionGrantEnded,
                "User",
                user_id,
                json!({
                    "user_id": user_id,
                    "grant_id": grant_id,
                    "permission_id": permission_id,
                    "permission": permission_name,
                }),
                json!({
                    "user_id": user_id,
                    "grant_id": grant_id,
                    "permission_id": permission_id,
                    "permission": permission_name,
                    "reason_present": reason.is_some(),
                }),
                &context,
            )
            .await?;
            Ok(MutationOutcome {
                value: (user_id, grant_id),
                changed: true,
                tokens_revoked,
                audit_event: Some(AuditEvent::PermissionGrantEnded),
            })
        })
        .await
    }))
    .await
}
