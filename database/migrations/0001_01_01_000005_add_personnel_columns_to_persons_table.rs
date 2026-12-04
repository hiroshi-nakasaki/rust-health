use laravel::db::AnyTransaction;

// Personnel section, step 1 of 10: extend `persons` with the HR fields
// h-dashboard keeps per person — phone (issue #738), birth/hire dates
// and status (issue #223) — plus the indexes HR queries use.
// Forward-only migration: the initial migration is left untouched.
// `u_id` is not added here; it depends on the units module and comes
// later. Model and factory updates are step 3 of the plan, not this
// migration. `status` has no DB CHECK, like h-dashboard — the values
// (active | inactive | retired) are validated at the app layer.
pub async fn migrate(tx: &mut AnyTransaction<'_>) -> laravel::Result<()> {
    tx.schema()
        .alter("persons", |table| {
            table.string("phone").length(20).nullable();
            table.date("birth_date").nullable();
            table.date("hire_date").nullable();
            table.string("status").length(20).default("active");

            table.index(["status"]);
            table.index(["birth_date"]);
        })
        .await
}
