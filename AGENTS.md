# Laravel for Rust Application

This is a full-stack Laravel for Rust application with an Inertia + React + TypeScript + Tailwind frontend.

## Project Layout

- `src/app.rs` — Application configuration (`Application::configure()`), migrations, auth, routing, and middleware.
- `src/routes/` — Route definitions (`web.rs`, `api.rs`, `channels.rs`).
- `src/http/handlers/` — Request handlers organized by resource.
- `src/http/middleware/` — Application middleware (including `HandleInertiaRequests`).
- `src/models/` — Database models and factories.
- `src/config/` — Application configuration structs.
- `src/console/` — Console commands.
- `src/events/` & `src/listeners/` — Application events and listeners.
- `database/migrations/` — SQL migrations.
- `resources/js/pages/` — Inertia React page components.
- `tests/` — Feature and direct component tests (`#[laravel::test]`).

## Commands

- Run tests: `cargo test` (filter by name, e.g. `cargo test posts`)
- Run app commands: `laravel <command>` (e.g. `laravel route:list`, `laravel list`, `laravel migrate`), or `cargo run -- <command>` if the `laravel` CLI is not installed
- Lint Rust: `cargo clippy --all-targets`
- Format Rust: `cargo fmt`
- Typecheck frontend: `npm run types:check`
- Lint/format frontend: `npm run check` / `npm run check:fix`
- Build frontend assets: `npm run build` (or `npm run build:ssr` for SSR)

## Conventions

- Check the installed framework docs first. Never guess Laravel for Rust APIs from Laravel PHP or other Rust frameworks—use the `writing-laravel-rust-apps` skill to locate and read the exact Markdown docs for the installed `laravel-rust` version.
- Check sibling files before adding new code and match the application's existing patterns. Be disciplined about creating new folders—organize cleanly by domain, keep a model's factory and policy in the same file as the model, and group small sets of events or listeners together rather than splitting every type into its own file.
- Keep handlers lean and resource-oriented, using standard CRUD actions (`index`, `show`, `create`, `store`, `edit`, `update`, `destroy`). When an operation doesn't fit those verbs, create a focused sub-resource handler module rather than adding custom verb functions to an existing resource.
- Write expressive, direct, idiomatic Rust. Favor clear domain names, short cohesive functions, and shallow structure over layers of indirection (no speculative repositories or abstract wrappers). Use comments sparingly—only for a non-obvious *why*, never to narrate what the code does.
- Keep tests straightforward and focused on app behavior. Write HTTP feature tests (`app.get`, `app.post`, etc.) with subsystem fakes (`queue::fake`, `mail::fake`, etc.), and test jobs, listeners, and scheduled logic directly in their own test files. Verify changes with real tests rather than throwaway scripts, and do not test framework behavior itself.

## Phase 1 scope

Phase 1 is authentication with national code (کد ملی) only — login,
rate limiting, session/logout/password change, PHP bcrypt-hash
compatibility, and the Persian RTL login page. It is done; see the
Status checklists in `README.md`.

- Run it: dev — `laravel dev` (see README quick start); Docker —
  `docker compose up -d` (see README install guide).
- Out of scope for this phase: units, Sanctum / mobile API, and all other
  modules. Those are later phases, per the gradual migration RFC
  (Discussion #2069,
  https://github.com/asgarimehdi/h-dashboard/discussions/2069).
  Do not add them here without a new task.

## Post-auth phase: roles and permissions (done)

Implemented with `spatie-laravel-permission` 0.1.5 (0.1.2 until the Laravel Rust 0.3 step) (guard `web`, teams
off), mapping h-dashboard's PHP seeders 1:1 — 18 permissions, 4 roles
(`database/seeders/permissions.rs`, run with
`laravel db:seed --seeder=permissions`). Helpers in
`src/support/authorization.rs` (fail-closed `has_permission` /
`has_role`, subject morph `App\Models\User`); `UserPolicy` lives beside
`User` in `src/models/user.rs`; `/admin` is guarded by
`PermissionMiddleware` requiring `manage_users`. Tests in
`tests/permissions.rs` (mapping, idempotency, fail-closed, morph
interop, 401/403/200 on `/admin`).

## Personnel section (done)

10-step plan, complete. `Person` in `src/models/person.rs`
(`phone`, `birth_date`, `hire_date`, `status` default `active`;
relations to `Tahsil`/`Estekhdam`/`Semat`/`Radif` in
`src/models/{tahsil,estekhdam,semat,radif}.rs`, has-one `User`);
migrations `000005` (personnel columns on `persons`) and `000006`
(reference tables + seeders in `database/seeders/personnel.rs`).
`PersonPolicy` lives beside `Person`: read needs `kargozini` or
`manage_personnel`, write needs `manage_personnel` only. Routes in
`src/routes/web.rs` under `/kargozini/persons` (list, create, store,
edit, update, destroy); handlers in `src/http/handlers/personnel.rs`,
pages in `resources/js/pages/personnel/` (`Index`, `Create`, `Edit`)
plus `resources/js/components/PersonForm.tsx`. List supports search
(n_code/name, Persian digits normalized), reference filters, an
allowlisted sort and pagination (default 20, options 10/20/50), and
shows `has_account` per row. Form validation: `n_code` exactly 10
chars with a valid check digit and unique, `f_name`/`l_name` required,
FKs must exist, `phone` max 20 chars, valid dates, `status` only
`active|inactive|retired`; `n_code` is immutable on update. Delete is
a hard delete behind `manage_personnel`; it fails when the person has
an active user account (FK restrict). Sample data: `db:seed
sample_persons` (six persons, idempotent, opt-in — not part of the
default seeder). Tests in `tests/personnel.rs`.

Decisions to keep: the national-code check digit **is** validated in
the personnel form (unlike h-dashboard) so an un-loggable code can
never be registered; the four reference FKs are nullable for now and
get a NOT NULL follow-up migration later; `u_id` (unit) is nullable
in the form (unlike h-dashboard, where it is required) so people
seeded without a unit stay editable, and deleting a unit sets its
people's `u_id` to NULL. Soft-delete: Laravel Rust 0.1.4 does not
filter soft-deleted rows automatically — check `deleted_at IS NULL`
explicitly (the destroy path does this for the linked user account).

## Units section (steps 1–11 of 11 done)

`Unit`, `UnitType`, `UnitTypeRelationship` and `Region` in
`src/models/{unit,unit_type,region}.rs` (hierarchy via recursive CTE,
depth cap 100); migrations `000007` (the four unit tables) and
`000008` (`persons.u_id`, nullable, FK to `units` with `ON DELETE SET
NULL` / `ON UPDATE CASCADE`); seeders in `database/seeders/units.rs`
(23 types, 30 relationships, 9 regions, 834 units, idempotent).
`Person::unit` (BelongsTo) and `Unit::persons` (HasMany) are wired;
the personnel list shows the unit name, filters by `filter_u_id`,
searches the unit name (`exists_where`, the framework's `orWhereHas`)
and sorts by `unit_name` (correlated subquery, same pattern as the
other reference names). The personnel form and the list filter share
`resources/js/components/UnitTreePicker.tsx` (select indented by
depth, fed by `Unit::tree_options()`); the same component serves the
unit form's `parent_id` in step 6. `UnitPolicy` lives beside `Unit`
(read and write: `organization`; ticket toggle:
`manage_unit_tickets`); the seven `/units` routes are registered in
`src/routes/web.rs` behind `PermissionMiddleware` (`organization`).
Step 5 filled in the `index` handler (`src/http/handlers/units.rs`)
and the list page (`resources/js/pages/units/Index.tsx`): search in
`name`, type / region / parent / status filters, allowlisted sorting
(`id`, `name`, `unit_type_name`, `region_name`, `parent_name` — the
parent sort uses an aliased correlated subquery since the table is
`units` itself), pagination 20 with 10/20/50 options, h-dashboard
columns. Step 6 filled in the create/edit form
(`StoreUnit`/`UpdateUnit` with `Valid<T>`, mirroring `saveUnit()`:
`name` required, `unit_type_id` required and existing, `region_id`
nullable and existing, `parent_id` required unless the root type,
`description` max 20000) plus the three server rules — the parent
type must be allowed by the `unit_type_relationships` matrix
(including the self-edges `[22, 22]` and `[17, 17]`), no moving
under itself or a descendant, root units only for admins (a unit
that is already a root stays editable) — and the
`can_receive_tickets` flag, which is `#[fill(skip)]` and only
written for holders of `manage_unit_tickets`; the shared
`UnitForm.tsx` (with the tree picker for `parent_id`) backs
`units/Create.tsx` and `units/Edit.tsx`. Step 7 added the
`user_units` pivot (migration `000009`: `role` enum
`responsible|staff` default `staff`, `is_primary` default `false`,
`unique(user_id, unit_id)`, both FKs cascade, partial unique index
`user_units_one_primary_per_user`), `User::units()`
(BelongsToMany with the `UserUnit` join row), `primary_unit()`
and `set_primary_unit()` — the only writer of `is_primary`,
serialized per user with row locks like PHP (#2052, bounded retry
on unique violation) — the `user_units` seeder derived from
`persons.u_id` (also called by the default seeder), and the hook
in the personnel `store`/`update` handlers that sets the person's
unit as the primary unit of their login account (no account, no
error; a soft-deleted account is not touched; clearing `u_id`
leaves the primary untouched). Step 8 added the organizational
scope (`src/support/access.rs`: `accessible_unit_ids` — memberships
plus active descendants, no admin shortcut like PHP; scoped units
and personnel lists, scoped pickers, 403 scope checks on both
forms, and the decision-12 region rule). Step 9 added the delete /
deactivate / ticket-toggle path (`src/support/unit_deletion.rs`:
the impact service, the equivalent of h-dashboard's
`UnitDeletionService` — it counts only what exists here: child
units, personnel on `persons.u_id`, accounts on
`user_units.unit_id` with `deleted_at IS NULL` for the user; the
`destroy` handler refuses the delete with `describe_impact` unless
the impact is clear, with its own children-guard message first;
`set_inactive` flips `is_active`; `toggle_tickets` is gated by
`manage_unit_tickets` on top of the scope check and runs the
read-invert-save in one transaction with the row locked (#1849);
the list page has delete / deactivate / ticket-toggle buttons with
a confirm before the destructive ones). Step 10 filled in the org
chart (`units::chart` in `src/http/handlers/units.rs` and
`resources/js/pages/units/Chart.tsx`, the equivalent of
`units/chart.blade.php` in h-dashboard): the tree holds only the
caller's accessible units (step 8, no admin shortcut), nested in
memory from one name-ordered query with the depth capped at
`Unit::MAX_DEPTH` (100) — orphans and cycle leftovers list as
roots, nothing is hidden; the first three levels open by default,
a search term longer than 2 characters expands the ancestors of
its matches (at most 50, id-ordered — the tree is never filtered);
`?selected=<id>` fills the sticky detail panel with the type and
parent names, the direct and descendant user counts (both with
`deleted_at IS NULL`, decision 11) and at most 20 roster rows in
`users.id` order, and a selected unit outside the scope is 403
with h-dashboard's message. Tests in `tests/units.rs` and
`tests/personnel.rs`.

Step 11 closed the section with the two missing feature tests —
personnel-list scope exclusion (out-of-scope and NULL-`u_id` persons
not listed, `tests/personnel.rs`) and moving a non-root unit to the
root on update refused for non-admins (`tests/units.rs`) — plus the
README/AGENTS.md status updates; the full plan checklist (access,
validation, parent-type matrix incl. self-edges, cycle guard,
admin-only root, scope in both lists, delete impact, pagination,
search, chart) is now covered.

Known deferred items (not personnel work): the frontend format job
used to fail on `docker-compose.yml` and
`resources/js/pages/auth/ChangePassword.tsx` — fixed 7 December
2026 (commit `06007a3f`), and `npm run check` is green now. The
Docker smoke test still needs a server/CI environment.

## API-first phase (tasks 1–12 of 12 done)

The v1 skeleton and the ADR-2 error envelope. All v1 routes live
under `/api/v1` (`src/routes/api.rs` prefix group): public
`GET /api/v1/health` and `POST /api/v1/login`, plus the
self-scoped `POST /api/v1/logout`, `POST /api/v1/token/refresh`
and `GET /api/v1/me` behind the token guard (tasks 5–6), plus
the read-only units group (task 8) and the read-only persons
group (task 11). `GET /api/version` stays outside
v1, untouched. Every error under `/api/v1` renders exactly
`{message, code, errors?}` (`errors` only on 422): `code` is the
closed ADR-2 list in `src/support/api_error.rs`
(`AUTH_INVALID_CREDENTIALS` 401 login, `AUTH_UNAUTHENTICATED` 401
missing/invalid/expired/revoked token with no cause distinguished,
`AUTH_FORBIDDEN` 403, `RESOURCE_NOT_FOUND` 404 including
out-of-scope — never a separate out-of-scope code,
`VALIDATION_FAILED` 422, `RATE_LIMITED` 429 + `Retry-After`,
`TOKEN_REFRESH_TOO_EARLY` 400, `CONFLICT` 409 and
`PRECONDITION_FAILED` 412 reserved for idempotency/`If-Match`,
`SERVER_ERROR` 500 with no internal detail, even under
`APP_DEBUG`). Adding a code is allowed; changing an existing
code's meaning is not. `message` is Persian and changeable —
clients branch on status + `code` + `errors` keys only.

How it is wired: handlers raise `ApiError` (return
`Err(error.into_error())`, never `?` — the framework's blanket
conversion would lose the status) for the cases a status alone
cannot tell apart; `api_error::respond`, registered with
`errors.respond` in `src/app.rs`, rewrites every other rendered
error (validation `InvalidInput`, `TooManyAttempts`, `abort!`,
middleware, the API fallback, unexpected failures) into the
envelope for `/api/v1` paths only, keeping status and headers.
Framework error messages are replaced with the code's Persian
default, so a specific message means raising `ApiError`.
Web/Inertia errors render exactly as before. The envelope was
first feature-tested through a testing-only error probe; task 5
removed it and the shapes are pinned on the real paths
(`tests/api_auth.rs`, `tests/api_ability_gate.rs`, unknown-route
404 in `tests/api.rs`). The 400/409/412/500 codes have no real
path yet and are unit-tested in `src/support/api_error.rs`.

Task 2 added the token data layer only. Laravel Rust 0.1.4 has no
Sanctum, so tokens are hand-built on `api_tokens` (migration
`000010`, model `src/models/api_token.rs` with factory; reverse
`User::api_tokens` has-many): `user_id` FK cascade (`at_user_fk`),
`name`, `token_hash` (unique, 64-char SHA-256 hex — the plaintext
is never stored, there is no plaintext column, and the hash is
`#[serde(skip)]`), `abilities` jsonb (`Json<Vec<String>>`, read
abilities only in v1), `family_id` uuid (refresh family, task 6),
`expires_at` (required; 24h by plan), nullable `last_used_at` /
`rotated_at` / `revoked_at`, timestamps; indexes on `user_id` and
`family_id`. The factory needs a real user supplied
(`for_(ApiToken::user, &user)`) — a factory user has no person row
and the `users.n_code` FK rejects it. Migrations are forward-only
(no `down` in the framework); local reset is `migrate:fresh`.
Tests in `tests/api_tokens.rs` (factory, round-trip of
abilities/family/user, unique hash, cascade on user delete, exact
schema via `information_schema` + `pg_indexes`).

Task 3 added the token service and guard in
`src/support/api_tokens.rs` (`hex` + `sha2` deps, as the
framework's authentication guide prescribes). `issue(user, name,
abilities)` generates a 64-char alphanumeric plaintext via
`str::random` (OS CSPRNG, ≈381 bits), stores only its SHA-256
hex, defaults `expires_at` to 24h and a fresh `family_id` per
issue, and returns the plaintext once in `IssuedApiToken` (hand
`Debug` redacts it; never log it). `resolve(plain)` hashes,
looks up `token_hash`, and explicitly rejects expired,
`revoked_at`-set (covers rotated) and soft-deleted-user tokens —
every failure is `None`, and the guard renders one identical 401
`AUTH_UNAUTHENTICATED` envelope for all of them (missing/malformed
header included); success stamps `last_used_at` unconditionally
(one write per authenticated request; a failed stamp is a 500,
not a 401). `ApiTokenGuard` is a `#[singleton]` `RequestGuard`
mounted with `Authenticate::via::<ApiTokenGuard>()` on the v1
group in `src/routes/api.rs`. The current token reaches handlers
and later middleware through the hidden per-request context:
the guard `context::add_hidden`s a `CurrentApiToken { id,
abilities }` (no plaintext, no hash) and downstream code reads
`api_tokens::current()` — proven end to end by
`GET /api/v1/me` echoing the current token's abilities for a
real `.token(...)` request (task 5 replaced the original
testing-only authenticated probe). Caveat: `Authenticate::via` skips
the guard when a user is already on the request (`acting_as`),
so `current()` is `None` there — the ability gate fails closed
on `None` (task 4). Tests in `tests/api_token_guard.rs` (issue
stores only the hash + 24h + fresh family, resolve
success/rejections, guard admits a real token and exposes the
current token, all seven failure shapes byte-identical 401s).

Task 4 added the ability + permission gate. The single
permission -> ability mapping is `ABILITY_PERMISSIONS` /
`api_token_abilities(user)` in `src/support/api_tokens.rs`:
`organization` -> `units:read`, `kargozini` or
`manage_personnel` -> `persons:read`, in table order, no
duplicates, and nothing else — no write abilities and no
`notifications:*` are issued in v1, so a leaked token can never
write. Login issues only through that function and the
OpenAPI contract test (task 9) pins the same table. The gate is
`require_api_access(ability, permissions)` in
`src/http/middleware/api_access.rs`, mounted inside the guard
group: it requires BOTH the exact ability on the current token
(`api_tokens::current()`) AND any one of the named Spatie
permissions on the user, checked fresh per request — an ability
only attenuates, it never grants access alone, and revoking a
permission closes the API to issued tokens at once. Missing
either half, including `current() == None` under `acting_as`,
is 403 `AUTH_FORBIDDEN` in the ADR-2 envelope; a wildcard (`*`)
ability is not supported and does not pass (decision recorded
in the task 4 Notion output). The self-scoped routes (me,
logout — task 5; refresh — task 6) sit inside the guard group
but outside this gate. Proven through the testing-only
`GET /api/v1/_probe/gated/{units,persons}-read` probes with the
exact pairings the real units (task 8) and persons (task 11)
endpoints will use and real `.token(...)` requests; tests in
`tests/api_ability_gate.rs` (mapping for every permission
combination, both/ability-only/permission-only/neither,
wildcard and unrelated ability refused, persons any-of,
`acting_as` fail-closed).

Task 5 added the first real endpoints (`src/http/handlers/api.rs`,
routes in `src/routes/api.rs`). `POST /api/v1/login` is public:
`n_code` + `password` (+ optional `device_name`, max 100 chars,
trimmed, default token name `api`), Persian/Arabic digits
normalized and the check digit validated like the web login,
422 in the envelope with `errors.<field>`. Throttle mirrors the
web login — 5 *failed* attempts a minute per IP and per
account, success clears the account budget — under separate
`api-login:*` keys, refusing with 429 `RATE_LIMITED` +
`Retry-After` and firing `LoginLockout`. Credential checking is
manual, not `Auth::validate` (that needs the session guard):
query by `n_code`, one bcrypt verification always — the
account's hash, or a constant cost-12 dummy hash when the
account does not exist — and wrong password, unknown account
and soft-deleted account (`deleted_at` checked explicitly) are
the identical 401 `AUTH_INVALID_CREDENTIALS`. A successful
login rehashes when the configured cost rose (web parity),
fires `UserLoggedIn`, and answers `{token, token_type:
"Bearer", expires_at, expires_in, abilities}` with abilities
only from `api_token_abilities`. The 10-live-token cap lives in
`api_tokens::issue`: mint first, then prune (hard-delete) the
oldest live tokens beyond 10 in the same transaction, user row
locked; revoked/expired rows do not consume the budget and the
returned token is never pruned. `POST /api/v1/logout` revokes
only the current token (`revoked_at` stamp via
`api_tokens::revoke`, row kept — not h-dashboard's hard
delete), fires `UserLoggedOut`, answers `200 {message}`.
`GET /api/v1/me` answers exactly `{id, name, n_code, abilities,
units}`: name from the linked person, `n_code` masked by
`national_code::mask_national_code` (first three + last two,
`001*****79`), abilities from `api_tokens::current()` (the
token's own, never rebuilt from permissions), units = every
`user_units` membership `{id, name, role, is_primary}` in
unit-id order; no raw roles/permissions, no full national
code. Both self-scoped routes fail closed with 401
`AUTH_UNAUTHENTICATED` when there is no current token
(`acting_as`). The task-1 error probe and task-3 authenticated
probe are deleted; the gated probes remain (404 outside
testing) until tasks 8 and 11. Tests in `tests/api_auth.rs`
(login shape/abilities/Persian digits, identical 401s, 422s,
per-account and per-IP throttles, cap-10 prune, logout scope,
exact `/me` shape, fail-closed, no `n_code` in any path).

Task 6 added refresh + reuse detection (`api_tokens::refresh`
in `src/support/api_tokens.rs`, handler `api::refresh`, route
`POST /api/v1/token/refresh` inside the guard group, outside
the ability gate). Refresh rotates only the caller's current
token and only in the last 60 minutes of its life: earlier is
400 `TOKEN_REFRESH_TOO_EARLY` with the token left valid;
expired/invalid/missing is the guard's generic 401. Rotation
is one transaction locked on the token row
(`SELECT ... FOR UPDATE`, then re-check window/expiry/revoked
under the lock): conditional soft-revoke of the old row
(`rotated_at` + `revoked_at`, row kept), then mint the
replacement with the same `family_id` and `name`, abilities
rebuilt via `api_token_abilities` (never copied), 24-hour
expiry, response exactly login's shape (shared
`token_response` helper). A mint failure rolls the revoke
back. Live count is unchanged, so the cap of 10 holds and
nothing is pruned. Reuse detection lives in
`api_tokens::resolve` (the guard), like h-dashboard #2176:
presenting a row with `rotated_at` to any `/api/v1/*` route
revokes every still-active token of that family (conditional
`revoked_at IS NULL` update; only the request that revokes a
row logs one `api.token.reuse_detected` warning with only
token_id/user_id/family_id/timestamp) and answers the generic
401. Carve-outs: an expired rotated row is plain expiration
(no family revocation), and a merely revoked row (logout) is
not reuse. The race/reuse distinction: two concurrent
refreshes both pass the guard while the row is live, the row
lock serialises them, and the loser finds the row rotated
only after locking — clean 401, winner's token untouched;
a sequential replay meets the rotated row at the guard and
is reuse. No grace window, no Idempotency-Key. Soft-deleted
users fail at the guard on every request (family unusable
while deleted; sweeping the rows is task 7) and `acting_as`
with no current token fails closed 401. Tests in
`tests/api_auth.rs` (window incl. 61/60-minute boundary,
rebuild-on-permission-change, identical 401s, reuse via
refresh and via `/me`, other-family isolation, expired-rotated
and logout non-reuse, concurrent-refresh race at the service
level, cap-10 count unchanged).

Task 7 added the lifecycle revocations and the general rate
limit. `api_tokens::revoke_all_for_access_change(user)` hard-
deletes every `api_tokens` row of the user (h-dashboard's
Sanctum `tokens()->delete()`, not a `revoked_at` stamp), returns
the deleted count, and is idempotent. The web password change
(`auth::change_password`) calls it immediately after a
successful `update_password` — that framework operation bundles
the hash store with the session-fingerprint refresh and exposes
no transaction hook, so the delete cannot join its transaction;
it runs next and its error propagates. A failed change (wrong
current password, validation error) deletes nothing, the web
session is untouched beyond `update_password`'s own rotation,
and other users' tokens stay valid. There is no user/role
management UI yet: the function stands ready and tested for a
future effective role/permission change or permission
delete/rename to call, while a neutral edit (role rename,
unit-only change) must not, as in h-dashboard. The general
limit is `require_api_rate_limit`
(`src/http/middleware/api_rate_limit.rs`), mounted inside the
guard group and outside the ability gate, so the order is auth
-> rate limit -> ability and a gated 403 still counts, while a
missing/invalid token never reaches it and stays the generic
401. It is 60 requests a minute per user (key
`api-v1:user:{id}`, shared across the user's tokens/devices) on
every authenticated v1 route, self-scoped and gated probes
included; login (its own 5-a-minute throttle) and health sit
outside the guard group and are exempt. It uses
`rate_limit::attempt` (the framework token bucket: burst to 60,
then one request a second back) rather than the framework
`Throttle` middleware, because `Throttle` keys by the
authenticated user however they authenticated and would count
the token-less `acting_as` bypass, which must keep failing
closed 401/403 and never 429 — the middleware passes
`current() == None` through uncounted. Allowed responses carry
`X-RateLimit-Limit`/`X-RateLimit-Remaining`; the 61st request
is `TooManyAttempts`, rendered as the 429 `RATE_LIMITED`
envelope with `Retry-After` and `X-RateLimit-*` kept. Tests in
`tests/api_lifecycle.rs` (password change deletes all
tokens/families with real `.token(...)` requests and a fresh
login works, failed change keeps tokens, revoke-all
idempotent, 60 shared across two tokens and counting gated
403s then 61st 429, second user unaffected, health/login
exempt, recovery by time travel under a frozen clock).

## Skills

Load the relevant skill under `.agents/skills/` when working on these areas:

- `writing-laravel-rust-apps` — Locating version-matched framework docs, application structure, resource handlers, action functions, and Rust style.
- `database-and-models` — Models, typed queries, relationships, forward-only migrations, schema builder, and factories.
- `validation-and-input` — Typed request bodies (`Valid<T>`), query structs (`Query<T>`), authorization hooks, and custom rules.
- `auth-and-authorization` — Session/request authentication, auth pages, `#[policy]` structs, and permission checks.
- `queues-and-workflows` — Queued jobs, durable workflows, events, listeners, and scheduled tasks.
- `testing-laravel-rust-apps` — Writing feature tests, database/factory/seeder setup, faking subsystems, and testing jobs and scheduled code directly.
- `inertia-frontend` — Building Inertia v3 + React + TypeScript pages, forms, shared props, and Vite Plus assets.

Task 8 added the read-only units group (`units_index` /
`units_show` in `src/http/handlers/api.rs`, routes in
`src/routes/api.rs`), the end of the server-side walking
skeleton: `GET /api/v1/units` and `GET /api/v1/units/{id}`
behind the guard, the general rate limit and
`require_api_access(UNITS_READ, ["organization"])` — both
halves required, missing either (including no current token
under `acting_as`) is 403 `AUTH_FORBIDDEN`, no token is the
guard's generic 401. Scope is `access::accessible_unit_ids`
fail-closed with no admin shortcut: the list holds only
in-scope units, an empty scope is an empty list, and show of
an out-of-scope unit, a missing id and a non-numeric id are
the exact same 404 `RESOURCE_NOT_FOUND` (the id is taken as
`Params<String>` and parsed in the handler). The list query
is parsed strictly by hand from the raw query string (not
the web list's lenient `#[laravel::query]`): `search` (every
word must match `name`), filters `unit_type_id` / `region_id`
/ `parent_id` (positive ids) / `is_active` (`true`/`false`/
`1`/`0`), `sort` only from `id, name, unit_type_name,
region_name, parent_name` with `direction` `asc`/`desc`
(default `id` ascending, `id` ascending as tiebreak), and
the one v1 pagination shape `{data, meta:{current_page,
per_page, total, last_page}, links:{first, last, prev,
next}}` with `per_page` default 20, cap 100 — any invalid
`page`/`per_page`/filter/sort/direction is 422
`VALIDATION_FAILED` with `errors.<field>`, never a silent
clamp or fallback, and filters are always ANDed with the
scope so they can never widen it. Responses are the explicit
`ApiUnit` DTO with exactly `{id, name, description,
unit_type_id, unit_type_name, region_id, region_name,
parent_id, parent_name, lat, lng, is_active,
can_receive_tickets, created_at, updated_at}` (relation
names nullable, timestamps ISO-8601 UTC); show wraps the
same DTO in `{data: {...}}`. The task-4 gated units probe is
deleted and its gate tests moved to the real route
(`tests/api_ability_gate.rs`, `tests/api_lifecycle.rs`); the
persons probe remains until task 11. Tests in
`tests/api_units.rs` (scope + exact DTO + identical 404s,
empty scope, gate on both routes, pagination shape and
strict 422s, search/filters/sorts and their 422s, filter +
scope no-leak), all with real `.token(...)` requests.

Task 9 added the OpenAPI contract (`contracts/openapi.yaml`,
OpenAPI 3.1, `info.version` tracking v1) and its contract test
(`tests/api_contract.rs`, parsing via the `serde_yaml_ng`
dev-dependency). The spec documents every production v1 route —
health and login `x-access: public`, logout/refresh/me
`x-access: self`, units with `x-required-abilities: [units:read]`
+ `x-required-permissions: [organization]` — with exact schemas
from the task 5–8 implementation, the ADR-2 envelope as the
shared `ApiError` schema with the closed 10-code enum,
`Retry-After` on every 429, http bearer security only on
authenticated routes, and `Idempotency-Key`/`If-Match` + 409/412
as a documented reservation (`x-reserved-contract`, plus reserved
parameter components) that no operation uses yet. No examples
anywhere, so no real data can leak; `/api/version` is outside the
contract. The test compares the spec against the framework's own
route table (`app::create().routes()`, HEAD excluded) — 100%
path+method coverage both ways, with the testing-only persons
probe excluded by name (update that exclusion when task 11
removes the probe) — and pins zero `n_code` path parameters,
access metadata + security on every operation, the
abilities↔permissions invariant against `ABILITY_PERMISSIONS`
(the table `api_token_abilities` reads; the `Ability` enum is
exactly its abilities), the error enum against both the ADR-2
list and `ApiErrorCode`, exact response-schema key sets, and
`Retry-After` on every 429. Deleting a path from the spec turns
it red (verified by hand in task 9). No endpoint or behavior
changed; the generated client is task 10, persons task 11.

Task 10 added the generated Dart client to CI (the end of the
walking skeleton): the `API client (Dart)` job in
`.github/workflows/ci.yml` runs `scripts/generate-api-client.sh` on
every push/PR — OpenAPI Generator pinned to 7.28.0 (SHA-256-verified
jar from Maven Central, never latest; Temurin Java 21, Dart SDK
3.14.3 pinned) validates `contracts/openapi.yaml`, generates the
plain `dart` client (package `rust_health_api`, package:http, not
dart-dio) into git-ignored `build/api-client-dart`, and
compile-checks it (`dart analyze --no-fatal-warnings` — errors fatal,
the three known upstream `unawaited_return_in_try_block` warnings in
`lib/api_client.dart` are not — plus an AOT-compiled smoke program
constructing AuthApi/SystemApi/UnitsApi). The client is uploaded as
the `rust-health-api-dart-client` CI artifact and never committed;
the contract stays the source of truth, so a spec change that breaks
generation or the generated Dart fails CI. Consumers must set
`ApiClient(basePath: ...)` explicitly: the contract server is `/`
(same origin), so the generator default is `http://localhost` (see
`contracts/README.md`). No endpoint and no semantic spec change
(the spec was reformatted with `vp fmt` — the Frontend job had been
red since task 9 on its formatting; parsed equality verified); read-only
persons is task 11, hardening/CORS/prune task 12.

Task 11 added the read-only persons group (`persons_index` /
`persons_show` in `src/http/handlers/api.rs`, routes in
`src/routes/api.rs`): `GET /api/v1/persons` and
`GET /api/v1/persons/{id}` behind the guard, the general rate
limit and `require_api_access(PERSONS_READ, ["kargozini",
"manage_personnel"])` — both halves required, any-of on the
permissions, missing either (including no current token under
`acting_as`) is 403 `AUTH_FORBIDDEN`, no token is the guard's
generic 401. Scope is `access::accessible_unit_ids` applied to
`persons.u_id`, fail-closed with no admin shortcut: a null
`u_id` is never listed, an empty scope is an empty list, and
show of an out-of-scope, unit-less, missing or non-numeric id
are the exact same 404 `RESOURCE_NOT_FOUND` (the id is taken as
`Params<String>` and parsed in the handler). The list query is
parsed strictly by hand like units: `search` over
`n_code`/`f_name`/`l_name` with Persian/Arabic digits
normalized (unlike the web list, the unit name is not searched),
filters `t_id`/`e_id`/`s_id`/`r_id`/`u_id` (positive ids) and
`status` (`active`/`inactive`/`retired`), `sort` only from
`id, f_name, l_name, tahsil_name, estekhdam_name, semat_name,
radif_name, unit_name` — `n_code` is deliberately not sortable
(the returned value is masked; sorting by the full code would
leak its order) — with `direction` `asc`/`desc` (default `id`
ascending, `id` ascending as tiebreak), and the one v1
pagination shape with `per_page` default 20, cap 100 — any
invalid `page`/`per_page`/filter/sort/direction is 422
`VALIDATION_FAILED` with `errors.<field>`, and filters are
always ANDed with the scope (a `u_id` filter outside the scope
is an empty result, never an error or a leak). Responses are
the explicit `ApiPerson` DTO with exactly `{id, n_code,
f_name, l_name, hire_date, status, t_id, tahsil_name, e_id,
estekhdam_name, s_id, semat_name, r_id, radif_name, u_id,
unit_name, has_user_account, created_at, updated_at}`:
`n_code` masked like `/me` (never the full code), relation
names nullable, `hire_date` a plain date, timestamps ISO-8601
UTC, `has_user_account` only for an active account (explicit
`deleted_at IS NULL`), and `phone`/`birth_date` deliberately
absent in v1 (PII minimisation; a Flutter need would take a
separate decision); show wraps the same DTO in `{data: {...}}`.
Both operations are in `contracts/openapi.yaml` with
`x-required-abilities: [persons:read]` +
`x-required-permissions: [kargozini, manage_personnel]`, the
`Person`/`PersonListResponse`/`PersonShowResponse` schemas and
`Retry-After` on 429; the contract test counts 100% coverage
with no exclusions left, and the Dart smoke in
`scripts/generate-api-client.sh` constructs `PersonsApi` too.
The task-4 gated persons probe is deleted and its gate tests
moved to the real route (`tests/api_ability_gate.rs`); no probe
remains. Tests in `tests/api_persons.rs` (scope + exact DTO +
masked `n_code` + identical 404s, empty scope, gate any-of on
both routes, pagination shape and strict 422s,
search/filters/sorts and their 422s, filter + scope no-leak),
all with real `.token(...)` requests; 232 tests green.

Task 12 (hardening, closing the phase): CORS is no longer `Any` —
`src/config/cors.rs` reads `CORS_ALLOWED_ORIGINS` (comma-separated
exact origins; empty/unset = no browser origin, fail-closed, since
the native Flutter client needs no CORS and the web panel is
same-origin), `credentials: false`, methods `GET`/`POST`/`OPTIONS`
and headers `authorization`/`content-type`/`accept` only, paths
`api/*`; documented in `.env.example`, and the testing app allows
`https://allowed.example.com` so the CORS tests can tell allowed
from disallowed. Daily token prune: `api_tokens::prune_expired`
hard-deletes rows expired more than 24 hours ago (the Sanctum
24-hour grace; ~48h after issue), never touches unexpired rows
(revoked/rotated included, so reuse detection survives life+grace),
is idempotent and logs only the count; the
`api-tokens:prune-expired` console command
(`src/console/prune_api_tokens.rs`) is scheduled `daily()`
(`0 0 * * *`) in `src/console/mod.rs`. The plan section-7 numeric
exit criteria were verified one by one (contract test: 100% route
coverage with response/error schemas, zero `n_code` path params,
zero operations without access metadata, abilities↔permissions
invariant on 100% of routes, no spec examples; negative scope
tests green for units and persons; Dart client from the current
spec compiles in CI) and are checklisted in README's API sections
(fa + en) with the fixed v1 contracts. Tests in
`tests/api_hardening.rs` (allowed/disallowed/no-Origin CORS, prune
24h-grace boundary + idempotent, daily schedule registration).
Later work (write endpoints, new modules) follows the same fixed
contracts: error envelope + closed codes, one pagination shape,
masked `n_code` (never a path param), abilities only as a permission projection,
no `phone`/`birth_date` in persons, Idempotency-Key/If-Match
reserved until the first write endpoint, token lifecycle
24h/refresh-last-60min/cap-10/daily-prune-24h-grace, CORS via
`CORS_ALLOWED_ORIGINS` with empty default.

## Clear-Site-Data on web logout (backlog section 5, done)

The web `POST /logout` response sends `Clear-Site-Data: "cache"`,
exactly like h-dashboard (#2074, pinned by its
`LogoutTest::test_logout_clears_the_browser_cache`) — `"cache"` only,
not `"cookies"`/`"storage"`: `auth.logout()` already invalidates the
session/remember cookies and no DOM storage holds session data.
Implemented as the `clear_site_data_on_logout` middleware
(`src/http/middleware/clear_site_data.rs`, `Response::with_header`)
mounted only on that route in `src/routes/web.rs`; ordinary
responses carry no such header, and the redirect/session
behavior is unchanged. `POST /api/v1/logout` sends the same
header only on its session-cookie branch (follow-up #2448,
below); the Bearer branch carries none (the native client has
no browser site data to clear). Directives are quoted strings per spec;
browsers honour the header only in secure contexts (HTTPS). Tests:
`web_logout_sends_clear_site_data_cache_only` in `tests/auth.rs`
(header present with exact value on web logout, absent on login page
/ authenticated page) and the missing-header assertion in
`tests/api_auth.rs` logout test; 240 tests green. The Docker smoke
test remains blocked (needs Hiroshi's server).

## Tickets section (tasks 1–2 of 14 done)

Data layer only (migration `000011`): `tickets` (unique
`ticket_code` `T-` + 8, priority CHECK `low|normal|urgent` only,
status CHECK `created|forwarded|accepted|completed|rejected`
default `created`, `version` from 1 for If-Match, no
`task_id`/`schedule_id` until todos), `task_activities` (no CHECK
on `action` — h-dashboard's vocabulary is open; the transition
service owns it), `attachments`, `ticket_comments` (reply tree,
column-only soft delete — filter `deleted_at IS NULL` explicitly
everywhere, no `body_html`), `ticket_comment_reactions` (unique
triple), `notification_outbox` (events recorded in the transition
transaction; delivery is a later section), `idempotency_keys`
(unique `(user_id, route, key)`, SHA-256 request hash, saved
response for replay). Indexes `(unit_id, status)`,
`(current_assignee_id, status)`, `(ticket_id, parent_id,
created_at)`. FKs: destination unit RESTRICT, creator/assignee SET
NULL, ticket delete cascades activities/attachments/comments/
reactions, history actors RESTRICT. `Ticket` carries the
status/priority constants, the shared open/closed predicate
(archived is closed) and bounded-retry `generate_unique_code`
(the unique index stays the final guard; task 4 retries the
insert). Reverse relations live on `User`/`Unit`. Sample data is
the separate idempotent `sample_tickets` seeder, never the default
seeder. No endpoint/policy/ability/OpenAPI yet — task 2 of 14.
Tests in `tests/tickets.rs`; 251 tests green.

Task 2 added the access layer and the create-preparation pair.
`ABILITY_PERMISSIONS` gains `tickets:read` (any of
`create_ticket|view_assigned_tickets|view_all_tickets|manage_unit_tickets`
— `create_ticket` alone included, a deliberate deviation from
h-dashboard so the `user` role sees its own tickets) and
`tickets:write` (`create_ticket|manage_unit_tickets`), the first
write ability; login/refresh mint them through the same
`api_token_abilities`, and an ability still only attenuates (no
wildcard). `TicketPolicy` lives beside `Ticket`: `view` =
creator or current assignee, or destination in
`accessible_unit_ids` with `view_assigned_tickets|view_all_tickets`;
`manage` = `manage_unit_tickets` + destination in scope (the
creator/assignee exception grants no management); `create` =
`create_ticket` + eligible destination, cross-unit. No admin
shortcut, empty scope fail-closed; task 3 renders out-of-scope
as the identical 404. The one destination predicate is
`support::tickets::is_eligible_target_unit`
(`can_receive_tickets` + `is_active` + not the creator's
`persons.u_id`; no person/`u_id` = no exclusion), with
`is_eligible_target` (validator form) and
`eligible_target_unit_ids` (picker form) both deciding through
it, so picker = validator = web form (tasks 4 and 11).
`GET /api/v1/tickets/meta` and `GET /api/v1/tickets/target-units`
sit behind `require_api_access(TICKETS_WRITE, ["create_ticket"])`
(auth -> rate limit -> ability; no current token/`acting_as`
fails closed 403): meta answers exactly
`{data:{statuses:[{value,label}],priorities:[{value,label}]}}`
with the official Persian labels (`Ticket::status_label` /
`priority_label`, no legacy `medium`/`high`); target-units lists
only eligible units — out-of-scope included, own/inactive/
non-receiving never — with name search, the one v1 pagination
shape (default 20, cap 100, invalid `page`/`per_page` 422) and
the exact 8-key DTO `{id,name,unit_type_id,unit_type_name,parent_id,parent_name,region_id,region_name}`.
Both operations are in `contracts/openapi.yaml`
(`x-required-abilities: [tickets:write]`,
`x-required-permissions: [create_ticket]`, exact schemas,
401/403/422/429 with `Retry-After`); the contract invariant is
now subset, not equality — an operation's permissions must each
issue its ability, but meta requires only `create_ticket` while
`tickets:write` is also issued for `manage_unit_tickets` (whose
holders fail that gate). The Dart smoke constructs `TicketsApi`.
No ticket read/create endpoint yet (tasks 3 and 4). Tests in
`tests/api_tickets.rs`; 256 tests green.

## User/role management section (tasks 1–12 of 12 done; tickets paused)

Hiroshi redirected on 2026-12-15: tickets pause after task 2 of
14 and user/role management (backlog section 8) is the current
phase. Task 1 was the 12-task plan (Notion only). Task 2 closed
the contract before any handler: `ABILITY_PERMISSIONS` gains
`users:read` + `users:write` from `manage_users` alone and
`roles:read` + `roles:write` from `manage_roles` alone (neither
permission issues the other pair; login/refresh mint through the
same `api_token_abilities`, refresh rebuilds from current
permissions, and tokens issued before the widening carry the new
abilities only after their next login/refresh — no token
migration). Abilities still only attenuate: every gated endpoint
also checks the fresh Spatie permission, no wildcard.
`contracts/openapi.yaml` now documents 26 PLANNED operations
(`x-planned: true` + `x-implementation-task`) beside the 11
implemented ones: users list/show/person-candidates (4/12),
create (5/12), full-sync update/reset-password/deactivate/
restore (6/12), unit membership (8/12), roles/permissions CRUD,
event-sourced role assignments and permission grants,
effective-access (7/12) and the scoped activity log (11/12).
Privilege assignment (create/update user, assignment/grant
create/end) is a dual gate — `x-required-permissions-mode: all`
with `users:write` + `roles:write` and `manage_users` +
`manage_roles` together; every other gate stays any-of.
Permission create/delete/rename is admin-only
(`x-required-role: admin` / `x-required-role-for-rename: admin`)
on top of `roles:write` + `manage_roles`, a label edit is not —
the shared contract names only `GET /permissions`, so the write
side is a recorded local extension. `Idempotency-Key` (8–128
chars, 24h, replay = same 201, different body = 409) sits on
`POST /users` and `POST /roles`; `If-Match` (ETag from
`updated_at` + internal version, stale = 412) on `PUT
/users/{id}`, `PATCH /roles/{role_id}` and `PUT
/roles/{role_id}/permissions`; no implemented handler reads
either yet. The PUT full-sync and the event-sourced assignment
model coexist: task 6/12 turns the PUT diff into the same
assignment/grant service calls (create/end + audit), never a
second logic path, and the web UI uses that service too.
`ApiErrorCode` gains `STEP_UP_REQUIRED` 403 and
`PASSWORD_CHANGE_REQUIRED` 403 (rust-health local, not in the
shared contracts) plus access-control section 10's
`ROLE_NOT_FOUND`/`PERMISSION_NOT_FOUND` 404,
`ROLE_ASSIGNMENT_CONFLICT` 409, `SCOPE_REQUIRED`/`SCOPE_INVALID`
422 and `SCOPE_OUT_OF_AUTHORITY` 403 (a target user outside
scope stays the identical 404 `RESOURCE_NOT_FOUND`; that code is
only for a granted scope beyond the caller's authority). The
shared contract's `ACCESS_DENIED` maps to `AUTH_FORBIDDEN` (no
separate code) and `DELEGATION_NOT_ALLOWED`/`DELEGATION_EXPIRED`
are deferred with general delegation. DTOs stay minimal:
masked `n_code` (3+2, never in a path), `must_change_password`
on the user DTO, `current_password`/`password` write-only,
person-candidates carry name + unit + masked code only (no
`phone`/`birth_date`) and the literal path is declared before
`/users/{id}`; effective-access is display-only, never proof of
authorization. The contract test accounts exactly —
documented = implemented + the explicit `PLANNED` list in
`tests/api_contract.rs`, no overlap, no gap, spec `x-planned`
markers equal to that list, planned routes still answering the
unknown-route 404 envelope — and each implementation task
removes its entries from `PLANNED` as its handler lands. No handler yet — the service layer is task 3 below.
Tests in `tests/api_contract.rs` (14) and
`tests/api_ability_gate.rs`; 260 tests green (from 256 at
tickets task 2), clippy and fmt clean.

Task 3 built the shared service layer and guards in
`src/support/user_role_management.rs` — the one mutation path
tasks 5–8 (API) and 10–11 (web) must call; never mutate
roles/permissions/users for this section anywhere else.
Functions: `create_user` (person + hand-set password, at
least one role, `must_change_password = true`), `update_user`
(settings only, neutral), `sync_user_roles`,
`sync_user_permissions`, `sync_user_units` (explicit
responsible/staff + primary, primary written only through
`User::set_primary_unit`), `reset_user_password`,
`deactivate_user`, `restore_user`, `create_role` /
`update_role` / `delete_role`, `create_permission` /
`update_permission` / `delete_permission`. Each takes the
actor `&User` plus an `AuditContext` (ip/user-agent) and
returns `MutationOutcome<T>` (`changed`, `tokens_revoked`,
`audit_event`); a no-op sync is `changed: false` with no
audit row and no revocation. Organizational scope is NOT
checked in the service — handlers resolve scope first
(out-of-scope target is the identical 404) — and step-up is
not executed there either: `requires_step_up(StepUpAction)`
is the shared pure decision handlers consult (create,
privilege addition, reset, deactivate) before calling.
Guards are judged in the mutation transaction on
`FOR UPDATE` locked rows from fresh state, refusals are
typed `GuardError` variants carried in `laravel::Error`
(downcast to recover; `api_code()` maps to ADR-2, guards are
403 `AUTH_FORBIDDEN`): delegation-ceiling delta (non-admin
adds only privilege they hold — direct/in-role permission in
their effective set, a role they hold or whose permissions
they all hold; neutral/removing edits above the ceiling
allowed), admin reservation (non-admin: no create/edit/
delete/assign of `admin`, no edit/reset/deactivate/restore
of its holder), `admin` role and `manage_users`/
`manage_roles` undeletable/unrenamable by anyone and
unstrippable from the `admin` role, permission
create/delete/rename admin-role only (label edit under
`manage_roles`), no self-edit of own roles/direct
permissions/unit memberships/deactivation even for admins,
last active admin survives (admin role + assignment + holder
rows locked before the count; two concurrent deactivations
of the two admins have exactly one winner — a sequential
last-admin refusal is unreachable by design, since a
distinct admin actor plus an admin target is already two
active admins). Actor permission gates are re-checked in the
service (privilege assignment is the dual
`manage_users` + `manage_roles` gate; a deactivated actor is
refused). Every mutation writes exactly one `activity_logs`
row in the same transaction via the central `record_audit`
helper (14 events `user.created/updated/password_reset/
deactivated/restored/roles_changed/permissions_changed/
units_changed`, `role.created/updated/deleted`,
`permission.created/updated/deleted`; old/new from ids and
role/permission names and booleans only — never password,
full `n_code`, settings or label content; append-only, no
log reading until task 11). Effective changes call
`api_tokens::revoke_all_for_access_change` for affected
users in the same transaction (user role/direct-permission/
unit change, held role's permission change, held
role/permission deletion, permission rename, password
reset, deactivation); neutral edits (label, non-reserved
role rename, settings) revoke nothing; restore deletes
stray token rows instead of reviving any. Migration
`000012` adds `users.must_change_password` (boolean, default
false; `User` field `#[default]`, factory leaves it false);
creation and admin reset set it, enforcement is task 9, so
login behavior is unchanged. No handler/UI/endpoint in this
task; PLANNED untouched. Stack discipline in this module
(CI overflowed the test thread unboxed): every mutation and
helper returns a boxed future (`BoxFuture`, same names/args,
awaited like an `async fn`), every leaf future (query,
registrar call, model write) is boxed before awaiting, each
mutation's transaction future is `Box::pin`ned, and each
mutation body runs as two boxed phases inside its
transaction (guards, then writes; a no-op sync is an
`unchanged` flag carried to the write phase, which returns
before any write/revoke/audit). The tests mirror this
(boxed helper futures, boxed leaf awaits, long scenarios
split into boxed phase helpers). Tests in
`tests/user_role_management.rs` (13 new, 273 total; the
database tests need Postgres, in CI and locally via the
temporary pgserver instance).

Task 4 added the read-only users group (`users_index` /
`users_person_candidates` / `users_show` in
`src/http/handlers/api.rs`, routes in `src/routes/api.rs`
with the literal `/users/person-candidates` declared before
`/users/{id}`): `GET /api/v1/users`,
`GET /api/v1/users/person-candidates` and
`GET /api/v1/users/{id}` behind the guard, the general rate
limit and `require_api_access(USERS_READ, ["manage_users"])`
— both halves required, missing either (including no
current token under `acting_as`) is 403 `AUTH_FORBIDDEN`, no
token is the guard's generic 401. Scope is decision 4
fail-closed with no admin shortcut: a target user is visible
only when their `persons.u_id` OR one of their `user_units`
memberships is inside `access::accessible_unit_ids` (two
`exists_where` conditions ORed; an empty set matches
nobody), an empty scope is an empty list, and show of an
out-of-scope, missing, soft-deleted (ordinary read) or
non-numeric id are the exact same 404 `RESOURCE_NOT_FOUND`
(the id is taken as `Params<String>` and parsed in the
handler; inactive accounts still list with
`status=inactive`). The list query is parsed strictly by
hand like units/persons: `search` over the person name
(every word must match `f_name`/`l_name`; a digit word also
matches `n_code`, Persian/Arabic digits normalized; blank
ignored), `status` `active`/`inactive`/`all` (default
`all`), `role_id` (holders only) and `unit_id` (members
only; a unit outside the scope is an empty page, never an
error or a leak) positive-id filters, `sort` only from
`id, name, created_at, updated_at` (`name` is the person's
first then last name via correlated subqueries on the
national-code join; `n_code` is not sortable) with
`direction` `asc`/`desc` (default `id` ascending, `id`
ascending as tiebreak), and the one v1 pagination shape
with `per_page` default 20, cap 100 — any invalid
`page`/`per_page`/filter/sort/direction is 422
`VALIDATION_FAILED` with `errors.<field>`. Responses are
the explicit `ApiUser` DTO with exactly `{id, person_id,
name, n_code, is_active, must_change_password, roles,
direct_permissions, units, created_at, updated_at}`:
`n_code` masked 3+2 (never the full code, never a path
parameter), roles/direct permissions as `{id, name, label}`
(guard `web` only, id order, a null label falls back to the
name — the contract requires a string), units as in `/me`,
timestamps ISO-8601 UTC, password/`settings`/`phone`/
`birth_date` absent; DTOs are assembled with three batch
queries (roles, direct permissions, memberships), not per
user. Show wraps the DTO in `{data: {...}}` and carries the
contract `ETag` header (opaque, from id + `updated_at`;
users have no internal version column yet, so `updated_at`
is the validator until the write task). Person-candidates
lists persons whose `u_id` is in scope with NO account at
all (`doesnt_have(Person::user)` — a soft-deleted account
excludes its person too, because the service refuses to
recreate one: restore, don't recreate; the contract text
said "no active account" and was corrected to match), with
the same search, a `unit_id` filter (outside scope = empty
page), sort `id`/`name` only, and the exact
`{person_id, name, n_code, unit_id, unit_name}` DTO. The
three operations left `x-planned`/`x-implementation-task`
in `contracts/openapi.yaml` and the `PLANNED` list in
`tests/api_contract.rs` (26 to 23); a planned operation
whose path is now routed for another method (`POST /users`,
`PUT /users/{id}`) answers 405 with the same
`RESOURCE_NOT_FOUND` envelope instead of 404, and the
contract test and spec notes say so. No write handler in
this task (create is task 5). Tests in `tests/api_users.rs`
(6 new, real `.token(...)` requests: scope both ways +
exact DTO + identical 404s, empty scope + admin no
shortcut, gate on all three routes, pagination shape and
strict 422s, search/filters/sorts and their 422s,
person-candidates incl. soft-deleted exclusion and the
literal route; 279 total), clippy and fmt clean.

Task 5 added `POST /api/v1/users` (`users_create` in
`src/http/handlers/api.rs`, route in `src/routes/api.rs`
with BOTH write gates stacked as two `require_api_access`
middlewares — `USERS_WRITE` + `["manage_users"]` and
`ROLES_WRITE` + `["manage_roles"]`; the framework chains
route middleware, order stays auth -> rate limit -> gates).
The handler is the only new logic; the mutation is the
task-3 `create_user` service, whose `GuardError`s are
recovered by downcast and mapped via `api_code()` (a
unique-violation race on `users.n_code` is also 409
`CONFLICT`). The body is parsed by hand from
`request.content()` — typed input would trim passwords,
null empty strings and ignore unknown fields — with strict
422s naming each field (`additionalProperties: false` at
both levels, unique positive ids, password 8–1024 chars,
`role_ids` non-empty; a non-object/invalid-JSON body is
422 `errors.body`). `current_password` is step-up, not
validation: missing/empty/over-long/non-string/wrong is
403 `STEP_UP_REQUIRED` (the contract lists it required;
the recorded decision is that its absence is the step-up
refusal, not a 422), verified with `hash::check` against
the caller before any scope answer, per
`requires_step_up(CreateUser)`. Person scope is the
handler's: `persons.u_id` inside `accessible_unit_ids`,
no admin shortcut, out-of-scope/unit-less/missing the
identical 404. Unit memberships are pre-validated before
the service (its `UnitNotFound` would be the wrong code):
duplicate or >1 primary 422 `SCOPE_INVALID`, unknown or
inactive unit one identical 422 `SCOPE_INVALID` (so an
inactive out-of-authority unit is indistinguishable from
a missing one), existing active unit outside the
accessible set 403 `SCOPE_OUT_OF_AUTHORITY`.
`Idempotency-Key` reuses the generic `idempotency_keys`
table from tickets task 1 (route column scopes it:
`POST /api/v1/users`; no tickets code touched): key
8–128 chars else 422 `errors.idempotency_key`, only the
SHA-256 of the canonical body stored (sorted keys,
integral numbers normalized; the body carries two
passwords and is never stored), lookup before validation
and step-up (a replay's hash proves the same
`current_password` was presented), same key + same body
replays the stored 201 + ETag (derived from the stored
DTO's id/`updated_at`) with no second account/audit,
different body 409 `CONFLICT`, expired (>24h) rows are
deleted and the key is free again, and a reservation row
(null response) is inserted before creation so concurrent
duplicates collide on the unique triple — deleted again
on any refusal so a failed request never burns the key,
and an in-flight reservation answers 409. Success is 201
`{data}` with the task-4 DTO (`api_users` on the reloaded
user) and the show-form ETag. The operation left
`x-planned`/`x-implementation-task` and `PLANNED` (23 to
22); the shared `IdempotencyKey` parameter description
now says honoured on `POST /users`, still PLANNED with
`POST /roles`, and the contract test's 409 rule now
allows the one implemented 409 (create) while 412 stays
planned-only. Tests in `tests/api_users.rs` (8 new, real
`.token(...)` requests: exact DTO + audit + password
verify + primary rules, dual gate incl. acting_as,
person scope/conflicts incl. soft-deleted, ceiling incl.
admin role, step-up + validation, unknown role/permission
rollback, unit scope, idempotency replay/conflict/expiry;
287 total), clippy and fmt clean.

Task 6 added the full-sync edit and the account lifecycle
(`users_update` / `users_reset_password` /
`users_deactivate` / `users_restore` in
`src/http/handlers/api.rs`, routes in `src/routes/api.rs`):
`PUT /api/v1/users/{id}` behind BOTH write gates stacked
like create, and `POST /users/{id}/reset-password`,
`.../deactivate`, `.../restore` behind `USERS_WRITE` +
`["manage_users"]` alone (auth -> rate limit -> gates
unchanged; ability-only, permission-only and `acting_as`
all fail closed 403, no token 401). Scope is decision 4
fail-closed with no admin shortcut on every operation:
the target is visible only when `persons.u_id` OR a
`user_units` membership is inside `accessible_unit_ids`,
and out-of-scope, missing, non-numeric and soft-deleted
targets are the identical 404 `RESOURCE_NOT_FOUND` —
restore alone reads soft-deleted accounts (its
out-of-scope/missing/non-numeric are still that 404, and
deactivating or resetting an already deactivated account
is the same 404, never a state-leaking conflict). Bodies
are parsed by hand, strict like create
(`additionalProperties: false`, unique positive ids,
`role_ids` at least one, all three sets required on the
edit, password 8–1024, `reason` at most 500 chars,
unknown fields named in one 422); `current_password` is
step-up, never validation. The edit is NOT three
sequential syncs: the service gained `sync_user_access`
(one transaction, dual gate, every guard of the three
single-aspect syncs judged before any write, so a
refusal on any aspect leaves all three untouched; each
changed aspect writes its own `user.roles_changed` /
`user.permissions_changed` / `user.units_changed` row
with the single-aspect payloads, an unchanged aspect
none; any effective change revokes the target's tokens
once and bumps `users.updated_at` so the ETag validator
moves, a fully neutral edit writes no audit, revokes
nothing and keeps the ETag; the judged plan is boxed
across the two transaction phases like the other
mutations). Self-edit, admin target only by an admin,
ceiling delta (addition above the ceiling refused,
neutral/removing edits above it allowed) and last-admin
survival are the service guards (a sequential last-admin
refusal stays unreachable by design; self-deactivate and
admin-target-by-non-admin are the tested refusals).
Step-up on the edit is required exactly when the diff
adds a role or a direct permission (an unknown id counts
as added, so missing step-up answers 403
`STEP_UP_REQUIRED` before `ROLE_NOT_FOUND` /
`PERMISSION_NOT_FOUND` 404; removals, neutral edits and
unit-only changes need none — unit addition is scope,
not privilege). Unit memberships are pre-validated like
create (duplicate/>1 primary/unknown/inactive 422
`SCOPE_INVALID`, active outside the accessible set 403
`SCOPE_OUT_OF_AUTHORITY`) and the recorded decision is
strict: keeping an existing membership that has fallen
outside the caller's scope is refused the same 403 —
the edit never re-grants scope the caller no longer
has; removing it, or a caller whose scope covers it, is
the way through. `If-Match` is honoured when sent
(exact compare against the show-form ETag from id +
`updated_at`; stale is 412 `PRECONDITION_FAILED` with no
change, absent proceeds; checked after scope, before
step-up). Reset always needs step-up, verified before
any scope answer like create (a stolen token cannot
probe targets; the edit checks scope first because its
step-up decision needs the diff): the service sets
`must_change_password`, bcrypt cost 12, revokes tokens,
one `user.password_reset` row; self-reset is allowed by
the service (not access self-edit) but the scope rule
still applies, so the caller must be visible to
themselves. Deactivate likewise step-up-first, then
scope; the service soft-deletes, revokes and audits
`user.deactivated`, and the response is the reloaded DTO
with `is_active: false` (column-only soft delete never
filters the reload). Its `reason` is accepted and
validated but deliberately NOT persisted — the audit
trail carries ids/names/booleans only (task 3), never
free-text content; that is a recorded gap against the
contract's original "recorded in the audit trail"
wording, and the `DeactivateUserRequest.reason`
description now says so (the planned assignment/grant
`reason` fields keep the original wording until their
task decides). Restore needs no step-up and declares no
request body: absent/empty/`{}` only, anything else one
422 naming `body`; the service's `restore_user` now
returns a no-op success for an already active account
(contract; `changed: false`, no audit, no revocation,
admin reservation still judged first) instead of the
task-3 conflict, clears the soft delete otherwise, and
deletes stray token rows instead of reviving any. All
four answer `200 {data}` with the task-4 DTO and the
show-form ETag; passwords never appear in a response,
audit row or log. The four operations left
`x-planned`/`x-implementation-task` and `PLANNED` (22 to
18); the spec intro and the shared `IfMatch` parameter
now say `If-Match` is honoured on `PUT /users/{id}` and
planned with the role edits, and the contract test's
412 rule now allows the one implemented 412 (the user
edit) beside the one implemented 409 (create). Tests in
`tests/api_users.rs` (8 new, real `.token(...)`
requests: full-sync audit-per-aspect + revoke + neutral
no-op, dual/single gates incl. acting_as, scope +
identical 404s incl. non-numeric/soft-deleted/admin
no-shortcut, self-edit/ceiling-delta/admin reservation/
self-deactivate/self-reset, If-Match stale/fresh/absent
+ step-up diff, reset step-up/revoke/login, deactivate/
restore incl. reason-not-persisted and already-active
no-op, validation/unknown-id atomicity/unit scope incl.
keeping an out-of-scope membership; 295 total),
clippy and fmt clean.

Task 7 added the roles/permissions API and the event-sourced
assignments/grants/effective-access group (handlers in
`src/http/handlers/api_roles.rs`, routes in `src/routes/api.rs`;
the idempotency helpers in `api.rs` generalized by route/ETag
kind so `POST /roles` reuses task 5's exactly): the 16
operations left `x-planned`/`x-implementation-task` and
`PLANNED` (18 to 2 — unit membership 8/12 and activity log
11/12 remain), and the contract test's 409/412 rules now name
the exact implemented sets. Gates are the contract's:
roles/permissions global behind `ROLES_READ|WRITE` +
`manage_roles` (permission create/delete/rename admin-role
only in the service, label edit under `manage_roles`),
assignment/grant create/end behind BOTH write gates stacked,
assignment list and effective access behind `USERS_READ` +
`manage_users`; target-user scope is decision 4 fail-closed
with no admin shortcut (out-of-scope/missing/soft-deleted/
non-numeric the identical 404, including an assignment/grant
whose owner is out of scope). Migration `000013` adds
`role_assignments` + `permission_grants`: grantor, reason,
timestamps, ended-by, name/label snapshots with no FK to
roles/permissions (deleting a role/permission ends its
records but history stays readable; a rename refreshes the
snapshots in the same transaction), partial unique indexes
for one active record per (user, role/permission), and a
backfill of existing pivot rows as active records with null
grantor/reason. The Spatie pivots stay the authorization
truth; the service writes both sides in one transaction on
every path that changes them — user creation, the
role/permission syncs and `sync_user_access` (diff ends/starts
records, no extra audit rows there), role/permission deletion
(ends records), and the new `create/end_role_assignment` +
`create/end_permission_grant` service functions (dual gate,
self-edit ban, admin reservation, ceiling on create,
last-admin on ending an `admin` assignment, duplicate active
assignment 409 `ROLE_ASSIGNMENT_CONFLICT` / duplicate grant
409 `CONFLICT`, ending an ended record the same conflicts;
one new audit event each — `user.role_assignment_created/
ended`, `user.permission_grant_created/ended` — with ids,
names and `reason_present` only, the reason itself stored on
the event record because the DTO returns it; effective change
revokes the target's tokens in the transaction). Two service
gaps against the contract closed here: `delete_role` now
judges the ceiling (a non-admin cannot delete a role carrying
a privilege they do not hold) and the `admin` role is fully
immutable in `update_role` (relabel and any permission-set
change refused for everyone, per the PATCH/PUT contract
descriptions; a neutral same-set re-sync stays a no-op).
Handlers own strict validation (machine name
`^[a-z][a-z0-9_-]*$`, label 1–255, unknown fields named,
strict list query/pagination), step-up exactly on privilege
addition (role create with permissions, permission-set
replace adding, assignment/grant create — verified before
any scope answer on the latter two; removals, neutral edits
and ends need none), scope codes (`SCOPE_REQUIRED` missing,
`SCOPE_INVALID` anything but `{"type":"membership"}`),
`Idempotency-Key` on `POST /roles` and `If-Match` on
`PATCH /roles/{role_id}` + `PUT /roles/{role_id}/permissions`
(stale 412, nothing applied; role ETag is
`"role-{id}-{updated_at}"` and an effective permission change
bumps `roles.updated_at` so it moves). DTOs are exact
(role with permission summaries + `users_count`, permission
with `roles_count`/`users_count`, assignment/grant with the
snapshot summary, effective access one row per source with
membership scope and `evaluated_at`, display-only). The Dart
smoke now constructs `UsersApi`/`RolesApi`/`PermissionsApi`
too. Next is task 8 (unit membership). Tests in
`tests/api_roles.rs` (8 new, real `.token(...)` requests:
exact DTOs + audit, both gates + fail-closed incl.
`acting_as`, ceiling + reservations incl. admin immutability,
step-up, last-admin/admin-assignment reservation, self-edit,
identical 404 out-of-scope, conflicts/duplicate names, token
revocation on effective change + none on neutral edit,
idempotency + If-Match; 303 total), clippy and fmt clean.

Task 8 added the unit-membership full-sync
(`users_replace_units` in `src/http/handlers/api.rs`, route
in `src/routes/api.rs`): `PUT /api/v1/users/{id}/units`
behind `USERS_WRITE` + `["manage_users"]` alone — membership
is scope, not privilege assignment, so no roles half and no
step-up (the contract declares no `current_password`; sending
one is an unknown-field 422). The handler reuses the task-6
helpers exactly: `scoped_user_target` (decision 4
fail-closed, no admin shortcut; out-of-scope, missing,
soft-deleted and non-numeric the identical 404),
`validate_unit_memberships` (duplicate / more than one
primary / unknown / inactive 422 `SCOPE_INVALID` — an
inactive out-of-authority unit indistinguishable from a
missing one — and an active unit beyond the caller's
authority 403 `SCOPE_OUT_OF_AUTHORITY`, including keeping a
membership that has fallen outside it) and the strict
hand-parsed body (`units` required, items exact, unknown
fields named). The mutation is only the service's
`sync_user_units` in one transaction: `manage_users`
re-checked fresh, self-edit refused even for an admin
(scope is judged first, so a caller not visible to
themselves gets the identical 404 instead), an admin target
only by an admin, primary resolved by `resolve_memberships`
(explicit, else previous primary when still in the set,
else first unit; empty list removes every membership) and
written only through `User::set_primary_unit`. An effective
change revokes every API token of the target and writes one
`user.units_changed` audit row (unit ids, roles and primary
flags only, ip/user-agent) in the same transaction — an
audit failure rolls memberships and revocation back with it
— and now also bumps `users.updated_at` so the ETag moves
(the single-aspect sync previously left the row alone,
unlike `sync_user_access`); a no-op (the resolved set
identical, roles and primary included, primary omitted but
kept included) revokes nothing, writes no audit row and
keeps the ETag. Success is `200 {data}` with the task-4 DTO
(masked `n_code`) and the ETag. The operation left
`x-planned`/`x-implementation-task` and `PLANNED` (2 to 1;
only the activity log task 11 remains). Recorded gap,
unchanged since task 2/3: the shared contracts model
membership as a time-bounded event with preserved history
and separate `/memberships` endpoints, while the executable
local contract is this full-sync on the `user_units` pivot
(removed rows deleted, history only in the audit row).
Tests in `tests/api_users.rs` (7 new, real `.token(...)`
requests: full-sync + primary rules keep-previous/first/
empty/explicit + exact DTO + audit payload + revocation,
no-op incl. omitted-primary, gate both halves + stale
permission + `acting_as`, identical 404s + admin no
shortcut + membership-only visibility, scope codes +
validation + keeping an out-of-scope membership, self-edit
incl. admin + admin reservation, audit-failure rollback via
a Postgres trigger; 310 total), clippy and fmt clean.

Task 9 added `must_change_password` enforcement (the flag
itself landed in task 3; until now nothing read it). API:
`require_password_changed`
(`src/http/middleware/must_change_password.rs`) is mounted
inside the token guard and the general rate limit, before
the ability gates — auth -> rate limit -> must-change ->
ability — around refresh and every gated route, while the
exempt self-scoped trio (`GET /me`,
`POST /auth/password/change`, `POST /logout`) sits outside
it in `src/routes/api.rs`; health/login stay public and a
flagged login still mints a restricted token. A flagged
caller gets 403 `PASSWORD_CHANGE_REQUIRED` in the envelope
whatever their abilities/permissions, refresh included, so
a restricted token cannot be rotated. The flag is read
fresh from the `users` row per request (never from the
token), so an admin reset restricts already-issued tokens
at once and clearing it lifts the restriction just as
fast. No current token (`acting_as`) passes the middleware
untouched, like the rate limit, so gated routes stay 403
`AUTH_FORBIDDEN` and self routes 401 — the fail-closed
answers did not change. `must_change_password` joined the
login answer and `GET /me` (additive, `n_code` still
masked); refresh shares the `token_response` shape and
carries the field too — `false` in practice, since refresh
is refused while flagged, but the caller's actual flag is
passed, never a hardcoded constant. The change endpoint is
the shared contract's `POST /api/v1/auth/password/change`
(identity v0.8 section 8; beside the flat login/logout/me
naming — a recorded gap in the spec intro, neither side
renamed), self-scoped with no ability gate, strict
hand-parsed body (unknown fields named in one 422
`VALIDATION_FAILED`, non-object/invalid JSON is
`errors.body`, passwords never trimmed). The mutation is
the service's `change_own_password` (boxed-future
discipline like the rest of the module): policy first
(8–1024 chars, the create/reset bounds, plus the web
form's different-from-current rule so the handed-over
password cannot be "changed" into itself — 422
`PASSWORD_POLICY_FAILED` naming `new_password`), then one
transaction that locks the user row, verifies the current
password against that locked fresh row (wrong, or a
deactivated/gone account, is the identical 422
`CURRENT_PASSWORD_INVALID` naming `current_password`),
stores the bcrypt-cost-12 hash, clears the flag, revokes
every API token including the current one and writes one
audit row. Both codes are identity v0.8 section 13,
added to `ApiErrorCode`, the spec enum and the contract
test's closed list; the flag and `PASSWORD_CHANGE_REQUIRED`
themselves are absent from the shared contracts — a
deliberate local deviation recorded in the spec intro.
The audit type reuses the web flow's `password_change`
(`AuditEvent::PasswordChanged`, same Persian description)
so both surfaces share one trail type; old/new carry the
user id and the flag transition as booleans only, with
ip/user-agent, never a password. Success is `200
{message}` like logout (the caller logs in again; no
token or profile to return). The web form's per-account
throttle applies unchanged and shared — five wrong
current-password guesses in 15 minutes under the same
`change-password:account:{id}` key
(`handlers::auth::change_password_limit` /
`change_password_throttle_key` are the one source), so
alternating surfaces cannot double the guesses; the
handler checks policy before the throttle (the web order:
validation, throttle, verification), a policy/structural
refusal burns nothing, a wrong current burns one, success
clears the budget, exhausted is 429 `RATE_LIMITED` +
`Retry-After`. Web: `redirect_if_password_change_required`
(same middleware file) wraps every authenticated page
except `GET`/`POST /change-password` and `POST /logout`
in `src/routes/web.rs`, redirecting a flagged user to
`/change-password` (no loop; assets are outside
`Authenticate`); a successful web change now also clears
the flag (right after `update_password`, in the same
small window as the existing token revocation, error
propagated), keeping the existing `PasswordChanged` audit
row and API-token revocation; unflagged users see no
change on either surface. OpenAPI: the new operation
(`x-access: self`, 200/401/422/429), `ChangePasswordRequest`
(write-only passwords, `additionalProperties: false`),
the two response fields, the enum additions, 403
`PASSWORD_CHANGE_REQUIRED` now documented on refresh and
on the units/persons/tickets gates that lacked it, and
the intro updated (implemented through task 9,
enforcement + contracts-silence + naming gap recorded);
`PLANNED` is untouched at 1 (activity log, task 11) and
the contract test stays exact. Tests in
`tests/api_must_change_password.rs` (9 new, real
`.token(...)` requests plus web sessions: restricted
trio + gated read/write + refresh 403, fresh flag read,
wrong-current/policy/structural refusals keeping flag and
token, successful change clearing the flag, revoking all
tokens, audit row with ip/user-agent and no password
material, fresh login with full access, unflagged
unaffected + voluntary change, `acting_as` fail-closed
unchanged, throttle burn/lockout, web redirect/no-loop/
clear-on-change, web logout while flagged; exact-shape
assertions in `tests/api_auth.rs` and
`tests/api_contract.rs` updated for the new fields and
codes; 319 total), clippy, fmt and `npm run check` clean.

Task 10 added the web user pages (`src/http/handlers/admin.rs`,
routes in `src/routes/web.rs`, pages
`resources/js/pages/admin/users/{Index,Create,Edit}.tsx` +
`resources/js/components/UserAccessForm.tsx`): `/admin` now
redirects to `/admin/users` (the placeholder is gone; the
route keeps its `manage_users` middleware, so guests still go
to `/login` and grant-less users get 403 before the redirect).
No security logic is duplicated — the handlers own only the
web gates (fresh `manage_users` for list/reset/deactivate/
restore, dual `manage_users` + `manage_roles` for create and
the full edit, nested middleware groups plus a fresh handler
re-check, mirroring the API), the fail-closed scope (the
API's `scoped_user_target` reused; out-of-scope, missing,
soft-deleted-where-the-API-excludes-it and non-numeric are
the identical web 404, never h-dashboard's revealing 403),
step-up (`current_password` on create, privilege-adding
edits, reset and deactivate — the framework has no
`auth.password_timeout`, so the recorded default; wrong or
empty is a form error on `current_password` and mutates
nothing; removals, neutral edits and restore need none) and
form validation equivalent to the API (guard refusals keep
the API's 403 and Persian message; missing role/permission/
unit and conflicts are field errors). Rows are the API DTO
(`api::api_users`), so `n_code` is masked 3+2 and never full
in props; the list mirrors the API search (multi-word name,
digit word = national code with Persian digits normalized),
status `active|inactive|all` (default all), role/unit
filters (an out-of-scope unit filter is an empty page, never
a probe), the `id|name|created_at|updated_at` sort allowlist
and personnel/units pagination (20, options 10/20/50), with
roles, memberships (responsible/staff + primary, shown
separate from the security role), active state and the
`must_change_password` badge. Create is only from the
person-candidates picker (person unit in scope, no account
at all — a soft-deleted account blocks candidacy, the task-4
recorded gap), hand-set password min:8, bcrypt cost 12,
`must_change_password=true`, at least one role, ceiling and
admin reservation from the service; the edit is the API
full-sync diff (at least one role, memberships a subset of
scope — keeping one that fell outside is 403, removing it is
the way through — no `n_code`/person change, self-edit
refused on the edit page and on submit even for an admin,
last-active-admin survival on the service's `FOR UPDATE`
rows). Reset/deactivate/restore follow the API lifecycle
(step-up before any scope answer on reset/deactivate, none
on restore; restore never revives tokens and is a no-op
success on an active user). Every mutation is the service's
one transaction: one `activity_logs` row (ids and
role/permission names only, ip/user-agent, never a password
or full national code), tokens revoked on an effective
access change and untouched by a neutral edit, full rollback
on error. There is no global menu/layout yet, so navigation
is the section header and the list's permission-gated actions
(`can_manage_roles`/`is_admin`/`current_user_id` props hide
buttons; handlers enforce). No new API endpoint and
`PLANNED` stays 1 (activity log, task 11); web
role/permission pages are also task 11. Tests in
`tests/admin_users.rs` (8 new: gates incl. fresh revocation
and the `/admin` redirect, scoped/searchable/filterable/
masked list + pagination, picker scope incl. soft-deleted
blocking, create audit + must-change, refusals mutating
nothing incl. wrong/empty step-up and ceiling, edit diff
neutral/removal/addition step-up rules + token revocation,
scope/self/admin-reservation identical 404s, reset/
deactivate/restore lifecycle; 327 total), clippy, fmt,
`npm run check` and `types:check` clean.

Task 11 added the web role/permission pages and the activity
log (`src/http/handlers/admin_roles.rs`, routes in
`src/routes/web.rs`, pages
`resources/js/pages/admin/{roles,permissions}/{Index,Create,Edit}.tsx`
+ `resources/js/pages/admin/activity-log/Index.tsx` +
`resources/js/components/AdminNamedForms.tsx`, the API handler
in `src/http/handlers/api_roles.rs`, the shared scoped query
in `src/support/activity_log.rs`): `/admin/roles` and
`/admin/permissions` behind fresh `manage_roles` (guests 302
to `/login`, no grant 403; global entities, no unit scope),
list search over name/label, the `id|name|label|created_at`
sort allowlist and 20/10/50 pagination, Persian labels,
permission sets/counts and holder counts (direct permission
holders are a count only — naming them would bypass the
scoped user list). Mutations are the task-3 service only:
ceiling delta, `admin` fully reserved for non-admins and
undeletable/unrenameable/immutable for everyone,
`manage_users`/`manage_roles` undeletable/unrenameable,
permission create/delete/rename admin-only (label edit under
`manage_roles`), duplicate name a field error (the web 409),
one audit row per mutation, full rollback, tokens revoked on
an effective change and untouched by a neutral edit. The
service also gained the effective self-edit guard this task
pinned: changing the permission set of, or deleting, a role
the actor holds is refused even for an admin (a neutral
rename/relabel of a held role stays allowed; permission
rename/delete keeps the task-7 rule, or every seeded
permission would be locked for the admin who holds it through
the `admin` role). Step-up is privilege addition only —
creating a role with permissions, adding a permission to a
role, and creating a permission (web-only; the task-7 API
create has none, a recorded surface difference).
`GET /api/v1/activity-log` is the last PLANNED operation
implemented exactly per `contracts/openapi.yaml` (its
`x-planned` markers and the contract test's PLANNED entry
removed, 1 to 0 — the contract now covers 100% of v1):
`users:read` + fresh `manage_users`, fail-closed without a
current token (`acting_as` too), inside the task-9 order
auth -> rate limit -> must-change -> ability, strict
documented filters (`type`, `subject_type`, `subject_id`,
`actor_user_id`, `from`, `to`), `created_at`+`id` descending,
per_page default 20 cap 100 with invalid values 422 and no
silent clamp, and the exact `ActivityLogEntry` DTO (ids and
role/permission names only). Visibility is one shared scoped
query for the API and the read-only web `/admin/activity-log`
(fresh `manage_users`, Persian type labels, same filters,
20/10/50 pagination, no edit/delete route or button):
user-subject rows only inside the viewer's scope (person
`u_id` OR a `user_units` membership in `accessibleUnitIds`,
soft-deleted included, no admin shortcut, empty scope sees
no user rows), role/permission-subject rows visible to the
`manage_users` holder (the recorded default), subject-less
login/logout rows only when their actor is in scope, any
other subject type hidden. The audit contract's conceptual
fields (outcome, request id, actor type, an independent
audit permission, `/audit-events`, export) are recorded gaps
deferred behind the implementable OpenAPI operation; no
endpoint beyond the documented one was added. Tests in
`tests/admin_roles.rs` and `tests/api_activity_log.rs` (7
new: gates incl. fresh revocation and section separation,
lists/search/pagination/counts, role CRUD step-up/ceiling/
reserved/self-edit/audit/revocation, permission CRUD
admin-only/reserved/step-up/revocation, web log scope/
filters/read-only, API gate fail-closed + must-change
ordering, API scope/filters/pagination/422/exact DTO with
real tokens; 334 total), clippy, fmt, `npm run check` and
`types:check` clean.

Task 12 closed the section (12/12): existing coverage was
audited against the plan's section-6 exit criteria and the
15 acceptance criteria of access-control contract v1.0
section 11, and only the missing scenarios were added, in
`tests/user_role_parity.rs` (5 tests, real `.token(...)` for
the API, web sessions for the web surface): responsible/
primary membership alone grants no permission on either
surface (contract 3/11); a direct grant and a role
permission are additive and end independently, effective on
the next request with token revocation (contract 2/8); a
role permission change reaches every holder on the next
request without re-assignment, revokes all their tokens and
writes exactly one audit row with ip/user_agent and no
password or full `n_code` (contract 7/14); creating a direct
permission grant without the manager's password is 403
`STEP_UP_REQUIRED` and writes nothing (the one privilege
mutation whose step-up the API suites had not pinned); and
identical ALLOW/DENY inputs decide identically on web and
API — non-admin granting `admin` or an above-ceiling
permission denied on both with no state or audit change,
out-of-scope/missing/non-numeric targets the uniform 404 on
both, a neutral edit allowed on both and revoking nothing
(contract 15 at scenario-matrix level; no live PHP-vs-Rust
run — a recorded gap). No code, endpoint or contract change
was needed and none was made: `PLANNED` stays 0 and no
inconsistency with the contract was found. The section's
fixed contracts, to keep in any later phase: abilities only
attenuate and every request re-checks the fresh permission;
delegation-ceiling delta (non-admin adds only privilege
they hold; neutral/removing edits above the ceiling
allowed); `admin` fully reserved for non-admins and the
`admin` role plus `manage_users`/`manage_roles`
undeletable/unrenamable by anyone; no self-edit of own
access even for an admin; last active admin survives on
`FOR UPDATE` rows (concurrent deactivations have exactly
one winner); step-up on account creation, privilege
addition, password reset and deactivation — a stolen API
token alone never suffices for a privilege mutation;
`must_change_password` closes everything except
me/change-password/logout until the user changes it
themselves; exactly one activity-log row per mutation in
the same transaction (no password, no full `n_code`, ip and
user_agent recorded, full rollback on error); token
revocation of affected users on every effective access
change (role/direct permission, role permissions, deleting
a held role/permission, password reset, deactivation, unit
membership) and none on a neutral edit; fail-closed scope
with no admin shortcut (empty scope sees nothing) and the
uniform 404 on web and API; masked `n_code`, never in a
path. Intentional deviations from h-dashboard and the
explicit contract gaps (per-grant scoped/time-bounded
assignment and automatic expiry, general delegation/
succession, final permission-code list and role matrix,
audit conceptual fields, web-only permission-create
step-up, scenario-level PHP parity) are recorded in the
README task-12 entries (both languages) — never diverge
silently. 339 tests green, clippy, fmt, `npm run check` and
`types:check` clean. The section is done; tickets remain
paused after task 2 of 14 until Hiroshi redirects back.

## Upstream sync phase (h-dashboard, approved 2026-12-24)

Task 1 of 6 done: API logout revokes the whole token family
(h-dashboard PR #2399). `api_tokens::revoke_family_on_logout(user,
current_id)` runs one transaction locked on the current token row
(the same `FOR UPDATE` lock `refresh` serialises on), re-reads the
row under the lock, fails closed (`None` -> generic 401) when the
token is not the caller's, and stamps `revoked_at` on every
still-active row of that `family_id` for that user. The lock is the
point: a successor minted by a concurrent refresh either already
exists when the family update runs (refresh committed first) and is
revoked with the rest, or is never minted (logout locked first, the
waiting refresh finds the row revoked). Other families are
untouched; already-revoked/rotated rows keep their stamps;
`rotated_at` is never written by logout, so replaying a logged-out
token is still not reuse (`resolve` carve-out unchanged). This
supersedes the task-5 note above that logout revokes only the
current token. Contract position: identity v0.8 section 6 already
requires all credentials of the logged-out session unusable with
other sessions untouched; the concurrent-refresh successor case is
not explicit in the contracts (unchanged since 2026-12-14,
f4a3254) — recorded gap, behavior follows upstream #2399, and the
logout description in `contracts/openapi.yaml` says so. Tests in
`tests/api_auth.rs` (logout kills a live same-family successor,
other family works, logout replay non-reuse with a post-logout
sibling; 340 total), clippy and fmt clean. Tickets stay paused; no
tickets files in this commit.

Task 2 of 6 done: unit web writes hardened under lock
(h-dashboard #2296 / #2292 / #2385). `store`, `update`,
`destroy` and `set_inactive` in `src/http/handlers/units.rs`
each run one `db::transaction` starting with `lock_unit_write`:
fixed order hierarchy advisory lock
(`pg_advisory_xact_lock(8229238596)`), actor `users` row,
actor `user_units` rows in id order, touched `units` rows in
id order `FOR UPDATE`. The advisory lock is the cycle guard's
teeth: row locks on the edited unit + new parent alone cannot
stop two concurrent reparents closing a cycle through disjoint
rows; unit writes are rare, so serializing them is free. Inside
the transaction, on fresh rows: scope re-check
(`accessible_unit_ids`, fail-closed, no admin shortcut) for the
unit and the new parent, server rules (root reservation judged
on the fresh `parent_id`, parent-type matrix, structural cycle
guard; a parent deleted since validation is a field error, not
a 404), region resolution, ticket flag. Delete counts impact
and deletes atomically — the row lock blocks dependent inserts
(FK `FOR KEY SHARE` conflicts with `FOR UPDATE`); an FK
violation from a lock-free writer rolls back and maps to the
children message as before. `toggle_tickets` keeps its own
row-lock transaction (it touches no hierarchy/scope input).
Population sync (#2356) does not apply (no populations module).
Contract position: these fixes are not in the contracts yet
(unchanged since 2026-12-14, f4a3254) — recorded gap, behavior
follows upstream. Tests in `tests/units.rs` (3 new: scope
re-check after membership removal across all four writes,
parent-out-of-scope + cycle rollback with no partial rename,
destroy refusal leaves dependents untouched; 343 total),
clippy and fmt clean. Tickets stay paused; no tickets files in
this commit.

Task 3 of 6 done: personnel web writes re-check scope under row
lock (h-dashboard #2400, web equivalent). `store`, `update` and
`destroy` in `src/http/handlers/personnel.rs` each run one
`db::transaction` starting with `lock_personnel_write`: fixed
order hierarchy advisory lock, actor `users` row, actor
`user_units` rows in id order (steps 1–3 are the shared
`access::lock_scope_write` in `src/support/access.rs`, which
`lock_unit_write` now also calls — one advisory key, so
personnel scope checks serialize with unit reparents), then
the person row `FOR UPDATE` (`store` locks actor + memberships
only), then the submitted unit/reference rows `FOR SHARE` in
fixed table order. Inside, on fresh rows: `manage_personnel`
re-checked, scope recomputed (`accessible_unit_ids`,
fail-closed, no admin shortcut; `None` u_id passes as before)
for the stored and submitted units with the existing Persian
403 messages, `n_code` uniqueness re-judged on store, FK
existence pinned by the shared locks (a vanished reference is
the same field validation error; unique/FK violations from a
racing writer map to field errors, never a 500). `destroy`
gained the scope check it never had (403
«شما مجاز به حذف این پرسنل نیستید.», unit-less persons stay
deletable) and its account check + soft-deleted-account
cleanup + delete are atomic under the person/account row
locks, FK violation rolling back to the existing flash
message. `sync_primary_unit` stays after commit on purpose:
scope was judged and committed in the personnel transaction,
and `set_primary_unit`'s own transaction + bounded unique
retry must not nest inside it. The personnel API is read-only;
a future personnel write API must carry this pattern from day
one. Contract position: #2400 hardening is not in the
contracts yet (unchanged since 2026-12-14, f4a3254) — recorded
gap, behavior follows upstream. Tests in `tests/personnel.rs`
(4 new: scope re-check after membership removal across all
three writes, person moved out of scope refused on
update/destroy, target unit taken out of scope refused on
store/update with no partial change, happy paths incl.
duplicate-code field error and unit-less destroy; 347 total),
clippy and fmt clean. Tickets stay paused; no tickets files in
this commit.

Task 4 of 6 done: permission names reserved as role names
(h-dashboard #2318), symmetric. The shared service
(`src/support/user_role_management.rs`, the one mutation path
for web `/admin/roles|permissions` and API
`/api/v1/roles|permissions`) now refuses creating or renaming
a role to an existing permission's name and, since permission
create/rename paths exist (admin-role only, not seed-only),
creating or renaming a permission to an existing role's name.
Comparison is trimmed + ASCII case-insensitive against the
live other table (guard `web`), inside the mutation
transaction under a shared advisory lock
(`pg_advisory_xact_lock(8229238597)`, taken first in all four
name mutations) so a concurrent role-create and
permission-create with the same new name cannot both pass;
a merely similar name stays allowed. Refusal is the new
`GuardError::CrossReservedName` (Persian message naming the
conflicting stored name): web renders it as a form error on
`name`, API as 422 `VALIDATION_FAILED` — the existing
`admin`/`manage_users`/`manage_roles` reservations are
unchanged (`manage_*` as role names now refuse via this
check). Renaming *into* a collision is refused; a neutral
edit keeping a legacy colliding name is grandfathered
(no seeded role collides: admin/unit_manager/expert/user vs
the 18 permissions). No migration — validation-layer rule,
like the duplicate-name check. Contract position: no
reserved-name rule in access-control v1.0 /
users-persons-organization v0.9 (unchanged since 2026-12-14,
f4a3254) — recorded gap, behavior follows upstream #2318.
Tests: service + web + API (3 new: create incl. `manage_*`,
rename, case/whitespace variants at service level,
similar-not-equal, reserved still refused, reverse
permission direction, happy paths; 350 total), clippy and
fmt clean. Tickets stay paused; no tickets files in this
commit.

Task 5 of 6 done: `autoComplete="off"` on admin search/filter
inputs (h-dashboard #2409). All 7 `type="search"` inputs
(admin users/roles/permissions lists, person-candidate picker
on admin user create, personnel list, units list + chart) and
all 4 activity-log filter inputs (subject_id, actor_user_id,
from, to) carry `autoComplete="off"` — attribute-only, no
behavior/query-param/styling change. Ordinary form fields
keep browser defaults. Credential fields were already correct
and untouched: login n_code `username` + password
`current-password`, change-password `current-password` /
`new-password` x2, admin user create + password reset
`new-password`, step-up `current-password`. No combobox or
select component exposes a text input (native selects only),
so no recorded remainder. The upstream root cause (always-
rendered step-up modal) does not exist here (modal renders on
action) and was not chased. No backend/API/OpenAPI/migration
change, no frontend test pattern exists for this, so grep
verification (11 inputs) is the record. Contract position:
contracts (unchanged since 2026-12-14, f4a3254) say nothing
about HTML autocomplete attributes — recorded gap, hardening
follows upstream #2409. Frontend check/types, full 350 tests,
clippy and fmt clean. Tickets stay paused; no tickets files
in this commit.

Task 6 of 6 done — section 9 complete (6 of 6): readiness separate
from liveness + production sample-seeder guard (h-dashboard
#2279/#2353). `GET /api/v1/health` stays dependency-free
liveness; `GET /api/v1/health/ready` beside it is public,
unauthenticated, rate-limit-exempt, and runs `SELECT 1` under
a 2-second `laravel::task::timeout` — 200 `{status: ok}` when
the database answers, 503 `{status: unavailable}` (minimal, no
connection/internal detail) on failure or timeout. The failure
shape is the pure `readiness_response(bool)` beside the
handler, unit-tested; the live 200 is in `tests/api.rs`.
Documented in `contracts/openapi.yaml` (HealthResponse +
ReadinessUnavailableResponse), contract test keeps 100% v1
coverage, PLANNED 0. `sample_persons` and `sample_tickets` call
`seeders::ensure_sample_seeding_allowed` first, before any
row: production (incl. unset APP_ENV, the framework default,
and capitalised `Production`) is refused with an explicit
error and creates nothing; other environments unchanged;
reference seeders never call the guard and stay runnable in
production. Guard predicate `sample_seeding_allowed` is
unit-tested in `database/seeders/mod.rs`; the non-production
path stays covered by the existing sample_persons tests.
`ops:check`/log rotation (#2366/#2283) recorded out of scope:
logs go to stderr, rotation is the Docker log driver's job on
the server, readiness is the ops probe, no new infrastructure.
Contract position: contracts unchanged since 2026-12-14
(f4a3254) say nothing about readiness probes or seeder
environment guards — recorded gap, behavior follows upstream.
`sample_tickets` initially had no guard because adding one
requires editing `database/seeders/tickets.rs` (no central
seeder hook exists in laravel-rust 0.1.4) and tickets are
paused; Hiroshi approved the one-line guard on 2026-12-25
(option 1), so it was added with no ticket behavior change
and tickets stay paused. Section 9 (upstream sync) is closed.
3 new tests, 353 total, clippy and fmt clean.

Follow-up #2448 done (after section 9 closed): session-cookie
branch on `POST /api/v1/logout` (h-dashboard #2448, upstream
commit c6a8d009). Logout moved out of the token-guard group into
its own stack — `EncryptCookies -> StartSession ->
authenticate_api_logout -> require_api_logout_csrf ->
require_api_rate_limit -> handler` (`src/routes/api.rs`,
`src/http/middleware/api_logout.rs`) — the only v1 route with a
session stack; no other route becomes cookie-authenticatable.
The dual-auth middleware is custom, not `Authenticate::via`, so
`Auth<User>` stays the session guard and `auth.logout()` keeps
exact web-logout semantics for the session account; the resolved
branch rides hidden request context
(`api_tokens::ApiLogoutContext`: token_user_id +
session_user_id) and the handler fails closed (401) without it.
A presented Bearer is judged first and alone: invalid/malformed
is the generic 401 `AUTH_UNAUTHENTICATED`, no cookie fallback,
session untouched. No Bearer: the session user (session or
remember cookie, as web logout) closes the session; a
soft-deleted session user does not authenticate (explicit
`deleted_at` check) and the invalid session is left untouched;
the branch also requires a `Cookie` header so the testing
`acting_as` bypass keeps failing closed. Both credentials
together — even from different accounts — revoke the family AND
close the session. CSRF (`require_api_logout_csrf` delegating to
the framework `PreventRequestForgery`) is required whenever a
session will be closed, combined case included; failure is 419
in the ADR-2 envelope with the new closed-list code
`CSRF_TOKEN_MISMATCH` (adding a code is allowed; existing
meanings unchanged), and neither credential is touched.
Bearer-only requests skip CSRF and carry no `Clear-Site-Data`;
the header (`"cache"`, shared `CLEAR_SITE_DATA_CACHE` constant)
is sent exactly when a session was closed. Both branches keep
our `200 {message}` shape — upstream answers 204, deliberately
not adopted. One `logout` activity row per terminated account
(same account both branches = 1, two accounts = 2). The cookie
branch counts in the same 60/min per-user rate-limit budget
(`require_api_rate_limit` keys on the logout context), and
logout stays outside `require_password_changed`, so flagged
users can log out on both branches. Contract position: the
shared contracts at f4a3254 (2026-12-14),
identity-authentication-and-sessions v0.8, document only Bearer
logout — no cookie branch, no `Clear-Site-Data` — recorded gap,
behavior follows upstream #2448; `contracts/openapi.yaml`
documents both branches, the header and the 419, and the
contract test pins them (PLANNED stays 0). Tests in
`tests/api_auth.rs`, `tests/api_must_change_password.rs`,
`tests/api_contract.rs` (7 new, 360 total), clippy and fmt
clean. Tickets stay paused; no tickets files touched.

## Laravel Rust stepwise upgrade (backlog section 10, step 2)

Step 1 of 4 done 2026-12-27: `laravel-rust` `"0.1"` (0.1.4) ->
`"0.2"` (0.2.0) in `Cargo.toml` + `Cargo.lock`. The only 0.2
breaking change is the `migrations!` macro moving to module level:
`laravel::db::migrations!(fn migrations = "database/migrations");`
at the top of `src/app.rs` and `.with_migrations(migrations())` in
`configure()`; `schema!` unchanged, no other compile adaptation
needed. Lockfile diff is only the laravel-rust family 0.1.4 ->
0.2.0 plus `multer` 3.1.0 -> 4.0.0-rc.1 (required by 0.2).
`spatie-laravel-permission` 0.1.2 allows `laravel-rust >=0.1.0,
<1.0`, so a plain `cargo update -p laravel-rust` also resolves a
second, latest laravel-rust for spatie — pin it back with
`cargo update -p laravel-rust@<latest> --precise 0.2.0` so exactly
one framework version is in the tree (same care on the 0.3/0.4/0.5
steps). 0.2 behavior notes checked: sticky reads-after-write now
default on (no read replicas configured here, no `DB_STICKY`
override added), zero `Decimal` keeps scale (no Decimal columns or
assertions in the app), JSON key budget scales with `LimitBody`
(no contract surface change), `jobs (queue, id)` index is optional
for existing apps and was not added. No external API/web behavior
change; contracts unchanged at f4a3254, PLANNED stays 0. 360 tests
green, clippy/fmt/frontend clean, 14 migrations applied from
scratch on local Postgres. Tickets stay paused; no tickets files
in this commit. Next steps are separate tasks: 0.3 (sqlx removal,
CSRF 403), 0.4 (validation syntax), 0.5 (localization, DB retry).

## Laravel Rust stepwise upgrade, step 2 of 4 (0.3)

Step 2 of 4 done 2026-12-27: `laravel-rust` `"0.2"` (0.2.0) ->
`"0.3"` (0.3.0) in `Cargo.toml` + `Cargo.lock`, with Hiroshi's
explicit approval after a security warning. Breaking changes
applied: (1) sqlx removal / unified DB API — `AnyTransaction` ->
`Transaction` in the 12 migration files that used it (000000,
000003-000013; cache/jobs migrations were already clean),
including the tickets migration 000011 as a mechanical rename
only (no schema/behavior change; tickets stay paused, no other
tickets file touched). No `AnyConnection`/`AnyRow`/`AnyQuery`,
`db::sqlx`, `connection_for`/`default_connection_for`,
`AssertSqlSafe` or `sqlx::Error` usage existed. (2) CSRF:
`PreventRequestForgery` now raises 403 `TokenMismatch` with an
`X-CSRF-Error: token-mismatch` header instead of 419. The
published v1 contract pins 419 `CSRF_TOKEN_MISMATCH` for the
cookie branch of `POST /api/v1/logout`, so
`require_api_logout_csrf` (`src/http/middleware/api_logout.rs`)
catches the framework `TokenMismatch` and translates it to
`ApiError::csrf_token_mismatch()` — status, code, ADR-2
envelope, OpenAPI and PLANNED=0 unchanged, and no
`X-CSRF-Error` header on the API response. Web (non-API) CSRF
failures now get the framework 403 + header: a forced
framework change; the shared contracts (f4a3254) are silent on
CSRF status, recorded as an explicit gap/decision.
`spatie-laravel-permission` 0.1.2 does not compile on 0.3 (it
imports the removed `AnyTransaction`; same for 0.1.3/0.1.4), so
it moved to 0.1.5, the first 0.3-compatible release (requires
laravel-rust >=0.3 and `spatie-laravel-package-tools` >=0.1.8;
lock holds package-tools 0.1.8). Its 0.1.3/0.1.4 additions
(`PermissionTo` ability, `PhpPermissionCache`, `HasRoles`
trait) are opt-in and unused here. Same spatie guard as 0.2: a
plain `cargo update -p laravel-rust` resolved a second,
latest laravel-rust (0.6.0) for spatie — pinned back with
`cargo update -p laravel-rust@0.6.0 --precise 0.3.0` so exactly
one framework version (0.3.0) is in the tree. Lockfile: laravel
family 0.2.0 -> 0.3.0, sqlx family removed, `tokio-postgres`
0.7.19 in. 0.3 behavior notes checked: untyped Postgres
parameters (no raw `concat('%', $n, '%')` pattern in the code;
searches use the typed query builder `.contains()`, no casts
needed, tests green), API JSON 404/405 (existing api fallback
kept — it still takes precedence — and the envelope rewrite
preserves `RESOURCE_NOT_FOUND` for unknown v1 routes and 405s;
contract test green), fallbacks now GET/HEAD only (no
`without_middleware` workaround existed to remove), idle
connections closed after 75s and huge-JSON 413 (noted only, no
contract change). 360 tests green, clippy/fmt/frontend clean,
14 migrations applied from scratch on local Postgres (35
tables). Next steps are separate tasks: 0.4 (validation
syntax), 0.5 (localization, DB retry).

## Laravel Rust stepwise upgrade, step 3 of 4 (0.4)

Step 3 of 4 done 2026-12-28: `laravel-rust` `"0.3"` (0.3.0) ->
`"0.4"` (0.4.0) in `Cargo.toml` + `Cargo.lock`. Breaking
changes applied: (1) validation choice rules take an array —
all 13 `one_of(...)` sites moved to `one_of([...])` in
`src/http/handlers/admin.rs` (5), `personnel.rs` (4),
`units.rs` (2) and `admin_roles.rs` (2), including the
`each(one_of([...]))` forms in admin.rs; no
`not_one_of`/`contains`/`doesnt_contain` validation rules and
no `required_if` exist in the code, so the conditional-rule
any-of array semantics change nothing here. (2)
`RequestGuard::user` now takes `&mut Request` —
`ApiTokenGuard` in `src/support/api_tokens.rs` updated, body
unchanged. The rest of the 0.4 upgrade guide (crate
`docs/upgrade.md` v0.4.0 + changelog, read in full) does not
apply, grep-verified: no ULID usage (lowercase storage is a
no-op), no `scope_bindings` or scoped nested route bindings
(unrelated-child 500s cannot occur), no `S3Disk` struct
literals (new `prefix` field) and no `TypesenseEngine` (new
`embedding_api_key` field), no model field/method named
`load_where`, `first_or_create`/`update_or_create` already
pass lookup conditions everywhere, no `Decimal`, no
`chunk_by_id`/`lazy_by_id`/`cursor_paginate`. Forced
framework behavior change: remember-me cookies issued before
0.4 stop working — 0.4 checks the expiration date inside the
cookie and older cookies do not carry one, so a remembered
user must sign in again once their session expires. The
shared contracts (f4a3254) are silent on the remember-cookie
format; recorded as an explicit gap/decision, no workaround
adopted. New 0.4 features deliberately NOT enabled/adopted:
auth events, built-in login throttling
(`auth.attempt(...).throttle(...)` — our own rate limiting
stays), unique jobs, Precognition, `remember_for` /
`logout_current_device`, relationship `with_where` loaders.
`spatie-laravel-permission` stays 0.1.5: unlike the 0.3 step
it compiles on 0.4 unchanged (its laravel-rust range is
`>=0.3.0, <1.0`), so no spatie bump was forced;
`spatie-laravel-package-tools` stays 0.1.8. Same spatie guard
as 0.2/0.3: a plain `cargo update -p laravel-rust` resolved a
second, latest laravel-rust (0.6.0) for spatie — pinned back
with `cargo update -p laravel-rust@0.6.0 --precise 0.4.0` so
exactly one framework version (0.4.0, 21 laravel-rust-*
subcrates at 0.4.0) is in the tree. No external API/web
behavior change; contracts unchanged at f4a3254, OpenAPI
unchanged, PLANNED stays 0. No tickets files touched at all
this step (not even a mechanical migration rename); tickets
stay paused. 360 tests green, clippy/fmt/frontend clean,
14 migrations applied from scratch on local Postgres
(35 tables). Next step is a separate task: 0.5
(localization, DB retry).

## Laravel Rust stepwise upgrade, sub-step 4 of 6 (0.5)

Sub-step 4 of 6 done 2026-12-29: `laravel-rust` `"0.4"` (0.4.0) ->
`"0.5"` (0.5.0) in `Cargo.toml` + `Cargo.lock`, under Hiroshi's
2026-12-29 decision to extend the stepwise upgrade to 0.7 and
freeze there (1.0 separate, later). None of the three 0.5
breaking changes apply, grep-verified against the crate
`docs/upgrade.md` v0.5.0 + changelog (read in full): no
`queue::dispatch`/`bulk`/`chain` or `JobId`/`ChainDispatched`
anywhere (dispatch now returns `Option`), no
`retry_on_lost_connection` call (removed), and no
`config::app::App` struct literal (new `locale`/
`fallback_locale` fields, from `APP_LOCALE`/
`APP_FALLBACK_LOCALE`, both default `en`) — so no compile
adaptation was needed. Built-in localization was deliberately
NOT adopted: no `lang/` directory, no `APP_LOCALE` set, default
locale stays `en`, and the Persian validation messages remain
the existing literal strings (tests assert them unchanged); no
translation files were added. Two framework behavior changes,
both recorded as explicit contract gaps (shared contracts
unchanged at f4a3254, silent on both): (1) lost-connection DB
retry — a query whose connection drops is retried once on a new
connection, writes included, but never inside a transaction or
for cursors. Audit of must-not-repeat inserts: they are either
inside transactions (personnel/unit store, the user/role
service incl. its audit rows and `user_units` inserts, API
token issue/refresh) or unique-index-backed (`persons`/`users`
`n_code`, `api_tokens.token_hash`, `idempotency_keys`
`(user_id, route, key)` with the violation handled,
`user_units` `(user_id, unit_id)` plus the partial
one-primary index, `role_assignments`/`permission_grants`
partial one-active indexes, `tickets.ticket_code` and the
reaction triple — tickets paused); no increment/decrement
updates exist. The only non-unique outside-transaction inserts
are the login/logout/password activity-log listener rows (a
duplicate is an extra audit row, no domain state) and the
seeder `first_or_create` reference names
(tahsils/estekhdams/semats/radifs `name` has no unique index,
matching h-dashboard's schema) — residual risk recorded, no
schema change made in an upgrade step. (2) IPv6 rate limits:
guest/login limits now count a `/64` network as one visitor;
per the upgrade guide our own login keys moved from
`request.ip()` to `request.ip_network()` — web login in
`src/http/handlers/auth.rs`, API login in
`src/http/handlers/api.rs` (IPv4 unchanged; the full address
still goes to the audit log/events; the general API limit is
per-user and unaffected). New 0.5 features deliberately NOT
enabled/adopted: localization/JSON translations, the AI SDK
(feature `ai` stays off), `Auth::validate` on session-less
routes (API login keeps its manual credential check).
`spatie-laravel-permission` stays 0.1.5: it compiles on 0.5
unchanged (range `>=0.3.0, <1.0`, verified in its
`Cargo.toml.orig`; the 0.1.9 release was not adopted since no
bump was forced), `spatie-laravel-package-tools` stays 0.1.8.
Same spatie guard as 0.2–0.4: a plain `cargo update -p
laravel-rust` resolved a second, newer laravel-rust (0.6.0)
for spatie — pinned back with `cargo update -p
laravel-rust@0.6.0 --precise 0.5.0` so exactly one framework
version (0.5.0, 23 laravel-rust-* subcrates at 0.5.0) is in
the tree. No endpoint/error-code/envelope/scope/OpenAPI
change, PLANNED stays 0. No tickets files touched at all this
step; tickets stay paused. 360 tests green, clippy/fmt/
frontend (types/check/build) clean, 14 migrations applied
from scratch on local Postgres (35 tables). Next sub-steps
are separate tasks: 0.6, then 0.7 (freeze there until
Records + Audit planning ends).

## Laravel Rust stepwise upgrade, sub-step 5 of 6 (0.6)

Sub-step 5 of 6 done 2026-12-29: `laravel-rust` `"0.5"` (0.5.0) ->
`"0.6"` (0.6.0) in `Cargo.toml` + `Cargo.lock`. Breaking changes
in the crate `docs/upgrade.md` v0.6.0 + changelog (read in full)
grep-verified: (1) new English inflection rules for default table
names / resource route parameters / `plural`+`singular` helpers —
every model names its table explicitly except `ActivityLog`
(`#[model]` in `src/models/activity_log.rs`), whose regular
plural `activity_logs` is unchanged under the new rules, and
there is no `.constrained()`, `resource!`, `.plural()` or
`.singular()` anywhere in `src/`/`database/`/`tests/`, so no
explicit-table pin and no migration/table rename was needed.
(2) No `isolation_lock_expires_at` (now `isolated_for`), no
`RelationCount` (now `RelationAggregate<u64>`), no hand-written
`fn token_can` clashing with the `Authenticatable` derive's new
method, no `two_factor` field on `User`, no `S3Disk`/`Mail`/
`Anthropic`/`Cloud` struct literals (new config fields), no AI
SDK `Step`/`StepResponse`/`ProviderError`/`StreamStart` types
(feature `ai` stays off). (3) `distinct` validation sits on
`Vec` fields only (admin.rs/admin_roles.rs, with `each(...)`),
so the list-only rule still compiles. Behavioral notes checked:
`ip_address` columns are already `table.string(..).length(45)`
in the users/activity_logs migrations, so the new PostgreSQL
`inet` default for `table.ip_address(..)` does not apply and the
`Option<String>` fields keep reading them; no `upsert` anywhere
(MySQL note N/A); no `lang/` directory (zh_TW note N/A). The one
real adaptation is login throttling, on by default in 0.6:
`Auth::attempt`/`validate` allow five attempts per minute per
login + client network, counted before the password check and
cleared on success, answering 429 `InvalidInput` on the login
field with an English message. Source check
(laravel-rust-http-0.6.0 `auth/guard.rs`): `validate` hard-codes
`LOGIN_LIMIT` and has no configurator — only `attempt()` has
`.throttle(Limit)` — and `AuthConfig` has no throttle knob, so
the framework limit cannot be configured or disabled on the
`validate` path. The web login was the only `validate` call
site (API login was already manual), so it now checks
credentials manually exactly like `handlers::api::login`: user
lookup by `n_code`, `hash::check`, dummy-hash bcrypt for unknown
accounts (the shared `DUMMY_PASSWORD_HASH` moved to
`handlers::auth` as `pub(crate)`), soft-deleted accounts refused
with the same generic Persian error, rehash-on-success when the
configured cost rose. Our own two budgets stay the only login
limiter (5 failed/min per IP-network and per account, 429
`TooManyAttempts` + `LoginLockout` event on web; `429
RATE_LIMITED` + `Retry-After` envelope on API) — no
double-throttle and no external behavior change, proven by the
existing auth/API login tests. Recorded side differences: the
framework `CredentialsValidated` event is no longer emitted (no
listeners existed) and a soft-deleted account with the correct
password no longer gets its hash upgraded (rehash only after
acceptance, same as API login). New 0.6 features deliberately
NOT adopted: personal access tokens (manual `api_tokens` stays,
abilities/refresh/family revocation unchanged), two-factor
authentication (no `two_factor` field or challenge),
`RequirePassword`, `logout_other_devices`. `spatie-laravel-
permission` stays 0.1.5: it compiles on 0.6 unchanged (range
`>=0.3.0, <1.0`, verified in its `Cargo.toml.orig`),
`spatie-laravel-package-tools` stays 0.1.8. Unlike 0.2–0.5, a
plain `cargo update -p laravel-rust` resolved no second, newer
laravel-rust for spatie (0.7.0 exists but was not taken), so no
pin-back was needed; exactly one framework version (0.6.0, 24
laravel-rust-* subcrates at 0.6.0 incl. the new
laravel-rust-inflector; pluralizer dropped, qrcode + crc32fast
added) is in the tree. Shared contracts unchanged at f4a3254 and
silent on framework-internal login throttling; the manual-check
decision is recorded explicitly, no endpoint/error-code/
envelope/scope/OpenAPI change, PLANNED stays 0. No tickets
files touched at all this step; tickets stay paused. 360 tests
green, clippy/fmt/frontend (types/check/build) clean, 14
migrations applied from scratch on local Postgres (35 tables).
Next sub-step is a separate task: 0.7 (freeze there until
Records + Audit planning ends).

## Laravel Rust stepwise upgrade, sub-step 6 of 6 (0.7, freeze)

Sub-step 6 of 6 done 2026-12-29: `laravel-rust` `"0.6"` (0.6.0) ->
`"0.7"` (0.7.0) in `Cargo.toml` + `Cargo.lock`, freezing on 0.7
until Records + Audit planning ends (Hiroshi's delegated ceiling
decision 2026-12-29; 1.0 is a separate, later decision — do not
upgrade past 0.7 without his word). The crate `docs/upgrade.md`
v0.7.0 section + changelog were read in full and every item
grep-verified. The only breaking change does not apply:
`config::app::App` gained an `asset_url: Option<String>` field,
but no `App {` struct literal exists in `src/`/`tests/`/
`database/` (only `config::app::Environment` is imported, in the
seeders), so no compile adaptation was needed and no code
changed at all this step. Behavioral changes checked: (1)
`ASSET_URL` now serves the built Vite assets from that URL —
it is set nowhere here (absent from `.env.example`,
`docker-compose.yml`, `Dockerfile`, `nginx.conf` and the code),
so assets keep loading locally exactly as before; recorded
explicitly that setting it in production would move asset
loading to that URL and `public/build` would have to be
uploaded there first. (2) `SQS_REGION` now wins over
`AWS_DEFAULT_REGION` for the `sqs` connection — `SQS_REGION`
appears nowhere in code/config/`.env.example` (only
`SQS_PREFIX`/`SQS_QUEUE`/`SQS_SUFFIX` and
`AWS_DEFAULT_REGION=us-east-1`), so region resolution is
unchanged; the `sqs` feature stays enabled but no queue/SQS
code runs. (3) AI conversation file references, files to
OpenAI-compatible providers (`Attachment::from_url` erroring
for non-images), web-search domain filters (Gemini erroring),
Typesense/Meilisearch null-filter errors and the
`workflow:recover` 15-minute wait do not apply: no AI/search/
workflow code exists here (features stay
`database-postgres,redis,sqs`, no `ai` feature; the tickets
`Attachment` model is unrelated; `WORKFLOW_STORE=memory` in
`src/testing.rs` is only a test env default). (4) The optional
agent-skills refresh was deliberately NOT done: `.agents/skills`
keeps its seven current skills and the Skills list above is
unchanged. Changelog items also checked: `.env` is loaded into
the process environment before the app is built (no direct
`std::env::var` reads in `src/`, so nothing observes the
earlier timing); the framework HTTP client gains HTTP/2 (no
outbound HTTP client in the code); `json_contains` GIN,
`PreventStaleDatabaseReads` for session API requests, database
cache keys over 255 chars, large-SQS-payload retention and the
filtered-`belongs_to_many` join-row fix change nothing on
current paths (no `json_contains`/`PreventStaleDatabaseReads`/
`Cache::` call sites; the two `belongs_to_many` relations,
`User.units` and `UnitType.allowed_parent_types`, are not
mutated through a filtered relation); MySQL/MariaDB and SQLite
fixes are N/A (PostgreSQL only); translated-template `None`
placeholders N/A (no `lang/` directory, no translation calls).
New 0.7 features deliberately NOT adopted: CDN asset serving
via `ASSET_URL`, `SQS_REGION`, AI file/tool/media features.
`spatie-laravel-permission` stays 0.1.5: it compiles on 0.7
unchanged (range `>=0.3.0, <1.0`, verified in its
`Cargo.toml.orig`), `spatie-laravel-package-tools` stays 0.1.8.
As on 0.6, a plain `cargo update -p laravel-rust` resolved
exactly one framework version (0.7.0, 24 laravel-rust-*
subcrates at 0.7.0; `laravel-vite-rust` 0.1.1 -> 0.1.2 rode
along), so no pin-back was needed. Shared contracts unchanged
at f4a3254 and silent on `ASSET_URL`/`SQS_REGION`/`.env` load
timing; recorded explicitly as a gap/decision, no
endpoint/error-code/envelope/scope/OpenAPI change, PLANNED
stays 0. No tickets files touched at all this step; tickets
stay paused. 360 tests green, clippy/fmt/frontend
(types/check/build) clean, 14 migrations applied from scratch
on local Postgres (35 tables). Freeze on 0.7 until Records +
Audit planning ends; any move to 1.0 needs Hiroshi's separate
decision.

## Records + Audit section (tasks 1-12 of 12 done — phase complete; tickets paused)

Task 1 of 12 done 2026-12-30: contracts-first OpenAPI + vocabulary,
no handler and no external behavior change beyond minting the new
permission/ability vocabulary. Contracts pulled first (already up
to date at f4a3254; records v1.1, audit v1.3, decision matrix v4.2
stage 4). `contracts/openapi.yaml` (`info.version` 1.1.0 -> 1.2.0)
now documents exactly 11 PLANNED operations with
`x-planned: true` + `x-implementation-task`, following the
user/role phase pattern: `GET /api/v1/audit-events` and `/{id}`
(6/12); `GET`/`POST /api/v1/records`, `GET /api/v1/records/{id}`
(9/12); `PATCH /api/v1/records/{id}`,
`POST /api/v1/records/{id}/archive|restore|transfer-ownership|assign`
(10/12); `GET /api/v1/records/{id}/history` (11/12). Each names
its `x-required-abilities`/`x-required-permissions`, reachable
errors and the one pagination shape (`per_page` default 20, cap
100, invalid 422, never a silent clamp); no `n_code` in paths and
no secret/token/password/full national code in any DTO (the
create request cannot even name a creator). The record DTO is the
general envelope with the one reference type `general`
(title + description): owner (explicit `owner_type` user|unit),
creator, recording unit, subject unit and assignee stay
independent (records v1.1 section 3), `version` starts at 1 and
increments on every effective mutation, status is
`active`|`archived`, archived records leave the default list but
keep show/history. The audit-event DTO carries occurred/recorded
at, actor type/user/name, action code, subject, outcome
(`SUCCESS`|`DENIED`|`FAILURE`), request id, description,
normalized `changes` (`{field, before, after}`, redacted at write
time), authority context and ip; the write-time visibility
snapshot itself is not exposed. Audit export and retention are
deferred and not even PLANNED (plan gap 9), so
`AUDIT_EXPORT_NOT_ALLOWED` / `AUDIT_RETENTION_RESTRICTS_ACCESS`
are not issued.

Eight error codes joined the closed ADR-2 list
(`src/support/api_error.rs` + the spec enum, constructors ready
for the handler tasks; as with the user/role phase's planned
codes, the variants are public vocabulary pinned by the contract
test and the unit test, not dead code): `RECORD_NOT_FOUND` 404
(missing or out of scope, identical), `RECORD_VERSION_CONFLICT`
409, `RECORD_ARCHIVED` 409, `RECORD_SCOPE_REQUIRED` 422 (errors
names `scope`: a unit-less record owned by another user needs a
recording or subject unit), `RELATED_UNIT_OUT_OF_SCOPE` 403 (a
referenced owner/recording/subject unit outside the accessible
units, or nonexistent, identically), `AUDIT_EVENT_NOT_FOUND` 404
(identical out of scope), `AUDIT_ACCESS_DENIED` 403 (the audit
gate, instead of the generic `AUTH_FORBIDDEN`),
`AUDIT_FILTER_INVALID` 422 (invalid audit filters; pagination
stays `VALIDATION_FAILED`). Deferred with explicit decisions,
pinned absent by the contract test: `RECORD_HAS_DEPENDENCIES`
(no physical-delete operation in this phase),
`RECORD_STATE_RESTRICTS_CHANGE` (no published/approved lifecycle
state beyond active/archived), `OWNERSHIP_CHANGE_NOT_ALLOWED` /
`ASSIGNMENT_CHANGE_NOT_ALLOWED` (the gate refusal stays
`AUTH_FORBIDDEN` like every gated operation).

Decisions recorded in the spec: record `If-Match` is REQUIRED
and version-based (`RecordIfMatch`/`RecordETag`, quoted version;
missing/malformed 422 naming `if_match`, stale 409
`RECORD_VERSION_CONFLICT` — a deliberate deviation from the
optional user/role `If-Match` and its 412, plan gap 11);
`Idempotency-Key` on `POST /records` like users/roles; record
visibility is `manage_records` plus one of recording unit /
subject unit / unit owner inside the accessible units, a
unit-less record only for its personal owner, creator or
assignee, assignee status alone never opens a unit record, no
admin shortcut, out of scope the same 404 (gap 12); audit
visibility is the write-time snapshot, fail-closed, same 404;
record history needs only `records:read` + `manage_records` and
record visibility, not `view_audit`; archive/restore of an
already-archived/active record and same-value patch/transfer/
assign are no-op successes (version unchanged, no audit row),
while edit/assign/transfer on an archived record is 409
`RECORD_ARCHIVED`; ownership transfer requires a `reason` and is
a DUAL gate (`records:write` + `records:transfer` abilities AND
`manage_records` + `transfer_record_ownership` permissions,
`x-required-permissions-mode: all`), so the special permission
never substitutes for record visibility. Collaborator, hash
chain, Workflow/Files/Notifications stay out; Laravel Rust stays
frozen at 0.7.

Permissions `view_audit`, `manage_records` and
`transfer_record_ownership` were added to
`database/seeders/permissions.rs` (21 permissions now; the first
18 keep the h-dashboard 1:1 mapping) seeded to `admin` only —
a recorded deviation from the 18-permission parity, fail-closed.
Abilities in `ABILITY_PERMISSIONS` (`src/support/api_tokens.rs`)
are attenuation-only, each from its own permission alone:
`view_audit` -> `audit:read`, `manage_records` ->
`records:read` + `records:write`, `transfer_record_ownership` ->
`records:transfer`; login/refresh mint them through the same
`api_token_abilities` (refresh rebuilds from current
permissions), and pre-existing tokens gain them only at next
login/refresh. Permission-count pins updated consistently
(`tests/permissions.rs`, `tests/api_roles.rs`,
`tests/admin_roles.rs`: 18 -> 21; admin-only seeding asserted).
The contract test (`tests/api_contract.rs`) pins PLANNED to
exactly these 11 (documented = implemented + PLANNED, spec
markers exact, planned routes still answer the unknown-route
404 envelope), the dual-gate shapes (7 total), the
Idempotency-Key/If-Match placement (record edit 409, never 412),
the 12 paginated lists, the exact Record/AuditEvent DTO keys and
the deferred codes' absence. No tickets files touched; tickets
stay paused. Next tasks implement in order: 2/12 audit schema
evolution, 3/12 single audit writer, 4/12 request id, 5/12
writer migration, 6/12 audit read API, 7/12 activity-log/web
compatibility, 8/12 records schema, 9/12 records create/list/
show, 10/12 record write operations, 11/12 history + conformance
(PLANNED back to 0), 12/12 phase close.

Task 2 of 12 done 2026-12-30: audit schema evolution, schema
only, no handler and no external behavior change beyond the
append-only guarantee. Migration `000014` evolves
`activity_logs` in place into the general Audit table (no
parallel table, no rename; DTO `ActivityLogEntry`, `GET
/api/v1/activity-log`, web `/admin/activity-log` and the current
writers unchanged; PLANNED stays exactly 11). New columns with
CHECKs + NOT NULL: `actor_type` (`user|system|service`, DB
default `user`), `outcome` (`SUCCESS|DENIED|FAILURE`, default
`SUCCESS`), nullable `request_id` / `authority_context` jsonb,
normalized `changes` jsonb `[{field, before, after}]` (default
`[]`, array CHECK; `old_values`/`new_values` stay),
`occurred_at`/`recorded_at` timestamptz (default `now()`), and
the write-time visibility snapshot `visibility`
(`global|units|hidden`, default `hidden` fail-closed) +
`visibility_unit_ids` jsonb (default `[]`, array CHECK). The
audit contract v1.3 names no visibility values (section 8 only
requires an independent permission plus organizational scope),
so the planner-recorded vocabulary stands — no contract
difference. The DB defaults are deliberate: current writers
(auth listeners, user/role service) do not set the new columns
until task 5, so interim rows get `visibility='hidden'` — the
recorded temporary fail-closed approximation, never compensated
by an insert trigger or hidden logic; the task-3 writer writes
the snapshot explicitly.

Backfill ran in the same migration before the trigger:
`actor_type='user'`, `outcome='SUCCESS'`,
`occurred_at`/`recorded_at` from `created_at` (`AT TIME ZONE
'UTC'`; `created_at` is a naive UTC framework timestamp),
`request_id`/`authority_context` NULL, `changes` derived only
when both `old_values` and `new_values` are jsonb objects
(union of keys sorted by field, missing key `null`, otherwise
`[]`) with sensitive keys removed at every depth (lower-cased
key containing password/passwd/secret/token/credential/api_key/
private_key/n_code/national/phone/mobile/email/birth_date/
date_of_birth/hire_date, or exactly `settings`; the one
exception is the boolean `must_change_password` the writers
record), and the visibility snapshot by the current
`scoped_page` rules over today's data — the legacy-row
approximation, recorded explicitly: subject `Role`/`Permission`
=> `global`/`[]`; subject `User` => `units` from that user's
`persons.u_id` (through `n_code`) union `user_units.unit_id`,
deduplicated and sorted, soft-deleted accounts included like
the read rule; no subject => the same from the actor; unknown
subject, `User` with a missing/null id, a user/actor with no
unit, or a missing actor => `hidden`/`[]`. Subject types in
current code are exactly `User`, `Role`, `Permission` or NULL.
The backfill strip function was dropped in the same migration;
redaction in code is the task-3 writer's job. Indexes:
`(type, created_at)` — the plan called it `(action,
created_at)`, but the column is `type` and is not renamed; the
naming difference is recorded — `(subject_type, subject_id,
created_at)`, `(request_id)`, `(outcome, created_at)`, beside
the existing `(user_id, created_at)`; Laravel-style names.

Append-only is now a database guarantee: function +
`BEFORE UPDATE OR DELETE` trigger `activity_logs_append_only`
rejects every update/delete with `activity_logs is append-only:
<OP> is not allowed` (no row data in the message). That also
blocks the `user_id` FK's `ON DELETE SET NULL` from firing:
hard-deleting a user who has audit rows fails — including the
personnel destroy path that first removes a soft-deleted
account, which now refuses (via the trigger error, not the
friendly FK message) when that account has audit rows. Recorded
decision: correct Audit behavior, the FK is not changed to work
around it, and no update/delete API/web path was added. The
`ActivityLog` model carries the new fields typed
(`visibility_unit_ids: Json<Vec<i64>>`, `#[default]` on the
defaulted fields so `create!` may omit them like the current
writers; no factory exists for this model). Verified locally:
fresh migrations 15/35 tables with columns/CHECKs/indexes/
trigger inspected, upgrade over 13 sample legacy rows (User
with units, Role, Permission, no-subject with unit-having
actor, unknown/missing/no-unit subjects, soft-deleted subject,
object and non-object old/new, nested sensitive keys) with
every backfill value checked in psql, legacy-shape insert
defaults, UPDATE/DELETE rejected; 365 tests green (361 + 4 new
in `tests/audit_schema.rs`), clippy/fmt/frontend clean. Next:
3/12 single audit writer, 4/12 request id, 5/12 writer
migration (interim `hidden` rows end there), then 6/12 onward
as listed above. Tickets stay paused; no tickets files.

Task 3 of 12 done 2026-12-30: the single Audit writer
(`src/support/audit_writer.rs`, registered in
`src/support/mod.rs`). No handler/endpoint, no migration of
the current writers (task 5), no request-id middleware
(task 4); current writers, DTO `ActivityLogEntry`,
`scoped_page` and both read paths untouched, PLANNED stays
exactly 11, Laravel Rust frozen at 0.7. The writer has no
production caller yet (tests only), so external behavior is
unchanged and interim rows from the current writers still
get the DB-default `visibility='hidden'` until task 5.

`AuditAction` is the one registry of allowed
`activity_logs.type` codes. The 21 current codes extracted
from the writers are preserved exactly: `login`, `logout`,
`password_change` (auth listeners; the user/role service
reuses `password_change`), `user.created`, `user.updated`,
`user.password_reset`, `user.deactivated`, `user.restored`,
`user.roles_changed`, `user.permissions_changed`,
`user.units_changed`, `user.role_assignment_created`,
`user.role_assignment_ended`,
`user.permission_grant_created`,
`user.permission_grant_ended`, `role.created`,
`role.updated`, `role.deleted`, `permission.created`,
`permission.updated`, `permission.deleted`. Eight new
grouped dotted codes are defined in this task and emitted
by no writer yet: `identity.login_failed` (task 5),
`audit.read` (tasks 6-7), `record.created`,
`record.updated`, `record.archived`, `record.restored`,
`record.ownership_transferred`, `record.assigned` (tasks
9-11; only `record.created` was named in the plan, the
other five follow its operation list and are recorded here
so those tasks use exactly these codes). There is no
constructor from an arbitrary string: `from_code` validates
against the registry and an unknown code is rejected
(`AuditWriteError::UnknownAction`), never written raw. The
Persian `description` is derived from the registry only —
callers cannot supply free text.

`AuditActor` is opaque and comes only from the internal
authenticated context: `authenticated(&User)` reads the id
from the model (no raw-id/string/request constructor, so
actor forgery is impossible by API design — task 5's
listeners must load the `User` instead of passing the event
id), and `system(origin)` / `service(name)` are explicit
internal constructors whose origin is a compile-time
`&'static str` literal that cannot be client input; they
store `user_id` NULL. `AuthorityContext` holds only a
validated effective role/permission name (non-empty, at
most 128 chars, no whitespace/control) or the system
origin, serialized `{"type":"role|permission|system",
"reference":name}`; no delegation form exists yet (gap 1:
no real delegation in the system), no free-form JSON, and
never a secret/token. Outcome is typed
`SUCCESS|DENIED|FAILURE`; `occurred_at` is an optional
caller input defaulting to `recorded_at`, which is always
the writer's clock; `request_id` is an optional internal
input only, format-validated (at most 128 chars,
`[A-Za-z0-9._-]`), malformed refused fail-closed.

Changes: the caller passes old/new JSON objects (the
current-writer shape); a non-object side is refused. A
field allowlist applies at every object depth — extracted
from the current writers (`user_id`, `role_id(s)`, `role(s)`,
`permission_id(s)`, `permission(s)`, `assignment_id`,
`grant_id`, `holder_user_ids`, `name`, `label_present`,
`reason_present`, `settings_present`,
`must_change_password`, `active`, `unit_memberships`,
`unit_id`, `is_primary`) plus record-envelope ids for tasks
9-11 (`status`, `version`, `owner_type`, `owner_id`,
`creator_user_id`, `recording_unit_id`, `subject_unit_id`,
`assignee_user_id`); free text is recorded as a
`*_present` boolean, never content. Non-allowlisted fields
are dropped, and sensitive keys are dropped at every depth
with the exact `000014` marker family (password/passwd/
secret/token/credential/api_key/private_key/n_code/
national/phone/mobile/email/birth_date/date_of_birth/
hire_date, exact `settings`; sensitive wins over the
allowlist). The boolean `must_change_password` exception
from task 2 is preserved, and boolean-only fields
(`must_change_password`, `*_present`, `active`,
`is_primary`) keep only boolean values. `changes` is
`[{field, before, after}]` over the union of surviving
keys sorted by field, missing side `null`; `old_values`/
`new_values` store the same sanitized data (planner
default, DTO compatibility).

Subject is typed `AuditSubject::{User, Role, Permission,
Record, Other(&'static str, id)}`. `Record` is only the
typed extension point: its visibility rule does not exist
until tasks 8-11, so it snapshots `hidden` fail-closed and
no record logic lives in the writer; `Other` is likewise
always `hidden`. The visibility snapshot at write time
follows `scoped_page`/the backfill exactly: Role/Permission
subject `global`/`[]`; User subject `units` from
`persons.u_id` (through `n_code`) union `user_units`,
deduplicated and sorted, soft-deleted included; no subject
from the actor's units; unknown/record/unit-less/missing
subject or a system/service actor with no subject
`hidden`/`[]`. It reads the subject's units inside the
caller's transaction as they are at write time (post-
mutation state as the caller ordered it) and the stored
snapshot is never recomputed when the subject later
changes units.

Atomic and fail-closed (audit contract section 7):
`write()` opens no transaction and no separate connection,
inserts on the caller's ambient transaction like the
current writers, validates before inserting, and
propagates every error (`AuditWriteError` carried in
`laravel::Error`, downcastable; messages name the rule
only, never a submitted value) so a sensitive operation
cannot succeed without its trail and a caller rollback
rolls the audit row back too. No update/delete path exists
in the service. Tests: 9 unit tests in the module
(registry uniqueness/round-trip, current vocabulary,
unknown rejection, deep redaction, allowlist/boolean drops,
non-object refusal, authority validation, system/service
actor shape, request-id format) and 5 integration tests in
`tests/audit_writer.rs` (typed stored row with sanitized
changes/old/new/authority, visibility cases + immutability
after subject unit change and soft-delete, DENIED/FAILURE
rows, caller rollback + writer-failure fail-closed with the
operation rolled back, actor identity from the
authenticated user). Task 4 (request id) is recorded below;
next is 5/12 writer migration (interim `hidden` rows end
there), then 6/12 onward as listed above. Tickets stay
paused; no tickets files.

Task 4 of 12 added the request correlation id (audit
contract v1.3 AUD-07). One global middleware,
`add_request_id` (`src/http/middleware/request_id.rs`),
prepended in `src/app.rs` as the outermost layer, covers
web routes and `/api/v1/*` alike; every inner layer keeps
its order (auth -> rate limit -> must-change -> ability
gate), and because the header is attached to whatever
response comes back, error responses carry it too — proven
for API 401/403/404/422/429 (login throttle, `Retry-After`
kept), web guest 302, web 403 (permission and CSRF; the
web CSRF refusal is 403, only the API logout maps it to
419), web 404, health, readiness, `/up`, `/api/version`, a
static file and a CORS preflight. The shared contracts
name no header/format/cap, so the recorded local defaults
are: header `X-Request-Id`; a client value is preserved
exactly only when it is the single header value and passes
the one shared rule in `src/support/request_id.rs`
(`is_valid`: 1-128 chars, ASCII alphanumerics plus `-_.` —
the task-3 writer rule, which the writer now calls instead
of its own copy; no colon); missing/empty/oversized/
malformed/duplicated/non-text values are replaced with a
fresh UUID v4 (`laravel::str::uuid`, OS CSPRNG, no new
dependency, Cargo files untouched) and never reflected.
The decided id goes into the hidden per-request context
before the request proceeds (typed `RequestId`,
`request_id::current()`, the `api_tokens::current()`
pattern) and the audit writer consumes it: explicit
internal `AuditEvent::request_id` wins, else the context
id, else null outside a request. The current writers are
NOT migrated yet (task 5), so no production row records it
until then; no handler/endpoint/permission added, bodies
unchanged, the id is header-only and never in the ADR-2
envelope, correlation only (never auth/idempotency/rate
limit) and never logged alongside secrets. OpenAPI
(`info.version` 1.2.0 -> 1.3.0): shared
`components/parameters/RequestId` +
`components/headers/RequestId`, referenced by all 50
operations and all 274 documented responses (implemented
and PLANNED alike); PLANNED stays exactly 11 and the
contract test pins the header on every operation/response.
Recorded gap: the CORS allowlist (`authorization`,
`content-type`, `accept`) is unchanged, so a cross-origin
browser client cannot yet send or read `X-Request-Id`;
same-origin web and the native client are unaffected.
Tests: 3 unit (`src/support/request_id.rs`: rule,
resolve/duplicates, UUID v4 uniqueness), 7 feature
(`tests/request_id.rs`: generated+unique, preserved on web
+ API incl. real-token `/me`, invalid replaced, API/web
error coverage, AUD-07 writer sharing/override/null — the
context reproduced via the middleware's own accessor fed
from real responses, since no handler calls the writer
yet) and 1 contract; duplicated/non-ASCII/control values
cannot be constructed by the test client and are pinned
at unit level (`resolve` over header values, `None` for
non-text). Tickets untouched.

Task 5 of 12 migrated every current writer onto the single
Audit writer and added the DENIED events; no new endpoint,
PLANNED stays exactly 11, Laravel Rust frozen at 0.7, DTO
`ActivityLogEntry` and both activity-log read paths
unchanged (only two web labels added for the new codes).
Grep proof: the only `create!(ActivityLog` in `src/` is in
`src/support/audit_writer.rs`; the old direct inserts in
`src/listeners/mod.rs` and
`src/support/user_role_management.rs` (`record_audit`) are
gone, replaced by `audit_writer::write` calls — no
double-write anywhere. Each mutation still writes exactly
one row in its transaction (fail-closed: a writer failure
rolls the mutation back, pinned by the existing
audit-failure rollback test), a no-op writes none, `type`
strings and Persian descriptions are the registry's (the
service's duplicate `AuditEvent::description` was deleted;
`AuditEvent::as_str` now delegates to the registry action),
ip/user_agent are preserved, and every new row carries
normalized `actor_type`/`outcome`/`authority_context`/
`changes`, the real write-time visibility snapshot (the
DB-default `hidden` interim period is over) and
`request_id` from the task-4 context (explicit > context >
null). Auth listeners load the `User` (the events carry
only `user_id`): login/logout no subject (snapshot from the
actor's units), `password_change` subject the user.
Recorded authority rule: the permission gating the
mutation's domain — `manage_users` for `user.*` (including
the dual-gate create/full-sync/assignment/grant, which
record the `user.*` half), `manage_roles` for
`role.*`/`permission.*` — and for the self-service identity
events (login/logout/`password_change`, web listener and
service alike) the system origin `identity.session` /
`identity.self_service` via the new
`AuthorityContext::system` constructor; being the
authenticated account owner is the whole authority there.
Login/logout `old_values`/`new_values` are now `{}` (the
writer's normalized empty object) instead of NULL; the DTO
shape is unchanged.

Failed login (plan gap 2): web and API credential failure
and lockout/rate-limiting each write exactly one
`identity.login_failed` row, outcome DENIED, through a new
`LoginFailed` event and the existing `LoginLockout` event
(now carrying user agent + surface) into the listeners. No
user actor (system actor `identity.login`), no subject, so
`visibility='hidden'`/`[]` fail-closed; no national code,
no password, and wrong-password / unknown-account /
soft-deleted rows and responses are indistinguishable. The
only payload is the coarse `reason_category`
(`invalid_credentials` | `locked_out`) plus `surface`
(`web` | `api`) in `changes`/`new_values` — both fields
joined the writer allowlist in this task. Ordinary
validation errors (422) write no event. A failed
login-failed write is reported, never propagated: the
generic 401/form error and the 429 are byte-identical
whether the audit write succeeds or not (tested with a
failing-insert trigger).

Sensitive access denial: one middleware,
`audit_denied_admin_mutations`
(`src/http/middleware/audit_denied.rs`), mounted as a group
outside every layer that can refuse with 403 and inside
the authentication layer that knows the actor — API inside
the token guard + general rate limit, wrapping must-change
and the ability gates; web inside `Authenticate` + the
must-change redirect, wrapping both admin permission
groups. A 403 from any inner layer (ability/permission
gate, must-change, API step-up, scope-out-of-authority,
service guards: ceiling, admin reservation, self-edit,
last admin) on a user/role management mutation writes
exactly one DENIED row with the attempted action code;
no inner layer records its own, so there is no
double-write. The attempted action/subject come from the
route shape (mapping unit-tested against the route table;
assignment/grant-end subjects resolve through the record's
user, a missing record records no subject). No event for
ordinary validation (422), out-of-scope/missing 404
(recording it would leak existence — the planner default),
GET reads/forms, CSRF refusals (the web CSRF layer runs
outside this middleware; forgery refusal is not access
denial), unauthenticated requests, or the web step-up form
error (not a 403 — recorded surface difference; API
step-up is 403 and does record). The row's
`reason_category` is the coarse `forbidden` plus `surface`;
which inner layer refused is not distinguished. The DENIED
write is best-effort by recorded decision: the operation
was already refused, so a write failure is reported
(`laravel::report`) and the original 403 returns
byte-identical, never a 500 (tested with a failing-insert
trigger). One new registry code, added only through the
typed registry: `user.access_changed` (30 codes now), used
solely for the DENIED full-sync user edit
(`PUT /users/{id}`, `PUT /admin/users/{id}`), whose success
writes the per-aspect rows; it is never emitted with
SUCCESS. DENIED rows with an in-scope subject appear in
the existing activity-log DTO like any other entry;
failed-login rows (no actor, no subject) stay invisible to
`scoped_page`. External behavior otherwise unchanged:
responses, ADR-2 envelope, 5/minute web+API login throttle
(separate keys), token revocation, step-up/ceiling rules.
Tests: 12 new integration tests in
`tests/audit_migration.rs` (normalized login/logout/
password-change rows with supplied request ids and unit
visibility; one normalized row per representative service
mutation incl. assignment/grant and service
`password_change`; failed login web+API identical
responses/rows, 422 none, soft-deleted same row; web+API
lockout exactly one `locked_out` row; API gate + web gate
403 one DENIED row each; service-guard 403 one row;
validation + out-of-scope 404 none; DENIED and
login-failed write failures keep the 403/401) and 3
route-mapping unit tests in the middleware. The
audit-count helpers in `tests/admin_roles.rs`,
`tests/admin_users.rs`, `tests/api_roles.rs`,
`tests/api_users.rs` and `tests/user_role_parity.rs` now
count SUCCESS rows only (they always counted the
successful-mutation trail; DENIED rows are pinned in the
new file, and the parity test now expects exactly the 4
DENIED rows its 4 refusals write). 405 tests green. Next:
6/12 audit-events read API, 7/12 activity-log/web
compatibility + `audit.read`, 8-11 records, 12 phase
close. Tickets stay paused; no tickets files.

Task 6 of 12 done 2026-12-31: the general audit read API,
`GET /api/v1/audit-events` + `GET /api/v1/audit-events/{id}`,
exactly per `contracts/openapi.yaml` (`x-planned` /
`x-implementation-task` and the contract-test PLANNED entries
removed from these two operations only, PLANNED 11 -> 9,
`info.version` 1.3.0 -> 1.4.0; contracts still f4a3254, audit
v1.3, decision matrix v4.2 — the spec governed over planner
defaults everywhere and no difference needed recording beyond
the decisions below). Gate: a dedicated middleware
`require_audit_access` (`src/http/middleware/api_access.rs`,
sharing the attenuation-only `gate_passes` check with
`require_api_access`) requires `audit:read` on the current
token AND the fresh `view_audit` permission; either half
alone, and `acting_as` with no current token, refuse
fail-closed with `403 AUDIT_ACCESS_DENIED` (the audit
contract's own code, not `AUTH_FORBIDDEN`), inside the
auth -> rate limit -> must-change -> gate order, so a
flagged caller still gets `PASSWORD_CHANGE_REQUIRED` first.
The scoped read lives in `src/support/audit_events.rs`
(`scoped_page` / `scoped_one` / `record_read`); handlers in
`src/http/handlers/api_roles.rs` beside the activity log. No
edit/delete route exists on either path (405).

Visibility (snapshot ceiling + final owner): `global` events
with a Role/Permission subject are visible to every gate
holder; `units` events only when `visibility_unit_ids`
intersects `accessible_unit_ids` (one `json_contains` per
accessible unit) AND the current/final owner is still in
scope — a User subject's current units (`persons.u_id` union
`user_units`, soft-deleted included, precomputed as the set
of user ids currently in scope) or, for a subject-less
event, the actor's; Role/Permission subjects have no unit
owner. `hidden` events, unknown subject types and `Record`
subjects (rule lands in tasks 8-11) are never visible
through this API, a `global` row about a user does not widen
past the unit rule, and there is no admin shortcut (an empty
scope, admin included, sees the global events only). This is
the upstream h-dashboard #2473/#2474 reconciliation recorded
as an explicit gap (contracts records v1.1 / audit v1.3 are
silent): scope is never resolved from the creation-time
snapshot alone, the snapshot is a ceiling that never widens
(a subject who moved INTO the caller's scope after the event
stays hidden), a subject/actor who moved away, is gone or is
unit-less has no provable current owner and fails closed.
Out-of-scope, hidden, missing, non-numeric, zero and negative
ids are the identical `404 AUDIT_EVENT_NOT_FOUND` body.

Filters are exactly the documented parameters
(`actor_user_id`, `actor_type`, `action`, `subject_type`,
`subject_id`, `outcome`, `request_id`, `from`/`to` inclusive
on `occurred_at`) and only narrow the visible set; newest
first (`occurred_at` desc, `id` desc), the one pagination
shape (`data` + `meta` + `links`, `per_page` default 20 cap
100). Strictness recorded beyond the spec's letter,
fail-closed for a sensitive search: an invalid filter is
`422 AUDIT_FILTER_INVALID` naming the field and invalid
pagination `422 VALIDATION_FAILED`, never a silent clamp or
fallback; an unknown or duplicated query parameter is a
filter error naming it (a typo must not silently widen the
search); `action` must be a registered `AuditAction` code;
`subject_type` must be `User`/`Role`/`Permission`/`Record`
and `subject_id` requires it; `request_id` must pass the
shared correlation-id format rule; an inverted `from`/`to`
range names both fields; filter + pagination errors together
answer `AUDIT_FILTER_INVALID` naming every invalid field.
The DTO is exactly the contract's 15-key `AuditEvent` (the
snapshot itself is not exposed, `actor_name` from the
actor's person, null for system/service/gone actors), and
`changes` + `authority_context` are re-masked on read
(`audit_writer::mask_changes_for_read` /
`mask_authority_for_read`, the writer's allowlist and
sensitive-key rules; a malformed authority reads as null) so
no secret/token/password/full national code can leave even
on a legacy or directly-inserted row.

`audit.read` (AUD-09): exactly one row per successful
list/detail read through the single writer, written after
the fetch and before the response (its own row is never in
its own response, no recursion), none for a refused read
(403 gate / 404 / 422 / 405 — the DENIED middleware does not
record GETs and this gate records nothing). The row has no
subject, so the writer snapshots it from the reader's own
units (`units`, or `hidden` for a unit-less reader — recorded
but not visible through this API); authority is the
`view_audit` permission; `changes` carry only `surface=api`,
`read_kind=list|detail`, `result_count` and, on a detail
read, `audit_event_id` (three allowlist additions in the
writer, for `audit.read` only — never filter values or
returned content); ip/user-agent and the request-id context
ride along like every writer row. A failed `audit.read`
write is fail-closed (the backlog default, chosen and
tested): the handler reports the error and answers `500
SERVER_ERROR` with no data, list and detail alike. The
legacy `GET /api/v1/activity-log` and web page are untouched
(task 7), though `audit.read` rows with an in-scope actor
now appear there like any subject-less entry (web label
added). Tests: 4 new integration tests in
`tests/api_audit_events.rs` (real tokens; gate incl.
acting_as/must-change ordering, snapshot + final-owner
visibility matrix incl. moved-away/moved-in/gone/unit-less/
unknown/Record/hidden/global-user, identical 404s, filters +
strict 422 matrix, pagination shape, exact DTO + read
masking with secret scan, exactly-one `audit.read` + none
for refused + trigger-tested fail-closed write; AUD-02/03/
06/08/09/10 referenced), 2 read-masking unit tests in the
writer, 1 contract test pinning the implemented pair; 412
tests green, clippy/fmt/frontend clean, PLANNED exactly 9,
Laravel Rust frozen at 0.7. Next: 7/12 activity-log/web
compatibility, 8-11 records, 12 phase close. Tickets stay
paused; no tickets files.

Task 7 of 12 done 2026-12-31: activity-log legacy + web
compatibility on the same Audit store. `GET
/api/v1/activity-log` and web `/admin/activity-log` keep
working on `activity_logs` (no parallel store, no rename)
with the legacy gate unchanged by recorded default — API
`users:read` + fresh `manage_users`, web fresh
`manage_users`, never widened or narrowed to
`audit:read`/`view_audit` (the task-6 general surface) —
and the existing filters, newest-first (`created_at`, id)
order, pagination and `ActivityLogEntry` DTO keys exactly
as before; PLANNED stays exactly 9 and no endpoint was
added. OpenAPI got a documentation-only touch (the
activity-log description now states the reconciled
visibility, the `audit.read` recording and the fail-closed
500, a `500` response was documented, `info.version`
1.4.0 -> 1.4.1; no schema shape change).

Visibility is now the one shared task-6 condition
(`audit_events::visibility_condition`, made `pub(crate)`
and called by `support::activity_log::scoped_page` instead
of its old current-units-only rule): snapshot ceiling +
current/final owner, global role/permission events for
every gate holder, `hidden`/unknown/`Record` subjects
never, no admin shortcut, empty unit scope sees the global
events only (the notes' "empty scope = empty list" read
against task 6 and the pre-existing legacy behavior, both
of which show the global entries to an empty scope).
Recorded conflict and chosen default: the old legacy rule
demonstrably showed `hidden` rows whose subject/actor is
currently in scope (the interim task-2-to-5 rows under the
DB default and any directly-inserted row) and
moved-into-scope rows; the fail-closed default was chosen,
so those rows vanish from the legacy/web surfaces too and
nothing is widened — recorded in the module docs, README
fa+en and here, not silent. Seeded rows in
`tests/api_activity_log.rs` / `tests/admin_roles.rs` now
carry the writer's snapshot, and their counting assertions
account for the `audit.read` rows each successful read
writes (including the page-2 window shifting by page 1's
own read).

Web: type labels and filter options are derived from the
`AuditAction` registry itself (`activity_type_label`
delegates to the registry description), so
`identity.login_failed`, `audit.read`,
`user.access_changed` and the not-yet-emitted `record.*`
codes are all labelled and filterable with no drift;
outcome (plus Persian label) and request_id are new list
columns, carried `#[serde(skip)]` on the entry and exposed
only in the web row props, never in the API DTO (least
invasive fit, recorded). Filters, pagination (20, options
10/20/50) and `autoComplete="off"` are unchanged; the web
list stays lenient (an invalid filter field is dropped and
the scoped list served — there is no web 422 surface for
this page, pinned in the compat test). `old_values` /
`new_values` are re-masked on read on both surfaces
(`audit_writer::mask_values_for_read`: writer allowlist +
sensitive-key rules, non-object reads as null).

`audit.read` (plan gap 8): exactly one row per successful
legacy API list read and per successful web list read,
through the single writer via the generalized
`audit_events::record_read` (surface `api`/`web`, authority
`manage_users` — which distinguishes a legacy read from a
general read's `view_audit` without a new field; changes
only surface/read_kind/result_count, request id from the
task-4 context, actor from the authenticated context),
written after the fetch so its own row is never in its own
response and never recurses. None on guest (401 API / 302
web), 403 (including `acting_as` on the API) or 422 (API);
write failure is fail-closed on both surfaces (API 500
`SERVER_ERROR` with no data; web 500 with no list — the
handler reports and aborts 500, trigger-tested). No
update/delete path anywhere: only GET routes exist for
`/api/v1/activity-log`, `/api/v1/audit-events[/{id}]` and
`/admin/activity-log`, no handler or UI control edits or
deletes an entry (the web page's only button submits the
filter form), the only `create!(ActivityLog` in `src/` is
the writer, and the `000014` append-only trigger stays the
last line. Tests: 4 new integration tests in
`tests/activity_log_compat.rs` (visibility matrix incl.
moved-away/moved-in/gone/unit-less/hidden/global-user/
unknown/Record/DENIED, exactly-one `audit.read` + stored
fields + request-id correlation, masking with secret scan,
refusals write none, 405s, trigger-tested fail-closed
write on both surfaces, web labels/options/outcome/
request_id), 1 contract test pinning the legacy gate/DTO/
500 documentation, 3 unit tests (registry labels, outcome
labels, old/new read masking); 420 tests green, clippy/fmt/
frontend clean, PLANNED exactly 9, Laravel Rust frozen at
0.7. Next: 8/12 records schema, 9-11 records, 12 phase
close. Tickets stay paused; no tickets files.

Task 8 of 12 done 2027-01-01: Record core schema + ownership /
assignment history tables, schema and models only — no
handler, route or DTO, no `contracts/openapi.yaml` change,
PLANNED stays exactly 9 and the records routes still answer
404 (create/list/show task 9, writes task 10, history
task 11). Forward migration `000015` creates `records` with
the section-3 concepts as independent columns: `type` CHECK
only `general` (default `general`; future types widen the
CHECK with their own forward migration — explicit gap),
`title` NOT NULL, nullable `description`, `status`
`active|archived` (default `active`), bigint `version`
default 1 CHECK >= 1 (task-10 `If-Match`), `creator_user_id`
NOT NULL FK RESTRICT (Creator is historical and immutable),
`owner_type` `user|unit` + `owner_id` NOT NULL with no FK —
the owner is polymorphic and its referential integrity is
validated in the service layer of tasks 9/10 (explicit gap,
pinned in tests: the database alone accepts a dangling owner
id), nullable `recording_unit_id` / `subject_unit_id` FKs to
`units` RESTRICT (independent concepts, neither silently
rewritten), nullable `assignee_user_id` / `archived_by` SET
NULL, nullable `archived_at` with the consistency CHECK
(archived exactly when `archived_at` is set; `archived_by`
may be NULL on an archived record after that account is
hard-deleted), timestamps, and the scope indexes (recording
unit, subject unit, (owner_type, owner_id), creator,
assignee, (status, created_at)). `record_ownership_history`
(from-owner pair nullable for the initial row at creation,
to-owner pair NOT NULL with the owner-type CHECK,
`changed_by_user_id` NOT NULL RESTRICT, nullable `reason`,
`created_at` only) and `record_assignment_history` (nullable
from/to assignee FKs RESTRICT so the historical id survives,
same actor/reason/created_at shape) both index
(record_id, created_at), reference `records` RESTRICT, and
are append-only at the database level — BEFORE UPDATE OR
DELETE triggers rejecting every rewrite, the `000014`
`activity_logs` pattern. Collaborator has no table in this
phase (explicit plan deferral until Workflow/Files).
Models `Record` / `RecordOwnershipHistory` /
`RecordAssignmentHistory` in `src/models/record.rs` with
relations (creator, recording/subject unit, assignee,
`archived_by_user` — the relation cannot share the
`archived_by` column name — both histories, history record /
changed_by / from/to assignee), constants
(`TYPE_GENERAL`, `STATUSES`, `OWNER_TYPES`), `is_archived()`
and factories (real creator via `for_(Record::creator, ..)`;
the polymorphic owner pair is a documented `owner_id: 0`
placeholder callers override). Fresh migration (16
migrations) and upgrade over existing data (rewound to the
pre-`000015` state with sample rows; only `000015` ran, data
preserved) both proven on local Postgres, schema inspected
with psql. Tests: 7 new in `tests/records_schema.rs`
(defaults + relations round-trip incl. factory, CHECK
rejections on record and history owner types, archived
consistency both ways, invalid FKs + RESTRICT deletes +
dangling-owner gap, SET NULL assignee/archived_by,
append-only UPDATE+DELETE on both histories, schema
inspection of columns/FK delete rules/CHECKs/indexes/
triggers/no-collaborator-table); 427 tests green,
clippy/fmt/frontend clean, PLANNED exactly 9, Laravel Rust
frozen at 0.7. Next: 9/12 records create/list/show, 10-11
records writes/history, 12 phase close. Tickets stay paused;
no tickets files.

Task 9 of 12 done 2027-01-01: records create/list/show API
(`POST /api/v1/records`, `GET /api/v1/records`,
`GET /api/v1/records/{id}` in
`src/http/handlers/api_records.rs`, routes in
`src/routes/api.rs` inside the auth -> rate limit ->
must-change -> gate order), exactly per
`contracts/openapi.yaml` (`x-planned` /
`x-implementation-task` removed from these three operations
only, PLANNED 9 -> 6, `info.version` 1.4.1 -> 1.5.0;
contracts still f4a3254, records v1.1, audit v1.3). The
task-10 writes (PATCH/archive/restore/transfer/assign) and
task-11 history stay unrouted (404, or 405 on the routed
show path). Gates: reads `records:read` + fresh
`manage_records`, creation `records:write` +
`manage_records`, attenuation-only, fail-closed without a
current token (`acting_as` included), must-change judged
first. Spec-over-task-defaults decisions, recorded
explicitly: visibility is plan gap 12 as documented — a
record is visible when its recording unit, subject unit or
unit owner is inside `accessible_unit_ids`, or when it is
completely unit-less (no recording/subject unit, personal
owner) and the caller is that owner, its creator or its
assignee; creator/assignee status alone never opens a unit
record outside scope (the transferred-away shape), an
empty unit scope still sees its unit-less personal records
(not an empty list), and there is no admin shortcut.
Creation defaults follow the spec too: an omitted owner is
the creator personally, `owner_type`/`owner_id` together or
not at all, and recording/subject units are never defaulted
(not to the caller's primary unit — the spec defines no
such default and defines `RECORD_SCOPE_REQUIRED` in
unit-less terms). Creator only from the authenticated
account; unknown fields (client-supplied creator, version,
status, archived_*, id, timestamps) are 422 naming each;
`type` only `general` (default), title trimmed 1-255,
description optional up to 20000 stored as submitted. A
referenced unit (unit owner, recording, subject) outside
the accessible units or nonexistent is the identical
`403 RELATED_UNIT_OUT_OF_SCOPE`; a unit-less record owned
by someone other than the creator without a recording or
subject unit is `422 RECORD_SCOPE_REQUIRED` naming `scope`;
a personal owner or assignee must be an existing active
account (`deleted_at IS NULL`), else 422 naming the field —
the field combination is judged together on locked rows
(records v1.1 section 5), not id by id. List: archived
excluded by default (`status=archived` lists them, show
still answers them), default sort `created_at` desc with
the `id`/`created_at`/`updated_at`/`title` allowlist and a
same-direction id tie-break, every-word title search,
documented filters ANDed with scope, one pagination shape
(`per_page` 20/100), strict 422 naming the field including
unknown/duplicated parameters and `owner_id` without
`owner_type` (audit-list strictness pattern). Show:
out-of-scope, missing, non-numeric, zero and negative are
the identical `404 RECORD_NOT_FOUND` body; the `ETag` is
the quoted `version`. `Idempotency-Key` like users/roles
(optional, 8-128 chars with control characters also 422,
24h per user+route+key on the existing `idempotency_keys`
table — no new migration; only the canonical-body SHA-256
hash and the stored 201 response are kept, never the raw
body; replay carries the same `ETag`, a different body is
`409 CONFLICT`, a refused creation never burns the key).
Creation is one fail-closed transaction on locked rows
(involved user rows in id order, then the scope locks):
the record, the initial ownership-history row (from null,
no reason), the initial assignment-history row only when
an assignee is given, exactly one `record.created` through
the single Audit writer (authority `manage_records`, subject
`Record`, changes = envelope ids/status/version plus
`title_present`/`description_present` booleans — two
allowlist additions in the writer — never content, secret
or national code), and the idempotency record; any failure
rolls all of it back (trigger-tested for both the audit
and the history write). The writer now snapshots `Record`
subjects from the record's recording/subject/unit-owner
units at write time (unit-less or missing record = `hidden`
— the audit trail has no personal-visibility dimension, so
a unit-less record's events stay invisible through the
audit reads, fail-closed), and the shared audit-read
visibility condition narrows `Record` subjects by the
record's current unit relations (snapshot ceiling + final
owner, never wider; a record transferred out of scope
takes its earlier events with it). List/show write no
audit event (the spec asks for none; `audit.read` belongs
to the audit reads). Explicit gap: the DTO's
`updated_by_user_id` is always null — the task-8 schema has
no such column and no edit operation exists yet; the
column lands with the task-10 writes rather than being
invented here. Tests: 8 new integration tests in
`tests/api_records.rs` (real tokens; gate four states +
must-change ordering, create defaults/DTO/history/audit
incl. snapshot and secret scan, validation + scope refusal
matrix with identical related-unit 403s, visibility
list/show matrix incl. descendant, transferred-away
creator/assignee, archived, empty scope and admin, strict
list filters/sort/pagination, idempotency
replay/conflict/other-user/expiry/key-not-burned, atomicity
under failing audit and history writes, planned writes
still 404/405 and audit-read following the record), 1 new
contract test pinning the implemented trio; 436 tests
green, clippy/fmt/frontend clean, PLANNED exactly 6,
Laravel Rust frozen at 0.7. Next: 10/12 record write
operations, 11/12 history + conformance (PLANNED back to
0), 12 phase close. Tickets stay paused; no ticket files.

Task 10 of 12 done 2027-01-01: record write operations
(`PATCH /api/v1/records/{id}`,
`POST /api/v1/records/{id}/archive|restore|
transfer-ownership|assign` in
`src/http/handlers/api_records.rs`, routes in
`src/routes/api.rs` inside the auth -> rate limit ->
must-change -> gate order), exactly per
`contracts/openapi.yaml` (`x-planned` /
`x-implementation-task` removed from these five operations
only, PLANNED 6 -> 1 with only history left for 11/12,
`info.version` 1.5.0 -> 1.6.0; contracts still f4a3254,
records v1.1, audit v1.3). Gates: writes `records:write` +
fresh `manage_records`, transfer the dual gate
(`records:write` + `records:transfer` AND `manage_records`
+ `transfer_record_ownership`, two stacked gates like
`POST /users`), attenuation-only, fail-closed without a
current token (`acting_as` included), must-change judged
first, and the permission re-checked fresh inside the
locked transaction. Scope is the task-9 visibility judged
on the fresh row locked `FOR UPDATE` inside the
transaction (lock order: involved user rows in id order,
then `access::lock_scope_write`, then the record row;
actor re-read active under lock, deactivated = 401) — the
current/final owner governs, never the creation snapshot,
creator/assignee alone never opens a unit record, no admin
shortcut, out-of-scope/missing/non-numeric/zero/negative
the identical `404 RECORD_NOT_FOUND`. Spec-over-task-
defaults decisions, recorded explicitly: PATCH edits
`title`/`description` only (no related-unit fields exist
on it, so `RELATED_UNIT_OUT_OF_SCOPE` is unreachable
there; owner/recording/subject/assignee/creator/version/
status/archived_* are unknown fields, 422 naming each; at
least one field, `description: null` clears, title trimmed
like create) behind the required quoted-version `If-Match`
(missing/malformed 422 naming `if_match`, judged after
scope like the user edit; stale 409
`RECORD_VERSION_CONFLICT` on the fresh row, before the
archived check; archive/restore/transfer/assign take no
`If-Match`); archive/restore take no body (absent/empty/
`{}` only, else 422 naming `body`) and an invalid
transition is a no-op success, not the task-note 409 —
likewise an unchanged patch, same-owner transfer and
same-assignee assign are 200 no-ops (version,
`updated_by_user_id`, history and audit untouched), while
PATCH/transfer/assign on an archived record refuse 409
`RECORD_ARCHIVED` even when they would be no-ops, before
reference validation. Transfer `reason` is required
(trimmed, stored in the ownership history; audit carries
`reason_present` only), assign `reason` optional (blank =
null, assignment history), `assignee_user_id` key required
and nullable (unassign). Reference rules judged inside
after scope/archived/no-op (a no-op short-circuits before
them): unit owner outside `accessibleUnitIds` or
nonexistent identically 403 `RELATED_UNIT_OUT_OF_SCOPE`,
personal owner/assignee existing active else 422 naming
the field; no `RECORD_SCOPE_REQUIRED` on transfer (spec
silent — a unit-less record transferred to another
personal owner stays visible to its creator/assignee per
gap 12, recorded). Migration `000016` adds
`records.updated_by_user_id` (nullable FK SET NULL +
index, model field + `updated_by` relation), closing the
task-9 gap: set to the actor on every effective mutation
of the five operations (paired with `updated_at`), never
on a no-op/refusal, null until the first effective
mutation (DTO description updated to match). Every
effective mutation increments `version` by exactly one,
writes its ownership/assignment history row where the
operation has one, and exactly one
`record.updated|archived|restored|ownership_transferred|
assigned` through the single Audit writer in the same
transaction — record row updated first, so the writer's
snapshot carries the final owner/status/version (transfer
to a unit snapshots the new unit, to a unit-less personal
owner `hidden`; read side narrows by current relations,
never wider); authority `manage_records`, transfer
`transfer_record_ownership` (the dual gate's
distinguishing half, recorded); changes are the
before/after envelope (ids/status/version/owner/recording/
subject/assignee/updated_by/archived_by) plus
title/description presence and `title_changed`/
`description_changed` booleans and `reason_present` —
three writer-allowlist additions, never title/description/
reason content, secret or national code (the spec's
"before/after values" read through the allowlist).
Refusals/no-ops write no success event and no DENIED
event (spec does not ask); audit/history failure rolls
record + history + audit back together (trigger-tested).
Responses are `200 {data: DTO}` + version `ETag`, the DTO
re-read from the stored row inside the transaction.
Tests: 7 new integration tests in `tests/api_records.rs`
(real tokens; gate four states + dual-gate subsets +
must-change ordering, patch/no-op/If-Match/forged-field
matrix incl. archived order, write scope matrix with
identical three-way 404s, archive/restore lifecycle +
no-op + final-state snapshot, transfer history/audit/
refusals/final-owner visibility incl. audit-read leaving
with the record, assign/unassign/no-op/refusals,
atomicity under failing audit and both history writes),
1 new contract test pinning the five writes (PLANNED
exactly 1, implemented-409 list gains patch/transfer/
assign, archive/restore document no 409), schema test
pins the new column/FK/index; 444 tests green,
clippy/fmt/frontend clean, PLANNED exactly 1, Laravel
Rust frozen at 0.7. Next: 11/12 history + conformance
(PLANNED back to 0), 12/12 phase close. Tickets stay
paused; no ticket files.

Task 11 of 12 done 2027-01-01: record history +
conformance. `GET /api/v1/records/{id}/history`
(`records_history` in `src/http/handlers/api_records.rs`,
query + read recording in `src/support/audit_events.rs`
`record_history_page`/`record_history_read`) behind
`records:read` + fresh `manage_records` (no separate
`view_audit`), attenuation-only, fail-closed without a
current token, inside auth -> rate limit -> must-change
-> gate. Record scope judged FIRST (task-9 visibility;
out-of-scope/missing/non-numeric/zero/negative =
identical `404 RECORD_NOT_FOUND`, no event; an invalid
query on a missing record is that 404, never a
distinguishing 422 — the If-Match ordering), then
pagination (exactly documented `page`/`per_page`,
default 20 cap 100, invalid/unknown/duplicated = 422
`VALIDATION_FAILED` naming the field, no clamp). Source
is audit events with subject Record only, never merged
with the ownership/assignment history tables; consistency
proven by the AUD-04 reconstruction test (before/after
owner+assignee chain from the returned history = current
record + both history tables; creator never changes).
Per-event visibility is the shared task-6 condition
(snapshot ceiling, current/final owner governs per
#2473/#2474, `hidden` invisible AND uncounted in total,
no admin shortcut): a unit-less record its owner sees
answers an empty page (its events snapshot `hidden`;
audit has no personal-visibility dimension — recorded
fail-closed), a snapshot that never named the caller's
unit stays hidden even when the record is in scope via
another relation, and the history leaves with the record
on transfer out of scope. Order is the spec's newest
first (`occurred_at` desc, id desc) — spec over the
task-note ascending default, recorded. DTO is the exact
15-key `AuditEvent`, changes/authority re-masked on read.
Exactly one `audit.read` per successful read via the
single writer, subject = the record, authority
`manage_records`, `read_kind: history`, changes only
surface/read_kind/result_count, snapshot from the
record's current unit relations — so it joins the
history on the NEXT read and counting tests account for
it explicitly (never silently filtered); none on
403/404/422/405; write failure fail-closed 500
`SERVER_ERROR` no data (500 now documented for the op).
No update/delete route for history/audit (405s; grep:
only `create!(ActivityLog` in `src/` is the single
writer). OpenAPI: x-planned removed from the last op,
PLANNED 1 -> 0 (contract test requires zero; documented
= implemented, zero n_code in paths, ability<->permission
invariant), `info.version` 1.6.0 -> 1.7.0, history
description + documented 500 only — no schema shape
change. REC-01..10 + AUD-01..10 except AUD-05
(Workflow) matrix recorded in the task output with
existing/new test names; only missing coverage added
(5 new integration tests in `tests/api_records.rs`:
gate/scope/identical-404 incl. creator/assignee/personal
owner/admin/after-transfer, event visibility ceiling +
total + unit-less empty page + archived readable,
pagination/order/DTO/masking/strict 422, audit.read
exactly-once + AUD-07 request-id correlation +
fail-closed + 405s, AUD-04 reconstruction; 1 new contract
test; the task-9 history-unrouted test now pins the
routed history). 450 tests green, clippy/fmt/frontend
clean, PLANNED exactly 0, Laravel Rust frozen at 0.7.
Next: 12/12 phase close-out (final README/AGENTS).
Tickets stay paused; no ticket files.

Task 12 of 12 done 2027-01-02: phase close-out, no new endpoint,
feature, schema or test (the coverage audit found no genuinely
missing coverage; docs only — this entry, the section heading
above, and the README fa+en task-12 lines). Exit criteria
re-verified with evidence: PLANNED = 0 (contract test
`records_audit_contract_has_no_planned_operations_left` green,
documented = implemented routes, 100% of the v1 contract,
OpenAPI `info.version` 1.7.0, zero `n_code` in paths,
ability<->permission invariant; the only `x-planned: true`
string left in the spec is the historical mention in the info
description, 0 operations); the REC-01..REC-10 + AUD-01..AUD-10
matrix from task 11 re-checked criterion by criterion, every
named test grep-verified to exist in its file. AUD-05 is the
Workflow transition, excluded per the plan and deferred to the
Workflow phase (decision matrix v4.2 stage 5); audit export
(`/audit-exports`) + retention automation are a SEPARATE
explicit deferral (plan gap 9 — not built, not even PLANNED, no
automatic deletion, `AUDIT_EXPORT_NOT_ALLOWED` /
`AUDIT_RETENTION_RESTRICTS_ACCESS` not issued); the task notes
conflate the two, both are recorded here correctly. Fixed
contracts of the phase: single append-only Audit writer
(`src/support/audit_writer.rs`, the only `create!(ActivityLog`
in `src/`, database trigger, zero update/delete routes in API
and web); write-time visibility snapshot as ceiling +
current/final-owner rule (upstream #2473/#2474; contracts
silent, explicit gap); record envelope type `general` (only
record type); required version-based `If-Match`, stale =
`409 RECORD_VERSION_CONFLICT`; exactly one `audit.read` per
successful Audit/history read through the single writer, none
on a refused read. Deliberate deviations/deferrals, explicit:
hash chain deferred (contract-optional); no Collaborator
table (until Workflow/Files); owner polymorphic without FK
(service-layer referential integrity); visibility vocabulary
`global|units|hidden` (contract silent; unit-less record =
empty history, no personal-visibility dimension, fail-closed);
Laravel Rust frozen at 0.7, the 1.0 upgrade a separate later
decision. 450 tests green (above the 360 exit baseline),
clippy/fmt/frontend clean, tickets still paused, no ticket
files touched. Proposed next phase per decision matrix v4.2
order: Workflow (stage 5, incl. AUD-05) — proposal only,
nothing queued without Hiroshi's word.
