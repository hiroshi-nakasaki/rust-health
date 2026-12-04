use laravel::db::AnyTransaction;

// Spatie roles/permissions tables (spatie/laravel-permission-rust).
//
// `spatie_permission::migrate` creates the PHP-compatible schema
// (`roles`, `permissions`, `role_has_permissions`, `model_has_roles`,
// `model_has_permissions`) with timestamps; teams stay disabled, like
// h-dashboard (`config/permission.php`: `'teams' => false`).
//
// PHP's tables also carry a nullable `label` column that the Rust models
// do not map, so it is added here for a shared database: PHP seeders
// write it, and a Rust-only database simply leaves it NULL.
pub async fn migrate(tx: &mut AnyTransaction<'_>) -> laravel::Result<()> {
    spatie_permission::migrate(tx).await?;

    tx.schema()
        .alter("permissions", |table| {
            table.string("label").nullable();
        })
        .await?;

    tx.schema()
        .alter("roles", |table| {
            table.string("label").nullable();
        })
        .await
}
