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
        }
    }

    pub const fn status(self) -> StatusCode {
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

    pub fn conflict() -> Self {
        Self::new(ApiErrorCode::Conflict)
    }

    pub fn precondition_failed() -> Self {
        Self::new(ApiErrorCode::PreconditionFailed)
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
