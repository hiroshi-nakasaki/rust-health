//! The `/api/v1` error envelope (ADR-2 of the API-first plan).
//!
//! Every error under `/api/v1` renders as exactly
//! `{ "message": …, "code": …, "errors": { "<field>": […] } }`, where
//! `errors` is present only on `422`. `code` is machine-readable and
//! stable — clients branch on status + `code` + the `errors` keys,
//! never on `message`, which is Persian and may change. The code list
//! is closed: a new code may be added, an existing code's meaning
//! never changes.
//!
//! Handlers raise [`ApiError`] for the cases a status alone cannot
//! tell apart (a failed login vs. a missing token, an early token
//! refresh). Everything else the framework raises — `abort!`,
//! validation, the rate limiter, a missing model, an unexpected
//! failure — is mapped onto the same envelope by [`respond`], which
//! is registered with `with_errors` in `src/app.rs` and only touches
//! `/api/v1` requests. Web (Inertia/HTML) errors render exactly as
//! before.
//!
//! An out-of-scope entity is deliberately `RESOURCE_NOT_FOUND`, the
//! same as a missing one, so the API never leaks that it exists.

use std::collections::BTreeMap;
use std::fmt;

use laravel::prelude::*;
use laravel::rate_limit::TooManyAttempts;
use laravel::validation::InvalidInput;
use serde_json::{Value, json};

/// The closed ADR-2 code list. Adding a variant is allowed;
/// changing what an existing variant means is not.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ApiErrorCode {
    /// 401 — login credentials did not match.
    AuthInvalidCredentials,
    /// 401 — no token, or a token that is invalid, expired or
    /// revoked. The cause is never distinguished.
    AuthUnauthenticated,
    /// 403 — authenticated, but the token ability or the Spatie
    /// permission is missing.
    AuthForbidden,
    /// 404 — missing, or outside the caller's scope.
    ResourceNotFound,
    /// 422 — validation failed; `errors` names each field.
    ValidationFailed,
    /// 429 — rate limited; the response carries `Retry-After`.
    RateLimited,
    /// 400 — token refresh attempted before its window.
    TokenRefreshTooEarly,
    /// 409 — reserved for idempotency conflicts.
    Conflict,
    /// 412 — reserved for `If-Match` precondition failures.
    PreconditionFailed,
    /// 500 — unexpected failure; no internal detail is exposed.
    ServerError,
    /// 403 — a sensitive mutation needs the caller's current
    /// password in the same request (step-up) and it was absent
    /// or wrong. A rust-health local addition (user/role
    /// management task 2 of 12); not in the shared contracts yet.
    StepUpRequired,
    /// 403 — the caller must change their own password before
    /// using the API beyond me/change-password/logout. A
    /// rust-health local addition (user/role management task 2
    /// of 12); not in the shared contracts yet.
    PasswordChangeRequired,
    /// 404 — a referenced role does not exist (shared contract,
    /// access-control v1.0 section 10). A target *user* outside
    /// scope stays `ResourceNotFound`, never this code.
    RoleNotFound,
    /// 404 — a referenced permission does not exist or is not
    /// visible (access-control v1.0 section 10).
    PermissionNotFound,
    /// 409 — a role assignment conflicts with the current state
    /// (duplicate active assignment, or ending an ended one;
    /// access-control v1.0 section 10).
    RoleAssignmentConflict,
    /// 422 — a required organizational scope was not supplied
    /// (access-control v1.0 section 10).
    ScopeRequired,
    /// 422 — a supplied organizational scope is invalid
    /// (access-control v1.0 section 10).
    ScopeInvalid,
    /// 403 — a granted scope reaches beyond the caller's own
    /// authority (access-control v1.0 section 10). Distinct
    /// from a target user outside scope, which stays the
    /// identical 404 `ResourceNotFound`.
    ScopeOutOfAuthority,
    /// 422 — the caller's current password did not match on
    /// `POST /auth/password/change` (shared contract, identity
    /// v0.8 sections 8 and 13; user/role management task 9 of
    /// 12). The `errors` map names `current_password`.
    CurrentPasswordInvalid,
    /// 422 — the new password does not meet the current policy
    /// (identity v0.8 sections 8 and 13; task 9 of 12). The
    /// `errors` map names `new_password`.
    PasswordPolicyFailed,
    /// 419 — a state-changing cookie request failed CSRF
    /// protection (`PreventRequestForgery`): only the
    /// session-closing branch of `POST /api/v1/logout`
    /// (h-dashboard #2448) can answer it. A rust-health local
    /// addition; the shared contracts document no cookie branch
    /// yet (recorded gap).
    CsrfTokenMismatch,
    /// 404 — a record does not exist or is outside the caller's
    /// visibility scope; the two are identical so existence never
    /// leaks (shared contract, records v1.1 section 12; Records +
    /// Audit task 1 of 12, handler in task 9).
    RecordNotFound,
    /// 409 — the `If-Match` version sent with a record edit is
    /// stale (records v1.1 sections 7 and 12). A deliberate
    /// deviation from the user/role edits, whose stale `If-Match`
    /// is 412 `PreconditionFailed`: the records contract names
    /// 409 for a version conflict (plan gap 11).
    RecordVersionConflict,
    /// 409 — an ordinary operation (edit, assign, transfer) was
    /// attempted on an archived record (records v1.1 section 12).
    RecordArchived,
    /// 422 — a record was created without the organizational
    /// scope its ownership needs (records v1.1 section 12): a
    /// unit-less record may only be personal to its creator, so
    /// an owner who is another user needs a recording or subject
    /// unit (plan gap 12). The `errors` map names `scope`.
    RecordScopeRequired,
    /// 403 — a unit referenced by a record operation (owner,
    /// recording or subject unit) is outside the caller's
    /// accessible units, or does not exist; the two are identical
    /// (records v1.1 section 12).
    RelatedUnitOutOfScope,
    /// 404 — an audit event does not exist or is outside the
    /// caller's snapshot visibility scope; identical either way
    /// (shared contract, audit v1.3 section 13; handler in task 6).
    AuditEventNotFound,
    /// 403 — the caller lacks the independent audit-read gate
    /// (`view_audit` permission + `audit:read` ability; audit
    /// v1.3 sections 8 and 13). Distinct from the generic
    /// `AuthForbidden` every other gated operation answers.
    AuditAccessDenied,
    /// 422 — an audit search filter is invalid (unknown outcome
    /// or actor type, malformed or inverted time range, subject
    /// id without subject type; audit v1.3 section 13). The
    /// `errors` map names each invalid filter; pagination stays
    /// `ValidationFailed` like every list.
    AuditFilterInvalid,
}

impl ApiErrorCode {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::AuthInvalidCredentials => "AUTH_INVALID_CREDENTIALS",
            Self::AuthUnauthenticated => "AUTH_UNAUTHENTICATED",
            Self::AuthForbidden => "AUTH_FORBIDDEN",
            Self::ResourceNotFound => "RESOURCE_NOT_FOUND",
            Self::ValidationFailed => "VALIDATION_FAILED",
            Self::RateLimited => "RATE_LIMITED",
            Self::TokenRefreshTooEarly => "TOKEN_REFRESH_TOO_EARLY",
            Self::Conflict => "CONFLICT",
            Self::PreconditionFailed => "PRECONDITION_FAILED",
            Self::ServerError => "SERVER_ERROR",
            Self::StepUpRequired => "STEP_UP_REQUIRED",
            Self::PasswordChangeRequired => "PASSWORD_CHANGE_REQUIRED",
            Self::RoleNotFound => "ROLE_NOT_FOUND",
            Self::PermissionNotFound => "PERMISSION_NOT_FOUND",
            Self::RoleAssignmentConflict => "ROLE_ASSIGNMENT_CONFLICT",
            Self::ScopeRequired => "SCOPE_REQUIRED",
            Self::ScopeInvalid => "SCOPE_INVALID",
            Self::ScopeOutOfAuthority => "SCOPE_OUT_OF_AUTHORITY",
            Self::CurrentPasswordInvalid => "CURRENT_PASSWORD_INVALID",
            Self::PasswordPolicyFailed => "PASSWORD_POLICY_FAILED",
            Self::CsrfTokenMismatch => "CSRF_TOKEN_MISMATCH",
            Self::RecordNotFound => "RECORD_NOT_FOUND",
            Self::RecordVersionConflict => "RECORD_VERSION_CONFLICT",
            Self::RecordArchived => "RECORD_ARCHIVED",
            Self::RecordScopeRequired => "RECORD_SCOPE_REQUIRED",
            Self::RelatedUnitOutOfScope => "RELATED_UNIT_OUT_OF_SCOPE",
            Self::AuditEventNotFound => "AUDIT_EVENT_NOT_FOUND",
            Self::AuditAccessDenied => "AUDIT_ACCESS_DENIED",
            Self::AuditFilterInvalid => "AUDIT_FILTER_INVALID",
        }
    }

    pub fn status(self) -> StatusCode {
        match self {
            Self::AuthInvalidCredentials | Self::AuthUnauthenticated => StatusCode::UNAUTHORIZED,
            Self::AuthForbidden => StatusCode::FORBIDDEN,
            Self::ResourceNotFound => StatusCode::NOT_FOUND,
            Self::ValidationFailed => StatusCode::UNPROCESSABLE_ENTITY,
            Self::RateLimited => StatusCode::TOO_MANY_REQUESTS,
            Self::TokenRefreshTooEarly => StatusCode::BAD_REQUEST,
            Self::Conflict => StatusCode::CONFLICT,
            Self::PreconditionFailed => StatusCode::PRECONDITION_FAILED,
            Self::ServerError => StatusCode::INTERNAL_SERVER_ERROR,
            Self::StepUpRequired | Self::PasswordChangeRequired | Self::ScopeOutOfAuthority => StatusCode::FORBIDDEN,
            Self::RoleNotFound | Self::PermissionNotFound => StatusCode::NOT_FOUND,
            Self::RoleAssignmentConflict => StatusCode::CONFLICT,
            Self::ScopeRequired | Self::ScopeInvalid => StatusCode::UNPROCESSABLE_ENTITY,
            Self::CurrentPasswordInvalid | Self::PasswordPolicyFailed => StatusCode::UNPROCESSABLE_ENTITY,
            // 419 (Laravel's "page expired") has no named
            // `StatusCode` constant.
            Self::CsrfTokenMismatch => StatusCode::from_u16(419).expect("419 is a valid status code"),
            Self::RecordNotFound | Self::AuditEventNotFound => StatusCode::NOT_FOUND,
            Self::RecordVersionConflict | Self::RecordArchived => StatusCode::CONFLICT,
            Self::RecordScopeRequired | Self::AuditFilterInvalid => StatusCode::UNPROCESSABLE_ENTITY,
            Self::RelatedUnitOutOfScope | Self::AuditAccessDenied => StatusCode::FORBIDDEN,
        }
    }

    /// The default Persian message. Handlers may replace it with a
    /// more specific one; clients must not branch on the text.
    pub const fn default_message(self) -> &'static str {
        match self {
            Self::AuthInvalidCredentials => "نام کاربری یا رمز عبور اشتباه است.",
            Self::AuthUnauthenticated => "برای دسترسی به این بخش باید وارد شوید.",
            Self::AuthForbidden => "شما مجوز دسترسی به این بخش را ندارید.",
            Self::ResourceNotFound => "مورد درخواستی یافت نشد.",
            Self::ValidationFailed => "داده‌های ارسالی معتبر نیستند.",
            Self::RateLimited => "تعداد درخواست‌ها بیش از حد مجاز است. لطفاً کمی بعد دوباره تلاش کنید.",
            Self::TokenRefreshTooEarly => "هنوز زمان تمدید توکن فرا نرسیده است.",
            Self::Conflict => "درخواست با وضعیت فعلی منبع تداخل دارد.",
            Self::PreconditionFailed => "منبع از زمان خواندن آن تغییر کرده است. لطفاً دوباره تلاش کنید.",
            Self::ServerError => "خطای داخلی سرور رخ داد. لطفاً کمی بعد دوباره تلاش کنید.",
            Self::StepUpRequired => "برای انجام این عملیات رمز عبور فعلی خود را وارد کنید.",
            Self::PasswordChangeRequired => "پیش از ادامه باید رمز عبور خود را تغییر دهید.",
            Self::RoleNotFound => "نقش درخواستی یافت نشد.",
            Self::PermissionNotFound => "مجوز درخواستی یافت نشد.",
            Self::RoleAssignmentConflict => "این انتساب نقش با وضعیت فعلی تداخل دارد.",
            Self::ScopeRequired => "محدوده سازمانی لازم تعیین نشده است.",
            Self::ScopeInvalid => "محدوده سازمانی تعیین‌شده معتبر نیست.",
            Self::ScopeOutOfAuthority => "محدوده درخواستی از اختیار شما فراتر است.",
            Self::CurrentPasswordInvalid => "رمز عبور فعلی اشتباه است.",
            Self::PasswordPolicyFailed => "رمز عبور جدید سیاست رمز عبور را رعایت نمی‌کند.",
            Self::CsrfTokenMismatch => "توکن امنیتی معتبر نیست. صفحه را تازه‌سازی و دوباره تلاش کنید.",
            Self::RecordNotFound => "رکورد درخواستی یافت نشد.",
            Self::RecordVersionConflict => {
                "نسخه رکورد با نسخه فعلی آن تطابق ندارد. رکورد را دوباره بخوانید و تلاش کنید."
            }
            Self::RecordArchived => "این رکورد بایگانی شده است و عملیات عادی روی آن مجاز نیست.",
            Self::RecordScopeRequired => "محدوده سازمانی لازم برای این رکورد تعیین نشده است.",
            Self::RelatedUnitOutOfScope => "واحد مرتبط خارج از محدوده مجاز شماست.",
            Self::AuditEventNotFound => "رویداد ممیزی درخواستی یافت نشد.",
            Self::AuditAccessDenied => "شما مجوز مشاهده ممیزی را ندارید.",
            Self::AuditFilterInvalid => "فیلتر جستجوی ممیزی معتبر نیست.",
        }
    }

    /// The code a framework-raised error with this status maps to.
    /// Statuses outside the ADR-2 list still get the envelope: an
    /// unknown route or method is `RESOURCE_NOT_FOUND`, any other
    /// client error is a validation-style refusal, and every server
    /// error is `SERVER_ERROR` with its status kept.
    fn for_status(status: StatusCode) -> Self {
        match status {
            StatusCode::UNAUTHORIZED => Self::AuthUnauthenticated,
            StatusCode::FORBIDDEN => Self::AuthForbidden,
            StatusCode::NOT_FOUND | StatusCode::METHOD_NOT_ALLOWED => Self::ResourceNotFound,
            StatusCode::UNPROCESSABLE_ENTITY => Self::ValidationFailed,
            // A 419 (the logout cookie branch's CSRF refusal,
            // translated from the framework's 403 `TokenMismatch`
            // since laravel-rust 0.3) keeps its own code instead
            // of rendering as a validation failure.
            status if status.as_u16() == 419 => Self::CsrfTokenMismatch,
            StatusCode::TOO_MANY_REQUESTS => Self::RateLimited,
            StatusCode::BAD_REQUEST => Self::TokenRefreshTooEarly,
            StatusCode::CONFLICT => Self::Conflict,
            StatusCode::PRECONDITION_FAILED => Self::PreconditionFailed,
            _ if status.is_server_error() => Self::ServerError,
            _ => Self::ValidationFailed,
        }
    }
}

/// An API error a handler raises on purpose, with its ADR-2 code.
/// Return it with `Err(error.into_error())` — a plain `?` would use
/// the framework's blanket conversion and lose the status.
#[derive(Debug, Clone)]
pub struct ApiError {
    code: ApiErrorCode,
    message: String,
    errors: Option<BTreeMap<String, Vec<String>>>,
    retry_after_secs: Option<u64>,
}

impl ApiError {
    pub fn new(code: ApiErrorCode) -> Self {
        Self {
            code,
            message: code.default_message().to_owned(),
            errors: None,
            retry_after_secs: None,
        }
    }

    pub fn invalid_credentials() -> Self {
        Self::new(ApiErrorCode::AuthInvalidCredentials)
    }

    pub fn unauthenticated() -> Self {
        Self::new(ApiErrorCode::AuthUnauthenticated)
    }

    pub fn forbidden() -> Self {
        Self::new(ApiErrorCode::AuthForbidden)
    }

    pub fn not_found() -> Self {
        Self::new(ApiErrorCode::ResourceNotFound)
    }

    pub fn token_refresh_too_early() -> Self {
        Self::new(ApiErrorCode::TokenRefreshTooEarly)
    }

    /// The 419 CSRF refusal for the session-closing branch of
    /// `POST /api/v1/logout`. Since laravel-rust 0.3 the
    /// framework's `PreventRequestForgery` raises a 403
    /// `TokenMismatch`; the logout middleware translates it to
    /// this error so the published v1 contract (419
    /// `CSRF_TOKEN_MISMATCH`, OpenAPI) is unchanged.
    pub fn csrf_token_mismatch() -> Self {
        Self::new(ApiErrorCode::CsrfTokenMismatch)
    }

    pub fn conflict() -> Self {
        Self::new(ApiErrorCode::Conflict)
    }

    pub fn precondition_failed() -> Self {
        Self::new(ApiErrorCode::PreconditionFailed)
    }

    pub fn step_up_required() -> Self {
        Self::new(ApiErrorCode::StepUpRequired)
    }

    pub fn password_change_required() -> Self {
        Self::new(ApiErrorCode::PasswordChangeRequired)
    }

    pub fn role_not_found() -> Self {
        Self::new(ApiErrorCode::RoleNotFound)
    }

    pub fn permission_not_found() -> Self {
        Self::new(ApiErrorCode::PermissionNotFound)
    }

    pub fn role_assignment_conflict() -> Self {
        Self::new(ApiErrorCode::RoleAssignmentConflict)
    }

    /// A 422 scope refusal naming each invalid field, like
    /// [`Self::validation`] but with the scope code.
    pub fn scope_required(errors: BTreeMap<String, Vec<String>>) -> Self {
        Self {
            errors: Some(errors),
            ..Self::new(ApiErrorCode::ScopeRequired)
        }
    }

    /// A 422 scope refusal naming each invalid field, like
    /// [`Self::validation`] but with the scope code.
    pub fn scope_invalid(errors: BTreeMap<String, Vec<String>>) -> Self {
        Self {
            errors: Some(errors),
            ..Self::new(ApiErrorCode::ScopeInvalid)
        }
    }

    pub fn scope_out_of_authority() -> Self {
        Self::new(ApiErrorCode::ScopeOutOfAuthority)
    }

    /// A 422 current-password refusal naming `current_password`,
    /// like [`Self::validation`] but with the identity code.
    pub fn current_password_invalid(errors: BTreeMap<String, Vec<String>>) -> Self {
        Self {
            errors: Some(errors),
            ..Self::new(ApiErrorCode::CurrentPasswordInvalid)
        }
    }

    /// A 422 new-password policy refusal naming `new_password`,
    /// like [`Self::validation`] but with the identity code.
    pub fn password_policy_failed(errors: BTreeMap<String, Vec<String>>) -> Self {
        Self {
            errors: Some(errors),
            ..Self::new(ApiErrorCode::PasswordPolicyFailed)
        }
    }

    pub fn record_not_found() -> Self {
        Self::new(ApiErrorCode::RecordNotFound)
    }

    pub fn record_version_conflict() -> Self {
        Self::new(ApiErrorCode::RecordVersionConflict)
    }

    pub fn record_archived() -> Self {
        Self::new(ApiErrorCode::RecordArchived)
    }

    /// A 422 record-scope refusal naming the missing scope, like
    /// [`Self::validation`] but with the records code.
    pub fn record_scope_required(errors: BTreeMap<String, Vec<String>>) -> Self {
        Self {
            errors: Some(errors),
            ..Self::new(ApiErrorCode::RecordScopeRequired)
        }
    }

    pub fn related_unit_out_of_scope() -> Self {
        Self::new(ApiErrorCode::RelatedUnitOutOfScope)
    }

    pub fn audit_event_not_found() -> Self {
        Self::new(ApiErrorCode::AuditEventNotFound)
    }

    pub fn audit_access_denied() -> Self {
        Self::new(ApiErrorCode::AuditAccessDenied)
    }

    /// A 422 audit-filter refusal naming each invalid filter,
    /// like [`Self::validation`] but with the audit code.
    pub fn audit_filter_invalid(errors: BTreeMap<String, Vec<String>>) -> Self {
        Self {
            errors: Some(errors),
            ..Self::new(ApiErrorCode::AuditFilterInvalid)
        }
    }

    /// A 429 with the `Retry-After` the client must wait, in seconds.
    pub fn rate_limited(retry_after_secs: u64) -> Self {
        Self {
            retry_after_secs: Some(retry_after_secs.max(1)),
            ..Self::new(ApiErrorCode::RateLimited)
        }
    }

    /// A 422 naming each invalid field, as `errors.<field>: […]`.
    pub fn validation(errors: BTreeMap<String, Vec<String>>) -> Self {
        Self {
            errors: Some(errors),
            ..Self::new(ApiErrorCode::ValidationFailed)
        }
    }

    /// Replace the default message with a more specific Persian one.
    pub fn with_message(mut self, message: impl Into<String>) -> Self {
        self.message = message.into();
        self
    }

    pub const fn code(&self) -> ApiErrorCode {
        self.code
    }
}

impl fmt::Display for ApiError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for ApiError {}

impl ApiError {
    /// The handler error carrying this code's status (and the
    /// `Retry-After` header on a 429).
    pub fn into_error(self) -> laravel::Error {
        let retry_after_secs = self.retry_after_secs;
        let status = self.code.status();
        let error = laravel::Error::new(status, self);
        match retry_after_secs {
            Some(secs) => error.with_header("retry-after", secs.to_string()),
            None => error,
        }
    }
}

/// Whether the path belongs to the v1 API — `/api/v1` itself or
/// anything under it, but not a sibling such as `/api/v1beta`.
pub fn is_api_v1_path(path: &str) -> bool {
    path == "/api/v1" || path.starts_with("/api/v1/")
}

/// The envelope body for an error: exactly `{message, code}`, plus
/// `errors` on a 422 that names fields.
fn envelope(message: &str, code: ApiErrorCode, errors: Option<Value>) -> Value {
    let mut body = json!({ "message": message, "code": code.as_str() });
    if let Some(errors) = errors {
        body["errors"] = errors;
    }
    body
}

/// Rewrite a rendered error response into the ADR-2 envelope when
/// the request is under `/api/v1`; leave every other response —
/// web, Inertia, `/api/version` — exactly as the framework rendered
/// it. Registered with `errors.respond` in `src/app.rs`, so it also
/// covers errors raised by middleware and the fallback route, and
/// it keeps the response's status and headers (including
/// `Retry-After` on a 429).
pub fn respond(response: Response, error: &laravel::Error, request: &Request) -> Response {
    if !is_api_v1_path(request.path()) {
        return response;
    }

    let status = response.status();
    let (code, message, errors) = if let Some(api_error) = error.downcast_ref::<ApiError>() {
        (
            api_error.code,
            api_error.message.clone(),
            api_error
                .errors
                .as_ref()
                .map(|errors| serde_json::to_value(errors).unwrap_or_else(|_| json!({}))),
        )
    } else if let Some(invalid) = error.downcast_ref::<InvalidInput>() {
        (
            ApiErrorCode::ValidationFailed,
            invalid.to_string(),
            Some(serde_json::to_value(invalid.errors()).unwrap_or_else(|_| json!({}))),
        )
    } else if error.is::<TooManyAttempts>() {
        (
            ApiErrorCode::RateLimited,
            ApiErrorCode::RateLimited.default_message().to_owned(),
            None,
        )
    } else {
        // A framework error: keep only its status. Its message may
        // be English or name internals (a missing model's key, a
        // failure's cause), so the envelope uses the code's Persian
        // default — a handler that wants a specific message raises
        // `ApiError` instead. This also keeps a 500 free of internal
        // detail even when `APP_DEBUG` is on.
        let code = ApiErrorCode::for_status(status);
        (code, code.default_message().to_owned(), None)
    };

    let headers: Vec<(String, String)> = response
        .headers()
        .iter()
        .filter(|(name, _)| !matches!(name.as_str(), "content-length" | "content-type" | "transfer-encoding"))
        .filter_map(|(name, value)| {
            value
                .to_str()
                .ok()
                .map(|value| (name.as_str().to_owned(), value.to_owned()))
        })
        .collect();

    let mut rewritten = Response::new((status, Json(envelope(&message, code, errors))));
    for (name, value) in headers {
        rewritten = rewritten.with_header(name, value);
    }
    rewritten
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_code_has_its_adr2_status_and_name() {
        let cases = [
            (ApiErrorCode::AuthInvalidCredentials, 401, "AUTH_INVALID_CREDENTIALS"),
            (ApiErrorCode::AuthUnauthenticated, 401, "AUTH_UNAUTHENTICATED"),
            (ApiErrorCode::AuthForbidden, 403, "AUTH_FORBIDDEN"),
            (ApiErrorCode::ResourceNotFound, 404, "RESOURCE_NOT_FOUND"),
            (ApiErrorCode::ValidationFailed, 422, "VALIDATION_FAILED"),
            (ApiErrorCode::RateLimited, 429, "RATE_LIMITED"),
            (ApiErrorCode::TokenRefreshTooEarly, 400, "TOKEN_REFRESH_TOO_EARLY"),
            (ApiErrorCode::Conflict, 409, "CONFLICT"),
            (ApiErrorCode::PreconditionFailed, 412, "PRECONDITION_FAILED"),
            (ApiErrorCode::ServerError, 500, "SERVER_ERROR"),
            (ApiErrorCode::StepUpRequired, 403, "STEP_UP_REQUIRED"),
            (ApiErrorCode::PasswordChangeRequired, 403, "PASSWORD_CHANGE_REQUIRED"),
            (ApiErrorCode::RoleNotFound, 404, "ROLE_NOT_FOUND"),
            (ApiErrorCode::PermissionNotFound, 404, "PERMISSION_NOT_FOUND"),
            (ApiErrorCode::RoleAssignmentConflict, 409, "ROLE_ASSIGNMENT_CONFLICT"),
            (ApiErrorCode::ScopeRequired, 422, "SCOPE_REQUIRED"),
            (ApiErrorCode::ScopeInvalid, 422, "SCOPE_INVALID"),
            (ApiErrorCode::ScopeOutOfAuthority, 403, "SCOPE_OUT_OF_AUTHORITY"),
            (ApiErrorCode::CurrentPasswordInvalid, 422, "CURRENT_PASSWORD_INVALID"),
            (ApiErrorCode::PasswordPolicyFailed, 422, "PASSWORD_POLICY_FAILED"),
            (ApiErrorCode::CsrfTokenMismatch, 419, "CSRF_TOKEN_MISMATCH"),
            (ApiErrorCode::RecordNotFound, 404, "RECORD_NOT_FOUND"),
            (ApiErrorCode::RecordVersionConflict, 409, "RECORD_VERSION_CONFLICT"),
            (ApiErrorCode::RecordArchived, 409, "RECORD_ARCHIVED"),
            (ApiErrorCode::RecordScopeRequired, 422, "RECORD_SCOPE_REQUIRED"),
            (ApiErrorCode::RelatedUnitOutOfScope, 403, "RELATED_UNIT_OUT_OF_SCOPE"),
            (ApiErrorCode::AuditEventNotFound, 404, "AUDIT_EVENT_NOT_FOUND"),
            (ApiErrorCode::AuditAccessDenied, 403, "AUDIT_ACCESS_DENIED"),
            (ApiErrorCode::AuditFilterInvalid, 422, "AUDIT_FILTER_INVALID"),
        ];
        for (code, status, name) in cases {
            assert_eq!(code.status().as_u16(), status, "{name}");
            assert_eq!(code.as_str(), name);
            assert!(!code.default_message().is_empty(), "{name}");
        }
    }

    #[test]
    fn framework_statuses_map_onto_the_closed_list() {
        assert_eq!(
            ApiErrorCode::for_status(StatusCode::UNAUTHORIZED),
            ApiErrorCode::AuthUnauthenticated
        );
        assert_eq!(
            ApiErrorCode::for_status(StatusCode::METHOD_NOT_ALLOWED),
            ApiErrorCode::ResourceNotFound
        );
        assert_eq!(
            ApiErrorCode::for_status(StatusCode::SERVICE_UNAVAILABLE),
            ApiErrorCode::ServerError
        );
        assert_eq!(
            ApiErrorCode::for_status(StatusCode::from_u16(419).expect("419 is a valid status code")),
            ApiErrorCode::CsrfTokenMismatch
        );
    }

    #[test]
    fn only_v1_paths_are_rewritten() {
        assert!(is_api_v1_path("/api/v1"));
        assert!(is_api_v1_path("/api/v1/health"));
        assert!(!is_api_v1_path("/api/v1beta"));
        assert!(!is_api_v1_path("/api/version"));
        assert!(!is_api_v1_path("/login"));
    }

    #[test]
    fn the_envelope_has_errors_only_when_fields_are_named() {
        let plain = envelope("پیام", ApiErrorCode::ResourceNotFound, None);
        assert_eq!(plain, json!({ "message": "پیام", "code": "RESOURCE_NOT_FOUND" }));

        let with_fields = envelope(
            "پیام",
            ApiErrorCode::ValidationFailed,
            Some(json!({ "n_code": ["کد ملی معتبر نیست."] })),
        );
        assert_eq!(with_fields["code"], "VALIDATION_FAILED");
        assert_eq!(with_fields["errors"]["n_code"][0], "کد ملی معتبر نیست.");
    }
}
