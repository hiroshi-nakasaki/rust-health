//! The single Audit writer (Records + Audit task 3 of 12;
//! contracts: audit-and-event-history v1.3 sections 2-8, plan
//! gaps 1, 2, 4, 5). Every future audit row goes through
//! [`write`]: a typed [`AuditAction`] registry, an actor taken
//! from the internal authenticated context (never client
//! input), a typed outcome, changes normalized to
//! `[{field, before, after}]` behind a field allowlist with
//! sensitive keys removed at every depth, and the write-time
//! visibility snapshot of migration `000014`.
//!
//! Task 5 of 12 migrated every current writer onto [`write`]
//! (auth listeners, the user/role service, the failed-login
//! DENIED events and the sensitive-admin-mutation DENIED
//! middleware), so no production code inserts into
//! `activity_logs` anywhere else and the database-default
//! `visibility = 'hidden'` interim period is over: every new
//! row carries the normalized actor/outcome/authority/changes
//! and the real write-time visibility snapshot. Task 6 of 12
//! adds the general audit read API (`GET /api/v1/audit-events`
//! and `/{id}`, `support::audit_events`), whose successful
//! reads write exactly one `audit.read` row through this
//! writer, and the read-side re-masking helpers
//! ([`mask_changes_for_read`], [`mask_authority_for_read`]) so
//! a legacy or directly-inserted row can never leak a secret
//! through the DTO even though every production write is
//! already sanitized here. PLANNED drops from 11 to 9.
//! Task 9 of 12 gives `Record` subjects their snapshot rule
//! (below) as `record.created` becomes the first record event,
//! and task 10 of 12 emits the remaining `record.*` actions
//! (updated/archived/restored/ownership_transferred/assigned)
//! from the record write operations, always after the record
//! row itself is updated inside the transaction, so the
//! snapshot carries the final owner/status/version state.
//!
//! Atomicity and fail-closed behavior (audit contract section
//! 7): [`write`] opens no transaction and no separate
//! connection — it inserts on the caller's ambient transaction
//! exactly like the current writers, so a caller rollback
//! rolls the audit row back with the operation, and any error
//! from the writer (unknown action, invalid input, database
//! failure) propagates to the caller instead of being
//! swallowed, so a sensitive operation cannot succeed without
//! its trail. There is deliberately no update or delete path
//! here; the table is append-only (trigger from `000014`).

use std::fmt;

use laravel::db::{self, Json};
use laravel::model::create;
use laravel::time::Timestamp;
use serde_json::{Map, Value, json};

use crate::models::{ActivityLog, User};
use crate::support::request_id;

/// Why the writer refused an event. Carried inside
/// `laravel::Error` (like the user/role `GuardError`) so it can
/// cross `db::transaction`; recoverable by downcast. Messages
/// name the rule only — never a submitted value, so a rejected
/// secret cannot leak through an error.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AuditWriteError {
    /// The action code is not in the [`AuditAction`] registry.
    UnknownAction,
    /// `old_values`/`new_values` was not a JSON object.
    ChangesNotObject,
    /// The internal request id failed the format rule.
    InvalidRequestId,
    /// The authority reference failed the format rule.
    InvalidAuthority,
}

impl fmt::Display for AuditWriteError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::UnknownAction => "unknown audit action code",
            Self::ChangesNotObject => "audit changes must be JSON objects",
            Self::InvalidRequestId => "invalid audit request id",
            Self::InvalidAuthority => "invalid audit authority reference",
        })
    }
}

impl std::error::Error for AuditWriteError {}

fn refuse<T>(error: AuditWriteError) -> laravel::Result<T> {
    Err(laravel::Error::new(500, error))
}

/// One audit action code — the single registry of allowed
/// `activity_logs.type` values (audit contract section 4).
/// There is no constructor from an arbitrary string:
/// [`AuditAction::from_code`] validates against this registry
/// and rejects anything else, so an unregistered code can
/// never be written raw. New codes are added here, in the
/// grouped dotted format, and nowhere else.
///
/// The first 21 variants preserve the current vocabulary
/// exactly (auth listeners + user/role service, extracted
/// 2026-12-30); the legacy undotted `login` / `logout` /
/// `password_change` codes stay as they are — history is not
/// renamed. `identity.login_failed` is emitted since task 5
/// (failed login and lockout, outcome DENIED, no actor user
/// and no subject, so it snapshots `hidden` fail-closed and
/// never discloses whether the account exists).
/// `user.access_changed` was added in task 5 for exactly one
/// purpose: the DENIED event of the full-sync user edit
/// (`PUT /users/{id}`), whose success writes the per-aspect
/// `user.roles_changed` / `user.permissions_changed` /
/// `user.units_changed` rows — a refused attempt has no
/// single aspect, so it records the attempted operation under
/// this code and never appears with outcome SUCCESS.
/// `audit.read` is emitted since task 6 (one row per
/// successful `GET /api/v1/audit-events` list/detail read;
/// task 7 extended it to the legacy API and web list reads).
/// `record.created` is emitted since task 9 and the other
/// `record.*` variants since task 10 (the record writes).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AuditAction {
    // Current vocabulary — auth listeners.
    Login,
    Logout,
    PasswordChange,
    // Current vocabulary — user/role service.
    UserCreated,
    UserUpdated,
    UserPasswordReset,
    UserDeactivated,
    UserRestored,
    UserRolesChanged,
    UserPermissionsChanged,
    UserUnitsChanged,
    UserAccessChanged,
    UserRoleAssignmentCreated,
    UserRoleAssignmentEnded,
    UserPermissionGrantCreated,
    UserPermissionGrantEnded,
    RoleCreated,
    RoleUpdated,
    RoleDeleted,
    PermissionCreated,
    PermissionUpdated,
    PermissionDeleted,
    // New in this task; emitted by later tasks only.
    IdentityLoginFailed,
    AuditRead,
    RecordCreated,
    RecordUpdated,
    RecordArchived,
    RecordRestored,
    RecordOwnershipTransferred,
    RecordAssigned,
}

impl AuditAction {
    /// Every registered action, in registry order.
    pub const ALL: [Self; 30] = [
        Self::Login,
        Self::Logout,
        Self::PasswordChange,
        Self::UserCreated,
        Self::UserUpdated,
        Self::UserPasswordReset,
        Self::UserDeactivated,
        Self::UserRestored,
        Self::UserRolesChanged,
        Self::UserPermissionsChanged,
        Self::UserUnitsChanged,
        Self::UserAccessChanged,
        Self::UserRoleAssignmentCreated,
        Self::UserRoleAssignmentEnded,
        Self::UserPermissionGrantCreated,
        Self::UserPermissionGrantEnded,
        Self::RoleCreated,
        Self::RoleUpdated,
        Self::RoleDeleted,
        Self::PermissionCreated,
        Self::PermissionUpdated,
        Self::PermissionDeleted,
        Self::IdentityLoginFailed,
        Self::AuditRead,
        Self::RecordCreated,
        Self::RecordUpdated,
        Self::RecordArchived,
        Self::RecordRestored,
        Self::RecordOwnershipTransferred,
        Self::RecordAssigned,
    ];

    /// The stored `activity_logs.type` code.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Login => "login",
            Self::Logout => "logout",
            Self::PasswordChange => "password_change",
            Self::UserCreated => "user.created",
            Self::UserUpdated => "user.updated",
            Self::UserPasswordReset => "user.password_reset",
            Self::UserDeactivated => "user.deactivated",
            Self::UserRestored => "user.restored",
            Self::UserRolesChanged => "user.roles_changed",
            Self::UserPermissionsChanged => "user.permissions_changed",
            Self::UserUnitsChanged => "user.units_changed",
            Self::UserAccessChanged => "user.access_changed",
            Self::UserRoleAssignmentCreated => "user.role_assignment_created",
            Self::UserRoleAssignmentEnded => "user.role_assignment_ended",
            Self::UserPermissionGrantCreated => "user.permission_grant_created",
            Self::UserPermissionGrantEnded => "user.permission_grant_ended",
            Self::RoleCreated => "role.created",
            Self::RoleUpdated => "role.updated",
            Self::RoleDeleted => "role.deleted",
            Self::PermissionCreated => "permission.created",
            Self::PermissionUpdated => "permission.updated",
            Self::PermissionDeleted => "permission.deleted",
            Self::IdentityLoginFailed => "identity.login_failed",
            Self::AuditRead => "audit.read",
            Self::RecordCreated => "record.created",
            Self::RecordUpdated => "record.updated",
            Self::RecordArchived => "record.archived",
            Self::RecordRestored => "record.restored",
            Self::RecordOwnershipTransferred => "record.ownership_transferred",
            Self::RecordAssigned => "record.assigned",
        }
    }

    /// The Persian `description` stored on the row. Derived
    /// from the registry only — callers cannot supply free
    /// text, so no secret can ride in through the description.
    /// Existing labels match the current writers and the web
    /// list exactly.
    pub const fn description(self) -> &'static str {
        match self {
            Self::Login => "ورود به سیستم",
            Self::Logout => "خروج از سیستم",
            Self::PasswordChange => "تغییر رمز عبور",
            Self::UserCreated => "ساخت حساب کاربری",
            Self::UserUpdated => "ویرایش حساب کاربری",
            Self::UserPasswordReset => "بازنشانی رمز عبور کاربر",
            Self::UserDeactivated => "غیرفعال‌سازی حساب کاربری",
            Self::UserRestored => "بازیابی حساب کاربری",
            Self::UserRolesChanged => "تغییر نقش‌های کاربر",
            Self::UserPermissionsChanged => "تغییر مجوزهای مستقیم کاربر",
            Self::UserUnitsChanged => "تغییر عضویت واحدی کاربر",
            Self::UserAccessChanged => "ویرایش دسترسی کاربر",
            Self::UserRoleAssignmentCreated => "انتساب نقش به کاربر",
            Self::UserRoleAssignmentEnded => "پایان انتساب نقش کاربر",
            Self::UserPermissionGrantCreated => "اعطای مجوز مستقیم به کاربر",
            Self::UserPermissionGrantEnded => "پایان اعطای مجوز مستقیم کاربر",
            Self::RoleCreated => "ساخت نقش",
            Self::RoleUpdated => "ویرایش نقش",
            Self::RoleDeleted => "حذف نقش",
            Self::PermissionCreated => "ساخت مجوز",
            Self::PermissionUpdated => "ویرایش مجوز",
            Self::PermissionDeleted => "حذف مجوز",
            Self::IdentityLoginFailed => "ورود ناموفق",
            Self::AuditRead => "مشاهده سوابق حسابرسی",
            Self::RecordCreated => "ساخت رکورد",
            Self::RecordUpdated => "ویرایش رکورد",
            Self::RecordArchived => "بایگانی رکورد",
            Self::RecordRestored => "بازیابی رکورد",
            Self::RecordOwnershipTransferred => "انتقال مالکیت رکورد",
            Self::RecordAssigned => "انتساب رکورد",
        }
    }

    /// Parse a stored or configured code against the registry.
    /// Anything unregistered is rejected, never passed through.
    pub fn from_code(code: &str) -> Result<Self, AuditWriteError> {
        Self::ALL
            .into_iter()
            .find(|action| action.as_str() == code)
            .ok_or(AuditWriteError::UnknownAction)
    }
}

/// The typed outcome (audit contract section 6; the
/// `activity_logs.outcome` CHECK from `000014`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AuditOutcome {
    Success,
    Denied,
    Failure,
}

impl AuditOutcome {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Success => "SUCCESS",
            Self::Denied => "DENIED",
            Self::Failure => "FAILURE",
        }
    }
}

/// Where the actor's authority came from (audit contract
/// section 3, plan gap 1): the actor's effective role or
/// permission, or the system origin. There is no delegation
/// in the system yet, so no delegator form exists; when
/// Workflow/Delegation lands it is added here. Only a
/// validated name is stored — never a token, password or
/// secret, and there is no free-form JSON input.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AuthorityContext {
    Role(String),
    Permission(String),
    SystemOrigin(String),
}

impl AuthorityContext {
    /// The actor acted under this effective role.
    pub fn role(name: &str) -> Result<Self, AuditWriteError> {
        Self::validated(name).map(Self::Role)
    }

    /// The actor acted under this effective permission.
    pub fn permission(name: &str) -> Result<Self, AuditWriteError> {
        Self::validated(name).map(Self::Permission)
    }

    fn system_origin(origin: &'static str) -> Self {
        Self::SystemOrigin(origin.to_string())
    }

    /// The authority is an internal system rule rather than a
    /// role/permission the actor holds — for the self-service
    /// identity events (login, logout, own password change),
    /// where being the authenticated account owner is the
    /// whole authority. `origin` is a compile-time literal,
    /// like the system/service actor origins, so it cannot be
    /// client input.
    pub fn system(origin: &'static str) -> Self {
        Self::system_origin(origin)
    }

    /// A role/permission name as stored in the database:
    /// non-empty, bounded, no whitespace or control
    /// characters. Anything else is refused rather than
    /// written into the trail.
    fn validated(name: &str) -> Result<String, AuditWriteError> {
        let valid = !name.is_empty() && name.len() <= 128 && !name.chars().any(|c| c.is_whitespace() || c.is_control());
        if valid {
            Ok(name.to_string())
        } else {
            Err(AuditWriteError::InvalidAuthority)
        }
    }

    fn to_json(&self) -> Value {
        let (kind, reference) = match self {
            Self::Role(name) => ("role", name),
            Self::Permission(name) => ("permission", name),
            Self::SystemOrigin(origin) => ("system", origin),
        };
        json!({ "type": kind, "reference": reference })
    }
}

/// Who acted, taken from the internal authenticated context
/// (audit contract section 3): the client cannot forge
/// `actor_id`/`actor_type` because there is no constructor
/// from a raw id, a string or request data. A human actor is
/// built only from the authenticated [`User`] model the
/// handler/service already holds; `system`/`service` actors
/// come only from the explicit internal constructors below,
/// whose origin/name is a compile-time `&'static str` literal
/// — by construction it cannot be client input.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuditActor {
    kind: ActorKind,
    authority: Option<AuthorityContext>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum ActorKind {
    User(i64),
    System,
    Service,
}

impl AuditActor {
    /// The signed-in user, from the authenticated context.
    /// The id is read from the model, never supplied
    /// separately.
    pub fn authenticated(user: &User) -> Self {
        Self {
            kind: ActorKind::User(user.id),
            authority: None,
        }
    }

    /// An internal system component or scheduled operation.
    /// `origin` names the process/rule that initiated it
    /// (audit contract section 3) and becomes the authority
    /// context.
    pub fn system(origin: &'static str) -> Self {
        Self {
            kind: ActorKind::System,
            authority: Some(AuthorityContext::system_origin(origin)),
        }
    }

    /// A service/integration account acting through an
    /// internal path. `name` identifies the service and
    /// becomes the authority context.
    pub fn service(name: &'static str) -> Self {
        Self {
            kind: ActorKind::Service,
            authority: Some(AuthorityContext::system_origin(name)),
        }
    }

    /// Record the effective role/permission the human actor
    /// acted under. System/service actors already carry their
    /// origin; this replaces it only when a caller explicitly
    /// knows better, still through the validated forms.
    pub fn with_authority(mut self, authority: AuthorityContext) -> Self {
        self.authority = Some(authority);
        self
    }

    /// The stored `activity_logs.actor_type`.
    pub fn actor_type(&self) -> &'static str {
        match self.kind {
            ActorKind::User(_) => "user",
            ActorKind::System => "system",
            ActorKind::Service => "service",
        }
    }

    /// The stored `activity_logs.user_id`: `Some` only for a
    /// human actor.
    pub fn user_id(&self) -> Option<i64> {
        match self.kind {
            ActorKind::User(id) => Some(id),
            ActorKind::System | ActorKind::Service => None,
        }
    }
}

/// What the event is about. The stored `subject_type` values
/// are the existing vocabulary (`User`, `Role`, `Permission`)
/// plus `Record` (task 9 of 12: its snapshot is the record's
/// recording/subject/unit-owner units at write time, and a
/// unit-less or missing record snapshots `hidden`).
/// [`Self::Other`] covers a future subject type before its
/// visibility rule lands and is always `hidden`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AuditSubject {
    User(i64),
    Role(i64),
    Permission(i64),
    Record(i64),
    Other(&'static str, i64),
}

impl AuditSubject {
    fn stored(self) -> (&'static str, i64) {
        match self {
            Self::User(id) => ("User", id),
            Self::Role(id) => ("Role", id),
            Self::Permission(id) => ("Permission", id),
            Self::Record(id) => ("Record", id),
            Self::Other(kind, id) => (kind, id),
        }
    }
}

/// The fields that may appear in `changes` / `old_values` /
/// `new_values`, at any object depth. Extracted from what the
/// current writers record (ids, role/permission names,
/// booleans, unit memberships) plus the record-envelope ids
/// tasks 9-11 will need. Everything else is dropped, not
/// written: free text (titles, descriptions, reasons, labels,
/// settings) is recorded as a `*_present` boolean by callers,
/// never as content. Adding a field is a deliberate edit
/// here, beside the sensitive-key rule below.
const ALLOWED_FIELDS: &[&str] = &[
    // Current writers (user/role service).
    "user_id",
    "role_id",
    "role_ids",
    "role",
    "roles",
    "permission_id",
    "permission_ids",
    "permission",
    "permissions",
    "assignment_id",
    "grant_id",
    "holder_user_ids",
    "name",
    "label_present",
    "reason_present",
    "settings_present",
    "must_change_password",
    "active",
    "unit_memberships",
    "unit_id",
    "is_primary",
    // DENIED events (task 5): the coarse refusal category and
    // the surface, never the submitted identifier or content.
    // `reason_category` values are a closed internal set
    // (`invalid_credentials`, `locked_out`, `forbidden`);
    // `surface` is `web` or `api`.
    "reason_category",
    "surface",
    // Audit read (tasks 6-7, 11): which read surface answered
    // (`surface` is `api` or `web`; `read_kind` is `list` |
    // `detail` | `history`), how many events it returned, and
    // for a detail read the event id that was read. Never the
    // filter values or the returned content. The legacy
    // activity-log read is told apart from the general
    // audit-events read by its authority (`manage_users`
    // vs `view_audit`), and a record-history read by its
    // `manage_records` authority plus the record subject, not
    // by a new field.
    "read_kind",
    "result_count",
    "audit_event_id",
    // Record envelope (tasks 9-11): ids, status, version and
    // free-text presence booleans only, never the content.
    // Task 10 adds the last-editor/archiver ids and the
    // title/description changed booleans (which field an edit
    // touched, never its before/after content).
    "title_present",
    "description_present",
    "title_changed",
    "description_changed",
    "status",
    "version",
    "owner_type",
    "owner_id",
    "creator_user_id",
    "recording_unit_id",
    "subject_unit_id",
    "assignee_user_id",
    "updated_by_user_id",
    "archived_by_user_id",
];

/// Boolean-only fields: a non-boolean value under one of
/// these keys is dropped even though the field is
/// allowlisted. `must_change_password` is the recorded
/// exception to the password rule (a boolean flag the
/// current writers record, not a credential — task 2); the
/// `*_present` flags follow the same shape so content can
/// never be smuggled under a presence key.
const BOOLEAN_FIELDS: &[&str] = &[
    "title_present",
    "description_present",
    "title_changed",
    "description_changed",
    "must_change_password",
    "settings_present",
    "label_present",
    "reason_present",
    "active",
    "is_primary",
];

/// A key is sensitive when its lower-cased name contains a
/// secret / credential / identity marker — the same family
/// the `000014` backfill stripped (h-dashboard's
/// `ActivityLogService` rule): password, token, secret, full
/// national code, phone, email, identifying dates. The exact
/// key `settings` (free-form preferences) is sensitive too.
/// The one exception is the boolean `must_change_password`.
fn is_sensitive_key(key: &str) -> bool {
    let key = key.to_ascii_lowercase();
    if key == "must_change_password" {
        return false;
    }
    if key == "settings" {
        return true;
    }
    [
        "password",
        "passwd",
        "secret",
        "token",
        "credential",
        "api_key",
        "private_key",
        "n_code",
        "national",
        "phone",
        "mobile",
        "email",
        "birth_date",
        "date_of_birth",
        "hire_date",
    ]
    .iter()
    .any(|marker| key.contains(marker))
}

/// Sanitize one JSON value recursively: object keys survive
/// only when allowlisted and not sensitive (sensitive wins),
/// boolean-only fields keep only booleans, arrays sanitize
/// element-wise, scalars pass through. Applied to both sides
/// of `changes` and to `old_values`/`new_values`, so a
/// sensitive key nested at any depth never persists.
fn sanitize(value: &Value) -> Value {
    match value {
        Value::Object(map) => Value::Object(
            map.iter()
                .filter(|(key, val)| {
                    ALLOWED_FIELDS.contains(&key.as_str())
                        && !is_sensitive_key(key)
                        && (!BOOLEAN_FIELDS.contains(&key.as_str()) || val.is_boolean())
                })
                .map(|(key, val)| (key.clone(), sanitize(val)))
                .collect(),
        ),
        Value::Array(items) => Value::Array(items.iter().map(sanitize).collect()),
        scalar => scalar.clone(),
    }
}

/// Normalize old/new objects into the stored shapes: the
/// sanitized `old_values`/`new_values` pair (DTO
/// compatibility — the planner-recorded default) and the
/// `changes` array `[{field, before, after}]` over the union
/// of surviving keys, sorted by field, a missing side as
/// `null` (the same shape the `000014` backfill derived).
fn normalize_changes(old_values: &Value, new_values: &Value) -> Result<(Value, Value, Value), AuditWriteError> {
    let (Value::Object(old), Value::Object(new)) = (old_values, new_values) else {
        return Err(AuditWriteError::ChangesNotObject);
    };
    let old = match sanitize(&Value::Object(old.clone())) {
        Value::Object(map) => map,
        _ => unreachable!("sanitize keeps objects as objects"),
    };
    let new = match sanitize(&Value::Object(new.clone())) {
        Value::Object(map) => map,
        _ => unreachable!("sanitize keeps objects as objects"),
    };
    let mut fields: Vec<&String> = old.keys().chain(new.keys()).collect();
    fields.sort();
    fields.dedup();
    let changes: Vec<Value> = fields
        .into_iter()
        .map(|field| {
            json!({
                "field": field,
                "before": old.get(field).cloned().unwrap_or(Value::Null),
                "after": new.get(field).cloned().unwrap_or(Value::Null),
            })
        })
        .collect();
    Ok((Value::Object(old), Value::Object(new), Value::Array(changes)))
}

/// Re-mask a stored `changes` value for the read DTO (task 6
/// of 12). Production rows are already sanitized at write
/// time, but a legacy or directly-inserted row must not be
/// able to leak a secret, token, password or full national
/// code through `GET /api/v1/audit-events`: only well-formed
/// `{field, before, after}` entries whose field is allowlisted
/// and not sensitive survive, and both sides are sanitized
/// again at every depth with the same rules as the writer.
/// Anything malformed (not an array, a non-object entry, a
/// missing/non-string field) is dropped, never passed
/// through; a missing side reads as `null`, exactly like the
/// stored shape.
pub fn mask_changes_for_read(changes: &Value) -> Value {
    let Some(entries) = changes.as_array() else {
        return Value::Array(Vec::new());
    };
    Value::Array(
        entries
            .iter()
            .filter_map(|entry| {
                let object = entry.as_object()?;
                let field = object.get("field")?.as_str()?;
                if !ALLOWED_FIELDS.contains(&field) || is_sensitive_key(field) {
                    return None;
                }
                let side = |key: &str| match object.get(key) {
                    Some(value) => sanitize(value),
                    None => Value::Null,
                };
                // A boolean-only field keeps only booleans on
                // read too, so content smuggled under a
                // presence/flag key never leaves.
                let side = |key: &str| {
                    let value = side(key);
                    if BOOLEAN_FIELDS.contains(&field) && !value.is_boolean() && !value.is_null() {
                        Value::Null
                    } else {
                        value
                    }
                };
                Some(json!({
                    "field": field,
                    "before": side("before"),
                    "after": side("after"),
                }))
            })
            .collect(),
    )
}

/// Re-mask a stored `old_values` / `new_values` object for
/// the legacy activity-log read DTO (task 7 of 12): the same
/// allowlist + sensitive-key rules as the writer, applied on
/// read so a legacy or directly-inserted row cannot leak a
/// secret, token, password or full national code through
/// `GET /api/v1/activity-log` or the web list. A non-object
/// stored value (never produced by the writer) reads as
/// `null`, fail-closed; `null` stays `null`.
pub fn mask_values_for_read(values: Option<&Value>) -> Option<Value> {
    match values {
        Some(Value::Object(_)) => Some(sanitize(values.expect("object checked"))),
        _ => None,
    }
}

/// Re-mask a stored `authority_context` for the read DTO
/// (task 6 of 12): only the writer's own
/// `{"type": "role|permission|system", "reference": name}`
/// shape survives, with the reference judged by the same
/// format rule as at write time. Anything else — extra keys,
/// a free-form object, a malformed reference — reads as
/// `null` (the legacy-row value), never as stored, so no
/// secret can ride out through this field.
pub fn mask_authority_for_read(authority: Option<&Value>) -> Option<Value> {
    let object = authority?.as_object()?;
    if object.len() != 2 {
        return None;
    }
    let kind = object.get("type")?.as_str()?;
    if !matches!(kind, "role" | "permission" | "system") {
        return None;
    }
    let reference = object.get("reference")?.as_str()?;
    AuthorityContext::validated(reference).ok()?;
    Some(json!({ "type": kind, "reference": reference }))
}

/// One event to write. Built only through this builder: the
/// actor and action are typed, the description comes from
/// the registry, and there is no field a client payload could
/// be deserialized into.
#[derive(Debug, Clone)]
pub struct AuditEvent {
    actor: AuditActor,
    action: AuditAction,
    outcome: AuditOutcome,
    subject: Option<AuditSubject>,
    old_values: Value,
    new_values: Value,
    request_id: Option<String>,
    ip_address: Option<String>,
    user_agent: Option<String>,
    occurred_at: Option<Timestamp>,
}

impl AuditEvent {
    pub fn new(actor: AuditActor, action: AuditAction, outcome: AuditOutcome) -> Self {
        Self {
            actor,
            action,
            outcome,
            subject: None,
            old_values: Value::Object(Map::new()),
            new_values: Value::Object(Map::new()),
            request_id: None,
            ip_address: None,
            user_agent: None,
            occurred_at: None,
        }
    }

    pub fn subject(mut self, subject: AuditSubject) -> Self {
        self.subject = Some(subject);
        self
    }

    /// The before/after objects, as the current writers build
    /// them (ids, names, booleans). Both are sanitized by the
    /// writer; a non-object side is refused at write time.
    pub fn changes(mut self, old_values: Value, new_values: Value) -> Self {
        self.old_values = old_values;
        self.new_values = new_values;
        self
    }

    /// Optional explicit internal correlation id. When set it
    /// wins over the current request's id; when left `None`
    /// the writer records the request context's id (task 4),
    /// or null outside a request. A malformed explicit id is
    /// refused at write time, never stored.
    pub fn request_id(mut self, request_id: Option<String>) -> Self {
        self.request_id = request_id;
        self
    }

    /// Request metadata, as the current writers record it.
    pub fn request_metadata(mut self, ip_address: Option<String>, user_agent: Option<String>) -> Self {
        self.ip_address = ip_address;
        self.user_agent = user_agent;
        self
    }

    /// When the operation happened, when the caller knows it
    /// better than the write moment. `recorded_at` is always
    /// the writer's own clock and cannot be supplied.
    pub fn occurred_at(mut self, occurred_at: Timestamp) -> Self {
        self.occurred_at = Some(occurred_at);
        self
    }
}

/// The unit ids a user belongs to right now, inside the
/// caller's transaction: the person's `u_id` (through
/// `n_code`) union `user_units.unit_id`, deduplicated and
/// sorted, soft-deleted accounts included — exactly the
/// `scoped_page` / `000014` backfill rule. A missing user
/// yields no units and therefore fails closed to `hidden`.
async fn user_unit_ids(user_id: i64) -> laravel::Result<Vec<i64>> {
    let rows = db::query!(
        "SELECT p.u_id AS unit_id FROM users u \
         JOIN persons p ON p.n_code = u.n_code \
         WHERE u.id = {user_id} AND p.u_id IS NOT NULL \
         UNION \
         SELECT unit_id FROM user_units WHERE user_id = {user_id}"
    )
    .select()
    .await?;
    let mut ids: Vec<i64> = Vec::with_capacity(rows.len());
    for row in rows {
        ids.push(row.try_get::<i64>("unit_id")?);
    }
    ids.sort_unstable();
    ids.dedup();
    Ok(ids)
}

/// The unit ids a record belongs to right now, inside the
/// caller's transaction (task 9 of 12): its recording unit,
/// subject unit and unit owner, deduplicated and sorted —
/// the same unit relations record visibility judges (plan
/// gap 12). A missing record, or a completely unit-less one
/// (personal owner, no recording/subject unit), yields no
/// units and therefore snapshots `hidden`: the audit trail
/// has no personal-visibility dimension, so a unit-less
/// record's events stay invisible through the audit reads,
/// fail-closed, even to its owner/creator/assignee.
async fn record_unit_ids(record_id: i64) -> laravel::Result<Vec<i64>> {
    let rows = db::query!(
        "SELECT recording_unit_id AS unit_id FROM records \
         WHERE id = {record_id} AND recording_unit_id IS NOT NULL \
         UNION \
         SELECT subject_unit_id AS unit_id FROM records \
         WHERE id = {record_id} AND subject_unit_id IS NOT NULL \
         UNION \
         SELECT owner_id AS unit_id FROM records \
         WHERE id = {record_id} AND owner_type = 'unit'"
    )
    .select()
    .await?;
    let mut ids: Vec<i64> = Vec::with_capacity(rows.len());
    for row in rows {
        ids.push(row.try_get::<i64>("unit_id")?);
    }
    ids.sort_unstable();
    ids.dedup();
    Ok(ids)
}

/// The write-time visibility snapshot (`visibility` +
/// `visibility_unit_ids`), with the same rules as
/// `scoped_page` and the `000014` backfill: a Role/Permission
/// subject is `global`; a User subject is `units` from that
/// user's units; a Record subject (task 9 of 12) is `units`
/// from the record's recording/subject/unit-owner units; no
/// subject is `units` from the actor's units (login/logout);
/// an unknown subject, a unit-less or missing record, a
/// user/actor with no unit, or a system/service actor with
/// no subject is `hidden` with no units — fail-closed. The
/// snapshot is stored on the row and never recomputed when
/// the subject later changes units; the read side narrows it
/// by the subject's current (final) owner, never widens it.
async fn visibility_snapshot(
    actor: &AuditActor,
    subject: Option<AuditSubject>,
) -> laravel::Result<(&'static str, Vec<i64>)> {
    let unit_ids = match subject {
        Some(AuditSubject::Role(_)) | Some(AuditSubject::Permission(_)) => {
            return Ok(("global", Vec::new()));
        }
        Some(AuditSubject::User(user_id)) => user_unit_ids(user_id).await?,
        Some(AuditSubject::Record(record_id)) => record_unit_ids(record_id).await?,
        Some(AuditSubject::Other(_, _)) => Vec::new(),
        None => match actor.user_id() {
            Some(actor_id) => user_unit_ids(actor_id).await?,
            None => Vec::new(),
        },
    };
    if unit_ids.is_empty() {
        Ok(("hidden", Vec::new()))
    } else {
        Ok(("units", unit_ids))
    }
}

/// Write one audit event and return the stored row. Runs on
/// the caller's ambient transaction (no separate connection,
/// no commit of its own): the caller wraps the sensitive
/// operation and this call in one `db::transaction`, a
/// rollback removes both, and any error here propagates so
/// the operation fails closed instead of succeeding without
/// its trail. Validation (changes shape, request id) happens
/// before the insert; the visibility snapshot reads the
/// subject's units as they are at write time inside that
/// same transaction.
pub async fn write(event: AuditEvent) -> laravel::Result<ActivityLog> {
    let (old_values, new_values, changes) = match normalize_changes(&event.old_values, &event.new_values) {
        Ok(normalized) => normalized,
        Err(error) => return refuse(error),
    };
    // Correlation (AUD-07): an explicit internal id wins,
    // otherwise the current request's id from the task-4
    // middleware context, otherwise null. The explicit form
    // is judged by the one shared format rule; a context id
    // already passed it in the middleware.
    let effective_request_id = match &event.request_id {
        Some(explicit) => {
            if !request_id::is_valid(explicit) {
                return refuse(AuditWriteError::InvalidRequestId);
            }
            Some(explicit.clone())
        }
        None => request_id::current().map(request_id::RequestId::into_string),
    };
    let (visibility, visibility_unit_ids) = visibility_snapshot(&event.actor, event.subject).await?;
    let (subject_type, subject_id) = match event.subject {
        Some(subject) => {
            let (kind, id) = subject.stored();
            (Some(kind.to_string()), Some(id))
        }
        None => (None, None),
    };
    let recorded_at: Timestamp = laravel::now().into();
    let occurred_at = event.occurred_at.unwrap_or(recorded_at);

    let row = create!(ActivityLog {
        user_id: event.actor.user_id(),
        actor_type: event.actor.actor_type().to_string(),
        activity_type: event.action.as_str().to_string(),
        subject_type,
        subject_id,
        outcome: event.outcome.as_str().to_string(),
        description: event.action.description().to_string(),
        old_values: Some(old_values),
        new_values: Some(new_values),
        changes,
        request_id: effective_request_id,
        authority_context: event.actor.authority.as_ref().map(|a| a.to_json()),
        ip_address: event.ip_address,
        user_agent: event.user_agent,
        visibility: visibility.to_string(),
        visibility_unit_ids: Json(visibility_unit_ids),
        occurred_at,
        recorded_at,
    })
    .await?;
    Ok(row)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn registry_codes_are_unique_and_round_trip() {
        let mut codes: Vec<&str> = AuditAction::ALL.iter().map(|a| a.as_str()).collect();
        codes.sort_unstable();
        codes.dedup();
        assert_eq!(codes.len(), AuditAction::ALL.len());
        for action in AuditAction::ALL {
            assert_eq!(AuditAction::from_code(action.as_str()), Ok(action));
        }
    }

    #[test]
    fn registry_preserves_the_current_vocabulary_exactly() {
        // The 21 codes the current writers emit (auth
        // listeners + user/role service), extracted from code.
        for code in [
            "login",
            "logout",
            "password_change",
            "user.created",
            "user.updated",
            "user.password_reset",
            "user.deactivated",
            "user.restored",
            "user.roles_changed",
            "user.permissions_changed",
            "user.units_changed",
            "user.role_assignment_created",
            "user.role_assignment_ended",
            "user.permission_grant_created",
            "user.permission_grant_ended",
            "role.created",
            "role.updated",
            "role.deleted",
            "permission.created",
            "permission.updated",
            "permission.deleted",
        ] {
            assert!(AuditAction::from_code(code).is_ok(), "{code}");
        }
        // New codes, grouped dotted format (`user.access_changed`
        // added in task 5 for the DENIED full-sync edit).
        for code in [
            "user.access_changed",
            "identity.login_failed",
            "audit.read",
            "record.created",
            "record.updated",
            "record.archived",
            "record.restored",
            "record.ownership_transferred",
            "record.assigned",
        ] {
            assert!(AuditAction::from_code(code).is_ok(), "{code}");
        }
    }

    #[test]
    fn unknown_action_is_rejected_not_passed_through() {
        for code in [
            "",
            "user.exploded",
            "record.deleted",
            "LOGIN",
            " login",
            "identity.login-failed",
            "anything.at.all",
        ] {
            assert_eq!(
                AuditAction::from_code(code),
                Err(AuditWriteError::UnknownAction),
                "{code:?}"
            );
        }
    }

    #[test]
    fn sensitive_keys_are_removed_at_every_depth() {
        let old = json!({
            "user_id": 7,
            "password": "old-secret",
            "nested": { "token": "abc" },
            "unit_memberships": [
                { "unit_id": 3, "role": "staff", "is_primary": true,
                  "n_code": "0012345678", "email": "a@example.com" }
            ],
            "settings": { "theme": "dark" },
            "must_change_password": true,
        });
        let new = json!({
            "user_id": 7,
            "new_password": "new-secret",
            "api_token": "xyz",
            "phone": "09123456789",
            "birth_date": "1990-01-01",
            "must_change_password": false,
            "active": false,
        });
        let (old, new, changes) = normalize_changes(&old, &new).unwrap();
        let stored = json!({ "old": old, "new": new, "changes": changes }).to_string();
        for leaked in [
            "old-secret",
            "new-secret",
            "abc",
            "xyz",
            "0012345678",
            "a@example.com",
            "09123456789",
            "1990-01-01",
            "\"password\"",
            "\"new_password\"",
            "token",
            "n_code",
            "email",
            "phone",
            "birth_date",
            "settings",
            "nested",
        ] {
            assert!(!stored.contains(leaked), "leaked {leaked}: {stored}");
        }
        // The boolean must_change_password exception survives.
        assert_eq!(old["must_change_password"], json!(true));
        assert_eq!(new["must_change_password"], json!(false));
        assert_eq!(new["active"], json!(false));
        assert_eq!(
            old["unit_memberships"],
            json!([{ "unit_id": 3, "role": "staff", "is_primary": true }])
        );
        // changes is the union of surviving keys, sorted,
        // missing side null.
        let fields: Vec<&str> = changes
            .as_array()
            .unwrap()
            .iter()
            .map(|c| c["field"].as_str().unwrap())
            .collect();
        assert_eq!(
            fields,
            ["active", "must_change_password", "unit_memberships", "user_id"]
        );
        let active = &changes.as_array().unwrap()[0];
        assert_eq!(active["before"], Value::Null);
        assert_eq!(active["after"], json!(false));
    }

    #[test]
    fn non_allowlisted_and_non_boolean_flag_values_are_dropped() {
        let old = json!({
            "title": "free text",
            "reason": "free text",
            "reason_present": "not-a-boolean",
            "must_change_password": "hunter2",
            "name": "admin",
        });
        let (old, _, changes) = normalize_changes(&old, &json!({})).unwrap();
        assert_eq!(old, json!({ "name": "admin" }));
        assert_eq!(changes, json!([{ "field": "name", "before": "admin", "after": null }]));
    }

    #[test]
    fn non_object_changes_are_refused() {
        assert_eq!(
            normalize_changes(&json!([]), &json!({})),
            Err(AuditWriteError::ChangesNotObject)
        );
        assert_eq!(
            normalize_changes(&json!({}), &json!("x")),
            Err(AuditWriteError::ChangesNotObject)
        );
    }

    #[test]
    fn authority_holds_only_a_validated_name() {
        assert_eq!(
            AuthorityContext::role("admin").unwrap().to_json(),
            json!({ "type": "role", "reference": "admin" })
        );
        assert_eq!(
            AuthorityContext::permission("manage_users").unwrap().to_json(),
            json!({ "type": "permission", "reference": "manage_users" })
        );
        for bad in ["", "has space", "line\nbreak"] {
            assert_eq!(AuthorityContext::role(bad), Err(AuditWriteError::InvalidAuthority));
        }
        assert!(AuthorityContext::role(&"x".repeat(129)).is_err());
    }

    #[test]
    fn system_and_service_actors_have_no_user_id() {
        let system = AuditActor::system("scheduler.retention");
        assert_eq!(system.actor_type(), "system");
        assert_eq!(system.user_id(), None);
        assert_eq!(
            system.authority.as_ref().map(|a| a.to_json()),
            Some(json!({ "type": "system", "reference": "scheduler.retention" }))
        );
        let service = AuditActor::service("integration.import");
        assert_eq!(service.actor_type(), "service");
        assert_eq!(service.user_id(), None);
    }

    #[test]
    fn read_masking_drops_sensitive_and_malformed_changes() {
        // Task 6 of 12: a legacy/direct row cannot leak
        // through the audit read DTO.
        let stored = json!([
            { "field": "name", "before": "before_name", "after": "after_name" },
            { "field": "password", "before": "old-secret", "after": "new-secret" },
            { "field": "n_code", "before": null, "after": "0012345678" },
            { "field": "unit_memberships", "before": [],
              "after": [{ "unit_id": 3, "token": "abc", "email": "a@example.com" }] },
            { "field": "must_change_password", "before": "hunter2", "after": true },
            { "field": "title", "before": null, "after": "free text" },
            { "before": 1, "after": 2 },
            "not-an-object",
            { "field": "active", "after": false },
        ]);
        let masked = mask_changes_for_read(&stored);
        assert_eq!(
            masked,
            json!([
                { "field": "name", "before": "before_name", "after": "after_name" },
                { "field": "unit_memberships", "before": [], "after": [{ "unit_id": 3 }] },
                { "field": "must_change_password", "before": null, "after": true },
                { "field": "active", "before": null, "after": false },
            ])
        );
        for leaked in [
            "old-secret",
            "new-secret",
            "0012345678",
            "abc",
            "a@example.com",
            "hunter2",
            "free text",
        ] {
            assert!(!masked.to_string().contains(leaked), "leaked {leaked}");
        }
        assert_eq!(mask_changes_for_read(&json!({ "name": "x" })), json!([]));
        assert_eq!(mask_changes_for_read(&Value::Null), json!([]));
    }

    #[test]
    fn read_masking_sanitizes_old_new_values() {
        // Task 7 of 12: the legacy DTO's old/new objects are
        // re-masked on read with the writer's own rules.
        let stored = json!({
            "role_id": 3,
            "name": "after_name",
            "password": "hunter2",
            "n_code": "0012345678",
            "must_change_password": "not-a-boolean",
            "unit_memberships": [{ "unit_id": 3, "token": "abc" }],
            "title": "free text",
        });
        let masked = mask_values_for_read(Some(&stored)).expect("object stays an object");
        assert_eq!(
            masked,
            json!({
                "role_id": 3,
                "name": "after_name",
                "unit_memberships": [{ "unit_id": 3 }],
            })
        );
        for leaked in ["hunter2", "0012345678", "abc", "free text"] {
            assert!(!masked.to_string().contains(leaked), "leaked {leaked}");
        }
        assert_eq!(mask_values_for_read(None), None);
        assert_eq!(mask_values_for_read(Some(&json!({}))), Some(json!({})));
        // A non-object stored value is never passed through.
        assert_eq!(mask_values_for_read(Some(&json!(["secret"]))), None);
        assert_eq!(mask_values_for_read(Some(&json!("secret"))), None);
    }

    #[test]
    fn read_masking_keeps_only_the_writer_authority_shape() {
        assert_eq!(
            mask_authority_for_read(Some(&json!({ "type": "permission", "reference": "view_audit" }))),
            Some(json!({ "type": "permission", "reference": "view_audit" }))
        );
        assert_eq!(mask_authority_for_read(None), None);
        for bad in [
            json!({ "type": "permission", "reference": "view_audit", "token": "abc" }),
            json!({ "type": "delegation", "reference": "x" }),
            json!({ "type": "role", "reference": "has space" }),
            json!({ "reference": "view_audit" }),
            json!("view_audit"),
        ] {
            assert_eq!(mask_authority_for_read(Some(&bad)), None, "{bad}");
        }
    }

    #[test]
    fn request_id_format_is_the_shared_rule() {
        // The writer judges an explicit id by the one shared
        // rule in `support::request_id` (task 4); the rule
        // itself is pinned there.
        assert!(request_id::is_valid("req-01HXYZ_abc.def"));
        for bad in ["", "has space", "slash/id", "semi;colon"] {
            assert!(!request_id::is_valid(bad), "{bad:?}");
        }
        assert!(!request_id::is_valid(&"x".repeat(129)));
    }
}
