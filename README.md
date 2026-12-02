# rust-health

[فارسی](#فارسی) | [English](#english)

## فارسی

**rust-health** نسخه‌ی Rust داشبورد سلامت است؛ بر اساس
[h-dashboard](https://github.com/hiroshi-nakasaki/h-dashboard) (فورک
[asgarimehdi/h-dashboard](https://github.com/asgarimehdi/h-dashboard)) و با
[Laravel Rust](https://laravel.com/rust) ساخته می‌شود.

**محدوده‌ی فاز اول: فقط احراز هویت با کد ملی (کد ملی).**
ورود با `n_code` ده‌رقمی + رمز عبور انجام می‌شود؛ ثبت‌نام عمومی ندارد.
نقش‌ها و مجوزها، واحدها، API موبایل و بقیه‌ی ماژول‌ها خارج از این فاز هستند
و بعداً اضافه می‌شوند (طبق
[RFC مهاجرت تدریجی، Discussion #2069](https://github.com/asgarimehdi/h-dashboard/discussions/2069)).

### وضعیت

- [x] ارزیابی Laravel Rust — مناسب است (`laravel-rust 0.1.4` بتا)
- [ ] اسکلت پروژه و ساخت ریپو
- [ ] مدل داده با کد ملی
- [ ] لاگین با کد ملی + رمز عبور
- [ ] Rate limiting و امنیت لاگین
- [ ] سشن، لاگ‌اوت و تغییر رمز عبور
- [ ] سازگاری هش رمز با کاربران فعلی h-dashboard
- [ ] صفحه‌ی لاگین فارسی RTL
- [ ] تست‌ها + مستندسازی

### پیش‌نیازها

- Rust 1.99 یا بالاتر (تست‌شده با 1.100.1)
- [Laravel CLI](https://laravel.com/rust) نسخه‌ی 0.3.1
- PostgreSQL 16 (در ادامه با PostGIS)
- Node.js 24 برای فرانت (Vite)

### اجرای سریع (توسعه)

```shell
cp .env.example .env
laravel migrate
laravel dev   # اپ + queue worker + Vite روی http://127.0.0.1:8000
```

### نصب (Docker)

راهنمای نصب کامل با PostGIS + Docker + Nginx روی Docker در دست تهیه است و به
همین README اضافه می‌شود.

---

## English

**rust-health** is the Rust version of the health dashboard, based on
[h-dashboard](https://github.com/hiroshi-nakasaki/h-dashboard) (fork of
[asgarimehdi/h-dashboard](https://github.com/asgarimehdi/h-dashboard)),
built with [Laravel Rust](https://laravel.com/rust).

**Phase 1 scope: authentication with national code (کد ملی) only.**
Login uses a 10-digit `n_code` + password; there is no public registration.
Roles and permissions, units, the mobile API and all other modules are out of
scope for this phase and come later (see the
[gradual migration RFC, Discussion #2069](https://github.com/asgarimehdi/h-dashboard/discussions/2069)).

### Status

- [x] Laravel Rust evaluation — suitable (`laravel-rust 0.1.4` beta)
- [ ] Project skeleton and repository setup
- [ ] Data model with national code
- [ ] Login with national code + password
- [ ] Login rate limiting and security
- [ ] Session, logout and password change
- [ ] Password-hash compatibility with existing h-dashboard users
- [ ] Persian RTL login page
- [ ] Tests + documentation

### Requirements

- Rust 1.99 or newer (tested with 1.100.1)
- [Laravel CLI](https://laravel.com/rust) 0.3.1
- PostgreSQL 16 (PostGIS to follow)
- Node.js 24 for the frontend (Vite)

### Quick start (development)

```shell
cp .env.example .env
laravel migrate
laravel dev   # app + queue worker + Vite on http://127.0.0.1:8000
```

### Installation (Docker)

A full install guide with PostGIS + Docker + Nginx on Docker is being prepared
and will be added to this README.
