use std::collections::BTreeSet;
use std::path::PathBuf;

use app::support::api_error::ApiErrorCode;
use app::support::api_tokens::ABILITY_PERMISSIONS;
use laravel::testing::prelude::*;
use serde_yaml_ng::Value;

// API-first phase, task 9 of 12: the OpenAPI contract
// (`contracts/openapi.yaml`) and its contract test. The spec is
// the client-facing source of truth for `/api/v1`; these tests
// pin it to the code so the two cannot drift: every production
// v1 route is documented, every operation declares how it is
// reached, the abilities a gated route names are exactly what
// `api_token_abilities` can issue for its permissions, and the
// error-code enum is the closed ADR-2 list.
//
// User/role management, task 2 of 12: the section's contract is
// documented before any handler exists, so the accounting is now
// exact in three sets — documented operations = implemented
// routes + the explicit `PLANNED` list below, with no overlap
// and no gap. A planned operation carries `x-planned: true` and
// its implementation task in the spec, still answers the plain
// unknown-route 404 envelope, and each implementation task
// (4/12 users read, 5/12 create, 6/12 edit/lifecycle, 7/12
// roles/permissions/assignments, 8/12 unit membership, 11/12
// activity log) removes its entries from `PLANNED` as its
// handler lands; forgetting either half turns this file red.
//
// Records + Audit, task 1 of 12: the same contracts-first
// pattern opens the next phase — exactly 11 planned operations
// (audit-events read, the general record envelope and its
// history), each naming the task that implements it (6/12,
// 9/12, 10/12, 11/12). Task 6 of 12 implements the audit
// read pair, task 9 of 12 the records create/list/show trio,
// task 10 of 12 the five record writes and task 11 of 12 the
// record history, so PLANNED is back to exactly 0: every
// documented operation is routed.
// Except for the planned-404 probe, no database is needed: the
// route table comes from the built application, the mapping from
// `ABILITY_PERMISSIONS` (the table `api_token_abilities` reads),
// and the codes from `ApiErrorCode`.

/// No v1 route is excluded from the contract: task 11 removed
/// the last testing-only probe when the persons endpoints
/// landed, so every routed v1 operation must be documented.
const TESTING_ONLY_ROUTES: [(&str, &str); 0] = [];

/// The operations documented contracts-first but not
/// implemented yet, as `(method, path)`. This list is the only
/// place a documented-but-unrouted operation may hide: the spec
/// must mark exactly these `x-planned: true`, none of them may
/// be routed yet, and every other documented operation must be
/// routed. Remove an entry in the task that implements it (and
/// drop its `x-planned` markers in the spec).
///
/// User/role management documented its operations here in its
/// task 2 of 12 and removed them all by task 11 of 12 (the
/// activity log was last, PLANNED back to 0). Records + Audit
/// task 1 of 12 reopens the list with exactly its 11
/// operations; task 6 of 12 removes the audit-events pair,
/// task 9 of 12 the records create/list/show trio, task 10 of
/// 12 the five record writes and task 11 of 12 the record
/// history as their handlers land, so the list is empty
/// again (PLANNED = 0). Audit export and retention are
/// deferred (plan gap 9) and deliberately not planned.
const PLANNED: [(&str, &str); 0] = [];

fn planned_set() -> BTreeSet<(String, String)> {
    PLANNED
        .iter()
        .map(|(method, path)| (method.to_string(), path.to_string()))
        .collect()
}

/// The operations the spec itself marks `x-planned: true`.
fn spec_planned_set(spec: &Value) -> BTreeSet<(String, String)> {
    operations(spec)
        .into_iter()
        .filter(|(_, _, operation)| get(operation, "x-planned").and_then(Value::as_bool) == Some(true))
        .map(|(method, path, _)| (method, path))
        .collect()
}

/// Parameter names of an operation, resolving `$ref`s into
/// `components/parameters` (the shared Idempotency-Key/If-Match
/// headers), as `(name, in)` pairs.
fn parameter_names(spec: &Value, operation: &Value) -> Vec<(String, String)> {
    let mut names = Vec::new();
    let Some(parameters) = get(operation, "parameters") else {
        return names;
    };
    for parameter in parameters.as_sequence().expect("parameters is a list") {
        let resolved = match get(parameter, "$ref").and_then(Value::as_str) {
            Some(reference) => {
                let name = reference
                    .strip_prefix("#/components/parameters/")
                    .unwrap_or_else(|| panic!("unexpected parameter $ref {reference}"));
                required(required(required(spec, "components"), "parameters"), name)
            }
            None => parameter,
        };
        names.push((
            required(resolved, "name").as_str().expect("parameter name").to_string(),
            required(resolved, "in").as_str().expect("parameter in").to_string(),
        ));
    }
    names
}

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

    // Exact three-set accounting (user/role management task 2 of
    // 12): documented = implemented + PLANNED, PLANNED disjoint
    // from implemented, and the spec's own `x-planned` markers
    // are exactly the PLANNED list. Deleting a path from the
    // spec, documenting an unlisted future route, landing a
    // handler without removing its PLANNED entry, or removing an
    // entry without landing the handler all fail here.
    let planned = planned_set();
    assert_eq!(planned.len(), PLANNED.len(), "PLANNED has no duplicates");
    assert!(
        planned.is_disjoint(&routed),
        "a PLANNED operation is already routed: {:?}",
        planned.intersection(&routed).collect::<Vec<_>>()
    );
    let accounted: BTreeSet<(String, String)> = routed.union(&planned).cloned().collect();
    assert_eq!(
        documented, accounted,
        "documented operations are exactly the implemented routes plus PLANNED"
    );
    assert_eq!(
        spec_planned_set(&spec),
        planned,
        "the spec marks exactly the PLANNED operations x-planned"
    );
    assert!(
        documented.contains(&("get".to_string(), "/api/v1/health".to_string())),
        "health is permanent and public, so it is in the spec"
    );
    assert!(
        documented.contains(&("get".to_string(), "/api/v1/health/ready".to_string())),
        "readiness is permanent and public beside liveness, so it is in the spec"
    );
    assert!(
        !documented.iter().any(|(_, path)| path == "/api/version"),
        "/api/version is outside v1 and outside the contract"
    );

    // The literal person-candidates path is declared before the
    // parameterised user path, so it can never be read as an id
    // when task 4 of 12 routes both (the spec says so too).
    let paths: Vec<String> = required(&spec, "paths")
        .as_mapping()
        .expect("paths is a mapping")
        .keys()
        .map(|path| path.as_str().expect("path is a string").to_string())
        .collect();
    let candidates = paths
        .iter()
        .position(|path| path == "/api/v1/users/person-candidates")
        .expect("person-candidates is documented");
    let user = paths
        .iter()
        .position(|path| path == "/api/v1/users/{id}")
        .expect("user show is documented");
    assert!(candidates < user, "person-candidates is declared before /users/{{id}}");
}

#[laravel::test]
async fn planned_operations_still_answer_the_unknown_route_404(app: Application) {
    // PLANNED is empty since Records + Audit task 11 of 12, so
    // this probe iterates zero operations; it stays as the
    // guard for the next contracts-first phase. A PLANNED
    // operation answers with the ADR-2 `RESOURCE_NOT_FOUND`
    // envelope and
    // no extra keys: 404 like any unknown v1 path, or 405 when
    // the path itself is already routed for another method.
    // The implementation task for each entry replaces this
    // probe for its routes with real-endpoint tests.
    for (method, path) in PLANNED {
        let concrete = path
            .replace("{id}", "1")
            .replace("{user_id}", "1")
            .replace("{role_id}", "1")
            .replace("{assignment_id}", "1")
            .replace("{grant_id}", "1");
        let response = match method {
            "get" => app.get(&concrete).await,
            "post" => app.post(&concrete).await,
            "put" => app.put(&concrete).await,
            "patch" => app.patch(&concrete).await,
            "delete" => app.delete(&concrete).await,
            other => panic!("unexpected PLANNED method {other}"),
        };
        let status = response.status();
        assert!(
            status == 404 || status == 405,
            "{method} {concrete} is unimplemented (404, or 405 on a routed path), got {status}"
        );
        let body = response.json();
        let object = body
            .as_object()
            .unwrap_or_else(|| panic!("{method} {concrete} error body is a JSON object"));
        let mut keys: Vec<&str> = object.keys().map(String::as_str).collect();
        keys.sort_unstable();
        assert_eq!(
            keys,
            ["code", "message"],
            "{method} {concrete} is the exact not-found envelope"
        );
        assert_eq!(body["code"], "RESOURCE_NOT_FOUND", "{method} {concrete}");
        assert!(
            body["message"].as_str().is_some_and(|message| !message.is_empty()),
            "{method} {concrete} carries a message"
        );
    }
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

        // Planned markers are all-or-nothing: a PLANNED operation
        // names its implementation task, an implemented one
        // carries neither marker.
        let is_planned = planned_set().contains(&(method.clone(), path.clone()));
        assert_eq!(
            get(&operation, "x-planned").and_then(Value::as_bool),
            is_planned.then_some(true),
            "{method} {path} x-planned matches the PLANNED list"
        );
        assert_eq!(
            get(&operation, "x-implementation-task").is_some(),
            is_planned,
            "{method} {path} names its implementation task iff planned"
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
                if (method.as_str(), path.as_str()) == ("post", "/api/v1/logout") {
                    // Logout (#2448) is the one self-scoped
                    // operation with a second credential: Bearer
                    // or the web session cookie, never both
                    // required (each alternative is its own
                    // security requirement object).
                    assert_eq!(security.len(), 2, "{method} {path} names both credentials");
                    assert!(
                        get(&security[0], "bearerAuth").is_some(),
                        "{method} {path} uses bearerAuth"
                    );
                    assert!(
                        get(&security[1], "sessionCookie").is_some(),
                        "{method} {path} uses sessionCookie"
                    );
                } else {
                    assert_eq!(security.len(), 1, "{method} {path} needs the bearer token");
                    assert!(
                        get(&security[0], "bearerAuth").is_some(),
                        "{method} {path} uses bearerAuth"
                    );
                }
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
                // Permission mode: absent means any one named
                // permission satisfies the gate (persons); `all`
                // is the dual gate, where every named ability AND
                // every named permission is required. Naming
                // several abilities without `all` would be
                // ambiguous, so it is refused here.
                match get(&operation, "x-required-permissions-mode").and_then(Value::as_str) {
                    None => assert_eq!(
                        abilities.len(),
                        1,
                        "{method} {path} names several abilities without mode all"
                    ),
                    Some("all") => {
                        assert!(
                            abilities.len() > 1 && permissions.len() > 1,
                            "{method} {path} mode all is a real dual gate"
                        );
                    }
                    Some(other) => panic!("{method} {path} has unknown permissions mode {other}"),
                }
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
fn permission_definition_is_admin_only_in_the_contract() {
    // The shared contract names only GET /permissions; creating,
    // deleting or renaming a permission is the recorded local
    // extension (task 2 of 12) and is admin-only on top of the
    // roles:write + manage_roles gate, while a label-only edit
    // stays with manage_roles. The metadata must say so, not
    // just the prose.
    let spec = spec();
    let mut seen = BTreeSet::new();
    for (method, path, operation) in operations(&spec) {
        match (method.as_str(), path.as_str()) {
            ("post", "/api/v1/permissions") | ("delete", "/api/v1/permissions/{id}") => {
                assert_eq!(
                    get(&operation, "x-required-role").and_then(Value::as_str),
                    Some("admin"),
                    "{method} {path} is admin-only"
                );
                seen.insert((method, path));
            }
            ("patch", "/api/v1/permissions/{id}") => {
                assert_eq!(
                    get(&operation, "x-required-role-for-rename").and_then(Value::as_str),
                    Some("admin"),
                    "renaming a permission is admin-only"
                );
                assert!(
                    get(&operation, "x-required-role").is_none(),
                    "a label edit is not admin-only"
                );
                seen.insert((method, path));
            }
            _ => assert!(
                get(&operation, "x-required-role").is_none() && get(&operation, "x-required-role-for-rename").is_none(),
                "{method} {path} carries no stray role requirement"
            ),
        }
    }
    assert_eq!(seen.len(), 3, "all three permission writes are pinned");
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

    // For every gated operation, the named abilities and named
    // permissions must be derivable from each other through the
    // mapping, in both directions: every named ability is issued
    // by at least one named permission (a caller passing the
    // permission half can be minted the ability half), and every
    // named permission issues at least one named ability (no
    // permission is named that cannot contribute to the gate).
    //
    // Any-of operations (the default mode, one ability) keep the
    // stricter subset rule: every named permission issues that
    // ability. The subset may be strict — tickets meta/target-
    // units require `create_ticket` while `tickets:write` is also
    // issued for `manage_unit_tickets`, whose holders still fail
    // that permission gate.
    //
    // Dual-gate operations (`x-required-permissions-mode: all`,
    // user/role management task 2 of 12) name several abilities
    // and several permissions and require every one of both: the
    // pairing is pinned exactly — `users:write` + `roles:write`
    // with `manage_users` + `manage_roles` — so privilege
    // assignment can never be reached with only one half, and
    // neither permission issues the other pair. Records + Audit
    // task 1 of 12 adds the second dual-gate shape, record
    // ownership transfer: `records:write` + `records:transfer`
    // with `manage_records` + `transfer_record_ownership`, so
    // the special transfer permission never substitutes for
    // record visibility.
    let mut dual_gates = 0;
    for (method, path, operation) in operations(&spec) {
        let Some(abilities) = get(&operation, "x-required-abilities") else {
            continue;
        };
        let abilities: BTreeSet<String> = string_list(abilities).into_iter().collect();
        let permissions: BTreeSet<String> = string_list(required(&operation, "x-required-permissions"))
            .into_iter()
            .collect();
        let issuing = |ability: &str| -> BTreeSet<String> {
            ABILITY_PERMISSIONS
                .iter()
                .find(|(name, _)| *name == ability)
                .unwrap_or_else(|| panic!("{method} {path} requires unissuable ability {ability}"))
                .1
                .iter()
                .map(|permission| permission.to_string())
                .collect()
        };
        for ability in &abilities {
            assert!(
                !permissions.is_disjoint(&issuing(ability)),
                "{method} {path}: a named permission issues {ability}"
            );
        }
        for permission in &permissions {
            assert!(
                abilities.iter().any(|ability| issuing(ability).contains(permission)),
                "{method} {path}: {permission} issues a named ability"
            );
        }
        if get(&operation, "x-required-permissions-mode").and_then(Value::as_str) == Some("all") {
            dual_gates += 1;
            let set = |names: [&str; 2]| names.iter().map(|name| name.to_string()).collect::<BTreeSet<String>>();
            if (method.as_str(), path.as_str()) == ("post", "/api/v1/records/{id}/transfer-ownership") {
                assert_eq!(
                    abilities,
                    set(["records:transfer", "records:write"]),
                    "{method} {path} dual gate abilities"
                );
                assert_eq!(
                    permissions,
                    set(["manage_records", "transfer_record_ownership"]),
                    "{method} {path} dual gate permissions"
                );
                assert_eq!(issuing("records:write"), ["manage_records".to_string()].into());
                assert_eq!(
                    issuing("records:transfer"),
                    ["transfer_record_ownership".to_string()].into()
                );
            } else {
                assert_eq!(
                    abilities,
                    set(["roles:write", "users:write"]),
                    "{method} {path} dual gate abilities"
                );
                assert_eq!(
                    permissions,
                    set(["manage_roles", "manage_users"]),
                    "{method} {path} dual gate permissions"
                );
                // Each half is issued by exactly its own permission:
                // manage_users never mints roles:write and vice versa.
                assert_eq!(issuing("users:write"), ["manage_users".to_string()].into());
                assert_eq!(issuing("roles:write"), ["manage_roles".to_string()].into());
            }
        } else {
            for ability in &abilities {
                assert!(
                    permissions.is_subset(&issuing(ability)),
                    "{method} {path}: every permission for {ability} issues it"
                );
            }
        }
    }
    assert_eq!(
        dual_gates, 7,
        "create/update user, role assignment create/end, permission grant create/end and record ownership transfer"
    );
}

#[test]
fn the_error_code_enum_is_the_closed_list() {
    let spec = spec();
    let documented: BTreeSet<String> = string_list(required(
        required(required(schema(&spec, "ApiError"), "properties"), "code"),
        "enum",
    ))
    .into_iter()
    .collect();

    // The closed list: the ten ADR-2 codes, the two rust-health
    // local additions (STEP_UP_REQUIRED, PASSWORD_CHANGE_REQUIRED
    // — not in the shared contracts yet), the six access-
    // control section-10 codes and the two identity section-13
    // codes (CURRENT_PASSWORD_INVALID, PASSWORD_POLICY_FAILED,
    // task 9 of 12), CSRF_TOKEN_MISMATCH (419, the logout cookie
    // branch, #2448), and the eight Records + Audit codes
    // reachable from that phase's PLANNED operations (records
    // v1.1 section 12, audit v1.3 section 13; task 1 of 12). The
    // shared contract's ACCESS_DENIED is deliberately not a
    // separate code here (it maps to AUTH_FORBIDDEN) and
    // DELEGATION_NOT_ALLOWED / DELEGATION_EXPIRED are deferred
    // with general delegation, so neither may appear. Likewise
    // deferred, with explicit decisions: AUDIT_EXPORT_NOT_ALLOWED
    // and AUDIT_RETENTION_RESTRICTS_ACCESS (export/retention,
    // plan gap 9), RECORD_HAS_DEPENDENCIES (no physical-delete
    // operation), RECORD_STATE_RESTRICTS_CHANGE (no published
    // lifecycle state beyond active/archived) and
    // OWNERSHIP_CHANGE_NOT_ALLOWED / ASSIGNMENT_CHANGE_NOT_ALLOWED
    // (the gate refusal stays AUTH_FORBIDDEN).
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
        "STEP_UP_REQUIRED",
        "PASSWORD_CHANGE_REQUIRED",
        "ROLE_NOT_FOUND",
        "PERMISSION_NOT_FOUND",
        "ROLE_ASSIGNMENT_CONFLICT",
        "SCOPE_REQUIRED",
        "SCOPE_INVALID",
        "SCOPE_OUT_OF_AUTHORITY",
        "CURRENT_PASSWORD_INVALID",
        "PASSWORD_POLICY_FAILED",
        "CSRF_TOKEN_MISMATCH",
        "RECORD_NOT_FOUND",
        "RECORD_VERSION_CONFLICT",
        "RECORD_ARCHIVED",
        "RECORD_SCOPE_REQUIRED",
        "RELATED_UNIT_OUT_OF_SCOPE",
        "AUDIT_EVENT_NOT_FOUND",
        "AUDIT_ACCESS_DENIED",
        "AUDIT_FILTER_INVALID",
    ]
    .iter()
    .map(|code| code.to_string())
    .collect();
    assert_eq!(documented, expected, "the spec enum is the closed list");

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
        ApiErrorCode::StepUpRequired,
        ApiErrorCode::PasswordChangeRequired,
        ApiErrorCode::RoleNotFound,
        ApiErrorCode::PermissionNotFound,
        ApiErrorCode::RoleAssignmentConflict,
        ApiErrorCode::ScopeRequired,
        ApiErrorCode::ScopeInvalid,
        ApiErrorCode::ScopeOutOfAuthority,
        ApiErrorCode::CurrentPasswordInvalid,
        ApiErrorCode::PasswordPolicyFailed,
        ApiErrorCode::CsrfTokenMismatch,
        ApiErrorCode::RecordNotFound,
        ApiErrorCode::RecordVersionConflict,
        ApiErrorCode::RecordArchived,
        ApiErrorCode::RecordScopeRequired,
        ApiErrorCode::RelatedUnitOutOfScope,
        ApiErrorCode::AuditEventNotFound,
        ApiErrorCode::AuditAccessDenied,
        ApiErrorCode::AuditFilterInvalid,
    ]
    .iter()
    .map(|code| code.as_str().to_string())
    .collect();
    assert_eq!(documented, implemented, "spec and ApiErrorCode agree");
    for absent in [
        "ACCESS_DENIED",
        "DELEGATION_NOT_ALLOWED",
        "DELEGATION_EXPIRED",
        "AUDIT_EXPORT_NOT_ALLOWED",
        "AUDIT_RETENTION_RESTRICTS_ACCESS",
        "RECORD_HAS_DEPENDENCIES",
        "RECORD_STATE_RESTRICTS_CHANGE",
        "OWNERSHIP_CHANGE_NOT_ALLOWED",
        "ASSIGNMENT_CHANGE_NOT_ALLOWED",
    ] {
        assert!(!documented.contains(absent), "{absent} is not a local code");
    }
    // The new codes carry their contract statuses in code.
    for (code, status) in [
        (ApiErrorCode::StepUpRequired, 403),
        (ApiErrorCode::PasswordChangeRequired, 403),
        (ApiErrorCode::RoleNotFound, 404),
        (ApiErrorCode::PermissionNotFound, 404),
        (ApiErrorCode::RoleAssignmentConflict, 409),
        (ApiErrorCode::ScopeRequired, 422),
        (ApiErrorCode::ScopeInvalid, 422),
        (ApiErrorCode::ScopeOutOfAuthority, 403),
        (ApiErrorCode::CurrentPasswordInvalid, 422),
        (ApiErrorCode::PasswordPolicyFailed, 422),
        (ApiErrorCode::CsrfTokenMismatch, 419),
        (ApiErrorCode::RecordNotFound, 404),
        (ApiErrorCode::RecordVersionConflict, 409),
        (ApiErrorCode::RecordArchived, 409),
        (ApiErrorCode::RecordScopeRequired, 422),
        (ApiErrorCode::RelatedUnitOutOfScope, 403),
        (ApiErrorCode::AuditEventNotFound, 404),
        (ApiErrorCode::AuditAccessDenied, 403),
        (ApiErrorCode::AuditFilterInvalid, 422),
    ] {
        assert_eq!(code.status().as_u16(), status, "{}", code.as_str());
    }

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
    let cases: [(&str, &[&str]); 19] = [
        (
            "TokenResponse",
            &[
                "token",
                "token_type",
                "expires_at",
                "expires_in",
                "abilities",
                "must_change_password",
            ],
        ),
        (
            "MeResponse",
            &["id", "name", "n_code", "abilities", "units", "must_change_password"],
        ),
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
        ("TicketStatusEntry", &["value", "label"]),
        ("TicketPriorityEntry", &["value", "label"]),
        ("TicketMeta", &["statuses", "priorities"]),
        ("TicketMetaResponse", &["data"]),
        (
            "User",
            &[
                "id",
                "person_id",
                "name",
                "n_code",
                "is_active",
                "must_change_password",
                "roles",
                "direct_permissions",
                "units",
                "created_at",
                "updated_at",
            ],
        ),
        (
            "PersonCandidate",
            &["person_id", "name", "n_code", "unit_id", "unit_name"],
        ),
        (
            "Role",
            &[
                "id",
                "name",
                "label",
                "permissions",
                "users_count",
                "created_at",
                "updated_at",
            ],
        ),
        (
            "Permission",
            &[
                "id",
                "name",
                "label",
                "roles_count",
                "users_count",
                "created_at",
                "updated_at",
            ],
        ),
        ("EffectiveAccess", &["user_id", "permissions", "evaluated_at"]),
        (
            "ActivityLogEntry",
            &[
                "id",
                "actor_user_id",
                "actor_name",
                "type",
                "subject_type",
                "subject_id",
                "description",
                "old_values",
                "new_values",
                "ip_address",
                "created_at",
            ],
        ),
        (
            "Record",
            &[
                "id",
                "type",
                "title",
                "description",
                "status",
                "version",
                "creator_user_id",
                "owner_type",
                "owner_id",
                "recording_unit_id",
                "subject_unit_id",
                "assignee_user_id",
                "updated_by_user_id",
                "archived_at",
                "archived_by_user_id",
                "created_at",
                "updated_at",
            ],
        ),
        (
            "AuditEvent",
            &[
                "id",
                "occurred_at",
                "recorded_at",
                "actor_type",
                "actor_user_id",
                "actor_name",
                "action",
                "subject_type",
                "subject_id",
                "outcome",
                "request_id",
                "description",
                "changes",
                "authority_context",
                "ip_address",
            ],
        ),
        (
            "TicketTargetUnit",
            &[
                "id",
                "name",
                "unit_type_id",
                "unit_type_name",
                "parent_id",
                "parent_name",
                "region_id",
                "region_name",
            ],
        ),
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
fn every_operation_documents_the_request_id_header() {
    // Records + Audit task 4 of 12 (AUD-07): every operation
    // accepts the optional `X-Request-Id` request header and
    // every documented response carries it — implemented and
    // PLANNED alike, since the middleware is global. The id
    // is header-only: no schema gains a `request_id` property
    // from this (the AuditEvent DTO's own field is task 6).
    let spec = spec();

    let parameter = required(required(required(&spec, "components"), "parameters"), "RequestId");
    assert_eq!(required(parameter, "name").as_str(), Some("X-Request-Id"));
    assert_eq!(required(parameter, "in").as_str(), Some("header"));
    assert_eq!(
        get(parameter, "required").and_then(Value::as_bool),
        Some(false),
        "the request header is optional"
    );
    let header = required(required(required(&spec, "components"), "headers"), "RequestId");
    assert_eq!(required(required(header, "schema"), "maxLength").as_i64(), Some(128));

    for (method, path, operation) in operations(&spec) {
        assert!(
            parameter_names(&spec, &operation).contains(&("X-Request-Id".to_string(), "header".to_string())),
            "{method} {path} accepts X-Request-Id"
        );
        let responses = required(&operation, "responses")
            .as_mapping()
            .expect("responses is a mapping");
        for (status, response) in responses {
            let headers = required(response, "headers");
            assert!(
                get(headers, "X-Request-Id").is_some(),
                "{method} {path} {} carries X-Request-Id",
                status.as_str().unwrap_or("?")
            );
        }
    }
}

#[test]
fn logout_documents_the_cookie_branch() {
    // #2448: logout is the one operation with a 419 (CSRF on the
    // session-closing branch) and a Clear-Site-Data response
    // header, and the sessionCookie scheme exists beside
    // bearerAuth. No other operation may grow either.
    let spec = spec();
    let schemes = required(required(&spec, "components"), "securitySchemes");
    assert!(get(schemes, "bearerAuth").is_some(), "bearerAuth scheme");
    let session_cookie = required(schemes, "sessionCookie");
    assert_eq!(required(session_cookie, "type").as_str(), Some("apiKey"));
    assert_eq!(required(session_cookie, "in").as_str(), Some("cookie"));

    for (method, path, operation) in operations(&spec) {
        let responses = required(&operation, "responses");
        let is_logout = (method.as_str(), path.as_str()) == ("post", "/api/v1/logout");
        assert_eq!(
            get(responses, "419").is_some(),
            is_logout,
            "{method} {path} documents 419 iff it is logout"
        );
        if is_logout {
            let ok = required(responses, "200");
            let headers = required(ok, "headers");
            assert!(
                get(headers, "Clear-Site-Data").is_some(),
                "logout 200 documents Clear-Site-Data"
            );
        }
    }
}

#[test]
fn idempotency_and_if_match_live_only_on_their_writes() {
    // Task 9 reserved Idempotency-Key/If-Match + 409/412 with no
    // operation using them. User/role management task 2 of 12
    // moves them into the planned contract: Idempotency-Key on
    // POST /users and POST /roles only, If-Match on the user/role
    // edits (PUT /users/{id}, PATCH /roles/{role_id} and the
    // role-permissions replace) only. Task 5 of 12 implements
    // POST /users, so its 409 (already-has-an-account and the
    // idempotency conflict) is the one implemented 409. Task
    // 6 of 12 implements PUT /users/{id}, so its 412 (stale
    // If-Match) is the one implemented 412. Task 7 of 12
    // implements the role edits and the assignment/grant
    // writes, so the implemented 409s are exactly the writes
    // below (duplicate name, duplicate/end conflict,
    // idempotency) and the implemented 412s the three
    // If-Match edits. Records + Audit task 1 of 12 extends both
    // headers into the planned contract: Idempotency-Key also on
    // POST /records, and a REQUIRED version If-Match on
    // PATCH /records/{id} whose stale answer is 409
    // RECORD_VERSION_CONFLICT, deliberately not 412 (plan
    // gap 11) — so that one If-Match operation documents 409.
    let spec = spec();
    assert!(
        get(&spec, "x-reserved-contract").is_none(),
        "the task-9 reservation block is superseded by the planned contract"
    );

    let idempotency = required(required(required(&spec, "components"), "parameters"), "IdempotencyKey");
    assert_eq!(required(idempotency, "name").as_str(), Some("Idempotency-Key"));
    let key_schema = required(idempotency, "schema");
    assert_eq!(required(key_schema, "minLength").as_i64(), Some(8));
    assert_eq!(required(key_schema, "maxLength").as_i64(), Some(128));
    let if_match = required(required(required(&spec, "components"), "parameters"), "IfMatch");
    assert_eq!(required(if_match, "name").as_str(), Some("If-Match"));

    let mut idempotency_on = BTreeSet::new();
    let mut if_match_on = BTreeSet::new();
    for (method, path, operation) in operations(&spec) {
        let is_planned = planned_set().contains(&(method.clone(), path.clone()));
        for (name, location) in parameter_names(&spec, &operation) {
            if name == "Idempotency-Key" {
                assert_eq!(location, "header");
                idempotency_on.insert((method.clone(), path.clone()));
            }
            if name == "If-Match" {
                assert_eq!(location, "header");
                if_match_on.insert((method.clone(), path.clone()));
            }
        }
        if !is_planned {
            let responses = required(&operation, "responses");
            const IMPLEMENTED_412: [(&str, &str); 3] = [
                ("put", "/api/v1/users/{id}"),
                ("patch", "/api/v1/roles/{role_id}"),
                ("put", "/api/v1/roles/{role_id}/permissions"),
            ];
            if !IMPLEMENTED_412.contains(&(method.as_str(), path.as_str())) {
                assert!(
                    get(responses, "412").is_none(),
                    "{method} {path} is implemented but answers 412 outside the If-Match edits"
                );
            }
            const IMPLEMENTED_409: [(&str, &str); 13] = [
                ("post", "/api/v1/users"),
                ("post", "/api/v1/roles"),
                ("patch", "/api/v1/roles/{role_id}"),
                ("post", "/api/v1/permissions"),
                ("patch", "/api/v1/permissions/{id}"),
                ("post", "/api/v1/users/{user_id}/role-assignments"),
                ("post", "/api/v1/role-assignments/{assignment_id}/end"),
                ("post", "/api/v1/users/{user_id}/permission-grants"),
                ("post", "/api/v1/permission-grants/{grant_id}/end"),
                // Records + Audit task 9 of 12: the idempotency
                // conflict on record creation.
                ("post", "/api/v1/records"),
                // Records + Audit task 10 of 12: the record
                // edit's version conflict / archived refusal,
                // and the archived refusal on transfer/assign
                // (archive/restore themselves answer no 409 —
                // an invalid transition is a no-op success).
                ("patch", "/api/v1/records/{id}"),
                ("post", "/api/v1/records/{id}/transfer-ownership"),
                ("post", "/api/v1/records/{id}/assign"),
            ];
            if !IMPLEMENTED_409.contains(&(method.as_str(), path.as_str())) {
                assert!(
                    get(responses, "409").is_none(),
                    "{method} {path} is implemented but answers 409 outside the conflict writes"
                );
            }
        }
    }
    assert_eq!(
        idempotency_on,
        [
            ("post".to_string(), "/api/v1/users".to_string()),
            ("post".to_string(), "/api/v1/roles".to_string()),
            ("post".to_string(), "/api/v1/records".to_string()),
        ]
        .into_iter()
        .collect::<BTreeSet<_>>(),
        "Idempotency-Key is exactly on POST /users, POST /roles and POST /records"
    );
    assert_eq!(
        if_match_on,
        [
            ("put".to_string(), "/api/v1/users/{id}".to_string()),
            ("patch".to_string(), "/api/v1/roles/{role_id}".to_string()),
            ("put".to_string(), "/api/v1/roles/{role_id}/permissions".to_string()),
            ("patch".to_string(), "/api/v1/records/{id}".to_string()),
        ]
        .into_iter()
        .collect::<BTreeSet<_>>(),
        "If-Match is exactly on the user/role edits and the record edit"
    );
    // And those operations document the matching refusal.
    for (method, path, operation) in operations(&spec) {
        let responses = required(&operation, "responses");
        if idempotency_on.contains(&(method.clone(), path.clone())) {
            assert!(
                get(responses, "409").is_some(),
                "{method} {path} documents the idempotency conflict"
            );
        }
        if if_match_on.contains(&(method.clone(), path.clone())) {
            if (method.as_str(), path.as_str()) == ("patch", "/api/v1/records/{id}") {
                // The record edit's stale version is 409
                // RECORD_VERSION_CONFLICT, never 412 (gap 11).
                assert!(
                    get(responses, "409").is_some() && get(responses, "412").is_none(),
                    "{method} {path} documents the version conflict as 409, not 412"
                );
            } else {
                assert!(
                    get(responses, "412").is_some(),
                    "{method} {path} documents the stale-ETag refusal"
                );
            }
        }
    }
}

#[test]
fn planned_dtos_never_carry_secrets_or_a_full_national_code() {
    let spec = spec();
    let schemas = required(required(&spec, "components"), "schemas")
        .as_mapping()
        .expect("schemas is a mapping");

    // Every password-shaped property in every schema is
    // write-only, so no response can ever carry one; that covers
    // the step-up `current_password` on the planned writes.
    let mut current_passwords = 0;
    for (name, schema) in schemas {
        let name = name.as_str().expect("schema name");
        let Some(properties) = get(schema, "properties").and_then(Value::as_mapping) else {
            continue;
        };
        for (property, definition) in properties {
            let property = property.as_str().expect("property name");
            if property == "password" || property == "current_password" {
                assert_eq!(
                    get(definition, "writeOnly").and_then(Value::as_bool),
                    Some(true),
                    "{name}.{property} is write-only"
                );
                if property == "current_password" {
                    current_passwords += 1;
                }
            }
        }
    }
    assert!(
        current_passwords >= 5,
        "the planned sensitive writes carry step-up current_password"
    );

    // Response-side n_code is always the masked 3+2 pattern. The
    // one exception is LoginRequest, where the caller sends
    // their own code; it is never echoed back unmasked.
    for name in ["MeResponse", "Person", "User", "PersonCandidate"] {
        let n_code = required(required(schema(&spec, name), "properties"), "n_code");
        let pattern = required(n_code, "pattern").as_str().expect("masked pattern");
        assert!(
            pattern.contains("{3}") && pattern.contains("{2}"),
            "{name}.n_code is masked 3+2, got {pattern}"
        );
    }

    // Person candidates are minimised: name, unit, masked code —
    // no phone, no birth_date, not even as optional properties.
    let candidate = required(schema(&spec, "PersonCandidate"), "properties")
        .as_mapping()
        .expect("candidate properties");
    for forbidden in ["phone", "birth_date"] {
        assert!(
            !candidate.keys().any(|key| key.as_str() == Some(forbidden)),
            "PersonCandidate carries no {forbidden}"
        );
    }

    // The user DTO carries must_change_password, and
    // effective-access says in the contract that it is never
    // proof of authorization.
    let user_required = string_list(required(schema(&spec, "User"), "required"));
    assert!(
        user_required.iter().any(|field| field == "must_change_password"),
        "User DTO carries must_change_password"
    );
    let effective = required(schema(&spec, "EffectiveAccess"), "description")
        .as_str()
        .expect("effective-access description");
    assert!(
        effective.contains("never proof of authorization"),
        "effective-access is display-only in the contract"
    );
}

#[test]
fn planned_lists_keep_the_one_pagination_shape() {
    // Every list operation, implemented or planned, paginates
    // the one v1 way: per_page defaults to 20 and caps at 100
    // (an invalid value is 422 in the handler, never a silent
    // clamp), and every planned gated operation documents the
    // reachable 401/403/429 refusals with Retry-After on 429
    // (pinned separately for all operations).
    let spec = spec();
    let mut lists = 0;
    for (method, path, operation) in operations(&spec) {
        if planned_set().contains(&(method.clone(), path.clone())) {
            let responses = required(&operation, "responses");
            for status in ["401", "403", "429"] {
                assert!(get(responses, status).is_some(), "{method} {path} documents {status}");
            }
        }
        let Some(parameters) = get(&operation, "parameters") else {
            continue;
        };
        for parameter in parameters.as_sequence().expect("parameters is a list") {
            if get(parameter, "name").and_then(Value::as_str) == Some("per_page") {
                lists += 1;
                let schema = required(parameter, "schema");
                assert_eq!(required(schema, "default").as_i64(), Some(20), "{method} {path}");
                assert_eq!(required(schema, "maximum").as_i64(), Some(100), "{method} {path}");
                assert_eq!(required(schema, "minimum").as_i64(), Some(1), "{method} {path}");
            }
        }
    }
    assert_eq!(
        lists, 12,
        "units, persons, target-units, the six user/role lists and the records/audit lists"
    );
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

#[test]
fn records_audit_contract_has_no_planned_operations_left() {
    // Records + Audit task 1 of 12 documented exactly 11
    // planned operations; task 6 of 12 implemented the
    // audit-events pair, task 9 of 12 the records
    // create/list/show trio, task 10 of 12 the five record
    // writes and task 11 of 12 the record history (all pinned
    // separately), so no operation carries `x-planned` or
    // `x-implementation-task` any more and PLANNED is exactly
    // 0 (the accounting test above pins documented =
    // implemented). Audit export and retention are deferred
    // (plan gap 9), so no export path may appear even as
    // PLANNED.
    let spec = spec();
    for (method, path, operation) in operations(&spec) {
        assert!(
            !path.contains("audit-export") && !path.contains("retention"),
            "{method} {path}: audit export/retention is deferred, not planned"
        );
        assert!(
            get(&operation, "x-planned").is_none() && get(&operation, "x-implementation-task").is_none(),
            "{method} {path} carries no planned markers (PLANNED = 0)"
        );
        // No path may carry a national code (the accounting
        // tests pin this too; history included).
        assert!(!path.contains("n_code"), "{method} {path} carries no n_code");
    }
    assert!(PLANNED.is_empty(), "PLANNED is exactly 0");

    // The record/audit DTOs carry no secret-shaped field at
    // all: no password, token or national code property on
    // Record or AuditEvent, and the create request cannot
    // name a creator.
    for name in ["Record", "AuditEvent", "CreateRecordRequest"] {
        let properties = required(schema(&spec, name), "properties")
            .as_mapping()
            .expect("properties is a mapping");
        for forbidden in ["password", "current_password", "token", "n_code", "creator_user_id"] {
            if name == "CreateRecordRequest" || forbidden != "creator_user_id" {
                assert!(
                    !properties.keys().any(|key| key.as_str() == Some(forbidden)),
                    "{name} carries no {forbidden}"
                );
            }
        }
    }
    // The one reference record type of this phase.
    let record_type = required(required(schema(&spec, "Record"), "properties"), "type");
    assert_eq!(string_list(required(record_type, "enum")), ["general"]);
}

#[test]
fn audit_events_read_contract_is_implemented_exactly() {
    // Records + Audit task 6 of 12: the audit read pair left
    // PLANNED (11 -> 9) with its handlers. Both operations
    // keep the exact independent gate (`audit:read` +
    // `view_audit`), document their reachable refusals with
    // the audit codes, and carry no planned markers; no
    // update/delete operation for audit events exists
    // (append-only, audit v1.3 section 7).
    let spec = spec();
    let mut seen = 0;
    for (method, path, operation) in operations(&spec) {
        if path == "/api/v1/audit-events" || path == "/api/v1/audit-events/{id}" {
            assert_eq!(method, "get", "{path} is read-only");
            seen += 1;
            assert!(
                get(&operation, "x-planned").is_none() && get(&operation, "x-implementation-task").is_none(),
                "{method} {path} carries no planned markers"
            );
            assert_eq!(
                string_list(required(&operation, "x-required-abilities")),
                ["audit:read".to_string()],
                "{method} {path} abilities"
            );
            assert_eq!(
                string_list(required(&operation, "x-required-permissions")),
                ["view_audit".to_string()],
                "{method} {path} permissions"
            );
            let responses = required(&operation, "responses");
            for status in ["200", "401", "403", "429"] {
                assert!(get(responses, status).is_some(), "{method} {path} documents {status}");
            }
            let descriptions: String = responses
                .as_mapping()
                .expect("responses is a mapping")
                .values()
                .filter_map(|response| get(response, "description").and_then(Value::as_str))
                .collect::<Vec<_>>()
                .join(" ");
            let text = format!(
                "{} {descriptions}",
                get(&operation, "description")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
            );
            for code in if path == "/api/v1/audit-events" {
                &["AUDIT_ACCESS_DENIED", "AUDIT_FILTER_INVALID", "VALIDATION_FAILED"][..]
            } else {
                &["AUDIT_ACCESS_DENIED", "AUDIT_EVENT_NOT_FOUND"][..]
            } {
                assert!(text.contains(code), "{method} {path} documents {code}");
            }
            if path == "/api/v1/audit-events" {
                assert!(get(responses, "422").is_some(), "{method} {path} documents 422");
                assert!(get(responses, "404").is_none(), "the list never answers 404");
            } else {
                assert!(get(responses, "404").is_some(), "{method} {path} documents 404");
            }
        }
    }
    assert_eq!(seen, 2, "exactly the audit-events list/show pair");
}

#[test]
fn legacy_activity_log_contract_is_unchanged_but_reconciled() {
    // Records + Audit task 7 of 12: the legacy activity log
    // keeps its exact gate (`users:read` + `manage_users`,
    // never `audit:read`/`view_audit`), its DTO and its
    // read-only shape, and now documents the reconciled
    // visibility, the `audit.read` recording and its
    // fail-closed 500. PLANNED is exactly 0 since task 11 (pinned by
    // the accounting test above); no update/delete operation
    // for activity-log entries exists on any surface.
    let spec = spec();
    let mut seen = 0;
    for (method, path, operation) in operations(&spec) {
        if path == "/api/v1/activity-log" {
            assert_eq!(method, "get", "{path} is read-only");
            seen += 1;
            assert!(
                get(&operation, "x-planned").is_none() && get(&operation, "x-implementation-task").is_none(),
                "{method} {path} carries no planned markers"
            );
            assert_eq!(
                string_list(required(&operation, "x-required-abilities")),
                ["users:read".to_string()],
                "{method} {path} abilities unchanged"
            );
            assert_eq!(
                string_list(required(&operation, "x-required-permissions")),
                ["manage_users".to_string()],
                "{method} {path} permissions unchanged"
            );
            let responses = required(&operation, "responses");
            for status in ["200", "401", "403", "422", "429", "500"] {
                assert!(get(responses, status).is_some(), "{method} {path} documents {status}");
            }
            let description = get(&operation, "description")
                .and_then(Value::as_str)
                .unwrap_or_default();
            for phrase in [
                "audit.read",
                "SERVER_ERROR",
                "snapshot is a ceiling",
                "no update or delete",
            ] {
                assert!(description.contains(phrase), "{method} {path} documents {phrase:?}");
            }
        }
    }
    assert_eq!(seen, 1, "exactly the legacy activity-log list");

    // The DTO keys are exactly the contracted eleven: the
    // web-only outcome/request_id never enter the API body.
    let entry = schema(&spec, "ActivityLogEntry");
    let mut keys: Vec<&str> = required(entry, "properties")
        .as_mapping()
        .expect("properties is a mapping")
        .keys()
        .filter_map(Value::as_str)
        .collect();
    keys.sort_unstable();
    assert_eq!(
        keys,
        [
            "actor_name",
            "actor_user_id",
            "created_at",
            "description",
            "id",
            "ip_address",
            "new_values",
            "old_values",
            "subject_id",
            "subject_type",
            "type",
        ]
    );
}

#[test]
fn records_create_list_show_contract_is_implemented_exactly() {
    // Records + Audit task 9 of 12: the records create/list/
    // show trio left PLANNED (9 -> 6) with its handlers. Each
    // operation keeps its exact gate (`records:read` or
    // `records:write` + fresh `manage_records`), documents its
    // reachable refusals with the record codes, and carries no
    // planned markers; the write operations and the history
    // are pinned below.
    let spec = spec();
    let mut seen = 0;
    for (method, path, operation) in operations(&spec) {
        let expected = match (method.as_str(), path.as_str()) {
            ("get", "/api/v1/records") => Some(("records:read", &["200", "401", "403", "422", "429"][..])),
            ("post", "/api/v1/records") => Some(("records:write", &["201", "401", "403", "409", "422", "429"][..])),
            ("get", "/api/v1/records/{id}") => Some(("records:read", &["200", "401", "403", "404", "429"][..])),
            _ => None,
        };
        let Some((ability, statuses)) = expected else {
            continue;
        };
        seen += 1;
        assert!(
            get(&operation, "x-planned").is_none() && get(&operation, "x-implementation-task").is_none(),
            "{method} {path} carries no planned markers"
        );
        assert_eq!(
            string_list(required(&operation, "x-required-abilities")),
            [ability.to_string()],
            "{method} {path} abilities"
        );
        assert_eq!(
            string_list(required(&operation, "x-required-permissions")),
            ["manage_records".to_string()],
            "{method} {path} permissions"
        );
        let responses = required(&operation, "responses");
        for status in statuses {
            assert!(get(responses, status).is_some(), "{method} {path} documents {status}");
        }
        let descriptions: String = responses
            .as_mapping()
            .expect("responses is a mapping")
            .values()
            .filter_map(|response| get(response, "description").and_then(Value::as_str))
            .collect::<Vec<_>>()
            .join(" ");
        let text = format!(
            "{} {descriptions}",
            get(&operation, "description")
                .and_then(Value::as_str)
                .unwrap_or_default()
        );
        for code in match (method.as_str(), path.as_str()) {
            ("post", "/api/v1/records") => &[
                "AUTH_FORBIDDEN",
                "RELATED_UNIT_OUT_OF_SCOPE",
                "RECORD_SCOPE_REQUIRED",
                "CONFLICT",
            ][..],
            ("get", "/api/v1/records/{id}") => &["AUTH_FORBIDDEN", "RECORD_NOT_FOUND"][..],
            _ => &["AUTH_FORBIDDEN", "VALIDATION_FAILED"][..],
        } {
            assert!(text.contains(code), "{method} {path} documents {code}");
        }
        if method == "get" && path == "/api/v1/records" {
            assert!(get(responses, "404").is_none(), "the list never answers 404");
        }
    }
    assert_eq!(seen, 3, "exactly the records create/list/show trio");
}

#[test]
fn records_writes_contract_is_implemented_exactly() {
    // Records + Audit task 10 of 12: the five record writes
    // left PLANNED (6 -> 1; history followed in task 11) with their
    // handlers. Each keeps its exact gate — transfer the dual
    // gate with `x-required-permissions-mode: all` — documents
    // its reachable refusals with the record codes, answers
    // the version `ETag` on success, and carries no planned
    // markers. Archive/restore document no 409 (an invalid
    // transition is a no-op success); PATCH/transfer/assign
    // document the archived refusal.
    let spec = spec();
    type WriteGate = (
        &'static str,
        &'static str,
        &'static [&'static str],
        &'static [&'static str],
        &'static [&'static str],
        &'static [&'static str],
    );
    let expected: [WriteGate; 5] = [
        (
            "patch",
            "/api/v1/records/{id}",
            &["records:write"],
            &["manage_records"],
            &["200", "401", "403", "404", "409", "422", "429"],
            &[
                "AUTH_FORBIDDEN",
                "RECORD_NOT_FOUND",
                "RECORD_VERSION_CONFLICT",
                "RECORD_ARCHIVED",
            ],
        ),
        (
            "post",
            "/api/v1/records/{id}/archive",
            &["records:write"],
            &["manage_records"],
            &["200", "401", "403", "404", "422", "429"],
            &["AUTH_FORBIDDEN", "RECORD_NOT_FOUND"],
        ),
        (
            "post",
            "/api/v1/records/{id}/restore",
            &["records:write"],
            &["manage_records"],
            &["200", "401", "403", "404", "422", "429"],
            &["AUTH_FORBIDDEN", "RECORD_NOT_FOUND"],
        ),
        (
            "post",
            "/api/v1/records/{id}/transfer-ownership",
            &["records:write", "records:transfer"],
            &["manage_records", "transfer_record_ownership"],
            &["200", "401", "403", "404", "409", "422", "429"],
            &[
                "AUTH_FORBIDDEN",
                "RECORD_NOT_FOUND",
                "RECORD_ARCHIVED",
                "RELATED_UNIT_OUT_OF_SCOPE",
            ],
        ),
        (
            "post",
            "/api/v1/records/{id}/assign",
            &["records:write"],
            &["manage_records"],
            &["200", "401", "403", "404", "409", "422", "429"],
            &["AUTH_FORBIDDEN", "RECORD_NOT_FOUND", "RECORD_ARCHIVED"],
        ),
    ];
    let mut seen = 0;
    for (method, path, operation) in operations(&spec) {
        let Some((_, _, abilities, permissions, statuses, codes)) =
            expected.iter().find(|(m, p, ..)| *m == method && *p == path)
        else {
            continue;
        };
        seen += 1;
        assert!(
            get(&operation, "x-planned").is_none() && get(&operation, "x-implementation-task").is_none(),
            "{method} {path} carries no planned markers"
        );
        assert_eq!(
            string_list(required(&operation, "x-required-abilities")),
            abilities.iter().map(|a| a.to_string()).collect::<Vec<_>>(),
            "{method} {path} abilities"
        );
        assert_eq!(
            string_list(required(&operation, "x-required-permissions")),
            permissions.iter().map(|p| p.to_string()).collect::<Vec<_>>(),
            "{method} {path} permissions"
        );
        // Only the transfer dual gate requires every named
        // ability and permission together.
        assert_eq!(
            get(&operation, "x-required-permissions-mode").and_then(Value::as_str),
            (path.ends_with("transfer-ownership")).then_some("all"),
            "{method} {path} permissions mode"
        );
        let responses = required(&operation, "responses");
        for status in *statuses {
            assert!(get(responses, status).is_some(), "{method} {path} documents {status}");
        }
        if !statuses.contains(&"409") {
            assert!(
                get(responses, "409").is_none(),
                "{method} {path} documents no 409 (no-op success instead)"
            );
        }
        let ok = required(responses, "200");
        assert!(
            get(required(ok, "headers"), "ETag").is_some(),
            "{method} {path} answers the version ETag"
        );
        let descriptions: String = responses
            .as_mapping()
            .expect("responses is a mapping")
            .values()
            .filter_map(|response| get(response, "description").and_then(Value::as_str))
            .collect::<Vec<_>>()
            .join(" ");
        let text = format!(
            "{} {descriptions}",
            get(&operation, "description")
                .and_then(Value::as_str)
                .unwrap_or_default()
        );
        for code in *codes {
            assert!(text.contains(code), "{method} {path} documents {code}");
        }
    }
    assert_eq!(seen, 5, "exactly the five record write operations");
}

#[test]
fn records_history_contract_is_implemented_exactly() {
    // Records + Audit task 11 of 12: the record history left
    // PLANNED (1 -> 0, the last planned operation) with its
    // handler. It keeps its exact gate (`records:read` +
    // fresh `manage_records`, no separate `view_audit`),
    // documents its reachable refusals including the
    // fail-closed `audit.read` 500, answers the one v1
    // pagination shape over `AuditEvent`, and carries no
    // planned markers. No update/delete operation exists for
    // the history or the audit trail (append-only, audit v1.3
    // section 7; AUD-08).
    let spec = spec();
    let mut seen = 0;
    for (method, path, operation) in operations(&spec) {
        if path == "/api/v1/records/{id}/history"
            || path == "/api/v1/audit-events"
            || path == "/api/v1/audit-events/{id}"
            || path == "/api/v1/activity-log"
        {
            assert_eq!(method, "get", "{path} is read-only");
        }
        if path != "/api/v1/records/{id}/history" {
            continue;
        }
        seen += 1;
        assert!(
            get(&operation, "x-planned").is_none() && get(&operation, "x-implementation-task").is_none(),
            "{method} {path} carries no planned markers"
        );
        assert_eq!(
            string_list(required(&operation, "x-required-abilities")),
            ["records:read".to_string()],
            "{method} {path} abilities"
        );
        assert_eq!(
            string_list(required(&operation, "x-required-permissions")),
            ["manage_records".to_string()],
            "{method} {path} permissions (no view_audit)"
        );
        assert!(
            get(&operation, "x-required-permissions-mode").is_none(),
            "{method} {path} is a single gate, not a dual gate"
        );
        let responses = required(&operation, "responses");
        for status in ["200", "401", "403", "404", "422", "429", "500"] {
            assert!(get(responses, status).is_some(), "{method} {path} documents {status}");
        }
        assert!(get(responses, "409").is_none(), "{method} {path} documents no 409");
        let descriptions: String = responses
            .as_mapping()
            .expect("responses is a mapping")
            .values()
            .filter_map(|response| get(response, "description").and_then(Value::as_str))
            .collect::<Vec<_>>()
            .join(" ");
        let text = format!(
            "{} {descriptions}",
            get(&operation, "description")
                .and_then(Value::as_str)
                .unwrap_or_default()
        );
        for code in [
            "AUTH_FORBIDDEN",
            "PASSWORD_CHANGE_REQUIRED",
            "RECORD_NOT_FOUND",
            "VALIDATION_FAILED",
            "SERVER_ERROR",
            "audit.read",
            "no update or delete",
        ] {
            assert!(text.contains(code), "{method} {path} documents {code}");
        }
        // Pagination only: exactly the path id plus page and
        // per_page (and the shared request-id header), no
        // filter parameter is documented for this operation.
        let mut params = parameter_names(&spec, &operation);
        params.sort();
        assert_eq!(
            params,
            [
                ("X-Request-Id".to_string(), "header".to_string()),
                ("id".to_string(), "path".to_string()),
                ("page".to_string(), "query".to_string()),
                ("per_page".to_string(), "query".to_string()),
            ],
            "{method} {path} parameters"
        );
    }
    assert_eq!(seen, 1, "exactly the record history operation");
}
