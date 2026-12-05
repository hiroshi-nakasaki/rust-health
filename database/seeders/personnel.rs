//! Personnel reference data, mapped 1:1 from h-dashboard's PHP seeders
//! (`TahsilSeeder`, `EstekhdamSeeder`, `SematSeeder`, `RadifSeeder`,
//! fork `hiroshi-nakasaki/h-dashboard`, branch `beta`).
//!
//! Re-running is safe: each name is found by `first_or_create`, never
//! duplicated. The values are a fixed vocabulary — a new education
//! level or employment type is added here (and in PHP), not invented
//! per person.

use laravel::db::seeder;
use laravel::model::create;

use crate::models::{Estekhdam, Radif, Semat, Tahsil};

/// Education levels (تحصیلات), in h-dashboard's seeder order.
pub const TAHSILS: [&str; 6] = ["بیسواد", "دیپلم", "فوق دیپلم", "لیسانس", "فوق لیسانس", "دکتری"];

/// Employment types (استخدام), in h-dashboard's seeder order.
pub const ESTEKHDAMS: [&str; 5] = ["رسمی", "پیمانی", "قراردادی تبصره 3", "قراردادی تبصره 4", "شرکتی"];

/// Positions (سمت), in h-dashboard's seeder order.
pub const SEMATS: [&str; 2] = ["کارشناس آی تی", "آبدارچی"];

/// Organizational rows (ردیف سازمانی), in h-dashboard's seeder order.
pub const RADIFS: [&str; 2] = ["فناوری", "خدمات"];

#[seeder]
pub async fn personnel() -> laravel::Result<()> {
    for name in TAHSILS {
        Tahsil::first_or_create(Tahsil::name.eq(name), create!(Tahsil { name: name.to_string() })).await?;
    }

    for name in ESTEKHDAMS {
        Estekhdam::first_or_create(Estekhdam::name.eq(name), create!(Estekhdam { name: name.to_string() })).await?;
    }

    for name in SEMATS {
        Semat::first_or_create(Semat::name.eq(name), create!(Semat { name: name.to_string() })).await?;
    }

    for name in RADIFS {
        Radif::first_or_create(Radif::name.eq(name), create!(Radif { name: name.to_string() })).await?;
    }

    Ok(())
}
