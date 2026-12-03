use laravel::auth::RedirectIfAuthenticated;
use laravel::prelude::*;

use crate::http::handlers::{auth, welcome};

pub fn routes(route: &mut Router) {
    route.get("/", welcome::show);

    // Login is guest-only: a signed-in user visiting /login goes to `/`.
    // There is deliberately no /register route — like h-dashboard, where
    // it is commented out, accounts are created only via seeder/admin.
    route.middleware(RedirectIfAuthenticated).group(|route| {
        route.get("/login", auth::show_login);
        route.post("/login", auth::login);
    });

    route.fallback(async || laravel::abort(404));
}
