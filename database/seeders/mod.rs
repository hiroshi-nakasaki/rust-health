use laravel::db::seeder;
use laravel::model::create;

use crate::models::{Person, User};

#[seeder(default, without_events)]
pub async fn database() -> laravel::Result<()> {
    // A user cannot exist without its person row (`users.n_code` is a
    // foreign key to `persons.n_code`), so seed the person first.
    let person = create!(Person::factory() {
        n_code: "0012345679",
        f_name: "کاربر",
        l_name: "تستی",
    })
    .await?;

    create!(User::factory() {
        n_code: person.n_code,
        password: "password",
    })
    .await?;

    Ok(())
}
