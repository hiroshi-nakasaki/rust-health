//! DENIED audit events for sensitive user/role management
//! mutations (Records + Audit task 5 of 12; audit contract
//! v1.3 sections 6-7: access denials on sensitive operations
//! are recorded, ordinary validation errors are not).
//!
//! One middleware, mounted as a group *outside* every layer
//! that can refuse these mutations with 403 and *inside* the
//! authentication layer that knows the actor:
//!
//! - API: inside the token guard and the general rate limit,
//!   wrapping the must-change middleware and every ability
//!   gate (`src/routes/api.rs`).
//! - Web: inside `Authenticate` and the must-change redirect,
//!   wrapping both admin permission groups
//!   (`src/routes/web.rs`).
//!
//! So a 403 from any inner layer — ability/permission gate,
//! must-change, step-up, scope-out-of-authority, or the
//! service's own guards (ceiling, admin reservation, self-edit,
//! last admin) — produces exactly one DENIED row with the
//! attempted action code, and no layer records its own (no
//! double-write). The attempted action and subject come from
//! the route shape ([`attempted_mutation`], unit-tested
//! against the route table); the actor is the authenticated
//! user the outer layer already established, never client
//! input.
//!
//! Deliberately no event for: ordinary validation errors
//! (422, and the web step-up form error, which is not a 403),
//! out-of-scope or missing targets (the identical 404 —
//! recording those would leak that an out-of-scope entity
//! exists), reads and forms (GET), CSRF refusals (the web CSRF
//! layer runs outside this middleware; a forgery refusal is
//! not an access denial), and unauthenticated requests (401 /
//! guest redirect — no actor to attribute).
//!
//! The DENIED write is best-effort by recorded decision: the
//! operation was already refused, so a failed audit write must
//! not turn the 403 into a 500 or disclose anything new. A
//! write failure is reported (`laravel::report`) and the
//! original 403 response is returned byte-identical. This is
//! the one place the fail-closed rule does not apply — it
//! guards successful sensitive operations, and a denial is
//! not one. The row itself records only the coarse
//! `reason_category: "forbidden"` and the surface; which inner
//! layer refused is not distinguished, so the trail cannot be
//! used to probe gate internals.

use laravel::auth::Auth;
use laravel::db::{self, col};
use laravel::http::{Next, middleware};
use laravel::prelude::*;
use serde_json::json;

use crate::models::User;
use crate::support::audit_writer::{
    AuditAction, AuditActor, AuditEvent, AuditOutcome, AuditSubject, AuthorityContext, write,
};

/// A subject named by an assignment/grant record id: the
/// record's user is the subject, resolved at write time.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SubjectRef {
    User(i64),
    Role(i64),
    Permission(i64),
    RoleAssignment(i64),
    PermissionGrant(i64),
    None,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Attempt {
    action: AuditAction,
    subject: SubjectRef,
    authority_permission: &'static str,
    surface: &'static str,
}

const fn attempt(
    action: AuditAction,
    subject: SubjectRef,
    authority_permission: &'static str,
    surface: &'static str,
) -> Attempt {
    Attempt {
        action,
        subject,
        authority_permission,
        surface,
    }
}

/// Map a request to the sensitive mutation it attempts, or
/// `None` for everything else (reads, forms, other sections,
/// unknown paths). Mirrors the mutation routes in
/// `src/routes/api.rs` and `src/routes/web.rs` exactly; the
/// full-sync user edit records `user.access_changed` (see the
/// registry docs — its success writes per-aspect rows, a
/// refusal has no single aspect). A non-numeric id segment is
/// not a subject the path can name, so the attempt records no
/// subject rather than guessing.
fn attempted_mutation(method: &str, path: &str) -> Option<Attempt> {
    let segments: Vec<&str> = path.trim_matches('/').split('/').collect();
    let id = |segment: &str| segment.parse::<i64>().ok().filter(|id| *id > 0);
    match (method, segments.as_slice()) {
        // --- API (`/api/v1/...`) ---
        ("POST", ["api", "v1", "users"]) => Some(attempt(
            AuditAction::UserCreated,
            SubjectRef::None,
            "manage_users",
            "api",
        )),
        ("PUT", ["api", "v1", "users", user]) => Some(attempt(
            AuditAction::UserAccessChanged,
            id(user).map_or(SubjectRef::None, SubjectRef::User),
            "manage_users",
            "api",
        )),
        ("POST", ["api", "v1", "users", user, "reset-password"]) => Some(attempt(
            AuditAction::UserPasswordReset,
            id(user).map_or(SubjectRef::None, SubjectRef::User),
            "manage_users",
            "api",
        )),
        ("POST", ["api", "v1", "users", user, "deactivate"]) => Some(attempt(
            AuditAction::UserDeactivated,
            id(user).map_or(SubjectRef::None, SubjectRef::User),
            "manage_users",
            "api",
        )),
        ("POST", ["api", "v1", "users", user, "restore"]) => Some(attempt(
            AuditAction::UserRestored,
            id(user).map_or(SubjectRef::None, SubjectRef::User),
            "manage_users",
            "api",
        )),
        ("PUT", ["api", "v1", "users", user, "units"]) => Some(attempt(
            AuditAction::UserUnitsChanged,
            id(user).map_or(SubjectRef::None, SubjectRef::User),
            "manage_users",
            "api",
        )),
        ("POST", ["api", "v1", "users", user, "role-assignments"]) => Some(attempt(
            AuditAction::UserRoleAssignmentCreated,
            id(user).map_or(SubjectRef::None, SubjectRef::User),
            "manage_users",
            "api",
        )),
        ("POST", ["api", "v1", "users", user, "permission-grants"]) => Some(attempt(
            AuditAction::UserPermissionGrantCreated,
            id(user).map_or(SubjectRef::None, SubjectRef::User),
            "manage_users",
            "api",
        )),
        ("POST", ["api", "v1", "role-assignments", assignment, "end"]) => Some(attempt(
            AuditAction::UserRoleAssignmentEnded,
            id(assignment).map_or(SubjectRef::None, SubjectRef::RoleAssignment),
            "manage_users",
            "api",
        )),
        ("POST", ["api", "v1", "permission-grants", grant, "end"]) => Some(attempt(
            AuditAction::UserPermissionGrantEnded,
            id(grant).map_or(SubjectRef::None, SubjectRef::PermissionGrant),
            "manage_users",
            "api",
        )),
        ("POST", ["api", "v1", "roles"]) => Some(attempt(
            AuditAction::RoleCreated,
            SubjectRef::None,
            "manage_roles",
            "api",
        )),
        ("PATCH", ["api", "v1", "roles", role]) => Some(attempt(
            AuditAction::RoleUpdated,
            id(role).map_or(SubjectRef::None, SubjectRef::Role),
            "manage_roles",
            "api",
        )),
        ("DELETE", ["api", "v1", "roles", role]) => Some(attempt(
            AuditAction::RoleDeleted,
            id(role).map_or(SubjectRef::None, SubjectRef::Role),
            "manage_roles",
            "api",
        )),
        ("PUT", ["api", "v1", "roles", role, "permissions"]) => Some(attempt(
            AuditAction::RoleUpdated,
            id(role).map_or(SubjectRef::None, SubjectRef::Role),
            "manage_roles",
            "api",
        )),
        ("POST", ["api", "v1", "permissions"]) => Some(attempt(
            AuditAction::PermissionCreated,
            SubjectRef::None,
            "manage_roles",
            "api",
        )),
        ("PATCH", ["api", "v1", "permissions", permission]) => Some(attempt(
            AuditAction::PermissionUpdated,
            id(permission).map_or(SubjectRef::None, SubjectRef::Permission),
            "manage_roles",
            "api",
        )),
        ("DELETE", ["api", "v1", "permissions", permission]) => Some(attempt(
            AuditAction::PermissionDeleted,
            id(permission).map_or(SubjectRef::None, SubjectRef::Permission),
            "manage_roles",
            "api",
        )),
        // --- Web admin panel (`/admin/...`) ---
        ("POST", ["admin", "users"]) => Some(attempt(
            AuditAction::UserCreated,
            SubjectRef::None,
            "manage_users",
            "web",
        )),
        ("PUT", ["admin", "users", user]) => Some(attempt(
            AuditAction::UserAccessChanged,
            id(user).map_or(SubjectRef::None, SubjectRef::User),
            "manage_users",
            "web",
        )),
        ("POST", ["admin", "users", user, "reset-password"]) => Some(attempt(
            AuditAction::UserPasswordReset,
            id(user).map_or(SubjectRef::None, SubjectRef::User),
            "manage_users",
            "web",
        )),
        ("POST", ["admin", "users", user, "deactivate"]) => Some(attempt(
            AuditAction::UserDeactivated,
            id(user).map_or(SubjectRef::None, SubjectRef::User),
            "manage_users",
            "web",
        )),
        ("POST", ["admin", "users", user, "restore"]) => Some(attempt(
            AuditAction::UserRestored,
            id(user).map_or(SubjectRef::None, SubjectRef::User),
            "manage_users",
            "web",
        )),
        ("POST", ["admin", "roles"]) => Some(attempt(
            AuditAction::RoleCreated,
            SubjectRef::None,
            "manage_roles",
            "web",
        )),
        ("PUT", ["admin", "roles", role]) => Some(attempt(
            AuditAction::RoleUpdated,
            id(role).map_or(SubjectRef::None, SubjectRef::Role),
            "manage_roles",
            "web",
        )),
        ("DELETE", ["admin", "roles", role]) => Some(attempt(
            AuditAction::RoleDeleted,
            id(role).map_or(SubjectRef::None, SubjectRef::Role),
            "manage_roles",
            "web",
        )),
        ("POST", ["admin", "permissions"]) => Some(attempt(
            AuditAction::PermissionCreated,
            SubjectRef::None,
            "manage_roles",
            "web",
        )),
        ("PUT", ["admin", "permissions", permission]) => Some(attempt(
            AuditAction::PermissionUpdated,
            id(permission).map_or(SubjectRef::None, SubjectRef::Permission),
            "manage_roles",
            "web",
        )),
        ("DELETE", ["admin", "permissions", permission]) => Some(attempt(
            AuditAction::PermissionDeleted,
            id(permission).map_or(SubjectRef::None, SubjectRef::Permission),
            "manage_roles",
            "web",
        )),
        _ => None,
    }
}

/// Resolve the subject an attempt names. Assignment/grant
/// records resolve to their user; a missing record (the gate
/// refused before existence was judged) records no subject —
/// the row then snapshots from the actor's units and discloses
/// nothing about whether the record exists.
async fn resolve_subject(subject: SubjectRef) -> Option<AuditSubject> {
    match subject {
        SubjectRef::User(id) => Some(AuditSubject::User(id)),
        SubjectRef::Role(id) => Some(AuditSubject::Role(id)),
        SubjectRef::Permission(id) => Some(AuditSubject::Permission(id)),
        SubjectRef::RoleAssignment(assignment_id) => db::table("role_assignments")
            .filter(col("id").eq(assignment_id))
            .value::<i64>("user_id")
            .await
            .ok()
            .flatten()
            .map(AuditSubject::User),
        SubjectRef::PermissionGrant(grant_id) => db::table("permission_grants")
            .filter(col("id").eq(grant_id))
            .value::<i64>("user_id")
            .await
            .ok()
            .flatten()
            .map(AuditSubject::User),
        SubjectRef::None => None,
    }
}

/// Record one DENIED row for a 403 on a sensitive admin
/// mutation; every other response passes through untouched.
/// See the module docs for the mounting order and the
/// best-effort write decision.
#[middleware]
pub async fn audit_denied_admin_mutations(auth: Auth<User>, request: Request, next: Next) -> Response {
    let attempt = attempted_mutation(request.method().as_str(), request.path());
    let ip = request.ip().to_string();
    let user_agent = request.header("user-agent").map(str::to_string);
    // The actor, from the authentication layer outside this
    // middleware. No actor (guest, or the testing bypass)
    // means no attributable denial: pass through and let the
    // inner layers answer as they always have.
    let actor = match &attempt {
        Some(_) => auth.user().await.ok().flatten(),
        None => None,
    };

    let response = next.run(request).await;

    if response.status() == StatusCode::FORBIDDEN
        && let (Some(attempt), Some(actor)) = (attempt, actor)
    {
        let mut event = AuditEvent::new(
            AuditActor::authenticated(&actor).with_authority(
                AuthorityContext::permission(attempt.authority_permission).expect("static permission name is valid"),
            ),
            attempt.action,
            AuditOutcome::Denied,
        )
        .changes(
            json!({}),
            json!({ "reason_category": "forbidden", "surface": attempt.surface }),
        )
        .request_metadata(Some(ip), user_agent);
        if let Some(subject) = resolve_subject(attempt.subject).await {
            event = event.subject(subject);
        }
        // Best-effort (module docs): a failed write is reported
        // and the original 403 stands, byte-identical.
        if let Err(error) = write(event).await {
            laravel::report(error);
        }
    }

    response
}

#[cfg(test)]
mod tests {
    use super::*;

    fn action(method: &str, path: &str) -> Option<AuditAction> {
        attempted_mutation(method, path).map(|attempt| attempt.action)
    }

    #[test]
    fn every_admin_mutation_route_maps_to_its_attempted_action() {
        // API mutations.
        assert_eq!(action("POST", "/api/v1/users"), Some(AuditAction::UserCreated));
        assert_eq!(action("PUT", "/api/v1/users/7"), Some(AuditAction::UserAccessChanged));
        assert_eq!(
            action("POST", "/api/v1/users/7/reset-password"),
            Some(AuditAction::UserPasswordReset)
        );
        assert_eq!(
            action("POST", "/api/v1/users/7/deactivate"),
            Some(AuditAction::UserDeactivated)
        );
        assert_eq!(
            action("POST", "/api/v1/users/7/restore"),
            Some(AuditAction::UserRestored)
        );
        assert_eq!(
            action("PUT", "/api/v1/users/7/units"),
            Some(AuditAction::UserUnitsChanged)
        );
        assert_eq!(
            action("POST", "/api/v1/users/7/role-assignments"),
            Some(AuditAction::UserRoleAssignmentCreated)
        );
        assert_eq!(
            action("POST", "/api/v1/users/7/permission-grants"),
            Some(AuditAction::UserPermissionGrantCreated)
        );
        assert_eq!(
            action("POST", "/api/v1/role-assignments/9/end"),
            Some(AuditAction::UserRoleAssignmentEnded)
        );
        assert_eq!(
            action("POST", "/api/v1/permission-grants/9/end"),
            Some(AuditAction::UserPermissionGrantEnded)
        );
        assert_eq!(action("POST", "/api/v1/roles"), Some(AuditAction::RoleCreated));
        assert_eq!(action("PATCH", "/api/v1/roles/3"), Some(AuditAction::RoleUpdated));
        assert_eq!(action("DELETE", "/api/v1/roles/3"), Some(AuditAction::RoleDeleted));
        assert_eq!(
            action("PUT", "/api/v1/roles/3/permissions"),
            Some(AuditAction::RoleUpdated)
        );
        assert_eq!(
            action("POST", "/api/v1/permissions"),
            Some(AuditAction::PermissionCreated)
        );
        assert_eq!(
            action("PATCH", "/api/v1/permissions/4"),
            Some(AuditAction::PermissionUpdated)
        );
        assert_eq!(
            action("DELETE", "/api/v1/permissions/4"),
            Some(AuditAction::PermissionDeleted)
        );
        // Web admin mutations.
        assert_eq!(action("POST", "/admin/users"), Some(AuditAction::UserCreated));
        assert_eq!(action("PUT", "/admin/users/7"), Some(AuditAction::UserAccessChanged));
        assert_eq!(
            action("POST", "/admin/users/7/reset-password"),
            Some(AuditAction::UserPasswordReset)
        );
        assert_eq!(
            action("POST", "/admin/users/7/deactivate"),
            Some(AuditAction::UserDeactivated)
        );
        assert_eq!(
            action("POST", "/admin/users/7/restore"),
            Some(AuditAction::UserRestored)
        );
        assert_eq!(action("POST", "/admin/roles"), Some(AuditAction::RoleCreated));
        assert_eq!(action("PUT", "/admin/roles/3"), Some(AuditAction::RoleUpdated));
        assert_eq!(action("DELETE", "/admin/roles/3"), Some(AuditAction::RoleDeleted));
        assert_eq!(
            action("POST", "/admin/permissions"),
            Some(AuditAction::PermissionCreated)
        );
        assert_eq!(
            action("PUT", "/admin/permissions/4"),
            Some(AuditAction::PermissionUpdated)
        );
        assert_eq!(
            action("DELETE", "/admin/permissions/4"),
            Some(AuditAction::PermissionDeleted)
        );
    }

    #[test]
    fn reads_forms_and_other_sections_are_not_attempted_mutations() {
        for (method, path) in [
            ("GET", "/api/v1/users"),
            ("GET", "/api/v1/users/7"),
            ("GET", "/api/v1/roles/3"),
            ("GET", "/api/v1/activity-log"),
            ("POST", "/api/v1/login"),
            ("POST", "/api/v1/logout"),
            ("POST", "/api/v1/auth/password/change"),
            ("GET", "/admin/users"),
            ("GET", "/admin/users/create"),
            ("GET", "/admin/users/7/edit"),
            ("GET", "/admin/roles/3/edit"),
            ("GET", "/admin/activity-log"),
            ("POST", "/kargozini/persons"),
            ("PUT", "/units/3"),
            ("POST", "/admin/users/7/unknown"),
            ("DELETE", "/api/v1/users/7"),
        ] {
            assert_eq!(action(method, path), None, "{path}");
        }
    }

    #[test]
    fn subjects_come_from_the_path_and_non_numeric_ids_name_none() {
        let attempt = attempted_mutation("POST", "/api/v1/users/7/deactivate").unwrap();
        assert_eq!(attempt.subject, SubjectRef::User(7));
        assert_eq!(attempt.authority_permission, "manage_users");
        assert_eq!(attempt.surface, "api");
        let attempt = attempted_mutation("DELETE", "/admin/roles/3").unwrap();
        assert_eq!(attempt.subject, SubjectRef::Role(3));
        assert_eq!(attempt.authority_permission, "manage_roles");
        assert_eq!(attempt.surface, "web");
        let attempt = attempted_mutation("POST", "/api/v1/users/abc/deactivate").unwrap();
        assert_eq!(attempt.subject, SubjectRef::None);
        let attempt = attempted_mutation("POST", "/api/v1/role-assignments/9/end").unwrap();
        assert_eq!(attempt.subject, SubjectRef::RoleAssignment(9));
    }
}
