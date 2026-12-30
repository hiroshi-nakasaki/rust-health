//! The per-request correlation id (Records + Audit task 4 of
//! 12; contracts: audit-and-event-history v1.3 sections 2, 8
//! and 14, AUD-07). One id per request ties the response, the
//! audit events written while handling it, and any related
//! occurrences together.
//!
//! The shared contracts name no header, format or length cap,
//! so these are recorded local defaults: the header is
//! `X-Request-Id`, a client-supplied value is preserved
//! exactly only when it passes [`is_valid`] (the task-3 audit
//! writer's rule, now defined once here), and anything else —
//! missing, empty, oversized, malformed or duplicated — is
//! replaced with a fresh generated id and never reflected.
//! Generated ids are UUID v4 from the framework's OS-CSPRNG
//! helper (`laravel::str::uuid`).
//!
//! The id is correlation only. Client input influences
//! nothing else: it is never used for authentication,
//! idempotency or rate limiting, and it is carried in the
//! response header only, never in the ADR-2 error envelope
//! body. It is also never logged here; in particular it must
//! not be logged alongside tokens, passwords or a full
//! national code.

use std::fmt;

use serde::{Deserialize, Serialize};

/// The one header carrying the correlation id, in both
/// directions. Header names are case-insensitive on the wire;
/// this is the canonical spelling.
pub const HEADER_NAME: &str = "X-Request-Id";

/// The longest accepted client-supplied id. The audit
/// writer's task-3 cap, kept exactly.
pub const MAX_LENGTH: usize = 128;

const CONTEXT_KEY: &str = "request_id";

/// A validated request correlation id. Constructed only by
/// [`resolve`] (from the inbound header) or [`generate`], so
/// every value of this type is safe to reflect in a response
/// header and to store on an audit row.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct RequestId(String);

impl RequestId {
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// The id as an owned string, for storage on an audit row.
    pub fn into_string(self) -> String {
        self.0
    }
}

impl fmt::Display for RequestId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// The one request-id format rule, shared by the middleware
/// (inbound header) and the audit writer (explicit internal
/// input): non-empty, at most [`MAX_LENGTH`] characters, ASCII
/// letters/digits plus `-`, `_` and `.` only. Whitespace,
/// control characters, non-ASCII and every other punctuation
/// (including `:`) are refused, so a value can never smuggle
/// header injection or a second header line.
pub fn is_valid(request_id: &str) -> bool {
    !request_id.is_empty()
        && request_id.len() <= MAX_LENGTH
        && request_id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
}

/// A fresh cryptographically random id: UUID v4 from the
/// operating system's CSPRNG via the framework helper. Unique
/// per request for every practical purpose; no new dependency.
pub fn generate() -> RequestId {
    RequestId(laravel::str::uuid().to_string())
}

/// Decide the id for one request from its inbound header
/// values (`None` for a value that is not valid header text).
/// Exactly one value that passes [`is_valid`] is preserved
/// exactly; zero values, several values (a duplicated header
/// is ambiguous, so neither copy is trusted), or a single
/// invalid value all yield a fresh [`generate`]d id. The
/// rejected input is never reflected.
pub fn resolve<'a>(values: impl IntoIterator<Item = Option<&'a str>>) -> RequestId {
    let mut values = values.into_iter();
    match (values.next(), values.next()) {
        (Some(Some(value)), None) if is_valid(value) => RequestId(value.to_string()),
        _ => generate(),
    }
}

/// Record the current request's id for [`current`]. Called
/// only by the request-id middleware, before anything else in
/// the request runs. Stored as a *hidden* context value, like
/// the current API token, so it stays out of log lines.
pub fn set_current(request_id: &RequestId) {
    laravel::context::add_hidden(CONTEXT_KEY, request_id);
}

/// The current request's correlation id, or `None` outside a
/// request the middleware ran for (console commands, queued
/// jobs, tests that never entered a request). Call only
/// inside a request/application context.
pub fn current() -> Option<RequestId> {
    laravel::context::get_hidden(CONTEXT_KEY)
}

/// Forget the current context's id. The middleware's value
/// dies with the request context on its own; this exists for
/// tests that set a context by hand.
pub fn forget_current() {
    laravel::context::forget_hidden(CONTEXT_KEY);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_shared_rule_accepts_only_bounded_token_characters() {
        assert!(is_valid("req-01HXYZ_abc.def"));
        assert!(is_valid(&"x".repeat(MAX_LENGTH)));
        assert!(is_valid("550e8400-e29b-41d4-a716-446655440000"));

        for bad in [
            "",
            "has space",
            "tab\there",
            "line\nbreak",
            "carriage\rreturn",
            "colon:here",
            "slash/here",
            "plus+here",
            "quote\"here",
            "شناسه",
            "emoji-🔥",
        ] {
            assert!(!is_valid(bad), "{bad:?} must be refused");
        }
        assert!(!is_valid(&"x".repeat(MAX_LENGTH + 1)));
    }

    #[test]
    fn resolve_preserves_one_valid_value_and_replaces_everything_else() {
        assert_eq!(resolve([Some("client-id-1")]).as_str(), "client-id-1");

        // Missing, empty, oversized, malformed, non-text and
        // duplicated values are all replaced, never reflected.
        for values in [
            Vec::new(),
            vec![Some("")],
            vec![Some("has space")],
            vec![None],
            vec![Some("first-id"), Some("second-id")],
            vec![Some("same-id"), Some("same-id")],
        ] {
            let resolved = resolve(values);
            assert!(is_valid(resolved.as_str()), "generated id is valid");
            assert_ne!(resolved.as_str(), "first-id");
            assert_ne!(resolved.as_str(), "same-id");
        }
        let oversized = "x".repeat(MAX_LENGTH + 1);
        assert_ne!(resolve([Some(oversized.as_str())]).as_str(), oversized);
    }

    #[test]
    fn generated_ids_are_uuid_v4_and_unique() {
        let first = generate();
        let second = generate();
        assert_ne!(first, second);
        for id in [&first, &second] {
            let text = id.as_str();
            assert_eq!(text.len(), 36);
            assert_eq!(&text[14..15], "4", "version 4: {text}");
            assert!(is_valid(text));
        }
    }
}
