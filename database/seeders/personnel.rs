//! Personnel reference data, mapped 1:1 from h-dashboard's PHP seeders
//! (`TahsilSeeder`, `EstekhdamSeeder`, `SematSeeder`, `RadifSeeder`,
//! fork `hiroshi-nakasaki/h-dashboard`, branch `beta`).
//!
//! Re-running is safe: each name is found by `first_or_create`, never
//! duplicated. The values are a fixed vocabulary — a new education
//! level or employment type is added here (and in PHP), not invented
//! per person.
//!
//! Step 9 of 10 adds `sample_persons`: six sample people with valid
//! national codes and a spread of the reference values, phones, dates
//! and statuses, for a demo/dev database. It is a separate seeder —
//! `laravel db:seed --seeder=sample_persons` — not part of the default
//! `database` seeder, which stays the single login test user.

use laravel::db::seeder;
use laravel::model::create;
use laravel::time::civil::Date;

use crate::models::{Estekhdam, Person, Radif, Semat, Tahsil};
use crate::support::national_code;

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

/// One sample person: the fixed values `sample_persons` seeds.
///
/// `code_prefix` is the nine digits the national code is built from —
/// the check digit is computed by `national_code::with_check_digit`,
/// so every seeded code is valid by construction. The names are
/// distinct on purpose, so the list search can find each person alone.
pub struct SamplePerson {
    pub code_prefix: u32,
    pub f_name: &'static str,
    pub l_name: &'static str,
    pub tahsil: &'static str,
    pub estekhdam: &'static str,
    pub semat: &'static str,
    pub radif: &'static str,
    pub phone: Option<&'static str>,
    pub birth_date: &'static str,
    pub hire_date: &'static str,
    pub status: &'static str,
}

/// Six sample people: a spread of the reference values, phones, birth
/// and hire dates, and all three statuses (`active | inactive |
/// retired`). The national codes are fixed, so the same people come
/// back on every run — the seeder finds them by `n_code` and never
/// duplicates them.
pub const SAMPLE_PERSONS: [SamplePerson; 6] = [
    SamplePerson {
        code_prefix: 123_456_789,
        f_name: "سارا",
        l_name: "احمدی",
        tahsil: "لیسانس",
        estekhdam: "رسمی",
        semat: "کارشناس آی تی",
        radif: "فناوری",
        phone: Some("09123456789"),
        birth_date: "1990-05-17",
        hire_date: "2020-01-15",
        status: "active",
    },
    SamplePerson {
        code_prefix: 234_567_890,
        f_name: "علی",
        l_name: "محمدی",
        tahsil: "فوق لیسانس",
        estekhdam: "پیمانی",
        semat: "کارشناس آی تی",
        radif: "فناوری",
        phone: Some("09129876543"),
        birth_date: "1985-03-02",
        hire_date: "2015-06-01",
        status: "active",
    },
    SamplePerson {
        code_prefix: 345_678_901,
        f_name: "مریم",
        l_name: "رضایی",
        tahsil: "دکتری",
        estekhdam: "رسمی",
        semat: "کارشناس آی تی",
        radif: "خدمات",
        phone: Some("09135551234"),
        birth_date: "1978-11-25",
        hire_date: "2010-09-01",
        status: "active",
    },
    SamplePerson {
        code_prefix: 456_789_012,
        f_name: "رضا",
        l_name: "کریمی",
        tahsil: "دیپلم",
        estekhdam: "قراردادی تبصره 3",
        semat: "آبدارچی",
        radif: "خدمات",
        phone: Some("09141112233"),
        birth_date: "1995-07-08",
        hire_date: "2022-04-10",
        status: "inactive",
    },
    SamplePerson {
        code_prefix: 567_890_123,
        f_name: "فاطمه",
        l_name: "حسینی",
        tahsil: "فوق دیپلم",
        estekhdam: "قراردادی تبصره 4",
        semat: "کارشناس آی تی",
        radif: "فناوری",
        phone: None,
        birth_date: "1962-01-30",
        hire_date: "1990-02-01",
        status: "retired",
    },
    SamplePerson {
        code_prefix: 678_901_234,
        f_name: "محمد",
        l_name: "موسوی",
        tahsil: "لیسانس",
        estekhdam: "شرکتی",
        semat: "آبدارچی",
        radif: "خدمات",
        phone: Some("09156667788"),
        birth_date: "2000-09-12",
        hire_date: "2024-03-05",
        status: "active",
    },
];

/// Seed the six sample people (`SAMPLE_PERSONS`).
///
/// Sample/demo data, so the production guard runs first — before
/// even the reference rows — and a production run is refused with
/// an explicit error and creates nothing (upstream sync task 6
/// of 6, h-dashboard #2353; see `super::ensure_sample_seeding_allowed`).
/// Outside production: reference rows first — a sample person
/// points at them by name — then one `first_or_create` per
/// `n_code`, so re-running the seeder leaves the same six rows.
/// Run with `laravel db:seed --seeder=sample_persons`.
#[seeder]
pub async fn sample_persons() -> laravel::Result<()> {
    super::ensure_sample_seeding_allowed("sample_persons")?;

    personnel().await?;

    for sample in SAMPLE_PERSONS {
        let n_code = national_code::with_check_digit(sample.code_prefix);
        let tahsil = Tahsil::query()
            .filter(Tahsil::name.eq(sample.tahsil))
            .first()
            .await?
            .expect("personnel() seeds the reference rows");
        let estekhdam = Estekhdam::query()
            .filter(Estekhdam::name.eq(sample.estekhdam))
            .first()
            .await?
            .expect("personnel() seeds the reference rows");
        let semat = Semat::query()
            .filter(Semat::name.eq(sample.semat))
            .first()
            .await?
            .expect("personnel() seeds the reference rows");
        let radif = Radif::query()
            .filter(Radif::name.eq(sample.radif))
            .first()
            .await?
            .expect("personnel() seeds the reference rows");

        Person::first_or_create(
            Person::n_code.eq(n_code.clone()),
            create!(Person {
                n_code,
                f_name: sample.f_name.to_string(),
                l_name: sample.l_name.to_string(),
                t_id: Some(tahsil.id),
                e_id: Some(estekhdam.id),
                s_id: Some(semat.id),
                r_id: Some(radif.id),
                phone: sample.phone.map(str::to_string),
                birth_date: sample
                    .birth_date
                    .parse::<Date>()
                    .expect("sample birth dates are valid ISO dates"),
                hire_date: sample
                    .hire_date
                    .parse::<Date>()
                    .expect("sample hire dates are valid ISO dates"),
                status: sample.status.to_string(),
            }),
        )
        .await?;
    }

    Ok(())
}
