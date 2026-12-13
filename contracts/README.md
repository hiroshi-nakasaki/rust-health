# API contract

`openapi.yaml` is the OpenAPI 3.1 contract of the versioned `/api/v1`
surface (API-first phase, task 9 of 12). It is the source of truth:
every production v1 route is in it, and `tests/api_contract.rs` fails
when a route is missing from the contract or documented without
existing.

## Generated Dart client

CI generates a Dart client from this contract on every push and pull
request (the `API client (Dart)` job in `.github/workflows/ci.yml`,
task 10 of 12 — the end of the walking skeleton) and uploads it as the
`rust-health-api-dart-client` artifact. The generated code is never
committed; regenerate it instead:

```sh
bash scripts/generate-api-client.sh   # needs Java 21 + Dart SDK
```

The script pins OpenAPI Generator **7.28.0** (checksum-verified jar
from Maven Central, never `latest`), validates the spec, generates
the plain `dart` client (package `rust_health_api`, `pubVersion`
tracking `info.version`), then compile-checks it with `dart analyze`
(errors fatal; three known upstream warnings in `lib/api_client.dart`
are not) and an AOT-compiled smoke program that constructs every API
class. A spec change that breaks generation or the generated Dart
fails CI.

Using the client from Flutter: set `basePath` explicitly — the
contract's server is `/` (same origin), so the generated default is
`http://localhost`:

```dart
final client = ApiClient(
  basePath: 'https://your-host',
  authentication: HttpBearerAuth()..accessToken = tokenFromLogin,
);
final me = await AuthApi(client).getMe();
final units = await UnitsApi(client).listUnits(page: 1, perPage: 20);
```

Errors are the ADR-2 envelope `{message, code, errors?}`; branch on
the HTTP status and `code`, never on the Persian `message`.
