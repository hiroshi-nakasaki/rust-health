use std::collections::BTreeSet;
use std::path::PathBuf;

use app::support::api_error::ApiErrorCode;
use app::support::api_tokens::ABILITY_PERMISSIONS;
use serde_yaml_ng::Value;

// API-first phase, task 9 of 12: the OpenAPI contract
// (`contracts/openapi.yaml`) and its contract test. The spec is
// the client-facing source of truth for `/api/v1`; these tests
// pin it to the code so the two cannot drift: every production
// v1 route is documented (and nothing else is), every operation
// declares how it is reached, the abilities a gated route names
// are exactly what `api_token_abilities` can issue for its
// permissions, and the error-code enum is the closed ADR-2 list.
// No database is needed: the route table comes from the built
// application, the mapping from `ABILITY_PERMISSIONS` (the table
// `api_token_abilities` reads), and the codes from `ApiErrorCode`.

/// No v1 route is excluded from the contract: task 11 removed
/// the last testing-only probe when the persons endpoints
/// landed, so every routed v1 operation must be documented.
const TESTING_ONLY_ROUTES: [(&str, &str); 0] = [];

fn spec() -> Value {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("contracts/openapi.yaml");
    let text = std::fs::read_to_string(&path).unwrap_or_else(|error| panic!("read {}: {error}", path.display()));
    serde_yaml_ng::from_str(&text).expect("contracts/openapi.yaml parses as YAML")
}

fn get<'a>(value: &'a Value, key: &str) -> Option<&'a Value> {
    value
        .as_mapping()?
        .iter()
        .find(|(name, _)| name.as_str() == Some(key))
        .map(|(_, value)| value)
}

fn required<'a>(value: &'a Value, key: &str) -> &'a Value {
    get(value, key).unwrap_or_else(|| panic!("missing key {key}"))
}

fn string_list(value: &Value) -> Vec<String> {
    value
        .as_sequence()
        .unwrap_or_else(|| panic!("expected a list, got {value:?}"))
        .iter()
        .map(|item| {
            item.as_str()
                .unwrap_or_else(|| panic!("expected a string, got {item:?}"))
                .to_string()
        })
        .collect()
}

/// Every operation in the spec as `(method, path, operation)`.
fn operations(spec: &Value) -> Vec<(String, String, Value)> {
    let mut operations = Vec::new();
    for (path, item) in required(spec, "paths").as_mapping().expect("paths is a mapping") {
        let path = path.as_str().expect("path is a string").to_string();
        for (method, operation) in item.as_mapping().expect("path item is a mapping") {
            let method = method.as_str().expect("method is a string").to_string();
            operations.push((method, path.clone(), operation.clone()));
        }
    }
    operations
}

fn schema<'a>(spec: &'a Value, name: &str) -> &'a Value {
    required(required(required(spec, "components"), "schemas"), name)
}

#[test]
fn the_spec_parses_and_is_openapi_31_for_v1() {
    let spec = spec();
    let openapi = required(&spec, "openapi").as_str().expect("openapi version");
    assert!(openapi.starts_with("3.1."), "OpenAPI 3.1.x, got {openapi}");
    let version = required(required(&spec, "info"), "version")
        .as_str()
        .expect("info.version");
    assert!(
        version.starts_with("1."),
        "info.version tracks the v1 surface, got {version}"
    );
    assert!(!operations(&spec).is_empty(), "the spec documents operations");
}

#[test]
fn the_spec_covers_exactly_the_production_v1_routes() {
    let spec = spec();
    let documented: BTreeSet<(String, String)> = operations(&spec)
        .into_iter()
        .map(|(method, path, _)| (method, path))
        .collect();

    // The framework's own route table, not a hand-kept list: a new
    // v1 route that is not documented here fails this test, and a
    // documented route that no longer exists fails it too. HEAD is
    // the framework's automatic companion to GET, not an operation.
    let application = app::create();
    let mut routed = BTreeSet::new();
    let mut excluded = BTreeSet::new();
    for route in application.routes().iter() {
        if route.uri != "/api/v1" && !route.uri.starts_with("/api/v1/") {
            continue;
        }
        for method in &route.methods {
            let method = method.to_lowercase();
            if method == "head" {
                continue;
            }
            let entry = (method, route.uri.clone());
            if TESTING_ONLY_ROUTES.iter().any(|(m, p)| *m == entry.0 && *p == entry.1) {
                excluded.insert(entry);
            } else {
                routed.insert(entry);
            }
        }
    }

    let expected_excluded: BTreeSet<(String, String)> = TESTING_ONLY_ROUTES
        .iter()
        .map(|(method, path)| (method.to_string(), path.to_string()))
        .collect();
    assert_eq!(
        excluded, expected_excluded,
        "no testing-only route remains to exclude from the contract"
    );
    assert_eq!(
        documented, routed,
        "100% of production /api/v1 routes are in the spec, and nothing else is"
    );
    assert!(
        documented.contains(&("get".to_string(), "/api/v1/health".to_string())),
        "health is permanent and public, so it is in the spec"
    );
    assert!(
        !documented.iter().any(|(_, path)| path == "/api/version"),
        "/api/version is outside v1 and outside the contract"
    );
}

#[test]
fn no_path_parameter_is_a_national_code() {
    let spec = spec();
    for (method, path, operation) in operations(&spec) {
        for segment in path.split('/') {
            let parameter = segment.trim_start_matches('{').trim_end_matches('}');
            assert_ne!(parameter, "n_code", "{method} {path} puts a national code in the path");
        }
        if let Some(parameters) = get(&operation, "parameters") {
            for parameter in parameters.as_sequence().expect("parameters is a list") {
                if get(parameter, "in").and_then(Value::as_str) == Some("path") {
                    assert_ne!(
                        get(parameter, "name").and_then(Value::as_str),
                        Some("n_code"),
                        "{method} {path} declares an n_code path parameter"
                    );
                }
            }
        }
    }
}

#[test]
fn every_operation_declares_its_access() {
    let spec = spec();
    let mut operation_ids = BTreeSet::new();
    for (method, path, operation) in operations(&spec) {
        let operation_id = required(&operation, "operationId")
            .as_str()
            .expect("operationId is a string");
        assert!(
            operation_ids.insert(operation_id.to_string()),
            "duplicate operationId {operation_id}"
        );

        let access = get(&operation, "x-access").and_then(Value::as_str);
        let abilities = get(&operation, "x-required-abilities");
        let permissions = get(&operation, "x-required-permissions");
        let security = required(&operation, "security")
            .as_sequence()
            .expect("security is a list");

        match access {
            Some("public") => {
                assert!(
                    abilities.is_none() && permissions.is_none(),
                    "{method} {path} is public but names abilities/permissions"
                );
                assert!(security.is_empty(), "{method} {path} is public but requires security");
            }
            Some("self") => {
                assert!(
                    abilities.is_none() && permissions.is_none(),
                    "{method} {path} is self-scoped but names abilities/permissions"
                );
                assert_eq!(security.len(), 1, "{method} {path} needs the bearer token");
                assert!(
                    get(&security[0], "bearerAuth").is_some(),
                    "{method} {path} uses bearerAuth"
                );
            }
            Some(other) => panic!("{method} {path} has unknown x-access {other}"),
            None => {
                // A gated operation: both halves of the gate, named.
                let abilities =
                    string_list(abilities.unwrap_or_else(|| panic!("{method} {path} has no access metadata at all")));
                let permissions = string_list(
                    permissions.unwrap_or_else(|| panic!("{method} {path} names abilities but no permissions")),
                );
                assert!(!abilities.is_empty(), "{method} {path} names an ability");
                assert!(!permissions.is_empty(), "{method} {path} names a permission");
                assert_eq!(security.len(), 1, "{method} {path} needs the bearer token");
                assert!(
                    get(&security[0], "bearerAuth").is_some(),
                    "{method} {path} uses bearerAuth"
                );
            }
        }
    }
}

#[test]
fn gated_abilities_are_derivable_from_their_permissions() {
    let spec = spec();

    // The Ability enum is exactly the abilities the mapping issues.
    let documented: BTreeSet<String> = string_list(required(schema(&spec, "Ability"), "enum"))
        .into_iter()
        .collect();
    let issued: BTreeSet<String> = ABILITY_PERMISSIONS
        .iter()
        .map(|(ability, _)| ability.to_string())
        .collect();
    assert_eq!(documented, issued, "Ability enum matches the mapping");

    // For every gated operation, each named ability is issued by
    // `api_token_abilities` for exactly the named permissions: the
    // spec's permission set for an ability is the mapping's set, so
    // a token carrying the ability is always derivable from a user
    // holding one of those permissions, and no permission that
    // would issue the ability is left undocumented.
    for (method, path, operation) in operations(&spec) {
        let Some(abilities) = get(&operation, "x-required-abilities") else {
            continue;
        };
        let permissions: BTreeSet<String> = string_list(required(&operation, "x-required-permissions"))
            .into_iter()
            .collect();
        for ability in string_list(abilities) {
            let mapped = ABILITY_PERMISSIONS
                .iter()
                .find(|(name, _)| *name == ability)
                .unwrap_or_else(|| panic!("{method} {path} requires unissuable ability {ability}"));
            let mapped_permissions: BTreeSet<String> =
                mapped.1.iter().map(|permission| permission.to_string()).collect();
            assert_eq!(
                permissions, mapped_permissions,
                "{method} {path}: {ability} is issued for exactly these permissions"
            );
        }
    }
}

#[test]
fn the_error_code_enum_is_the_closed_adr2_list() {
    let spec = spec();
    let documented: BTreeSet<String> = string_list(required(
        required(required(schema(&spec, "ApiError"), "properties"), "code"),
        "enum",
    ))
    .into_iter()
    .collect();

    let expected: BTreeSet<String> = [
        "AUTH_INVALID_CREDENTIALS",
        "AUTH_UNAUTHENTICATED",
        "AUTH_FORBIDDEN",
        "RESOURCE_NOT_FOUND",
        "VALIDATION_FAILED",
        "RATE_LIMITED",
        "TOKEN_REFRESH_TOO_EARLY",
        "CONFLICT",
        "PRECONDITION_FAILED",
        "SERVER_ERROR",
    ]
    .iter()
    .map(|code| code.to_string())
    .collect();
    assert_eq!(documented, expected, "the spec enum is the ADR-2 list");

    // And the code's own list is the same set: adding an
    // `ApiErrorCode` variant without documenting it (or the
    // reverse) fails here.
    let implemented: BTreeSet<String> = [
        ApiErrorCode::AuthInvalidCredentials,
        ApiErrorCode::AuthUnauthenticated,
        ApiErrorCode::AuthForbidden,
        ApiErrorCode::ResourceNotFound,
        ApiErrorCode::ValidationFailed,
        ApiErrorCode::RateLimited,
        ApiErrorCode::TokenRefreshTooEarly,
        ApiErrorCode::Conflict,
        ApiErrorCode::PreconditionFailed,
        ApiErrorCode::ServerError,
    ]
    .iter()
    .map(|code| code.as_str().to_string())
    .collect();
    assert_eq!(documented, implemented, "spec and ApiErrorCode agree");

    // The envelope itself: message and code always, errors only
    // when fields are named (422), so it is not required.
    let required_fields: BTreeSet<String> = string_list(required(schema(&spec, "ApiError"), "required"))
        .into_iter()
        .collect();
    assert_eq!(
        required_fields,
        ["code", "message"].iter().map(|f| f.to_string()).collect()
    );
}

#[test]
fn response_schemas_pin_the_exact_shapes() {
    let spec = spec();
    let cases: [(&str, &[&str]); 6] = [
        (
            "TokenResponse",
            &["token", "token_type", "expires_at", "expires_in", "abilities"],
        ),
        ("MeResponse", &["id", "name", "n_code", "abilities", "units"]),
        (
            "Unit",
            &[
                "id",
                "name",
                "description",
                "unit_type_id",
                "unit_type_name",
                "region_id",
                "region_name",
                "parent_id",
                "parent_name",
                "lat",
                "lng",
                "is_active",
                "can_receive_tickets",
                "created_at",
                "updated_at",
            ],
        ),
        ("UnitListResponse", &["data", "meta", "links"]),
        (
            "Person",
            &[
                "id",
                "n_code",
                "f_name",
                "l_name",
                "hire_date",
                "status",
                "t_id",
                "tahsil_name",
                "e_id",
                "estekhdam_name",
                "s_id",
                "semat_name",
                "r_id",
                "radif_name",
                "u_id",
                "unit_name",
                "has_user_account",
                "created_at",
                "updated_at",
            ],
        ),
        ("PersonListResponse", &["data", "meta", "links"]),
    ];
    for (name, fields) in cases {
        let documented: BTreeSet<String> = string_list(required(schema(&spec, name), "required"))
            .into_iter()
            .collect();
        let expected: BTreeSet<String> = fields.iter().map(|field| field.to_string()).collect();
        assert_eq!(documented, expected, "{name} has exactly these keys");
    }
}

#[test]
fn every_429_documents_retry_after() {
    let spec = spec();
    for (method, path, operation) in operations(&spec) {
        let responses = required(&operation, "responses");
        if let Some(rate_limited) = get(responses, "429") {
            let headers = required(rate_limited, "headers");
            assert!(
                get(headers, "Retry-After").is_some(),
                "{method} {path} 429 carries Retry-After"
            );
        }
    }
}

#[test]
fn the_reserved_contract_is_documented_but_not_implemented() {
    let spec = spec();
    let reserved = required(&spec, "x-reserved-contract");
    assert_eq!(
        get(reserved, "status").and_then(Value::as_str),
        Some("reserved-not-implemented")
    );
    assert_eq!(
        string_list(required(reserved, "request_headers")),
        ["Idempotency-Key", "If-Match"]
    );
    assert_eq!(
        string_list(required(reserved, "error_codes")),
        ["CONFLICT", "PRECONDITION_FAILED"]
    );

    // No operation accepts the reserved headers or answers the
    // reserved codes yet; they arrive with the first write
    // endpoint, and this test is updated in that task.
    for (method, path, operation) in operations(&spec) {
        if let Some(parameters) = get(&operation, "parameters") {
            for parameter in parameters.as_sequence().expect("parameters is a list") {
                let name = get(parameter, "name").and_then(Value::as_str);
                assert!(
                    name != Some("Idempotency-Key") && name != Some("If-Match"),
                    "{method} {path} uses a reserved header before it is implemented"
                );
            }
        }
        let responses = required(&operation, "responses");
        for status in ["409", "412"] {
            assert!(
                get(responses, status).is_none(),
                "{method} {path} answers reserved {status} before it is implemented"
            );
        }
    }
}

#[test]
fn the_spec_carries_no_examples() {
    fn walk(value: &Value) {
        match value {
            Value::Mapping(mapping) => {
                for (key, value) in mapping {
                    let key = key.as_str().unwrap_or_default();
                    assert!(
                        key != "example" && key != "examples",
                        "the contract carries no examples, so no real data can leak"
                    );
                    walk(value);
                }
            }
            Value::Sequence(items) => items.iter().for_each(walk),
            _ => {}
        }
    }
    walk(&spec());
}
