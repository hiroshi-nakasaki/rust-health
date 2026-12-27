//! Web user administration (`/admin/users`, user/role management
//! task 10 of 12) — the Inertia counterpart of the task 4–6 and 8
//! API handlers, on the same task-3 service layer
//! (`support::user_role_management`). No security logic lives here
//! twice: this module owns only what the service deliberately does
//! not — the web gates (fresh `manage_users`, plus `manage_roles`
//! for create and the full edit, mirroring the API dual gate), the
//! fail-closed organizational scope (the API's
//! `scoped_user_target`, reused; out-of-scope, missing,
//! soft-deleted-where-the-API-excludes-it and non-numeric targets
//! are the identical web 404, never h-dashboard's revealing 403 —
//! the plan's deliberate deviation), step-up (`current_password`
//! on every privilege mutation; the framework has no
//! `auth.password_timeout`, so the recorded default applies) and
//! form validation equivalent to the API's.
//!
//! The masked user DTO is the API's own (`api::api_users`), so the
//! full national code never reaches HTML or Inertia props here
//! either. Every mutation delegates to the service, which writes
//! the `activity_logs` audit row (ids and role/permission names
//! only, with ip/user-agent) and revokes the target's API tokens
//! on an effective access change inside its transaction; a
//! neutral edit revokes nothing. `/admin` itself only redirects
//! to the list — the placeholder page is gone. There is no global
//! menu/layout in the app yet, so the navigation affordances are
//! the section header and the permission-gated actions on the
//! list (create/edit only for dual-gate holders, mirroring the
//! units list's `can_manage_unit_tickets` prop pattern).

use std::collections::BTreeSet;

use laravel::auth::Authenticated;
use laravel::db::{self, col};
use laravel::hash::Password;
use laravel::inertia::{self, Page, props};
use laravel::pagination::Paginator;
use laravel::prelude::*;
use laravel::validation::{ValidRequest, invalid};
use serde::Serialize;

use crate::http::handlers::api::{self, ApiUser};
use crate::models::{Person, Unit, UnitTreeOption, User};
use crate::support::access;
use crate::support::authorization;
use crate::support::national_code;
use crate::support::user_role_management::{
    self, CreateUser, GuardError, StepUpAction, UnitMembership, UnitMembershipRole, UserAccessSync,
};

/// `/admin` — the placeholder is replaced by a redirect to the
/// user list, the first (and so far only) admin section. The
/// route keeps its `manage_users` middleware, so guests still go
/// to `/login` and signed-in users without the grant get 403
/// before the redirect.
pub async fn index() -> Redirect {
    Redirect::to("/admin/users")
}

/// Require every named permission, read fresh from the database
/// (never from a stale session snapshot), or abort 403 — the web
/// form of the API gates. The route middleware already enforces
/// `manage_users` (and `manage_roles` on the dual-gate routes);
/// this is the same check inside the handler so a grant revoked
/// after login cannot slip through on either layer.
pub(crate) async fn require_permissions(user: &User, permissions: &[&str]) -> laravel::Result<()> {
    for permission in permissions {
        if !authorization::has_permission(user, permission).await? {
            laravel::abort!(403, "شما مجوز انجام این عملیات را ندارید.");
        }
    }
    Ok(())
}

/// Query-string filters for the users list, lenient like the
/// personnel/units lists (`#[laravel::query]` fallbacks: a stale
/// bookmark shows the list instead of failing it). The mutation
/// forms below are the strict side, equivalent to the API.
#[laravel::query]
#[derive(Serialize)]
pub struct UserFilters {
    /// Free-text search: every word must match the person name,
    /// and a digit word (Persian/Arabic digits normalized) also
    /// matches the national code — the API task-4 rule.
    #[validate(max_length(100))]
    pub search: Option<String>,
    /// `active` | `inactive` | `all` (default `all`: soft-deleted
    /// accounts are listed, marked inactive).
    #[validate(one_of(["active", "inactive", "all"]))]
    pub status: Option<String>,
    /// Exact-match filters on a held role and a unit membership.
    pub role_id: Option<i64>,
    pub unit_id: Option<i64>,
    /// Sort column — the API allowlist (`n_code` is not one: the
    /// returned value is masked). Anything else falls back to
    /// `id`.
    #[validate(one_of(["id", "name", "created_at", "updated_at"]))]
    pub sort: Option<String>,
    #[validate(one_of(["asc", "desc"]))]
    pub direction: Option<String>,
    /// Page size; only 10 / 20 / 50 are honored, anything else
    /// is 20, like personnel/units.
    pub per_page: Option<u64>,
}

/// The filters as the page receives them — resolved defaults
/// included, so the form and sort headers reflect the effective
/// state.
#[derive(Serialize)]
pub struct AppliedUserFilters {
    pub search: Option<String>,
    pub status: String,
    pub role_id: Option<i64>,
    pub unit_id: Option<i64>,
    pub sort: String,
    pub direction: String,
    pub per_page: u64,
}

/// One role/permission option of the filter and the forms:
/// `{id, name, label}`, the API summary shape (a missing label
/// falls back to the name).
#[derive(db::FromRow, Serialize)]
pub struct NamedOption {
    pub id: i64,
    pub name: String,
    pub label: Option<String>,
}

impl NamedOption {
    pub(crate) fn resolved(mut self) -> Self {
        if self.label.is_none() {
            self.label = Some(self.name.clone());
        }
        self
    }
}

/// The role or permission options of one table, guard `web`
/// only, in id order.
pub(crate) async fn named_options(table: &str) -> laravel::Result<Vec<NamedOption>> {
    let options: Vec<NamedOption> = db::table(table)
        .select([col("id"), col("name"), col("label")])
        .filter(col("guard_name").eq(authorization::GUARD))
        .order_by("id")
        .get()
        .await?;
    Ok(options.into_iter().map(NamedOption::resolved).collect())
}

/// The active units inside the caller's accessible set, as tree
/// options for the filter and the membership picker. Inactive
/// units are never offered for a new membership (the API refuses
/// them); `extra_ids` (the edit target's current memberships)
/// are merged in even when inactive or out of scope, so keeping
/// one is an explicit submit the server then refuses with a
/// clear error instead of a silent drop.
async fn unit_options(accessible_ids: &[i64], extra_ids: &[i64]) -> laravel::Result<Vec<UnitTreeOption>> {
    let active_ids: Vec<i64> = if accessible_ids.is_empty() {
        Vec::new()
    } else {
        db::table("units")
            .filter(col("id").is_in(accessible_ids) & col("is_active").eq(true))
            .pluck("id")
            .await?
    };
    let mut options = Unit::tree_options_in(&active_ids).await?;
    let offered: BTreeSet<i64> = options.iter().map(|option| option.id).collect();
    let missing: Vec<i64> = extra_ids.iter().copied().filter(|id| !offered.contains(id)).collect();
    if !missing.is_empty() {
        let units = Unit::query()
            .filter(Unit::id.is_in(missing))
            .order_by(Unit::id.asc())
            .get()
            .await?;
        for unit in units {
            options.push(UnitTreeOption {
                id: unit.id,
                name: unit.name.clone(),
                depth: 0,
                path: unit.name,
            });
        }
    }
    Ok(options)
}

/// The users list (`GET /admin/users`), behind fresh
/// `manage_users`. Scoped fail-closed exactly like the API list
/// (person unit OR a membership inside the accessible units, no
/// admin shortcut; an empty scope is an empty list), with the
/// same search, status/role/unit filters and sort allowlist;
/// pagination is the personnel/units shape (20, options
/// 10/20/50). Rows are the API DTO: name, masked `n_code` (3+2,
/// never full), roles, direct permissions, unit memberships
/// with `responsible`/`staff` and primary, active/inactive and
/// the `must_change_password` flag.
pub async fn users_index(
    Authenticated(user): Authenticated<User>,
    Query(filters): Query<UserFilters>,
) -> laravel::Result<Page> {
    require_permissions(&user, &["manage_users"]).await?;

    let per_page = match filters.per_page {
        Some(10) | Some(50) => filters.per_page.unwrap(),
        _ => 20,
    };
    let status = filters.status.as_deref().unwrap_or("all");
    let sort = filters.sort.as_deref().unwrap_or("id");
    let descending = filters.direction.as_deref() == Some("desc");

    let accessible_ids = access::accessible_unit_ids(&user).await?;
    let in_scope = || {
        User::person.exists_where(Person::u_id.is_in(accessible_ids.clone()))
            | User::units.exists_where(Unit::id.is_in(accessible_ids.clone()))
    };
    let mut users = User::query()
        .with(User::person)
        .filter(in_scope())
        .filter(match status {
            "active" => Some(User::deleted_at.is_null()),
            "inactive" => Some(User::deleted_at.is_not_null()),
            _ => None,
        });

    if let Some(role_id) = filters.role_id.filter(|id| *id > 0) {
        let holder_ids: Vec<i64> = db::table("model_has_roles")
            .filter(col("model_type").eq(authorization::USER_MORPH) & col("role_id").eq(role_id))
            .pluck("model_id")
            .await?;
        users = users.filter(User::id.is_in(holder_ids));
    }
    if let Some(unit_id) = filters.unit_id.filter(|id| *id > 0) {
        // A unit outside the scope yields an empty page: the
        // filter never widens (or probes) beyond the scope.
        let member_ids: Vec<i64> = if accessible_ids.contains(&unit_id) {
            db::table("user_units")
                .filter(col("unit_id").eq(unit_id))
                .pluck("user_id")
                .await?
        } else {
            Vec::new()
        };
        users = users.filter(User::id.is_in(member_ids));
    }
    if let Some(search) = &filters.search {
        let words: Vec<String> = national_code::normalize_national_code(search)
            .split_whitespace()
            .map(str::to_string)
            .collect();
        if !words.is_empty() {
            users = users.filter(db::all(words.into_iter().map(|word| {
                let name = Person::f_name.contains(&word) | Person::l_name.contains(&word);
                let person = if word.bytes().all(|byte| byte.is_ascii_digit()) {
                    name | Person::n_code.contains(&word)
                } else {
                    name
                };
                User::person.exists_where(person)
            })));
        }
    }

    users = match sort {
        "name" => {
            let first = db::table("persons")
                .select([col("persons.f_name")])
                .filter(col("persons.n_code").eq(col("users.n_code")));
            let last = db::table("persons")
                .select([col("persons.l_name")])
                .filter(col("persons.n_code").eq(col("users.n_code")));
            if descending {
                users.order_by(first.desc()).order_by(last.desc())
            } else {
                users.order_by(first.asc()).order_by(last.asc())
            }
        }
        "created_at" => users.order_by(if descending {
            User::created_at.desc()
        } else {
            User::created_at.asc()
        }),
        "updated_at" => users.order_by(if descending {
            User::updated_at.desc()
        } else {
            User::updated_at.asc()
        }),
        _ => users.order_by(if descending { User::id.desc() } else { User::id.asc() }),
    };
    if sort != "id" {
        users = users.order_by(User::id.asc());
    }

    let page = users.paginate(per_page).await?;
    let (total, current_page) = (page.total(), page.current_page());
    let rows = api::api_users(page.into_items()).await?;
    let users = Paginator::new(rows, total, per_page, current_page)
        .with_path("/admin/users")
        .appends(&filters);

    let roles = named_options("roles").await?;
    let units = unit_options(&accessible_ids, &[]).await?;
    // The create/edit actions render only for dual-gate holders
    // and the admin-target actions only for an admin — the
    // handlers enforce the same gates; this only hides buttons.
    let can_manage_roles = authorization::has_permission(&user, "manage_roles").await?;
    let is_admin = authorization::has_role(&user, "admin").await?;

    Ok(inertia::render(
        "admin/users/Index",
        props! {
            users,
            filters => AppliedUserFilters {
                search: filters.search,
                status: status.to_string(),
                role_id: filters.role_id,
                unit_id: filters.unit_id,
                sort: sort.to_string(),
                direction: if descending { "desc".to_string() } else { "asc".to_string() },
                per_page,
            },
            roles,
            units,
            can_manage_roles,
            is_admin,
            current_user_id => user.id,
        },
    ))
}

/// Query-string state of the create page's person picker.
#[laravel::query]
#[derive(Serialize)]
pub struct CandidateFilters {
    #[validate(max_length(100))]
    pub candidate_search: Option<String>,
    pub candidate_unit_id: Option<i64>,
}

/// One person who can be given an account, as the picker
/// receives it — name, unit and masked `n_code` only.
#[derive(Serialize)]
pub struct CandidateRow {
    pub person_id: i64,
    pub name: String,
    pub n_code: String,
    pub unit_id: i64,
    pub unit_name: String,
}

/// The create-account form (`GET /admin/users/create`), behind
/// the dual gate. The picker is the API person-candidates rule:
/// persons whose `u_id` is inside the caller's accessible units
/// and who have NO account at all — a soft-deleted account also
/// blocks candidacy (restore, don't recreate; the contract's
/// "no active account" wording is the recorded gap from task
/// 4). Search and the unit filter only narrow the scope.
pub async fn users_create(
    Authenticated(user): Authenticated<User>,
    Query(filters): Query<CandidateFilters>,
) -> laravel::Result<Page> {
    require_permissions(&user, &["manage_users", "manage_roles"]).await?;

    let accessible_ids = access::accessible_unit_ids(&user).await?;
    let mut persons = Person::query()
        .with(Person::unit)
        .filter(Person::u_id.is_in(accessible_ids.clone()))
        .doesnt_have(Person::user)
        .filter(
            filters
                .candidate_unit_id
                .filter(|id| *id > 0)
                .map(|id| Person::u_id.eq(id)),
        );
    if let Some(search) = &filters.candidate_search {
        let words: Vec<String> = national_code::normalize_national_code(search)
            .split_whitespace()
            .map(str::to_string)
            .collect();
        if !words.is_empty() {
            persons = persons.filter(db::all(words.into_iter().map(|word| {
                let name = Person::f_name.contains(&word) | Person::l_name.contains(&word);
                if word.bytes().all(|byte| byte.is_ascii_digit()) {
                    name | Person::n_code.contains(&word)
                } else {
                    name
                }
            })));
        }
    }
    let candidates = persons
        .order_by(Person::id.asc())
        .paginate(20)
        .await?
        .appends(&filters)
        .map(|person| CandidateRow {
            person_id: person.id,
            name: person.full_name(),
            n_code: national_code::mask_national_code(&person.n_code),
            unit_id: person.u_id.unwrap_or(0),
            unit_name: person.unit.as_ref().map(|unit| unit.name.clone()).unwrap_or_default(),
        });

    let roles = named_options("roles").await?;
    let permissions = named_options("permissions").await?;
    let units = unit_options(&accessible_ids, &[]).await?;

    Ok(inertia::render(
        "admin/users/Create",
        props! {
            candidates,
            candidate_search => filters.candidate_search,
            candidate_unit_id => filters.candidate_unit_id,
            roles,
            permissions,
            units,
        },
    ))
}

/// The access part of the create/edit forms, shared shape:
/// complete role / direct-permission sets and unit memberships
/// as parallel `unit_ids` + `unit_roles` lists with one
/// `primary_unit_id` (the web form encoding of the API's
/// `units` array; the service resolves the primary — explicit,
/// else the kept previous, else the first — and writes it only
/// through `User::set_primary_unit`).
fn memberships_from_form(
    unit_ids: &[i64],
    unit_roles: &[String],
    primary_unit_id: Option<i64>,
) -> laravel::Result<Vec<UnitMembership>> {
    if unit_ids.len() != unit_roles.len() {
        invalid!(unit_ids => "عضویت‌های واحدی معتبر نیستند.");
    }
    if let Some(primary) = primary_unit_id
        && !unit_ids.contains(&primary)
    {
        invalid!(primary_unit_id => "واحد اصلی باید یکی از واحدهای انتخاب‌شده باشد.");
    }
    let mut memberships = Vec::with_capacity(unit_ids.len());
    for (unit_id, role) in unit_ids.iter().zip(unit_roles) {
        let role = match UnitMembershipRole::parse(role) {
            Ok(role) => role,
            Err(_) => invalid!(unit_roles => "نقش عضویت واحد باید responsible یا staff باشد."),
        };
        memberships.push(UnitMembership {
            unit_id: *unit_id,
            role,
            is_primary: Some(*unit_id) == primary_unit_id,
        });
    }
    Ok(memberships)
}

/// Unit-membership scope, pre-validated like the API handler
/// (the service's `UnitNotFound` would be the wrong answer):
/// unknown or inactive units are one form error on `unit_ids`
/// (an inactive out-of-authority unit is indistinguishable from
/// a missing one), then an existing active unit beyond the
/// caller's authority is 403 — including keeping a membership
/// that has fallen outside the scope.
async fn validate_membership_scope(memberships: &[UnitMembership], accessible_ids: &[i64]) -> laravel::Result<()> {
    if memberships.is_empty() {
        return Ok(());
    }
    let unit_ids: Vec<i64> = memberships.iter().map(|membership| membership.unit_id).collect();
    let units = Unit::query().filter(Unit::id.is_in(unit_ids.clone())).get().await?;
    if units.len() != unit_ids.len() || units.iter().any(|unit| !unit.is_active) {
        invalid!(unit_ids => "یکی از واحدهای انتخاب‌شده معتبر نیست.");
    }
    if unit_ids.iter().any(|unit_id| !accessible_ids.contains(unit_id)) {
        laravel::abort!(403, "یکی از واحدهای انتخاب‌شده خارج از محدوده دسترسی شماست.");
    }
    Ok(())
}

/// Step-up: the manager's own current password, verified before
/// the mutation. Wrong or empty is a clear form error on
/// `current_password` and nothing is mutated — the web form of
/// the API's `403 STEP_UP_REQUIRED`.
pub(crate) async fn require_step_up(user: &User, current_password: Option<&Password>) -> laravel::Result<()> {
    let current_password = current_password
        .map(|password| password.as_str())
        .filter(|password| (1..=1024).contains(&password.chars().count()));
    if !api::step_up_ok(user, current_password).await {
        invalid!(current_password => "برای انجام این عملیات رمز عبور فعلی خود را درست وارد کنید.");
    }
    Ok(())
}

/// A service refusal as the web answer: a missing referenced
/// role/permission/unit and a state conflict are clear form
/// errors on the field that caused them; guard refusals
/// (ceiling, admin reservation, self-edit, last admin, missing
/// permission) keep the API's 403 with the same Persian message;
/// a missing user/person is the identical 404. A unique race on
/// the person's national code is the same already-has-account
/// form error as the sequential conflict.
fn map_guard_error(error: laravel::Error) -> laravel::Result<Redirect> {
    if let Some(guard) = error.downcast_ref::<GuardError>() {
        let message = guard.to_string();
        match guard {
            GuardError::RoleNotFound => invalid!(role_ids => "نقش انتخاب‌شده یافت نشد."),
            GuardError::PermissionNotFound => {
                invalid!(direct_permission_ids => "مجوز انتخاب‌شده یافت نشد.")
            }
            GuardError::UnitNotFound => invalid!(unit_ids => "واحد انتخاب‌شده یافت نشد."),
            GuardError::Conflict { .. } => invalid!(person_id => "{message}"),
            GuardError::Validation { .. } => invalid!(form => "{message}"),
            GuardError::UserNotFound | GuardError::PersonNotFound => {
                return Err(laravel::abort(404));
            }
            _ => laravel::abort!(403, "{message}"),
        }
    }
    if db::is_unique_violation(&error) {
        invalid!(person_id => "برای این شخص از قبل حساب کاربری وجود دارد.");
    }
    Err(error)
}

/// The create-account form body. Validation equivalent to the
/// API create: a person, a hand-set initial password
/// (8–1024 chars), at least one role, unique positive ids,
/// explicit `responsible|staff` per membership. The password is
/// write-only and never flashed back (`Password` field).
#[laravel::input]
#[validate(authenticated)]
pub struct StoreUser {
    #[validate(required, min_value(1))]
    pub person_id: i64,
    #[validate(required, password(min = 8), max_length(1024))]
    pub password: Password,
    #[validate(required, min_items(1), distinct, each(min_value(1)))]
    pub role_ids: Vec<i64>,
    #[serde(default)]
    #[validate(distinct, each(min_value(1)))]
    pub direct_permission_ids: Vec<i64>,
    #[serde(default)]
    #[validate(distinct, each(min_value(1)))]
    pub unit_ids: Vec<i64>,
    #[serde(default)]
    #[validate(each(one_of(["responsible", "staff"])))]
    pub unit_roles: Vec<String>,
    #[validate(min_value(1))]
    pub primary_unit_id: Option<i64>,
    pub current_password: Option<Password>,
}

/// Create an account (`POST /admin/users`), dual gate, step-up
/// always required and verified before any scope answer (like
/// the API, so a stolen session cannot probe persons or units),
/// then the person scope (out-of-scope, unit-less and missing
/// are the identical 404), unit-membership scope, and the
/// service's `create_user` — ceiling, admin reservation,
/// `must_change_password`, bcrypt cost 12, one audit row, all in
/// its transaction. The initial password never appears in the
/// response, the audit row or the flash.
pub async fn users_store(
    Authenticated(user): Authenticated<User>,
    form: ValidRequest<StoreUser>,
) -> laravel::Result<Redirect> {
    require_permissions(&user, &["manage_users", "manage_roles"]).await?;
    debug_assert!(user_role_management::requires_step_up(StepUpAction::CreateUser));
    require_step_up(&user, form.current_password.as_ref()).await?;

    let accessible_ids = access::accessible_unit_ids(&user).await?;
    let person = Person::query()
        .filter(Person::id.eq(form.person_id))
        .filter(Person::u_id.is_in(accessible_ids.clone()))
        .first()
        .await?;
    if person.is_none() {
        return Err(laravel::abort(404));
    }

    let memberships = memberships_from_form(&form.unit_ids, &form.unit_roles, form.primary_unit_id)?;
    validate_membership_scope(&memberships, &accessible_ids).await?;

    let context = api::audit_context(form.request());
    let outcome = user_role_management::create_user(
        &user,
        &context,
        CreateUser {
            person_id: form.person_id,
            password: form.password.as_str().to_string(),
            role_ids: form.role_ids.clone(),
            permission_ids: form.direct_permission_ids.clone(),
            unit_memberships: memberships,
        },
    )
    .await;
    if let Err(error) = outcome {
        return map_guard_error(error);
    }

    inertia::flash("status", "حساب کاربری با موفقیت ایجاد شد.")?;
    Ok(Redirect::to("/admin/users"))
}

/// The edit form (`GET /admin/users/{id}/edit`), dual gate. The
/// target resolves through the API scope (soft-deleted excluded,
/// like the API edit): out-of-scope and missing are the
/// identical 404. Editing one's own access is refused here
/// already (403), as the service refuses it on submit — even
/// for an admin. The person's name and masked code are
/// read-only; there is no `n_code`/person change.
pub async fn users_edit(Params(id): Params<String>, Authenticated(user): Authenticated<User>) -> laravel::Result<Page> {
    require_permissions(&user, &["manage_users", "manage_roles"]).await?;
    let Some(id) = api::parse_user_id(&id) else {
        return Err(laravel::abort(404));
    };
    let Some((target, accessible_ids)) = api::scoped_user_target(&user, id, false).await? else {
        return Err(laravel::abort(404));
    };
    if target.id == user.id {
        laravel::abort!(403, "نمی‌توانید دسترسی خودتان را ویرایش کنید.");
    }

    let mut rows = api::api_users(vec![target]).await?;
    let target_row: ApiUser = rows.pop().expect("one user in, one DTO out");
    let current_unit_ids: Vec<i64> = target_row.units.iter().map(|unit| unit.id).collect();

    let roles = named_options("roles").await?;
    let permissions = named_options("permissions").await?;
    let units = unit_options(&accessible_ids, &current_unit_ids).await?;

    Ok(inertia::render(
        "admin/users/Edit",
        props! {
            user => target_row,
            roles,
            permissions,
            units,
        },
    ))
}

/// The full-sync edit body: the complete role, direct
/// permission and membership sets (at least one role), like the
/// API `PUT`. `current_password` is step-up, demanded exactly
/// when the diff adds privilege.
#[laravel::input]
#[validate(authenticated)]
pub struct UpdateUser {
    #[validate(required, min_items(1), distinct, each(min_value(1)))]
    pub role_ids: Vec<i64>,
    #[serde(default)]
    #[validate(distinct, each(min_value(1)))]
    pub direct_permission_ids: Vec<i64>,
    #[serde(default)]
    #[validate(distinct, each(min_value(1)))]
    pub unit_ids: Vec<i64>,
    #[serde(default)]
    #[validate(each(one_of(["responsible", "staff"])))]
    pub unit_roles: Vec<String>,
    #[validate(min_value(1))]
    pub primary_unit_id: Option<i64>,
    pub current_password: Option<Password>,
}

/// Full-sync edit (`PUT /admin/users/{id}`), dual gate. Scope
/// first (identical 404), step-up exactly when the diff adds a
/// role or a direct permission (removals, neutral edits and
/// unit-only changes need none), unit-membership scope, then
/// the service's one-transaction `sync_user_access` — ceiling
/// delta, self-edit ban, admin reservation, last-admin
/// survival on `FOR UPDATE` rows, one audit row per changed
/// aspect, tokens revoked once on an effective change and not
/// at all on a neutral edit.
pub async fn users_update(
    Params(id): Params<String>,
    Authenticated(user): Authenticated<User>,
    form: ValidRequest<UpdateUser>,
) -> laravel::Result<Redirect> {
    require_permissions(&user, &["manage_users", "manage_roles"]).await?;
    let Some(id) = api::parse_user_id(&id) else {
        return Err(laravel::abort(404));
    };
    let Some((_target, accessible_ids)) = api::scoped_user_target(&user, id, false).await? else {
        return Err(laravel::abort(404));
    };

    let (current_role_ids, current_permission_ids) = api::current_access_ids(id).await?;
    let added = form.role_ids.iter().any(|role_id| !current_role_ids.contains(role_id))
        || form
            .direct_permission_ids
            .iter()
            .any(|permission_id| !current_permission_ids.contains(permission_id));
    if user_role_management::requires_step_up(StepUpAction::PrivilegeChange { added }) {
        require_step_up(&user, form.current_password.as_ref()).await?;
    }

    let memberships = memberships_from_form(&form.unit_ids, &form.unit_roles, form.primary_unit_id)?;
    validate_membership_scope(&memberships, &accessible_ids).await?;

    let context = api::audit_context(form.request());
    let outcome = user_role_management::sync_user_access(
        &user,
        &context,
        id,
        UserAccessSync {
            role_ids: form.role_ids.clone(),
            permission_ids: form.direct_permission_ids.clone(),
            unit_memberships: memberships,
        },
    )
    .await;
    if let Err(error) = outcome {
        return map_guard_error(error);
    }

    inertia::flash("status", "تغییرات حساب کاربری ذخیره شد.")?;
    Ok(Redirect::to("/admin/users"))
}

/// The reset-password body: a hand-set new password (8–1024
/// chars) plus step-up.
#[laravel::input]
#[validate(authenticated)]
pub struct ResetUserPassword {
    #[validate(required, password(min = 8), max_length(1024))]
    pub password: Password,
    pub current_password: Option<Password>,
}

/// Reset a password (`POST /admin/users/{id}/reset-password`),
/// fresh `manage_users`, step-up always and before any scope
/// answer, then the identical-404 scope. The service sets
/// `must_change_password`, revokes every token of the target
/// and writes one audit row with no password material.
pub async fn users_reset_password(
    Params(id): Params<String>,
    Authenticated(user): Authenticated<User>,
    form: ValidRequest<ResetUserPassword>,
) -> laravel::Result<Redirect> {
    require_permissions(&user, &["manage_users"]).await?;
    let Some(id) = api::parse_user_id(&id) else {
        return Err(laravel::abort(404));
    };
    debug_assert!(user_role_management::requires_step_up(StepUpAction::ResetPassword));
    require_step_up(&user, form.current_password.as_ref()).await?;
    if api::scoped_user_target(&user, id, false).await?.is_none() {
        return Err(laravel::abort(404));
    }

    let context = api::audit_context(form.request());
    let outcome = user_role_management::reset_user_password(&user, &context, id, form.password.as_str()).await;
    if let Err(error) = outcome {
        return map_guard_error(error);
    }

    inertia::flash("status", "رمز عبور کاربر بازنشانی شد.")?;
    Ok(Redirect::to("/admin/users"))
}

/// The deactivate body: step-up only (the UI confirms first).
#[laravel::input]
#[validate(authenticated)]
pub struct DeactivateUser {
    pub current_password: Option<Password>,
}

/// Deactivate (`POST /admin/users/{id}/deactivate`), fresh
/// `manage_users`, step-up always and before any scope answer,
/// then the identical-404 scope (an already deactivated target
/// is that same 404). The service soft-deletes, revokes every
/// token and audits; self-deactivation, an admin target by a
/// non-admin and the last active admin are refused 403.
pub async fn users_deactivate(
    Params(id): Params<String>,
    Authenticated(user): Authenticated<User>,
    form: ValidRequest<DeactivateUser>,
) -> laravel::Result<Redirect> {
    require_permissions(&user, &["manage_users"]).await?;
    let Some(id) = api::parse_user_id(&id) else {
        return Err(laravel::abort(404));
    };
    debug_assert!(user_role_management::requires_step_up(StepUpAction::DeactivateUser));
    require_step_up(&user, form.current_password.as_ref()).await?;
    if api::scoped_user_target(&user, id, false).await?.is_none() {
        return Err(laravel::abort(404));
    }

    let context = api::audit_context(form.request());
    let outcome = user_role_management::deactivate_user(&user, &context, id).await;
    if let Err(error) = outcome {
        return map_guard_error(error);
    }

    inertia::flash("status", "حساب کاربری غیرفعال شد.")?;
    Ok(Redirect::to("/admin/users"))
}

/// Restore (`POST /admin/users/{id}/restore`), fresh
/// `manage_users`, no step-up (the UI confirms first). The one
/// operation that finds soft-deleted accounts; out-of-scope,
/// missing and non-numeric are still the identical 404. Old
/// tokens are never revived — the service deletes stray rows —
/// and restoring an already active user is a no-op success.
pub async fn users_restore(
    Params(id): Params<String>,
    Authenticated(user): Authenticated<User>,
    request: Request,
) -> laravel::Result<Redirect> {
    require_permissions(&user, &["manage_users"]).await?;
    let Some(id) = api::parse_user_id(&id) else {
        return Err(laravel::abort(404));
    };
    debug_assert!(!user_role_management::requires_step_up(StepUpAction::RestoreUser));
    if api::scoped_user_target(&user, id, true).await?.is_none() {
        return Err(laravel::abort(404));
    }

    let context = api::audit_context(&request);
    let outcome = user_role_management::restore_user(&user, &context, id).await;
    if let Err(error) = outcome {
        return map_guard_error(error);
    }

    inertia::flash("status", "حساب کاربری بازیابی شد.")?;
    Ok(Redirect::to("/admin/users"))
}
