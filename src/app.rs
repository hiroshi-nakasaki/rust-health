use laravel::foundation::ApplicationBuilder;
use laravel::{Application, inertia, model};
use spatie_permission::{Role, service_provider};

use crate::http::middleware::{HandleInertiaRequests, add_request_id, example_middleware};
use crate::models::User;
use crate::routes;
use crate::support::api_error;

laravel::db::migrations!(fn migrations = "database/migrations");

pub fn configure() -> ApplicationBuilder {
    Application::configure()
        .with_migrations(migrations())
        .with_schema(laravel::db::schema!("database/schema"))
        .with_providers(|providers| {
            // Spatie roles/permissions (guard `web`, teams off — like
            // h-dashboard). Registers the `PermissionRegistrar`
            // singleton and the permission commands.
            providers.add(service_provider::<User, Role>());
        })
        .with_auth(|auth, _| {
            auth.session::<model::Users<User>>();
        })
        .with_routing(|routing, _| {
            routing
                .web(routes::web::routes)
                .api(routes::api::routes)
                .channels(routes::channels::routes)
                .health("/up");
        })
        .with_errors(|errors, _| {
            // ADR-2: errors under `/api/v1` render the
            // `{message, code, errors?}` envelope; every other
            // error (web/Inertia, `/api/version`) is untouched.
            errors.respond(api_error::respond);
        })
        .with_middleware(|middleware, _| {
            // Records + Audit task 4 of 12: the correlation id
            // is the outermost global middleware, so one
            // mechanism covers web and `/api/v1` alike and
            // error responses carry `X-Request-Id` too. Every
            // inner layer keeps its existing order.
            middleware.prepend(add_request_id);
            middleware.web(|web| {
                web.append(inertia::middleware(HandleInertiaRequests))
                    .append(example_middleware);
            });
        })
}

pub fn create() -> Application {
    configure().create()
}
