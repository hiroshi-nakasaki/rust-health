use laravel::db::AnyTransaction;

// User/role management, task 3 of 12: `users.must_change_password`.
//
// An admin sets the initial password by hand and hands it over out
// of band (like h-dashboard), and an admin password reset does the
// same; neither password may become the permanent one. The service
// layer (`crate::support::user_role_management`) sets this flag on
// account creation and on admin reset. Enforcement — web redirect
// to the change-password page and the API's 403
// `PASSWORD_CHANGE_REQUIRED` outside me/change-password/logout —
// is task 9 of 12; this migration and the model field change no
// login behavior yet. Existing rows default to `false`: their
// passwords were chosen by their owners, not handed over.
// Forward-only, like every migration here.
pub async fn migrate(tx: &mut AnyTransaction<'_>) -> laravel::Result<()> {
    tx.schema()
        .alter("users", |table| {
            table.boolean("must_change_password").default(false);
        })
        .await
}
