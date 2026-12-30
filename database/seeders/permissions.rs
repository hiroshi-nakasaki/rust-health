//! Roles and permissions, mapped 1:1 from h-dashboard's PHP seeders
//! (`database/seeders/PermissionSeeder.php` + `RoleSeeder.php`, guard
//! `web`, teams off), plus the Records + Audit vocabulary.
//!
//! The first 18 permissions and the 4 roles are the whole
//! authorization vocabulary the PHP app uses today; a new module adds
//! its permissions here (and in PHP) instead of inventing ad-hoc role
//! checks. Records + Audit task 1 of 12 adds three rust-health
//! permissions the PHP seeders do not have yet — `view_audit`,
//! `manage_records` and `transfer_record_ownership` (records v1.1 /
//! audit v1.3 contracts) — seeded to `admin` only, fail-closed, so no
//! other role gains audit or record access until an admin grants it.
//! That is a deliberate, recorded deviation from the 18-permission
//! h-dashboard parity.
//! Re-running is safe: existing rows are found, not duplicated, and each
//! role's permission set is synced to exactly the list below — like PHP's
//! `syncPermissions`. The seeded test user gets no role (fail-closed);
//! PHP's `RoleSeeder` gives `admin` to its demo users, which has no
//! equivalent here yet.

use laravel::db::{col, seeder, values};
use spatie_permission::PermissionRegistrar;

use crate::support::authorization::GUARD;

/// (name, Persian label) for every permission h-dashboard defines.
pub const PERMISSIONS: [(&str, &str); 21] = [
    ("kargozini", "کارگزینی"),
    ("map", "نقشه"),
    ("organization", "ساختار سازمانی"),
    ("op-cache", "دسترسی به کش سرور"),
    ("bw", "آنالیز شبکه"),
    ("view_all_tickets", "مشاهده مانیتورینگ کل تیکت‌ها"),
    ("create_ticket", "ثبت تیکت جدید"),
    ("manage_unit_tickets", "مدیریت و ارجاع تیکت‌های واحد"),
    ("view_assigned_tickets", "مشاهده تیکت‌های ارجاع شده به خود"),
    ("calendar", "تقویم کارها"),
    ("manage_users", "مدیریت کاربران"),
    ("manage_roles", "مدیریت نقش‌ها و دسترسی‌ها"),
    ("manage_hardware", "شناسنامه سخت افزار"),
    ("manage_zabbix", "مدیریت دستگاه‌های زبیکس"),
    ("view_hr_dashboard", "مشاهده داشبورد منابع انسانی"),
    ("manage_personnel", "مدیریت پرسنل"),
    ("manage_org_chart", "مدیریت چارت سازمانی"),
    ("manage_diseases", "مدیریت بیماری‌ها و فیلدها"),
    // Records + Audit (task 1 of 12): not in the PHP seeders yet;
    // admin only in the role mapping below.
    ("view_audit", "مشاهده ممیزی"),
    ("manage_records", "مدیریت رکوردها"),
    ("transfer_record_ownership", "انتقال مالکیت رکورد"),
];

/// (role, Persian label, permission names) — the exact PHP mapping.
pub const ROLES: [(&str, &str, &[&str]); 4] = [
    (
        "admin",
        "مدیر کل",
        &[
            "kargozini",
            "map",
            "organization",
            "op-cache",
            "bw",
            "view_all_tickets",
            "create_ticket",
            "manage_unit_tickets",
            "view_assigned_tickets",
            "calendar",
            "manage_users",
            "manage_roles",
            "manage_hardware",
            "manage_zabbix",
            "view_hr_dashboard",
            "manage_personnel",
            "manage_org_chart",
            "manage_diseases",
            "view_audit",
            "manage_records",
            "transfer_record_ownership",
        ],
    ),
    (
        "unit_manager",
        "مدیر واحد",
        &[
            "create_ticket",
            "manage_unit_tickets",
            "view_assigned_tickets",
            "organization",
            "manage_personnel",
        ],
    ),
    ("expert", "کارشناس واحد", &["create_ticket", "view_assigned_tickets"]),
    ("user", "کاربر", &["create_ticket"]),
];

#[seeder]
pub async fn permissions() -> laravel::Result<()> {
    let registrar = laravel::resolve::<PermissionRegistrar>().await?;

    // Permissions first: roles sync against them below.
    for (name, label) in PERMISSIONS {
        let permission = registrar.find_or_create_permission(name, GUARD).await?;
        // `label` is PHP display metadata — the Rust model does not map
        // it, so it is written with the table builder.
        laravel::db::table("permissions")
            .filter(col("id").eq(permission.id))
            .update(values! { label: label })
            .await?;
    }

    for (name, label, permission_names) in ROLES {
        let role = registrar.find_or_create_role(name, GUARD, None).await?;
        laravel::db::table("roles")
            .filter(col("id").eq(role.id))
            .update(values! { label: label })
            .await?;

        registrar
            .role(&role)
            .await?
            .sync_permissions(permission_names.iter().copied())
            .await?;
    }

    Ok(())
}
