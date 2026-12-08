//! Units section handlers.
//!
//! Step 4 of 11 registers the routes and the `organization` gate;
//! the handlers are stubs here — steps 5, 6, 9 and 10 fill them in
//! (list handler, validation + create/edit form, delete/impact,
//! chart). A stub returns a placeholder string, so a 200 means the
//! request reached the handler through the route table and the
//! middleware.

use laravel::prelude::*;

pub async fn index() -> &'static str {
    "units.index (stub)"
}

pub async fn create() -> &'static str {
    "units.create (stub)"
}

pub async fn store() -> &'static str {
    "units.store (stub)"
}

pub async fn edit(Params(id): Params<i64>) -> String {
    format!("units.edit {id} (stub)")
}

pub async fn update(Params(id): Params<i64>) -> String {
    format!("units.update {id} (stub)")
}

pub async fn destroy(Params(id): Params<i64>) -> String {
    format!("units.destroy {id} (stub)")
}

pub async fn chart() -> &'static str {
    "units.chart (stub)"
}
