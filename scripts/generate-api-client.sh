#!/usr/bin/env bash
# Generate and compile the Dart client for contracts/openapi.yaml.
#
# The generated client is a CI artifact, never committed: the contract
# (contracts/openapi.yaml) is the source of truth. CI runs this script
# on every push/PR, so a spec change that breaks generation or the
# generated Dart turns the build red (API-first phase, task 10 of 12).
#
# Requirements: Java 21 (OpenAPI Generator is a Java program) and the
# Dart SDK on PATH (or JAVA_BIN / DART_BIN pointing at them). The
# generator version is pinned below -- never "latest" -- and the jar
# downloaded from Maven Central is verified against its pinned
# SHA-256 before it runs. Set OPENAPI_GENERATOR_JAR to a pre-downloaded
# jar to skip the download (the checksum is still verified).
#
# Usage: bash scripts/generate-api-client.sh [output-dir]
#        (default output: build/api-client-dart, git-ignored)
set -euo pipefail

generator_version="7.28.0"
generator_sha256="5790e99b92fb0d3c423aebe524222fbb7b835e7088bafcc4f241f93f73845b00"
spec="contracts/openapi.yaml"
out="${1:-build/api-client-dart}"
java_bin="${JAVA_BIN:-java}"
dart_bin="${DART_BIN:-dart}"

case "$out" in
    ""|"/"|"."|"..")
        echo "refusing unsafe output dir: '$out'" >&2
        exit 2
        ;;
esac

jar="${OPENAPI_GENERATOR_JAR:-}"
if [ -z "$jar" ]; then
    jar="build/.cache/openapi-generator-cli-${generator_version}.jar"
    if [ ! -f "$jar" ]; then
        mkdir -p "$(dirname "$jar")"
        curl --fail --location --silent --show-error \
            --output "$jar" \
            "https://repo1.maven.org/maven2/org/openapitools/openapi-generator-cli/${generator_version}/openapi-generator-cli-${generator_version}.jar"
    fi
fi
echo "${generator_sha256}  ${jar}" | sha256sum --check --status - \
    || { echo "OpenAPI Generator jar checksum mismatch: $jar" >&2; exit 1; }

"$java_bin" -jar "$jar" validate -i "$spec"

rm -rf "$out"
# Plain `dart` (package:http), not dart-dio: the walking skeleton only
# has to prove the contract generates a compiling client, and the
# plain generator keeps the fewest dependencies. pubVersion tracks
# info.version in the contract (v1).
"$java_bin" -jar "$jar" generate \
    -i "$spec" \
    -g dart \
    -o "$out" \
    --additional-properties=pubName=rust_health_api,pubVersion=1.0.0

# Compile check. `dart analyze` errors are fatal; warnings are not,
# because generator 7.28.0 emits three known upstream warnings
# (unawaited_return_in_try_block in lib/api_client.dart) that no spec
# change can fix. The smoke program below is the real compile proof:
# it imports the whole client, constructs every API class and a model,
# and is AOT-compiled and run.
(
    cd "$out"
    "$dart_bin" pub get
    "$dart_bin" analyze --no-fatal-warnings
    mkdir -p tool
    cat > tool/smoke.dart <<'DART'
// CI smoke check for the generated client: importing and constructing
// every API class proves the generated Dart compiles as a whole.
// The basePath must be set explicitly: the contract's server is "/"
// (same origin), so the generator's default is http://localhost.
import 'package:rust_health_api/api.dart';

void main() {
  final client = ApiClient(
    basePath: 'https://example.invalid',
    authentication: HttpBearerAuth()..accessToken = 'smoke',
  );
  final auth = AuthApi(client);
  final system = SystemApi(client);
  final units = UnitsApi(client);
  final persons = PersonsApi(client);
  final tickets = TicketsApi(client);
  final users = UsersApi(client);
  final roles = RolesApi(client);
  final permissions = PermissionsApi(client);
  final login = LoginRequest(nCode: '0000000000', password: 'smoke');
  print('rust_health_api smoke: ${auth.runtimeType} '
      '${system.runtimeType} ${units.runtimeType} ${persons.runtimeType} '
      '${tickets.runtimeType} ${users.runtimeType} ${roles.runtimeType} '
      '${permissions.runtimeType} ${login.nCode} ${Ability.unitsColonRead}');
}
DART
    "$dart_bin" compile exe tool/smoke.dart -o tool/smoke
    ./tool/smoke
)

echo "Generated Dart client OK: $out (OpenAPI Generator $generator_version)"
