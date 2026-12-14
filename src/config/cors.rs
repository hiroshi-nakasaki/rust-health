use laravel::config::cors::{Allowed, Cors};
use laravel::config::{self, Env};
use laravel::time::ToSpan;

/// Parse `CORS_ALLOWED_ORIGINS`: a comma-separated list of exact
/// browser origins (API-first phase, task 12). Empty or unset
/// means no browser origin is allowed — fail-closed. The native
/// Flutter client sends no `Origin` and needs no CORS, and the
/// Inertia web panel is same-origin, so the safe default costs
/// nothing; a browser client on another origin is opted in
/// explicitly per environment, never by a wildcard.
fn allowed_origins(value: Option<&str>) -> Vec<String> {
    value
        .unwrap_or_default()
        .split(',')
        .map(str::trim)
        .filter(|origin| !origin.is_empty())
        .map(str::to_owned)
        .collect()
}

#[config::section]
fn cors(env: &Env) -> Cors {
    Cors {
        paths: vec!["api/*".to_owned()],
        // Only what the v1 API actually uses: reads and the
        // login/logout/refresh POSTs, plus the preflight itself.
        // A future write endpoint widens this list deliberately.
        methods: Allowed::only(["GET", "POST", "OPTIONS"]),
        origins: Allowed::only(allowed_origins(env.get::<String>("CORS_ALLOWED_ORIGINS").as_deref())),
        origin_patterns: Vec::new(),
        // Bearer auth without cookies: `credentials` stays false.
        headers: Allowed::only(["authorization", "content-type", "accept"]),
        exposed_headers: Vec::new(),
        max_age: Some(0.seconds().into()),
        credentials: false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unset_or_empty_origins_allow_no_browser_origin() {
        assert!(allowed_origins(None).is_empty());
        assert!(allowed_origins(Some("")).is_empty());
        assert!(allowed_origins(Some(" , ,")).is_empty());
    }

    #[test]
    fn origins_are_a_trimmed_comma_separated_list() {
        assert_eq!(
            allowed_origins(Some("https://app.example.com, https://admin.example.com")),
            ["https://app.example.com", "https://admin.example.com"]
        );
    }
}
