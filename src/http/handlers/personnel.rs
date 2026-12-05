//! Personnel section handlers — stubs (step 4 of 10).
//!
//! The routes and the `PersonPolicy` gate land in this step; the real
//! handlers come in steps 5–7 (list, create/edit, delete). Until then
//! each route answers with a placeholder so the route table and the
//! permission middleware are exercised end to end.

use laravel::prelude::*;

/// The personnel list (step 5 fills this in).
pub async fn index() -> &'static str {
    "لیست پرسنل"
}

/// The create-person form (step 6 fills this in).
pub async fn create() -> &'static str {
    "ایجاد شخص جدید"
}

/// Store a new person (step 6 fills this in).
pub async fn store() -> &'static str {
    "ایجاد شخص جدید"
}

/// The edit-person form (step 6 fills this in).
pub async fn edit(Params(id): Params<i64>) -> String {
    format!("ویرایش شخص {id}")
}

/// Update a person (step 6 fills this in).
pub async fn update(Params(id): Params<i64>) -> String {
    format!("ویرایش شخص {id}")
}

/// Delete a person (step 7 fills this in).
pub async fn destroy(Params(id): Params<i64>) -> String {
    format!("حذف شخص {id}")
}
