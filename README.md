# rust-health

[فارسی](#فارسی) | [English](#english)

## فارسی

**rust-health** نسخه‌ی Rust داشبورد سلامت است؛ بر اساس
[h-dashboard](https://github.com/hiroshi-nakasaki/h-dashboard) (فورک
[asgarimehdi/h-dashboard](https://github.com/asgarimehdi/h-dashboard)) و با
[Laravel Rust](https://laravel.com/rust) ساخته می‌شود.

**محدوده‌ی فاز اول: فقط احراز هویت با کد ملی (کد ملی).**
ورود با `n_code` ده‌رقمی + رمز عبور انجام می‌شود؛ ثبت‌نام عمومی ندارد.
واحدها، API موبایل و بقیه‌ی ماژول‌ها خارج از این فاز هستند
و بعداً اضافه می‌شوند (طبق
[RFC مهاجرت تدریجی، Discussion #2069](https://github.com/asgarimehdi/h-dashboard/discussions/2069)).

**فاز بعد — نقش‌ها و مجوزها — هم انجام شد** (بخش «نقش‌ها و مجوزها» پایین).

### وضعیت

- [x] ارزیابی Laravel Rust — مناسب است (`laravel-rust 0.1.4` بتا)
- [x] اسکلت پروژه و ساخت ریپو
- [x] مدل داده با کد ملی
- [x] لاگین با کد ملی + رمز عبور
- [x] Rate limiting و امنیت لاگین
- [x] سشن، لاگ‌اوت و تغییر رمز عبور
- [x] سازگاری هش رمز با کاربران فعلی h-dashboard
- [x] صفحه‌ی لاگین فارسی RTL
- [x] تست‌ها + مستندسازی
- [x] نقش‌ها و مجوزها با spatie/laravel-permission-rust (فاز بعد از احراز هویت)
- [x] بخش پرسنلی (۱۰ تسک) — مایگریشن persons (‏phone، ‏birth_date، ‏hire_date، ‏status + ایندکس‌ها)، جداول مرجع tahsils/estekhdams/semats/radifs با سیدرها، مدل Person با رابطه‌ها، PersonPolicy و روت‌های /kargozini/persons، لیست با جستجو/فیلتر/مرتب‌سازی/صفحه‌بندی، فرم ایجاد/ویرایش با اعتبارسنجی، حذف سخت با گیت manage_personnel، نمایش لینک حساب کاربری، سیدر نمونه + تست‌های feature
- [x] فاز API-first، تسک ۱ از ۱۲ — اسکلت routeهای `/api/v1` (فقط `GET /api/v1/health` عمومی؛ هنوز endpoint واقعی نیست) و پاکت خطای ADR-2: همه‌ی خطاهای v1 دقیقاً `{message, code, errors?}` هستند (`errors` فقط در 422)، با فهرست بسته‌ی codeها (`AUTH_INVALID_CREDENTIALS`، `AUTH_UNAUTHENTICATED`، `AUTH_FORBIDDEN`، `RESOURCE_NOT_FOUND`، `VALIDATION_FAILED`، `RATE_LIMITED` با `Retry-After`، `TOKEN_REFRESH_TOO_EARLY`، `CONFLICT`، `PRECONDITION_FAILED`، `SERVER_ERROR` بدون جزئیات داخلی)؛ خطای وب/Inertia و `/api/version` دست‌نخورده‌اند. نوع خطا و renderer در `src/support/api_error.rs`، تست‌ها در `tests/api.rs`
- [x] فاز API-first، تسک ۲ از ۱۲ — جدول و مدل `api_tokens` (مایگریشن `000010`): فقط هش SHA-256 توکن ذخیره می‌شود (`token_hash` یکتا، هیچ ستون plaintext نیست)، `abilities` از نوع jsonb، `family_id` از نوع uuid برای چرخش refresh، `expires_at` الزامی و `last_used_at`/`rotated_at`/`revoked_at` تهی‌پذیر، حذف کاربر توکن‌هایش را cascade حذف می‌کند. مدل `ApiToken` + factory در `src/models/api_token.rs`. تست‌ها در `tests/api_tokens.rs`
- [x] فاز API-first، تسک ۳ از ۱۲ — سرویس توکن + guard ‏(`src/support/api_tokens.rs`): صدور توکن opaque ‏۶۴کاراکتری از CSPRNG سیستم‌عامل (≈۳۸۱ بیت)، plaintext فقط یک بار برگردانده می‌شود و هرگز ذخیره/لاگ نمی‌شود، در دیتابیس فقط SHA-256 آن است؛ انقضای پیش‌فرض ۲۴ ساعت و `family_id` تازه برای هر صدور. resolve با چک صریح انقضا، ابطال (`revoked_at`) و کاربر soft-deleteشده؛ همه‌ی شکست‌ها (بدون هدر، بدشکل، ناموجود، منقضی، باطل‌شده، کاربر حذف‌شده) یک 401 یکسان با code ‏`AUTH_UNAUTHENTICATED` می‌دهند و از هم قابل تشخیص نیستند؛ `last_used_at` هنگام resolve موفق به‌روز می‌شود. guard از نوع `RequestGuard` با `Authenticate::via` روی گروه `/api/v1` سوار است و توکن جاری (id + abilities) از راه context مخفی درخواست به handler/middleware بعدی می‌رسد (`api_tokens::current()`) — با مسیر آزمایشی `GET /api/v1/_probe/authenticated` و توکن واقعی تست شده؛ هنوز endpoint واقعی نیست (login/me تسک ۵). تست‌ها در `tests/api_token_guard.rs`
- [x] فاز API-first، تسک ۴ از ۱۲ — middleware گیت ability + permission: تابع واحد `api_token_abilities(user)` در `src/support/api_tokens.rs` تنها منبع نگاشت است و فقط abilityهای خواندنی v1 را صادر می‌کند (`organization` ← `units:read`؛ `kargozini` یا `manage_personnel` ← `persons:read`؛ هیچ ability نوشتنی و هیچ `notifications:*`)، خروجی قطعی و بدون تکراری. middleware ‏`require_api_access(ability, permissions)` در `src/http/middleware/api_access.rs` هر دو را با هم می‌خواهد — ability توکن جاری و یکی از permissionهای اسپاتی کاربر (any-of) — چون ability فقط محدودکننده است و به‌تنهایی دسترسی نمی‌سازد؛ نبود هرکدام (از جمله نبود توکن جاری در `acting_as`) ‏403 با پاکت ADR-2 و code ‏`AUTH_FORBIDDEN` است و wildcard ‏(`*`) پشتیبانی نمی‌شود. مسیرهای self-scoped ‏(me/logout/refresh) از این گیت مستثنا هستند. اثبات سرتاسری با دو مسیر آزمایشی testing-only ‏`GET /api/v1/_probe/gated/{units,persons}-read` و توکن واقعی؛ هنوز endpoint تولیدی جدیدی نیست (login/me تسک ۵، units تسک ۸). تست‌ها در `tests/api_ability_gate.rs`
- [x] فاز API-first، تسک ۵ از ۱۲ — اولین endpointهای واقعی v1 در `src/http/handlers/api.rs`: ‏`POST /api/v1/login` عمومی (کد ملی + رمز، ارقام فارسی/عربی نرمال می‌شوند؛ throttle ‏۵ تلاش ناموفق در دقیقه هم per-IP هم per-account با کلیدهای جدا از ورود وب و 429 با `Retry-After`؛ رمز اشتباه، کاربر ناموجود — با dummy hash برای زمان ثابت — و کاربر soft-deleteشده هر سه یک 401 یکسان با `AUTH_INVALID_CREDENTIALS`؛ پاسخ موفق `{token, token_type: Bearer, expires_at, expires_in, abilities}` با abilities دقیقاً پروجکشن permissionهای فعلی و فقط read، نام توکن از `device_name` اختیاری با سقف ۱۰۰ نویسه و پیش‌فرض `api`، سقف ۱۰ توکن زنده برای هر کاربر با prune قدیمی‌ترین در همان تراکنش صدور)، ‏`POST /api/v1/logout` self-scoped (فقط توکن جاری با `revoked_at` باطل می‌شود، پاسخ `200 {message}`) و `GET /api/v1/me` self-scoped (دقیقاً `{id, name, n_code ماسک‌شده ۳ رقم اول + ۲ رقم آخر، abilities همان توکن جاری، units همه عضویت‌های user_units با role/is_primary}`؛ بدون نقش/permission خام و بدون کد ملی کامل). probeهای خطا و authenticated تسک‌های ۱ و ۳ حذف شدند و تست‌های شکل خطا به endpointهای واقعی منتقل شدند؛ probeهای gated تا تسک‌های ۸ و ۱۱ می‌مانند و بیرون از testing ‏404 هستند. تست‌ها در `tests/api_auth.rs`
- [x] فاز API-first، تسک ۶ از ۱۲ — refresh و تشخیص reuse: ‏`POST /api/v1/token/refresh` self-scoped و بدون گیت ability، فقط در ۶۰ دقیقه آخر عمر توکن (زودتر: 400 با code ‏`TOKEN_REFRESH_TOO_EARLY` و توکن فعلی معتبر می‌ماند؛ منقضی/نامعتبر/بدون توکن: همان 401 عمومی `AUTH_UNAUTHENTICATED`). چرخش در یک تراکنش با قفل ردیف توکن جاری: توکن جدید با همان `family_id` و همان `name`، abilities بازسازی‌شده از permissionهای فعلی (نه کپی از ردیف قدیمی، فقط readهای v1)، انقضای ۲۴ ساعت، پاسخ دقیقاً هم‌شکل login؛ ردیف قدیمی `rotated_at`+`revoked_at` می‌گیرد و حذف نمی‌شود. شمار توکن‌های زنده ثابت می‌ماند و سقف ۱۰ نقض نمی‌شود و توکن دیگری prune نمی‌شود. ارائه دوباره توکن rotateشده به هر مسیر `/api/v1/*` ‏(تشخیص در guard/resolve، مثل h-dashboard ‏#2176) reuse است: همه توکن‌های فعال همان family باطل می‌شوند، پاسخ همان 401 عمومی بدون هیچ نشانه، و لاگ ساخت‌یافته فقط با token_id/user_id/family_id/timestamp؛ familyهای دیگر سالم می‌مانند، توکن logoutشده (فقط `revoked_at`) و توکن rotateشده‌ی منقضی‌شده reuse نیستند. دو refresh هم‌زمان: یکی موفق، بازنده 401 تمیز و توکن برنده معتبر می‌ماند (بازنده بعد از گرفتن قفل ردیف را rotateشده می‌بیند، نه در guard؛ بدون grace window و بدون Idempotency-Key). کاربر soft-deleteشده و `acting_as` بدون توکن جاری fail-closed ‏401 می‌گیرند. تست‌ها در `tests/api_auth.rs`
- [x] فاز API-first، تسک ۷ از ۱۲ — ابطال‌های چرخه عمر توکن + rate limit عمومی v1: تغییر موفق رمز از مسیر وب همه توکن‌های API کاربر را سخت حذف می‌کند (مثل `tokens()->delete()` در h-dashboard، نه `revoked_at`) — بلافاصله بعد از `update_password`، چون آن عملیات فریم‌ورکی هوک تراکنش ندارد؛ تغییر ناموفق (رمز فعلی اشتباه یا خطای validation) هیچ توکنی را باطل نمی‌کند، سشن وب دست‌نخورده می‌ماند و توکن کاربر دیگر سالم است. تابع عمومی `revoke_all_for_access_change(user)` در `src/support/api_tokens.rs` همان حذف سخت است، تعداد حذف‌شده را برمی‌گرداند و idempotent است؛ الان UI مدیریت کاربر/نقش نیست و تابع آماده و تست‌شده است تا تغییر مؤثر نقش/permission و حذف یا rename permission در آینده آن را صدا بزنند (ویرایش خنثی مثل rename نقش یا تغییر فقط واحد نباید). rate limit عمومی: ۶۰ درخواست در دقیقه per-user روی مسیرهای احرازشده `/api/v1/*` با middleware `require_api_rate_limit` در `src/http/middleware/api_rate_limit.rs`، ترتیب auth ← rate limit ← گیت ability (درخواست 403شده هم شمرده می‌شود، بدون توکن همچنان 401 عمومی نه 429)، کلید user id است و چند دستگاه/توکن سقف مشترک دارند؛ login (throttle خودش) و `GET /api/v1/health` معاف‌اند. درخواست ۶۱ام 429 با پاکت ADR-2 و code `RATE_LIMITED` و هدرهای `Retry-After` و `X-RateLimit-*` می‌گیرد و پاسخ‌های مجاز هم `X-RateLimit-Limit/Remaining` دارند (token bucket فریم‌ورک: burst تا ۶۰، بعد بازگشت تدریجی ظرفیت). تست‌ها در `tests/api_lifecycle.rs`
- [x] فاز API-first، تسک ۸ از ۱۲ — units خواندنی (پایان walking skeleton سمت سرور): ‏`GET /api/v1/units` و `GET /api/v1/units/{id}` در `src/http/handlers/api.rs`، پشت guard توکن، rate limit عمومی و گیت `units:read` + ‏`organization` (هر دو لازم؛ ability به‌تنهایی دسترسی نمی‌سازد؛ نبود هرکدام 403 با `AUTH_FORBIDDEN`، بدون توکن 401 عمومی، `acting_as` بدون توکن جاری fail-closed). scope سازمانی fail-closed با `accessible_unit_ids` موجود (عضویت‌های `user_units` + نوادگان فعال، بدون میانبر admin): لیست فقط داخل scope و scope خالی = لیست خالی؛ واحد خارج از scope، id ناموجود و id غیرعددی هر سه دقیقاً یک 404 با `RESOURCE_NOT_FOUND` (بدون نشت وجود، بدون کد جدا). صفحه‌بندی یک‌شکل `{data, meta:{current_page, per_page, total, last_page}, links:{first, last, prev, next}}` با `per_page` پیش‌فرض ۲۰ و سقف ۱۰۰؛ `page`/`per_page` نامعتبر 422 با `errors.<field>`، نه clamp خاموش؛ ترتیب پیش‌فرض `id` صعودی. جستجو در `name` (هر کلمه باید match شود)، فیلترهای `unit_type_id`/`region_id`/`parent_id`/`is_active` و sort فقط از allowlist ‏(`id`, `name`, `unit_type_name`, `region_name`, `parent_name`) با `direction` ‏`asc`/`desc` — هم‌الگو با لیست وب؛ sort/جهت/فیلتر نامعتبر 422 و فیلترها هرگز scope را گسترش نمی‌دهند. پاسخ DTO صریح با دقیقاً ۱۵ کلید `{id, name, description, unit_type_id, unit_type_name, region_id, region_name, parent_id, parent_name, lat, lng, is_active, can_receive_tickets, created_at, updated_at}` (نام‌های رابطه‌ای nullable، زمان‌ها ISO-8601 UTC) و show همان DTO در `{data:{...}}`. probe گیت‌دار units تسک ۴ حذف و تست‌هایش به مسیر واقعی منتقل شدند؛ probe persons تا تسک ۱۱ می‌ماند. نوشتن units، قرارداد OpenAPI (تسک ۹) و persons (تسک ۱۱) خارج از این تسک‌اند. تست‌ها در `tests/api_units.rs`
- [x] فاز API-first، تسک ۹ از ۱۲ — قرارداد OpenAPI در `contracts/openapi.yaml` (OpenAPI 3.1، `info.version` هم‌گام با v1): همه مسیرهای تولیدی v1 ‏(`GET /health` و `POST /login` عمومی، `POST /logout` و `POST /token/refresh` و `GET /me` با `x-access: self`، `GET /units` و `GET /units/{id}` با `x-required-abilities: [units:read]` و `x-required-permissions: [organization]`) با schemaهای دقیق از روی پیاده‌سازی تسک‌های ۵ تا ۸، پاکت خطای ADR-2 به‌صورت schema مشترک با enum بسته ۱۰ کد، `Retry-After` روی هر 429، security از نوع http bearer فقط روی مسیرهای احرازشده، و رزرو مستند ولی پیاده‌نشده `Idempotency-Key`/`If-Match` و کدهای 409/412 تا اولین endpoint نوشتنی. هیچ exampleای در spec نیست تا داده واقعی/PII نشت نکند؛ `/api/version` بیرون از v1 و بیرون از قرارداد است. تست قرارداد در `tests/api_contract.rs` spec را parse می‌کند و با جدول route واقعی فریم‌ورک مقایسه می‌کند (پوشش ۱۰۰٪ مسیرها+متدها؛ تنها استثنای نام‌برده probe آزمایشی persons است که بیرون از testing ‏404 است و در تسک ۱۱ حذف می‌شود)، صفر پارامتر `n_code` در مسیرها، صفر عملیات بدون متادیتای دسترسی، invariant ‏abilities↔permissions از روی جدول `ABILITY_PERMISSIONS` و یکی بودن enum کدها با فهرست بسته ADR-2 را pin می‌کند؛ حذف یک مسیر از spec تست را قرمز می‌کند (عملاً امتحان شد). هیچ endpoint جدیدی ساخته نشد و رفتار endpointها عوض نشد؛ کلاینت تولیدشده تسک ۱۰ و persons تسک ۱۱ است. parse با dev-dependency ‏`serde_yaml_ng` انجام می‌شود
- [x] فاز API-first، تسک ۱۰ از ۱۲ — کلاینت تولیدشده در CI (پایان walking skeleton): جاب `API client (Dart)` در `.github/workflows/ci.yml` روی هر push/PR از روی `contracts/openapi.yaml` با OpenAPI Generator نسخه پین‌شده 7.28.0 (jar از Maven Central با چک‌سام SHA-256، هرگز latest؛ Java 21 Temurin و Dart SDK ‏3.14.3 پین‌شده) کلاینت Dart (پکیج `rust_health_api`، جنراتور ساده `dart` بر پایه package:http) تولید می‌کند، spec را validate می‌کند و کلاینت را کامپایل-چک می‌کند (`dart analyze` با خطای fatal و سه هشدار upstream شناخته‌شده در `lib/api_client.dart` غیرfatal، به‌علاوه برنامه smoke کامپایل‌شده AOT که همه کلاس‌های API را می‌سازد)؛ شکستن spec یا کلاینت تولیدشده CI را قرمز می‌کند. کلاینت فقط artifact ‏CI است (`rust-health-api-dart-client`) و در ریپو commit نمی‌شود — منبع حقیقت همان قرارداد است و `build/` در gitignore است؛ تولید محلی با `bash scripts/generate-api-client.sh` (راهنما در `contracts/README.md`، از جمله تنظیم صریح `basePath` چون سرور قرارداد `/` است و پیش‌فرض جنراتور `http://localhost` می‌شود). هیچ endpoint جدیدی ساخته نشد و spec از نظر معنایی تغییر نکرد (فقط با فرمت‌تر ریپو `vp fmt` بازفرمت شد تا جاب Frontend که از تسک ۹ روی فرمت `contracts/openapi.yaml` قرمز بود سبز شود؛ برابری معنایی با parse هر دو نسخه تأیید شد)؛ persons خواندنی تسک ۱۱ است
- [x] فاز API-first، تسک ۱۱ از ۱۲ — persons خواندنی: ‏`GET /api/v1/persons` و ‏`GET /api/v1/persons/{id}` پشت guard توکن، rate limit عمومی و گیت ‏`persons:read` + ‏`kargozini`/`manage_personnel` (any-of؛ هر دو نیمه لازم و ability فقط محدودکننده است، نبود توکن جاری در ‏`acting_as` ‏403 ‏`AUTH_FORBIDDEN`)، با scope سازمانی fail-closed روی ‏`persons.u_id` (عضویت‌ها + فرزندان فعال، بدون میان‌بر ادمین؛ ‏`u_id` تهی دیده نمی‌شود و scope خالی لیست خالی است؛ show خارج از scope/بدون واحد/ناموجود/غیرعددی هر چهار دقیقاً همان 404 ‏`RESOURCE_NOT_FOUND`). لیست همان شکل pagination واحد v1 را دارد (‏`per_page` پیش‌فرض ۲۰، سقف ۱۰۰، مقدار نامعتبر 422 بدون clamp خاموش، ترتیب پیش‌فرض ‏`id` صعودی)؛ جستجو روی ‏`n_code`/`f_name`/`l_name` با نرمال‌سازی ارقام فارسی، فیلترهای ‏`t_id`/`e_id`/`s_id`/`r_id`/`u_id`/`status` همیشه با scope ‏AND می‌شوند (فیلتر ‏`u_id` خارج از scope نتیجه خالی می‌دهد، نه خطا و نه نشت) و مرتب‌سازی فقط از allowlist لیست وب بدون ‏`n_code` (مقدار ماسک‌شده مرتب‌سازی معنادار ندارد و مرتب‌سازی روی کد کامل نشت ترتیب می‌دهد)؛ sort/direction/filter نامعتبر 422 است. پاسخ DTO صریح با دقیقاً ۱۹ کلید است: ‏`n_code` ماسک‌شده (۳ اول + ۲ آخر، هرگز کامل)، نام‌های رابطه nullable، ‏`hire_date` تاریخ ساده، ‏`has_user_account` فقط برای حساب فعال (‏`deleted_at IS NULL` صریح) و بدون ‏`phone`/`birth_date` در v1 (کمینه‌سازی PII)؛ show در ‏`{data: {...}}`. هر دو عملیات به ‏`contracts/openapi.yaml` اضافه شدند (‏`x-required-abilities: [persons:read]` و ‏`x-required-permissions: [kargozini, manage_personnel]`، خطاهای قابل وقوع و ‏`Retry-After` روی 429) و تست قرارداد همچنان پوشش ۱۰۰٪ مسیرها را می‌شمارد؛ probe آزمایشی persons تسک ۴ حذف و با تست endpoint واقعی جایگزین شد (دیگر هیچ probeای نیست) و smoke کلاینت Dart در CI حالا ‏`PersonsApi` را هم می‌سازد. تست‌ها در ‏`tests/api_persons.rs` (همه با توکن واقعی ‏`.token(...)`)؛ مجموع ۲۳۲ تست سبز، ‏clippy و ‏fmt تمیز. سخت‌سازی/CORS/prune تسک ۱۲ است
- [x] فاز API-first، تسک ۱۲ از ۱۲ — سخت‌سازی و بستن فاز: CORS از `Any` به فهرست صریح محیط تبدیل شد (`CORS_ALLOWED_ORIGINS` با مقادیر جداشده با کاما در `src/config/cors.rs`؛ خالی/تنظیم‌نشده یعنی هیچ origin مرورگری مجاز نیست — fail-closed، چون کلاینت Flutter نیتیو CORS نمی‌خواهد و پنل وب هم‌origin است؛ `credentials=false` ماند و methods/headers به نیاز واقعی v1 محدود شدند: `GET`/`POST`/`OPTIONS` و `Authorization`/`Content-Type`/`Accept`؛ مسیر `api/*` حفظ شد و متغیر در `.env.example` مستند شد). prune روزانه توکن‌ها: `api_tokens::prune_expired` ردیف‌هایی را که بیش از ۲۴ ساعت از انقضایشان گذشته hard-delete می‌کند (معادل `sanctum:prune-expired` با grace ‏۲۴ ساعت؛ عملاً حذف حدود ۴۸ ساعت بعد از صدور)، ردیف‌های منقضی‌نشده — حتی revoked/rotated — دست نمی‌خورند تا تشخیص reuse تا پایان عمر+grace ممکن بماند، idempotent است و فقط شمارش حذف‌شده‌ها لاگ می‌شود؛ command ‏`api-tokens:prune-expired` روزانه (`0 0 * * *`) در scheduler ثبت شد. معیار خروج عددی بخش ۷ طرح تک‌تک با شاهد راستی‌آزمایی شد (بخش «API» پایین). تست‌ها در `tests/api_hardening.rs`؛ فاز ۴ کامل شد (۱۲/۱۲)
- [x] بخش ۵ بک‌لاگ — هدر `Clear-Site-Data` روی خروج وب: پاسخ `POST /logout` هدر `Clear-Site-Data: "cache"` می‌فرستد، دقیقاً مثل h-dashboard (#2074؛ فقط `"cache"`، نه `"cookies"`/`"storage"` — کوکی‌های سشن/remember را `auth.logout()` باطل می‌کند و داده‌ای در DOM storage نیست)؛ با middleware ‏`clear_site_data_on_logout` در `src/http/middleware/clear_site_data.rs` فقط روی همین route. پاسخ‌های عادی (صفحه ورود، صفحه احرازشده) و `POST /api/v1/logout` این هدر را ندارند (کلاینت native داده مرورگری برای پاک‌کردن ندارد) و redirect و رفتار سشن عوض نشده. تست‌ها در `tests/auth.rs` و `tests/api_auth.rs`؛ ۲۴۰ تست سبز، clippy و fmt تمیز
- [x] بخش تیکت‌ها، تسک ۱ از ۱۴ — Migration و مدل‌ها: migration ‏`000011` هر هفت جدول را می‌سازد (`tickets` با `ticket_code` یکتا `T-` + ۸ نویسه، CHECK اولویت فقط `low|normal|urgent` و وضعیت فقط `created|forwarded|accepted|completed|rejected` با پیش‌فرض `created`، `version` از ۱ برای If-Match آینده، بدون `task_id`/`schedule_id` تا بخش todos؛ `task_activities` بدون CHECK روی `action` چون واژگان h-dashboard باز است؛ `attachments`؛ `ticket_comments` درختی با soft delete ستونی و بدون `body_html`؛ `ticket_comment_reactions` با یکتایی سه‌تایی؛ `notification_outbox` فقط ثبت رویداد؛ `idempotency_keys` با یکتایی `(user_id, route, key)`) و ایندکس‌های `(unit_id, status)`، `(current_assignee_id, status)` و `(ticket_id, parent_id, created_at)`. مدل‌ها و روابط (از جمله روابط معکوس روی `User`/`Unit`)، ثابت‌های وضعیت/اولویت و predicate مشترک باز/بسته (archived هم بسته است)، تولید کد با retry محدود، factory هر هفت مدل و seeder نمونه جدا و idempotent ‏`sample_tickets` (پنج تیکت با هر پنج وضعیت). هیچ endpoint/route/policy/ability یا تغییر OpenAPI در این تسک نیست (تسک ۲/۱۴). تست‌ها در `tests/tickets.rs`؛ ۲۵۱ تست سبز، clippy و fmt تمیز
- [x] بخش تیکت‌ها، تسک ۲ از ۱۴ — لایه دسترسی و آماده‌سازی ساخت: دو ability به نگاشت واحد `ABILITY_PERMISSIONS` اضافه شد (`tickets:read` از هر چهار مجوز تیکت — از جمله فقط `create_ticket`، انحراف عمدی از h-dashboard تا نقش `user` تیکت خودش را ببیند — و `tickets:write` از `create_ticket|manage_unit_tickets`؛ ability فقط تضعیف‌کننده است و login/refresh از همان `api_token_abilities` صادر می‌کنند). `TicketPolicy` کنار مدل: مشاهده = سازنده/مسئول فعلی یا (مقصد در اسکوپ و `view_assigned_tickets|view_all_tickets`)، مدیریت = `manage_unit_tickets` + مقصد در اسکوپ (استثنای سازنده/مسئول مدیریت نمی‌دهد)، ساخت = `create_ticket` + مقصد واجد شرایط و cross-unit؛ بدون میان‌بر ادمین، اسکوپ خالی fail-closed. predicate واحد مقصد در `src/support/tickets.rs` (`can_receive_tickets` + فعال + نبودن واحد خود سازنده؛ بدون `u_id` استثنا اعمال نمی‌شود) که picker و validator ساخت و فرم وب هر سه از آن استفاده می‌کنند. دو endpoint پشت `tickets:write` + `create_ticket`: ‏`GET /api/v1/tickets/meta` با شکل دقیق `{data:{statuses,priorities}}` و برچسب‌های رسمی فارسی، و `GET /api/v1/tickets/target-units` فقط واحدهای واجد شرایط (از جمله بیرون اسکوپ) با جستجو در نام، pagination یک‌شکل v1 ‏(پیش‌فرض ۲۰، سقف ۱۰۰، نامعتبر 422) و DTO دقیق ۸کلیدی. هر دو عملیات در `contracts/openapi.yaml` با متادیتای دسترسی؛ invariant قرارداد: مجوز عملیات زیرمجموعه مجوزهای صادرکننده ability است (meta فقط `create_ticket` می‌خواهد ولی `tickets:write` با `manage_unit_tickets` هم صادر می‌شود). هیچ endpoint خواندن/ساخت تیکت در این تسک نیست (تسک‌های ۳ و ۴). تست‌ها در `tests/api_tickets.rs`؛ ۲۵۶ تست سبز، clippy و fmt تمیز

- [x] بخش مدیریت کاربران و نقش‌ها، تسک ۲ از ۱۲ — قرارداد OpenAPI و abilities: چهار ability به نگاشت واحد `ABILITY_PERMISSIONS` اضافه شد (`users:read`+`users:write` فقط از `manage_users` و `roles:read`+`roles:write` فقط از `manage_roles`؛ هیچ‌کدام جفت دیگر را صادر نمی‌کند، ability فقط تضعیف‌کننده است و login/refresh از همان `api_token_abilities` صادر می‌کنند و refresh از مجوز فعلی بازسازی می‌کند؛ توکن‌های قبلی abilityهای جدید را تا login/refresh بعدی ندارند و مهاجرت توکن ساخته نمی‌شود). قرارداد بخش پیش از هر handler در `contracts/openapi.yaml` بسته شد: ۲۶ عملیات برنامه‌ریزی‌شده با `x-planned: true` و تسک پیاده‌سازی هرکدام (خواندن کاربران/person-candidates تسک ۴، ساخت ۵، ویرایش full-sync/بازنشانی رمز/غیرفعال/بازیابی ۶، نقش/مجوز و انتساب رویدادمحور و effective-access تسک ۷، عضویت واحدی ۸، activity-log تسک ۱۱) کنار ۱۱ عملیات پیاده‌شده؛ تخصیص امتیاز گیت دوگانه است (`users:write`+`roles:write` و `manage_users`+`manage_roles` با `x-required-permissions-mode: all`)، ساخت/حذف/تغییرنام مجوز فقط admin، `Idempotency-Key` روی `POST /users` و `POST /roles` و `If-Match` روی ویرایش کاربر/نقش، `n_code` فقط ماسک‌شده و هرگز در مسیر، `must_change_password` در DTO کاربر و `current_password` فقط write-only. هشت کد خطای تازه به `ApiErrorCode` و enum قرارداد اضافه شد (`STEP_UP_REQUIRED`/`PASSWORD_CHANGE_REQUIRED` افزوده محلی؛ شش کد بخش ۱۰ قرارداد دسترسی)؛ `ACCESS_DENIED` جدا نمی‌شود و به `AUTH_FORBIDDEN` نگاشت می‌شود و کدهای تفویض موکول‌اند. تست قرارداد دقیق حساب می‌کند: عملیات spec = پیاده‌شده + فهرست صریح `PLANNED` (بدون کم/زیاد/هم‌پوشانی)، مسیرهای PLANNED هنوز همان 404 پاکت خطا را می‌دهند و هر تسک بعدی ورودی‌اش را از `PLANNED` حذف می‌کند. هیچ handler/RoleGuard/migration در این تسک نیست (تسک ۳). تست‌ها در `tests/api_contract.rs` و `tests/api_ability_gate.rs`؛ ۲۶۰ تست سبز، clippy و fmt تمیز
- [x] بخش مدیریت کاربران و نقش‌ها، تسک ۳ از ۱۲ — لایه سرویس و گاردها (قلب بخش): ماژول مشترک `src/support/user_role_management.rs` تنها مسیر جهش برای وب و API آینده است (ساخت/ویرایش کاربر، sync نقش/مجوز مستقیم/عضویت واحدی با responsible/staff و primary صریح، ریست رمز، غیرفعال/بازیابی، CRUD نقش و مجوز) و همه گاردها داخل تراکنش روی ردیف‌های `FOR UPDATE` قفل‌شده از وضعیت تازه داوری می‌شوند: سقف تفویض delta (غیر-admin فقط امتیازی را اضافه می‌کند که خودش دارد — مجوز مستقیم/داخل نقش در مجموعه مؤثرش، نقشِ در اختیارش یا نقشی که همه مجوزهایش را دارد؛ ویرایش خنثی/کاهنده کاربر و نقش بالاتر از سقف مجاز، هر افزودنی بالاتر از سقف رد)، رزرو admin (غیر-admin نه نقش admin می‌سازد/ویرایش/حذف/تخصیص می‌دهد و نه کاربر دارای آن را ویرایش/ریست/غیرفعال/بازیابی می‌کند)، نقش admin و مجوزهای `manage_users`/`manage_roles` برای هیچ‌کس حذف/تغییرنام‌پذیر نیستند و از نقش admin هم جدا نمی‌شوند، ساخت/حذف/تغییرنام مجوز فقط دارنده نقش admin و ویرایش برچسب فارسی با `manage_roles`، ممنوعیت خودویرایشی دسترسی حتی برای admin، و بقای آخرین admin فعال روی ردیف‌های قفل‌شده (دو غیرفعال‌سازی هم‌زمان دو admin دقیقاً یک برنده دارد). خطاها تایپ‌دارند (`GuardError` داخل `laravel::Error` با نگاشت ADR-2؛ گاردها 403 `AUTH_FORBIDDEN`) و تصمیم step-up تابع خالص مشترک است، بدون اجرای آن در سرویس. هر جهش دقیقاً یک ردیف `activity_logs` در همان تراکنش می‌نویسد (۱۴ رویداد `user.*`/`role.*`/`permission.*` با actor و subject و old/new فقط از id و نام نقش/مجوز؛ هرگز رمز، کد ملی کامل، settings یا متن برچسب؛ append-only و بدون خواندن لاگ) و sync بدون تغییر نه لاگ دارد نه ابطال. تغییر مؤثر (نقش/مجوز مستقیم/عضویت واحدی کاربر، مجوزهای نقش در اختیار، حذف نقش/مجوز در اختیار، تغییرنام مجوز، ریست رمز، غیرفعال‌سازی) توکن‌های کاربران متأثر را با `revoke_all_for_access_change` در همان تراکنش حذف می‌کند؛ ویرایش خنثی (برچسب نقش/مجوز، نام نقش غیررزرو، settings) هیچ توکنی را باطل نمی‌کند و restore هرگز توکنی را زنده نمی‌کند. migration ‏`000012` ستون `users.must_change_password` را با پیش‌فرض false اضافه می‌کند (مدل و factory؛ ساخت حساب و ریست رمز آن را true می‌کنند) ولی هنوز هیچ اجباری در ورود نیست (تسک ۹). هیچ handler/UI/endpoint تازه‌ای نیست و فهرست PLANNED قرارداد دست نخورده. هر جهش و helper یک future ‏boxed برمی‌گرداند و هر جهش در دو فاز boxed داخل تراکنش خودش اجرا می‌شود (اول گاردها، بعد نوشتن) تا فریم‌های poll در بیلد debug برای استک ترد تست CI به‌اندازه کافی کوچک بمانند. تست‌ها در `tests/user_role_management.rs` (۱۳ تست تازه؛ مجموع ۲۷۳ تست، اجرای دیتابیسی روی Postgres در CI)، clippy و fmt تمیز
- [x] بخش مدیریت کاربران و نقش‌ها، تسک ۴ از ۱۲ — API خواندن کاربران: سه endpoint خواندنی پشت گارد توکن، محدودیت عمومی و گیت `users:read` + `manage_users` (هر دو نیمه لازم؛ ability فقط تضعیف‌کننده و نبود توکن جاری یعنی 403 fail-closed): `GET /api/v1/users` (جست‌وجوی نام و کد ملی با ارقام فارسی نرمال‌شده، فیلتر وضعیت `active`/`inactive`/`all` با پیش‌فرض all، فیلتر `role_id` و `unit_id` عضویت، مرتب‌سازی allowlist ‏`id`/`name`/`created_at`/`updated_at`، صفحه‌بندی یک‌شکل با 422 سخت‌گیرانه)، `GET /api/v1/users/person-candidates` (مسیر لفظی پیش از `{id}`؛ شخص داخل scope بدون هیچ حسابی — شخص دارای حساب حذف‌نرم‌شده هم کاندید نیست، چون حساب بازیابی می‌شود نه بازسازی؛ فقط نام و واحد و کد ملی ماسک‌شده) و `GET /api/v1/users/{id}` (همان DTO با هدر `ETag`). اسکوپ fail-closed تصمیم ۴ است: `persons.u_id` هدف یا یکی از عضویت‌های `user_units` او داخل `accessibleUnitIds` مدیر، بدون میانبر ادمین؛ اسکوپ خالی یعنی فهرست خالی و هدف خارج از اسکوپ، ناموجود، حذف‌نرم‌شده (خواندن عادی) و شناسه غیرعددی هر چهار 404 یکسان `RESOURCE_NOT_FOUND` می‌گیرند. DTO دقیقاً کلیدهای قرارداد را دارد (`n_code` ماسک‌شده ۳+۲، نقش‌ها و مجوزهای مستقیم `{id,name,label}`، عضویت‌ها `{id,name,role,is_primary}`، برچسب خالی یعنی نام) و رمز و `phone`/`birth_date` هرگز برنمی‌گردند. سه عملیات از `x-planned` قرارداد و فهرست `PLANNED` تست قرارداد حذف شدند (۲۶ به ۲۳؛ عملیات planned روی مسیرِ حالا route‌شده مثل `POST /users` پاسخ 405 با همان پاکت `RESOURCE_NOT_FOUND` می‌گیرد). تست‌ها در `tests/api_users.rs` (۶ تست تازه با توکن واقعی؛ مجموع ۲۷۹ تست)، clippy و fmt تمیز
- [x] بخش مدیریت کاربران و نقش‌ها، تسک ۶ از ۱۲ — API ویرایش full-sync و چرخه عمر حساب: ‏`PUT /api/v1/users/{id}` پشت هر دو گیت نوشتنی روی هم مثل ساخت (تخصیص نقش/مجوز مستقیم تخصیص امتیاز است) و ‏`POST /api/v1/users/{id}/reset-password` و ‏`.../deactivate` و ‏`.../restore` فقط پشت ‏`users:write` + ‏`manage_users`؛ نبود هر نیمه گیت (از جمله نبود توکن جاری در ‏`acting_as`) یعنی 403 با ‏`AUTH_FORBIDDEN` و بدون توکن 401. اسکوپ در هر چهار عملیات fail-closed و بدون میانبر ادمین است: ‏`persons.u_id` هدف یا یکی از عضویت‌های ‏`user_units` او داخل واحدهای قابل دسترس مدیر، و هدف خارج از اسکوپ، ناموجود، غیرعددی و حذف‌نرم‌شده هر چهار 404 یکسان ‏`RESOURCE_NOT_FOUND` می‌گیرند — فقط restore حساب حذف‌نرم‌شده را می‌خواند. هر سه مجموعه ویرایش (‏`role_ids` دست‌کم یکی، ‏`direct_permission_ids` و ‏`units`) کامل‌اند و مثل ساخت با دست و سخت‌گیرانه اعتبارسنجی می‌شوند؛ جهش، ‏`sync_user_access` تازه سرویس در یک تراکنش است (همه گاردها پیش از هر نوشتن داوری می‌شوند، پس رد شدن هر وجه — سقف تفویض delta، خودویرایشی، هدف admin توسط غیر-admin، نقش/مجوز ناموجود — هر سه را دست‌نخورده می‌گذارد؛ هر وجه تغییرکرده ردیف audit خودش را می‌نویسد ‏(`user.roles_changed`/`user.permissions_changed`/`user.units_changed`)، تغییر مؤثر توکن‌های هدف را یک بار باطل می‌کند و ویرایش خنثی نه audit دارد نه ابطال). ‏step-up ‏(`current_password`؛ نبود/اشتباه یعنی 403 با ‏`STEP_UP_REQUIRED`، هرگز 422) دقیقاً وقتی لازم است که diff نقش یا مجوز مستقیم اضافه کند؛ حذف، ویرایش خنثی و تغییر فقط‌واحدی نیازی ندارند. عضویت واحدی فراتر از اختیار مدیر 403 با ‏`SCOPE_OUT_OF_AUTHORITY` است — از جمله نگه داشتن عضویت موجودی که از اسکوپ مدیر بیرون افتاده — و واحد ناموجود/غیرفعال/تکراری یا بیش از یک primary یعنی 422 با ‏`SCOPE_INVALID`. ‏`If-Match` وقتی فرستاده شود رعایت می‌شود (ETag کهنه 412 با ‏`PRECONDITION_FAILED`، نبودنش یعنی ادامه). ریست همیشه step-up می‌خواهد (پیش از هر پاسخ اسکوپی بررسی می‌شود)، ‏`must_change_password` را true می‌کند، توکن‌ها را باطل و ‏`user.password_reset` را audit می‌کند؛ غیرفعال‌سازی هم همین‌طور، با ‏`is_active: false` در DTO پاسخ، و ‏`reason` اختیاری‌اش اعتبارسنجی می‌شود ولی عمداً ذخیره نمی‌شود (ردپای audit فقط id و نام و boolean دارد — شکاف ثبت‌شده نسبت به متن اولیه قرارداد که حالا در schema گفته شده). بازیابی step-up و بدنه درخواست نمی‌خواهد (فقط غایب/خالی/`{}`)، توکن قدیمی را هرگز زنده نمی‌کند و بازیابی کاربر فعال موفقیت بدون تغییر است. هر چهار پاسخ ‏`200 {data: {...}}` با DTO تسک ۴ و هدر ‏`ETag` است. عملیات از ‏`x-planned` قرارداد و فهرست ‏`PLANNED` تست قرارداد حذف شدند (۲۲ به ۱۸؛ قاعده 412 حالا تنها 412 پیاده‌شده را کنار 409 ساخت مجاز می‌داند). تست‌ها در ‏`tests/api_users.rs` (۸ تست تازه با توکن واقعی؛ مجموع ۲۹۵ تست)، clippy و fmt تمیز
- [x] بخش مدیریت کاربران و نقش‌ها، تسک ۷ از ۱۲ — API نقش‌ها و مجوزها + انتساب‌ها/اعطاها/دسترسی مؤثر: هر ۱۶ عملیات قرارداد (`GET/POST /roles`، `GET/PATCH/DELETE /roles/{role_id}`، `PUT /roles/{role_id}/permissions`، `GET/POST /permissions`، `PATCH/DELETE /permissions/{id}`، فهرست/ساخت انتساب نقش، پایان انتساب، ساخت/پایان اعطای مستقیم و `GET /users/{user_id}/effective-access`) با گیت‌های دقیق قرارداد پیاده شد (نقش/مجوز سراسری با `roles:read|write` + `manage_roles` و ساخت/حذف/تغییرنام مجوز فقط admin؛ انتساب/اعطا و پایان آن‌ها با گیت دوگانه؛ فهرست انتساب و دسترسی مؤثر با `users:read` + `manage_users`؛ کاربر هدف همیشه scoped و fail-closed بدون میان‌بر admin و 404 یکسان برای خارج از محدوده/ناموجود/غیرعددی). مدل رویدادمحور با migration ‏`000013` آمد: جدول‌های `role_assignments` و `permission_grants` (اعطاکننده، دلیل، زمان، پایان‌دهنده؛ نام/برچسب snapshot تا تاریخچه بعد از حذف نقش/مجوز بماند؛ ردیف‌های pivot موجود backfill شدند) و سرویس تسک ۳ آن‌ها را در همان تراکنش با pivotهای Spatie همگام نگه می‌دارد (ساخت کاربر، syncها، حذف نقش/مجوز). همه جهش‌ها از همان سرویس می‌گذرند: سقف تفویض delta، رزرو admin (نقش admin برای هیچ‌کس تغییرنام/تغییربرچسب/تغییرمجموعه‌مجوز/حذف نمی‌شود و حذف نقشِ دارای امتیاز بالاتر از سقف برای غیر-admin رد است)، مجوزهای رزرو حذف/تغییرنام‌ناپذیر، خودویرایشی ممنوع، بقای آخرین admin روی ردیف‌های قفل‌شده، step-up برای افزودن امتیاز (`403 STEP_UP_REQUIRED`) و نه برای حذف/ویرایش خنثی، کدهای بخش ۱۰ (`ROLE_NOT_FOUND`/`PERMISSION_NOT_FOUND`/`ROLE_ASSIGNMENT_CONFLICT`/`SCOPE_REQUIRED`/`SCOPE_INVALID`) و نام تکراری `409 CONFLICT`، `Idempotency-Key` روی ساخت نقش و `If-Match` روی ویرایش نقش (کهنه = `412` و هیچ تغییری اعمال نمی‌شود). تغییر مؤثر توکن‌های همه کاربران متأثر را در همان تراکنش باطل می‌کند و ویرایش خنثی (برچسب، re-sync همان مجموعه) هیچ توکنی را باطل نمی‌کند؛ هر جهش ردیف ممیزی خودش را دارد (فقط id و نام نقش/مجوز و `reason_present`؛ دلیل روی رکورد رویداد می‌ماند و در DTO برمی‌گردد). عملیات از `x-planned` و فهرست `PLANNED` تست قرارداد خارج شدند (۱۸ به ۲؛ فقط عضویت واحدی تسک ۸ و activity-log تسک ۱۱ ماندند). تست‌ها در `tests/api_roles.rs` (۸ تست تازه با توکن واقعی؛ مجموع ۳۰۳)، clippy و fmt تمیز
- [x] بخش مدیریت کاربران و نقش‌ها، تسک ۸ از ۱۲ — عضویت واحدی کاربر: `PUT /api/v1/users/{id}/units` (full-sync عضویت‌ها با نقش صریح `responsible|staff` و حداکثر یک `is_primary`؛ بدون primary صریح، primary قبلی اگر در مجموعه تازه باشد می‌ماند وگرنه اولین واحد primary می‌شود؛ لیست خالی همه عضویت‌ها را حذف می‌کند) پشت گیت `users:write` + `manage_users` به‌تنهایی (عضویت محدوده است نه اعطای امتیاز، پس نیمه نقش‌ها و step-up ندارد و `current_password` فیلد ناشناخته و 422 است). کاربر هدف scoped و fail-closed بدون میان‌بر admin (فقط وقتی `persons.u_id` یا یک عضویتش داخل واحدهای قابل‌دسترس باشد؛ خارج از محدوده/ناموجود/حذف‌شده/غیرعددی همان 404 یکسان `RESOURCE_NOT_FOUND`) و واحدهای مجموعه پیش از سرویس اعتبارسنجی می‌شوند (تکراری/دو primary/ناشناخته/غیرفعال 422 `SCOPE_INVALID` و واحد فعال خارج از اختیار 403 `SCOPE_OUT_OF_AUTHORITY`، از جمله نگه‌داشتن عضویتی که از محدوده خارج شده). جهش فقط از سرویس تسک ۳ (`sync_user_units`؛ `manage_users` تازه در تراکنش، خودویرایشی حتی برای admin ممنوع، هدف admin فقط برای admin، primary فقط از `User::set_primary_unit`)؛ تغییر مؤثر همه توکن‌های کاربر هدف را در همان تراکنش باطل و یک ردیف ممیزی `user.units_changed` ثبت می‌کند (فقط id واحد و نقش و primary، با ip/user-agent) و ETag را جابه‌جا می‌کند، و no-op (مجموعه حل‌شده یکسان) نه توکنی باطل می‌کند نه ردیف ممیزی دارد. عملیات از `x-planned` و فهرست `PLANNED` تست قرارداد خارج شد (۲ به ۱؛ فقط activity-log تسک ۱۱ ماند). تست‌ها در `tests/api_users.rs` (۷ تست تازه با توکن واقعی؛ مجموع ۳۱۰)، clippy و fmt تمیز
- [x] بخش مدیریت کاربران و نقش‌ها، تسک ۹ از ۱۲ — اعمال اجباری تغییر رمز (`must_change_password`): کاربری که admin ساخته یا رمزش را بازنشانی کرده، تا وقتی رمز تحویلی را عوض نکند در API فقط به `GET /api/v1/me` و `POST /api/v1/auth/password/change` و `POST /api/v1/logout` دسترسی دارد و refresh و همه endpointهای گیت‌دار 403 با `PASSWORD_CHANGE_REQUIRED` می‌گیرند (ترتیب auth ← rate limit ← must-change ← ability؛ پرچم در هر درخواست تازه از دیتابیس خوانده می‌شود، نه از توکن؛ login همچنان توکن محدود صادر می‌کند و پرچم در پاسخ login/refresh و `/me` برگردانده می‌شود). تغییر رمز طبق قرارداد مشترک (identity v0.8 بخش ۸ و کدهای بخش ۱۳): رمز فعلی اشتباه 422 `CURRENT_PASSWORD_INVALID`، رمز جدید خارج از سیاست (۸ تا ۱۰۲۴ نویسه و متفاوت از رمز فعلی) 422 `PASSWORD_POLICY_FAILED`، و در موفقیت — در یک تراکنش در لایه سرویس (`change_own_password`) — پرچم پاک، همه توکن‌ها از جمله توکن جاری باطل و یک ردیف ممیزی `password_change` (همان نوع وب، فقط id و boolean با ip/user-agent، بدون هیچ رمز) ثبت می‌شود؛ پاسخ `200 {message}` و ورود دوباره لازم است. throttle وب (۵ حدس اشتباه رمز فعلی در ۱۵ دقیقه برای هر حساب، با همان کلید) بین هر دو سطح مشترک است. در وب، کاربر پرچم‌دار از هر صفحه احرازشده به `/change-password` هدایت می‌شود (خود فرم و logout مستثنا، بدون حلقه) و تغییر موفق وب پرچم را پاک می‌کند. قراردادهای مشترک درباره خود پرچم و `PASSWORD_CHANGE_REQUIRED` ساکت‌اند (انحراف محلی آگاهانه، در مقدمه OpenAPI ثبت شده) و مسیر `/auth/password/change` کنار نام‌گذاری تخت login/logout/me یک شکاف نام‌گذاری ثبت‌شده است. تست‌ها در `tests/api_must_change_password.rs` (۹ تست تازه؛ مجموع ۳۱۹)، clippy و fmt و `npm run check` تمیز
- [x] بخش مدیریت کاربران و نقش‌ها، تسک ۱۰ از ۱۲ — صفحات وب کاربران (`/admin/users`): placeholder مسیر `/admin` با ریدایرکت به فهرست کاربران جایگزین شد و صفحات Inertia (فهرست/ساخت/ویرایش + ریست رمز/غیرفعال‌سازی/بازیابی با تأیید و مودال step-up) روی همان لایه سرویس تسک ۳ نشستند، بدون منطق امنیتی موازی و بدون endpoint API تازه (PLANNED همچنان ۱، فقط activity-log تسک ۱۱). گیت‌ها آینه API تسک‌های ۴ تا ۶ و ۸: فهرست/ریست/غیرفعال/بازیابی با `manage_users` تازه از دیتابیس، ساخت و ویرایش کامل گیت دوگانه `manage_users` + `manage_roles`؛ مهمان 302 به login و بدون مجوز 403. اسکوپ fail-closed بدون میانبر ادمین (شخص یا عضویت واحدی در `accessibleUnitIds`) و هدف بیرون اسکوپ/ناموجود/غیرعددی هر سه 404 یکسان وب (انحراف عمدی از 403 افشاگر h-dashboard). فهرست: جست‌وجوی چندکلمه‌ای نام + کد ملی با نرمال‌سازی ارقام فارسی، فیلتر وضعیت `active|inactive|all` (پیش‌فرض all)، نقش و واحد، مرتب‌سازی `id|name|created_at|updated_at`، صفحه‌بندی ۲۰ با گزینه‌های ۱۰/۲۰/۵۰؛ کد ملی فقط ماسک‌شده 3+2 (هرگز کامل در props)، نقش‌ها، واحدها با responsible/staff و primary جدا از نقش امنیتی، وضعیت فعال/غیرفعال و نشان `must_change_password`. ساخت فقط از picker شخص (بدون حساب، حتی soft-deleted مانع نامزدی است)، رمز دستی min:8 با bcrypt cost 12 و `must_change_password=true`، حداقل یک نقش، سقف تفویض RoleGuard؛ ویرایش full-sync به‌صورت diff (نقش/مجوز مستقیم/واحد، حداقل یک نقش، واحدها زیرمجموعه اسکوپ، بدون تغییر کد ملی/شخص، خودویرایشی ممنوع حتی برای ادمین، بقای آخرین ادمین فعال روی ردیف‌های `FOR UPDATE`). step-up با `current_password` در ساخت، افزودن امتیاز، ریست و غیرفعال‌سازی (فریم‌ورک `auth.password_timeout` ندارد؛ پیش‌فرض ثبت‌شده)، نه در حذف امتیاز/ویرایش خنثی/بازیابی؛ رمز اشتباه یا خالی یعنی هیچ جهشی و خطای روشن فرم. هر جهش یک ردیف audit در `activity_logs` (فقط id و نام نقش/مجوز + ip/user-agent، بدون رمز و کد ملی کامل) در همان تراکنش، تغییر مؤثر دسترسی توکن‌های هدف را باطل می‌کند و ویرایش خنثی نه؛ خطا یعنی rollback کامل. اپ منوی سراسری ندارد، پس ناوبری همان هدر بخش و دکمه‌های گیت‌دار فهرست است (ساخت/ویرایش فقط برای دارنده گیت دوگانه). صفحات وب نقش‌ها/مجوزها و لاگ فعالیت تسک ۱۱ است. تست‌ها در `tests/admin_users.rs` (۸ تست تازه؛ مجموع ۳۲۷)، clippy و fmt و `npm run check` و `types:check` تمیز
- [x] بخش مدیریت کاربران و نقش‌ها، تسک ۱۱ از ۱۲ — صفحات وب نقش‌ها و مجوزها + لاگ فعالیت (وب و API): ‏`/admin/roles` و `/admin/permissions` (فهرست با برچسب فارسی، شمار دارندگان، جست‌وجو و صفحه‌بندی ۱۰/۲۰/۵۰؛ ساخت/ویرایش/حذف با تأیید) روی همان لایه سرویس تسک ۳ و پشت `manage_roles` تازه از دیتابیس نشستند (مهمان 302 به login، بدون مجوز 403) و گاردهای تسک ۷ در سرویس داوری می‌شوند: سقف تفویض delta (غیر-admin فقط امتیازی را اضافه می‌کند که خودش دارد و ویرایش خنثی/کاهنده بالاتر از سقف مجاز است)، نقش `admin` برای غیر-admin کاملاً رزرو و برای همه حذف/تغییرنام‌ناپذیر (و تغییرناپذیر)، مجوزهای `manage_users`/`manage_roles` حذف/تغییرنام‌ناپذیر، ساخت/حذف/تغییرنام مجوز فقط admin و ویرایش برچسب با `manage_roles`، خودویرایشی مؤثر حتی برای admin ممنوع (تغییر یا حذف نقشِ در اختیار خود)، و بقای آخرین admin فعال روی ردیف‌های `FOR UPDATE`. step-up ‏(`current_password`، سازوکار تسک ۱۰) فقط برای افزودن امتیاز است: ساخت نقش با مجوز، افزودن مجوز به نقش و ساخت مجوز (فقط در وب؛ ساخت مجوز در API تسک ۷ step-up ندارد، تفاوت سطح ثبت‌شده)؛ حذف امتیاز و ویرایش خنثی بدون آن انجام می‌شود. تغییر مؤثر توکن‌های API همه دارندگان را در همان تراکنش سرویس باطل می‌کند و ویرایش خنثی هیچ توکنی را باطل نمی‌کند؛ هر جهش دقیقاً یک ردیف ممیزی دارد (`role.*`/`permission.*`، فقط id و نام‌ها، با ip/user-agent) و هنگام رد شدن rollback کامل است؛ نام تکراری خطای روشن روی فیلد نام می‌دهد (معادل وبِ 409 در API). ‏`GET /api/v1/activity-log` — آخرین عملیات PLANNED — دقیقاً طبق `contracts/openapi.yaml` پیاده شد (`x-planned` و ورودی PLANNED حذف شدند، ۱ به ۰، و قرارداد حالا ۱۰۰٪ سطح v1 را پوشش می‌دهد): پشت `users:read` + ‏`manage_users` تازه، fail-closed بدون توکن جاری (از جمله `acting_as`)، در ترتیب تسک ۹ (auth ← rate limit ← must-change ← ability)، با فیلترهای مستند (`type`، ‏`subject_type`، ‏`subject_id`، ‏`actor_user_id`، ‏`from`، ‏`to`)، مرتب‌سازی جدیدترین اول، صفحه‌بندی سخت‌گیرانه (پیش‌فرض ۲۰، سقف ۱۰۰، مقدار نامعتبر 422 ‏`VALIDATION_FAILED` بدون clamp خاموش) و DTO دقیق (فقط id و نام نقش/مجوز؛ هرگز رمز، توکن یا کد ملی کامل). دیده‌شدن از کوئری اسکوپ‌دار مشترک (`src/support/activity_log.rs`) می‌آید و در صفحه وب فقط‌خواندنی `/admin/activity-log` هم دقیقاً همان است (`manage_users` تازه، برچسب فارسی رویداد، همان فیلترها، صفحه‌بندی ۱۰/۲۰/۵۰، بدون هیچ دکمه ویرایش/حذف): ردیف‌های با subject کاربر فقط وقتی آن کاربر در محدوده بیننده باشد (واحد شخص یا عضویت واحدی در `accessibleUnitIds`، بدون میانبر admin و اسکوپ خالی یعنی هیچ ردیف کاربری)، ردیف‌های subject نقش/مجوز برای دارنده `manage_users` دیده می‌شوند (پیش‌فرض ثبت‌شده)، ردیف‌های بدون subject (ورود/خروج) فقط وقتی انجام‌دهنده‌شان در محدوده باشد و هر subject دیگری پنهان است. فیلدهای مفهومی قرارداد Audit (‏outcome، شناسه درخواست، نوع actor، مجوز مستقل مشاهده Audit، ‏`/audit-events` و خروجی) شکاف‌های ثبت‌شده و موکول‌اند و هیچ endpointی جز عملیات مستندشده ساخته نشد. تست‌ها در `tests/admin_roles.rs` و `tests/api_activity_log.rs` (۷ تست تازه، API با توکن واقعی؛ مجموع ۳۳۴)، clippy و fmt و `npm run check` و `types:check` تمیز
- [x] بخش مدیریت کاربران و نقش‌ها، تسک ۱۲ از ۱۲ — بستن بخش (تست‌های parity/امنیت سرتاسری + معیار خروج): بخش کامل شد (۱۲/۱۲). پوشش موجود در برابر معیار خروج طرح (بخش ۶) و ۱۵ معیار پذیرش قرارداد کنترل دسترسی v1.0 (بخش ۱۱) ممیزی شد و فقط سناریوهای گمشده در `tests/user_role_parity.rs` اضافه شدند (۵ تست): عضویت responsible/اصلی به‌تنهایی هیچ مجوزی نمی‌سازد (وب و API)، مجوز مستقیم و مجوز نقش افزایشی‌اند و مستقل پایان می‌یابند و در درخواست بعدی اثر می‌کنند، تغییر مجوزهای نقش بدون انتساب دوباره به همه دارندگان می‌رسد و توکن‌هایشان را باطل می‌کند، ساخت مجوز مستقیم بدون رمز مدیر 403 `STEP_UP_REQUIRED` است، و ورودی یکسان ALLOW/DENY در وب و API یکسان داوری می‌شود (اعطای نقش admin و مجوز بالاتر از سقف تفویض برای غیر-admin رد، هدف بیرون اسکوپ/ناموجود/غیرعددی 404 یکسان، ویرایش خنثی مجاز و بدون ابطال توکن). قراردادهای ثابت بخش: abilities فقط تضعیف‌کننده‌اند و هر درخواست مجوز تازه را چک می‌کند؛ سقف تفویض delta (غیر-admin فقط امتیازی را اضافه می‌کند که خودش دارد، ویرایش خنثی/کاهنده بالاتر از سقف مجاز است)؛ نقش admin برای غیر-admin کاملاً رزرو و نقش admin و مجوزهای `manage_users`/`manage_roles` برای هیچ‌کس حذف/تغییرنام‌پذیر نیستند؛ خودویرایشی دسترسی حتی برای admin ممنوع و آخرین admin فعال روی ردیف‌های `FOR UPDATE` زنده می‌ماند؛ step-up برای ساخت حساب، افزودن امتیاز، ریست رمز و غیرفعال‌سازی (توکن دزدیده‌شده به‌تنهایی کافی نیست)؛ `must_change_password` تا تغییر رمز توسط خود کاربر جز me/change-password/logout همه‌چیز را می‌بندد؛ هر جهش دقیقاً یک ردیف activity log در همان تراکنش دارد (بدون رمز و بدون کد ملی کامل، با ip و user_agent، rollback کامل هنگام خطا)؛ تغییر مؤثر دسترسی در همه مسیرها توکن‌های متأثر را باطل می‌کند و ویرایش خنثی نمی‌کند؛ اسکوپ fail-closed بدون میانبر ادمین و 404 یکسان در وب و API؛ `n_code` همیشه ماسک‌شده و هرگز در مسیر. انحراف‌های عمدی از h-dashboard: API-first کامل به‌جای web-only، `must_change_password`، ثبت activity log برای همه جهش‌ها، کنترل صریح responsible/staff و واحد اصلی، ممنوعیت کامل خودویرایشی و رزرو `manage_users`، پیاده‌نشدن تغییر `n_code` کاربر موجود، و 404 یکسان به‌جای 403 افشاگر. شکاف‌های صریح قرارداد (تصمیم ثبت‌شده، نه واگرایی بی‌صدا): انتساب محدوده‌دار/زمان‌دار به‌ازای هر grant و پایان خودکار (محدوده فعلی membership-based است و اعطاکننده/دلیل/زمان در audit و پاسخ API ثبت می‌شود)، تفویض اختیار عمومی و جانشینی (قرارداد Workflow/Delegation)، فهرست نهایی کدهای مجوز و ماتریس نقش‌های پیش‌فرض، فیلدهای مفهومی audit (outcome/request_id/actor_type و مجوز مستقل audit و export)، step-up ساخت مجوز فقط در وب (API تسک ۷ ندارد)، و برابری ALLOW/DENY با پیاده‌سازی PHP در حد ماتریس سناریوهای این بخش بررسی شده و اجرای زنده PHP در برابر Rust انجام نشده است. هیچ endpoint تازه‌ای اضافه نشد و `PLANNED` در تست قرارداد ۰ ماند؛ ۳۳۹ تست سبز، clippy و fmt و بررسی فرانت‌اند تمیز
- [x] همگام‌سازی با upstream، تسک ۱ از ۶ — ابطال کل خانواده توکن در logout API (h-dashboard PR ‏#2399): ‏`POST /api/v1/logout` دیگر فقط توکن جاری را باطل نمی‌کند؛ در یک تراکنش با قفل ردیف توکن جاری (`api_tokens::revoke_family_on_logout`، همان قفلی که refresh روی آن سریال می‌شود) همه ردیف‌های فعال همان `family_id` با `revoked_at` باطل می‌شوند، پس جانشینی که refresh هم‌زمان در همان خانواده ساخته باشد از logout زنده نمی‌ماند (اگر refresh اول commit شده باشد جانشینش هم باطل می‌شود، اگر logout قفل را اول بگیرد refresh منتظر می‌ماند و چیزی نمی‌سازد). خانواده‌های دیگر همان کاربر (ورود/دستگاه‌های دیگر) دست‌نخورده می‌مانند، ردیف‌های قبلاً باطل/چرخش‌یافته مهر اصلی‌شان را نگه می‌دارند و `rotated_at` هرگز در logout نوشته نمی‌شود، پس بازپخش توکن logoutشده همچنان reuse نیست. قرارداد identity v0.8 بخش ۶ از قبل می‌خواهد همه اعتبارنامه‌های نشست خارج‌شده غیرقابل استفاده و نشست‌های دیگر دست‌نخورده باشند، ولی حالت جانشین refresh هم‌زمان در قراردادها صریح نیست (قراردادها از ۲۰۲۶-۱۲-۱۴ بدون تغییر) — گپ صریح ثبت شد و رفتار طبق upstream پیاده شد، بدون واگرایی بی‌صدا. توضیح عملیات logout در `contracts/openapi.yaml` هم به‌روز شد. تست‌ها در `tests/api_auth.rs` (۱ تست تازه؛ مجموع ۳۴۰ تست)، clippy و fmt تمیز
- [x] همگام‌سازی با upstream، تسک ۲ از ۶ — سخت‌سازی نوشتن‌های وب واحدها زیر قفل (h-dashboard ‏#2296/#2292/#2385): هر چهار مسیر نوشتن وب واحدها (`store`/`update`/`destroy`/`set_inactive`) حالا در یک تراکنش قفل‌شده اجرا می‌شوند (`lock_unit_write` در `src/http/handlers/units.rs`، ترتیب قفل ثابت: قفل advisory سلسله‌مراتب، ردیف کاربر، ردیف‌های `user_units` کاربر به ترتیب id، ردیف‌های واحد به ترتیب id با `FOR UPDATE`). قفل advisory لازم است چون قفل فقط واحد ویرایش‌شده و والد جدید جلوی چرخه هم‌زمان از مسیر ردیف‌های دیگر را نمی‌گیرد؛ نوشتن‌های واحد عملیات نادر ادمین‌اند و سریال‌شدنشان هزینه محسوسی ندارد. اسکوپ سازمانی (`accessible_unit_ids`، fail-closed، بدون میان‌بر ادمین) برای واحد و والد جدید، قوانین سرور (رزرو ریشه، ماتریس نوع والد، گارد چرخه)، تعیین منطقه و پرچم تیکت همه داخل همان تراکنش و روی ردیف تازه بازبینی می‌شوند، پس حذف عضویت یا جابه‌جایی والد بین نمایش فرم و نوشتن، نوشتن را رد می‌کند و هیچ تغییری اعمال نمی‌شود. در حذف، شمارش impact (فرزند/پرسنل/حساب) و خود حذف اتمیک‌اند: قفل ردیف واحد جلوی نشستن وابسته تازه بین شمارش و حذف را می‌گیرد (بررسی FK به `FOR KEY SHARE` نیاز دارد که با `FOR UPDATE` ناسازگار است). همگام‌سازی جمعیت (#2356) موضوعیت ندارد چون ماژول populations ساخته نشده. این اصلاحات هنوز در قراردادها نیامده‌اند (بدون تغییر از ۲۰۲۶-۱۲-۱۴) — گپ صریح ثبت شد و رفتار طبق upstream پیاده شد. تست‌ها در `tests/units.rs` (۳ تست تازه؛ مجموع ۳۴۳ تست)، clippy و fmt تمیز
- [x] همگام‌سازی با upstream، تسک ۳ از ۶ — بازبینی اسکوپ نوشتن‌های وب پرسنلی زیر قفل ردیف (معادل وب h-dashboard ‏#2400): هر سه مسیر نوشتن (`store`/`update`/`destroy`) حالا در یک تراکنش قفل‌شده اجرا می‌شوند (`lock_personnel_write` در `src/http/handlers/personnel.rs`، ترتیب قفل ثابت: قفل advisory سلسله‌مراتب، ردیف کاربر، ردیف‌های `user_units` کاربر به ترتیب id — این سه گام تابع مشترک `access::lock_scope_write` است که نوشتن‌های واحد هم از آن استفاده می‌کنند تا بازبینی اسکوپ پرسنلی با جابه‌جایی واحدها سریال شود — سپس ردیف پرسنل با `FOR UPDATE` و ردیف‌های واحد/مرجع ارسالی با `FOR SHARE`). داخل تراکنش و روی ردیف تازه: گیت `manage_personnel` دوباره بررسی می‌شود، اسکوپ سازمانی برای واحد ذخیره‌شده و واحد ارسالی با همان پیام‌های فارسی 403 بازبینی می‌شود (`u_id` تهی مثل قبل مجاز است)، یکتایی کد ملی و وجود مراجع (t/e/s/r/u) دوباره سنجیده می‌شوند و نقض یکتا/کلید خارجیِ نویسنده هم‌زمان به همان خطای اعتبارسنجی فیلد نگاشت می‌شود، نه 500. حذف که قبلاً هیچ بررسی اسکوپی نداشت حالا برای پرسنل خارج از اسکوپ 403 می‌دهد و بررسی حساب + پاک‌سازی حساب soft-deleteشده + حذف اتمیک‌اند. هوک `setPrimaryUnit` عمداً بعد از commit می‌ماند چون تراکنش و retry خودش نباید داخل تراکنش پرسنلی تودرتو شود؛ اسکوپ پیش از آن داخل تراکنش سنجیده و commit شده است. API پرسنلی فعلاً فقط خواندنی است و API نوشتنی آینده باید همین الگو را از روز اول داشته باشد. این سخت‌سازی هنوز در قراردادها نیامده (بدون تغییر از ۲۰۲۶-۱۲-۱۴) — گپ صریح ثبت شد و رفتار طبق upstream پیاده شد. تست‌ها در `tests/personnel.rs` (۴ تست تازه؛ مجموع ۳۴۷ تست)، clippy و fmt تمیز
- [x] همگام‌سازی با upstream، تسک ۴ از ۶ — رزرو نام مجوزها برای نام نقش‌ها (h-dashboard ‏#2318)، متقارن: سرویس مشترک (`src/support/user_role_management.rs`، تنها مسیر تغییر برای وب `/admin/roles|permissions` و API ‏`/api/v1/roles|permissions`) حالا ساخت یا تغییرنام نقش به نام یک مجوز موجود را رد می‌کند و چون مسیر ساخت/تغییرنام مجوز وجود دارد (فقط مدیر کل، نه فقط seed)، ساخت یا تغییرنام مجوز به نام یک نقش موجود هم رد می‌شود. مقایسه بعد از trim و بدون حساسیت به بزرگی/کوچکی حروف، در برابر جدول زندهٔ طرف مقابل (guard ‏`web`) و داخل تراکنش تغییر زیر قفل advisory مشترک (`pg_advisory_xact_lock(8229238597)`، اولِ هر چهار تغییر نام) انجام می‌شود تا ساخت هم‌زمان نقش و مجوز با یک نام تازه هر دو رد نشوند؛ نام صرفاً مشابه مجاز می‌ماند. رد شدن با `GuardError::CrossReservedName` تازه است (پیام فارسی با نام متعارض): وب خطای فرم روی `name` و API پاسخ 422 `VALIDATION_FAILED` می‌دهد و رزروهای قبلی `admin`/`manage_users`/`manage_roles` بدون تغییر مانده‌اند (`manage_*` به‌عنوان نام نقش حالا با همین بررسی رد می‌شود). تغییرنام به نام متعارض رد می‌شود ولی ویرایش خنثی با نگه‌داشتن نام متعارض قدیمی مجاز است (هیچ نقش seedشده‌ای متعارض نیست). migration لازم نیست — قاعده در لایهٔ اعتبارسنجی است، مثل بررسی نام تکراری. این قاعده هنوز در قراردادها نیست (بدون تغییر از ۲۰۲۶-۱۲-۱۴) — گپ صریح ثبت شد و رفتار طبق upstream پیاده شد. تست‌ها در `tests/user_role_management.rs` و `tests/admin_roles.rs` و `tests/api_roles.rs` (۳ تست تازه؛ مجموع ۳۵۰ تست)، clippy و fmt تمیز
- [x] همگام‌سازی با upstream، تسک ۵ از ۶ — `autoComplete="off"` روی ورودی‌های جستجو/فیلتر ادمین (h-dashboard ‏#2409): هر ۷ ورودی `type="search"` فرانت‌اند Inertia (کاربران/نقش‌ها/مجوزهای ادمین، انتخاب‌گر نامزد شخص در ساخت کاربر، فهرست پرسنل، فهرست و چارت واحدها) و هر ۴ ورودی فیلتر لاگ فعالیت (شناسه موضوع/انجام‌دهنده و بازه تاریخ) حالا `autoComplete="off"` دارند تا مرورگر عبارت‌های جستجوی قبلی (نام، کد ملی و مانند آن) را در بافت ادمین پیشنهاد ندهد؛ تغییر فقط attribute است و رفتار جستجو، پارامترهای کوئری و استایل عوض نشده‌اند. فیلدهای عادی فرم (نام، برچسب، توضیح) پیش‌فرض مرورگر را نگه داشتند و فیلدهای credential از قبل درست بودند و دست نخوردند (ورود: کد ملی `username` و رمز `current-password`؛ تغییر رمز: `current-password`/`new-password`؛ ساخت/ریست رمز کاربر: `new-password`؛ step-up: `current-password`). هیچ combobox/کامپوننت انتخابی با ورودی متنی وجود ندارد (selectها بومی‌اند)، پس باقیمانده‌ای ثبت نشد. علت ریشه‌ای upstream (مودال step-up همیشه رندرشده) در فرانت‌اند React این پروژه وجود ندارد و تعقیب نشد. قراردادها (بدون تغییر از ۲۰۲۶-۱۲-۱۴) درباره attributeهای HTML ساکت‌اند — گپ صریح ثبت شد و سخت‌سازی طبق upstream پیاده شد. بدون تغییر بک‌اند/API/OpenAPI/migration؛ راستی‌آزمایی با grep (۱۱ مورد) و `npm run check` و `types:check` و مجموعه کامل ۳۵۰ تست سبز، clippy و fmt تمیز
- [x] همگام‌سازی با upstream، تسک ۶ از ۶ — readiness جدا از liveness و گارد سیدر نمونه در production (h-dashboard ‏#2279/#2353): ‏`GET /api/v1/health` همان liveness بدون وابستگی ماند و `GET /api/v1/health/ready` عمومی و بدون احراز هویت و معاف از rate limit اضافه شد که با `SELECT 1` سبک و تایم‌اوت ۲ ثانیه‌ای دیتابیس را واقعاً چک می‌کند؛ دیتابیس سالم 200 با `{status: ok}` و دیتابیس قطع/خراب/کند 503 با بدنه حداقلی `{status: unavailable}` بدون نشت جزئیات اتصال یا خطای داخلی. مسیر در `contracts/openapi.yaml` مستند شد و تست قرارداد پوشش ۱۰۰٪ سطح v1 را نگه داشت (PLANNED همچنان ۰). سیدرهای نمونه `sample_persons` و `sample_tickets` حالا پیش از ساخت هر ردیفی گارد fail-closed دارد (`ensure_sample_seeding_allowed` در `database/seeders/mod.rs`): در production با خطای صریح رد می‌شود و هیچ ردیفی نمی‌سازد، `APP_ENV` تنظیم‌نشده پیش‌فرض production فریم‌ورک است و `Production` با حرف بزرگ هم production حساب می‌شود؛ در محیط‌های دیگر رفتار قبلی حفظ شد و سیدرهای مرجع (`permissions`/`personnel`/`units` و مانند آن) از گارد مستثنا و در production قابل اجرا ماندند. قراردادها (بدون تغییر از ۲۰۲۶-۱۲-۱۴، f4a3254) درباره readiness و گارد محیطی سیدر ساکت‌اند — گپ صریح ثبت شد. `ops:check`/چرخش لاگ (#2366/#2283) خارج از اسکوپ این تسک ثبت شد: لاگ‌ها به stderr می‌روند و چرخش آن‌ها کار Docker log driver روی سرور است، نه کد اپ؛ readiness همان probe عملیاتی است و زیرساخت تازه‌ای ساخته نشد. گارد `sample_tickets` با تأیید هیروشی (۲۰۲۶-۱۲-۲۵، گزینه ۱) به‌صورت همان یک خط گارد در `database/seeders/tickets.rs` اضافه شد، بدون هیچ تغییر رفتار تیکت؛ تیکت‌ها همچنان متوقف‌اند. بخش ۹ (همگام‌سازی با upstream) با این تسک کامل و بسته شد: ۶ از ۶. تست‌ها: readiness در `tests/api.rs` و تست‌های واحد شکل 503 و گارد سیدر (۳ تست تازه؛ مجموع ۳۵۳)، clippy و fmt تمیز
- [x] همگام‌سازی با upstream، پی‌گیری #2448 — شاخه کوکی سشن در logout API (h-dashboard ‏#2448، کامیت upstream ‏c6a8d009): ‏`POST /api/v1/logout` حالا علاوه بر Bearer با کوکی سشن وب هم کار می‌کند و تنها مسیر v1 با استک سشن است (هیچ مسیر دیگری با کوکی احراز نمی‌شود). شاخه Bearer مثل قبل کل خانواده توکن را باطل می‌کند، بدون CSRF و بدون `Clear-Site-Data` (کلاینت native داده مرورگری ندارد)؛ Bearer ارائه‌شده ولی نامعتبر/بدشکل همان 401 عمومی `AUTH_UNAUTHENTICATED` است و به کوکی fallback نمی‌کند و سشن را نمی‌بندد. شاخه کوکی (بدون Bearer) سشن وب را دقیقاً مثل خروج وب می‌بندد (`auth.logout()`، ابطال remember) و پاسخ `Clear-Site-Data: "cache"` دارد — هدر فقط وقتی سشنی بسته شده باشد می‌آید. هر دو اعتبار با هم (حتی از دو حساب متفاوت) هم خانواده را باطل می‌کند هم سشن را می‌بندد، با یک ردیف activity log برای هر حساب خاتمه‌یافته. هر وقت سشنی بسته شود CSRF لازم است (همان `PreventRequestForgery` فریم‌ورک؛ بدون اثبات CSRF پاسخ 419 با کد تازه `CSRF_TOKEN_MISMATCH` در پاکت ADR-2 است و هیچ اعتباری دست نمی‌خورد)؛ کلاینت Bearer خالص کوکی سشن نمی‌فرستد و هرگز با CSRF مسدود نمی‌شود. شکل پاسخ هر دو شاخه همان `200 {message}` خودمان ماند (upstream ‏204 می‌دهد؛ عمداً پذیرفته نشد)، سقف نرخ همان بودجه ۶۰ در دقیقه هر کاربر است و کاربر `must_change_password` در هر دو شاخه می‌تواند خارج شود. شکاف قرارداد: قراردادهای مشترک در f4a3254 (identity-authentication-and-sessions ‏v0.8) فقط logout با Bearer را مستند کرده‌اند و شاخه کوکی و `Clear-Site-Data` در آن‌ها نیست — شکاف صریح ثبت شد و رفتار طبق upstream پیاده شد، بدون واگرایی بی‌صدا؛ `contracts/openapi.yaml` و تست قرارداد به‌روز شدند. تست‌ها در `tests/api_auth.rs` و `tests/api_must_change_password.rs` و `tests/api_contract.rs` (۷ تست تازه؛ مجموع ۳۶۰ تست)، clippy و fmt تمیز
- [x] ارتقای پله‌ای Laravel Rust، پله ۱ از ۴ — `laravel-rust` از 0.1.4 به 0.2.0 (`Cargo.toml` نسخه `"0.2"`)؛ تنها تغییر شکننده‌ی 0.2 اعمال شد: ماکروی `migrations!` از داخل `configure()` به اعلان سطح ماژول در `src/app.rs` منتقل شد (`laravel::db::migrations!(fn migrations = "database/migrations");` + `.with_migrations(migrations())`) و `schema!` دست‌نخورده ماند. هیچ رفتار خارجی API/وب عوض نشد (endpoint، کد خطا، envelope، scope؛ PLANNED همچنان ۰)؛ ۳۶۰ تست سبز، clippy و fmt و بررسی فرانت‌اند تمیز، مایگریشن‌ها از صفر روی Postgres محلی اعمال شدند. پله‌های 0.3 تا 0.5 تسک‌های جدا هستند
- [x] ارتقای پله‌ای Laravel Rust، پله ۲ از ۴ — `laravel-rust` از 0.2.0 به 0.3.0 (`Cargo.toml` نسخه `"0.3"`)؛ تغییرات شکننده‌ی 0.3 اعمال شدند: حذف sqlx و یکدست‌شدن API دیتابیس (`AnyTransaction` به `Transaction` در ۱۲ مایگریشن، از جمله مایگریشن تیکت‌ها فقط به‌صورت مکانیکی و بدون تغییر اسکیما/رفتار؛ تیکت‌ها همچنان متوقف‌اند) و CSRF فریم‌ورک که حالا به‌جای 419 پاسخ 403 با خطای `TokenMismatch` و هدر `X-CSRF-Error: token-mismatch` می‌دهد. قرارداد خارجی API حفظ شد: شاخه کوکی `POST /api/v1/logout` همچنان 419 با کد `CSRF_TOKEN_MISMATCH` در پاکت ADR-2 می‌دهد (میدل‌ور logout خطای فریم‌ورک را ترجمه می‌کند؛ OpenAPI و PLANNED=۰ بدون تغییر)، ولی شکست CSRF در وب (غیر API) حالا همان 403 فریم‌ورک است — تغییر اجباری فریم‌ورک؛ قراردادهای مشترک درباره وضعیت CSRF ساکت‌اند و این گپ/تصمیم صریح ثبت شد. `spatie-laravel-permission` از 0.1.2 به 0.1.5 رفت چون نسخه‌های قدیمی‌تر خودشان `AnyTransaction` حذف‌شده را import می‌کردند و روی 0.3 کامپایل نمی‌شدند (0.1.5 اولین نسخه سازگار با 0.3 است؛ `spatie-laravel-package-tools` هم به حداقل لازم 0.1.8 رسید) و در `Cargo.lock` دقیقاً یک نسخه `laravel-rust` ‏(0.3.0) هست. رفتارهای تازه 0.3 بررسی شدند: پارامتر بدون تایپ Postgres (الگوی concat خام در کد نیست؛ جستجوها query builder تایپ‌دارند و تست‌ها سبزند)، 404/405 جیسونی API (fallback و پاکت خطا حفظ شدند)، بستن اتصال بیکار بعد از ۷۵ ثانیه و 413 برای JSON خیلی بزرگ (فقط یادداشت، بدون تغییر قرارداد). ۳۶۰ تست سبز، clippy و fmt و بررسی فرانت‌اند تمیز، ۱۴ مایگریشن از صفر روی Postgres محلی (۳۵ جدول). پله‌های 0.4 و 0.5 تسک‌های جدا هستند
- [x] ارتقای پله‌ای Laravel Rust، پله ۳ از ۴ — `laravel-rust` از 0.3.0 به 0.4.0 (`Cargo.toml` نسخه `"0.4"`)؛ تغییرات شکننده‌ی 0.4 اعمال شدند: قواعد اعتبارسنجی `one_of` حالا آرایه می‌گیرند (هر ۱۳ سایت به فرم `one_of([...])` رفتند: `admin.rs` ‏۵، `personnel.rs` ‏۴، `units.rs` ‏۲، `admin_roles.rs` ‏۲، از جمله فرم‌های `each(one_of([...]))`؛ `not_one_of`/`contains`/`doesnt_contain`/`required_if` در کد نیستند) و امضای `RequestGuard::user` از `&Request` به `&mut Request` رسید (`ApiTokenGuard` در `src/support/api_tokens.rs`). بقیه‌ی موارد راهنمای 0.4 در این کد موضوعیت ندارند و با grep بررسی شدند: ULID (استفاده‌ای نیست؛ ذخیره‌سازی حروف کوچک اثری ندارد)، `scope_bindings`/بایندینگ تو در توی scoped (نیست)، `S3Disk`/`TypesenseEngine` (استفاده نمی‌شوند) و `load_where` (نامی در مدل‌ها نیست). تغییر رفتاری اجباری فریم‌ورک: کوکی‌های remember-me صادرشده با نسخه‌های قبل از 0.4 دیگر کار نمی‌کنند (0.4 تاریخ انقضای داخل کوکی را چک می‌کند و کوکی‌های قدیمی آن را ندارند)؛ کاربری که «مرا به خاطر بسپار» را زده بود بعد از انقضای سشن باید دوباره وارد شود — قراردادهای مشترک درباره قالب کوکی remember ساکت‌اند و این گپ/تصمیم صریح ثبت شد، بدون راه‌حل جایگزین. قابلیت‌های تازه 0.4 (رویدادهای احراز هویت، throttling داخلی ورود، unique jobs و مانند آن) فعال یا جایگزین نشدند. `spatie-laravel-permission` روی همان 0.1.5 ماند چون با 0.4 کامپایل می‌شود (محدوده‌اش `>=0.3.0, <1.0` است؛ برخلاف پله 0.3 ارتقایی لازم نبود) و `spatie-laravel-package-tools` هم 0.1.8 ماند؛ مثل پله‌های قبل `cargo update` نسخه دوم و تازه‌تری (0.6.0) برای spatie حل کرد که با `cargo update -p laravel-rust@0.6.0 --precise 0.4.0` برگردانده شد تا در `Cargo.lock` دقیقاً یک نسخه `laravel-rust` ‏(0.4.0) باشد. هیچ رفتار خارجی API/وب عوض نشد (endpoint، کد خطا، envelope، scope؛ OpenAPI و PLANNED=۰ بدون تغییر) و هیچ فایل تیکت دست نخورد؛ تیکت‌ها همچنان متوقف‌اند. ۳۶۰ تست سبز، clippy و fmt و بررسی فرانت‌اند تمیز، ۱۴ مایگریشن از صفر روی Postgres محلی (۳۵ جدول). پله 0.5 تسک جداست
- [x] ارتقای پله‌ای Laravel Rust، زیرگام ۴ از ۶ — `laravel-rust` از 0.4.0 به 0.5.0 (`Cargo.toml` نسخه `"0.5"`)؛ هر سه تغییر شکننده‌ی 0.5 در این کد موضوعیت ندارند و با grep بررسی شدند: `queue::dispatch` حالا `Option` برمی‌گرداند (هیچ dispatchای در کد نیست)، `retry_on_lost_connection` حذف شده (استفاده‌ای نبود) و `config::app::App` دو فیلد `locale`/`fallback_locale` گرفته (struct literalای از آن ساخته نمی‌شود)، پس هیچ تطبیق کامپایلی لازم نبود. localization داخلی 0.5 فعال نشد: پوشه `lang/` و `APP_LOCALE` نداریم، locale پیش‌فرض `en` می‌ماند و پیام‌های فارسی validation همان متن‌های صریح قبلی‌اند، بدون فایل ترجمه. دو تغییر رفتاری فریم‌ورک ثبت شد: (۱) retry خودکار نوشتن دیتابیس بعد از قطع اتصال (فقط بیرون تراکنش؛ نوشتن‌های نباید-تکرارشونده یا داخل تراکنش‌اند — ثبت پرسنل/واحد، سرویس کاربر/نقش، صدور/تازه‌سازی توکن — یا unique index دارند — کد ملی، `token_hash`، سه‌تایی idempotency، `user_units` و مانند آن — پس اسکیما عوض نشد؛ تنها باقیمانده‌ی بدون unique ردیف‌های audit ورود/خروج و نام‌های مرجع سیدرها هستند که تکرارشان حالت دامنه را خراب نمی‌کند و صریح ثبت شد) و (۲) سقف نرخ ورود برای IPv6 حالا شبکه `/64` را یک بازدیدکننده می‌شمارد: کلیدهای ورود وب و API طبق راهنمای ارتقا از `request.ip()` به `request.ip_network()` رفتند (IPv4 بدون تغییر؛ IP کامل در audit می‌ماند). `spatie-laravel-permission` روی همان 0.1.5 ماند چون با 0.5 کامپایل می‌شود (محدوده‌اش `>=0.3.0, <1.0` است؛ ارتقا به 0.1.9 لازم نبود) و `spatie-laravel-package-tools` هم 0.1.8 ماند؛ مثل پله‌های قبل `cargo update` نسخه دوم و تازه‌تری (0.6.0) برای spatie حل کرد که با `cargo update -p laravel-rust@0.6.0 --precise 0.5.0` برگردانده شد تا در `Cargo.lock` دقیقاً یک نسخه `laravel-rust` ‏(0.5.0) باشد. قراردادهای مشترک (f4a3254) درباره این دو رفتار فریم‌ورک ساکت‌اند و گپ صریح ثبت شد؛ endpoint و کد خطا و envelope و scope و OpenAPI و PLANNED=۰ بدون تغییر و هیچ فایل تیکت دست نخورد؛ تیکت‌ها همچنان متوقف‌اند. ۳۶۰ تست سبز، clippy و fmt و بررسی فرانت‌اند (types/check/build) تمیز، ۱۴ مایگریشن از صفر روی Postgres محلی (۳۵ جدول). زیرگام‌های 0.6 و 0.7 تسک‌های جدا هستند
- [x] ارتقای پله‌ای Laravel Rust، زیرگام ۵ از ۶ — `laravel-rust` از 0.5.0 به 0.6.0 (`Cargo.toml` نسخه `"0.6"`)؛ تغییرات شکننده‌ی 0.6 با grep بررسی شدند: قواعد تازه‌ی جمع/مفرد انگلیسی (نام جدول پیش‌فرض و پارامتر resource route) در این کد اثری ندارند — همه مدل‌ها نام جدول صریح دارند جز `ActivityLog` که جمع منظم `activity_logs` در هر دو قاعده یکی است، و `.constrained()` و `resource!` و `.plural()`/`.singular()` در کد نیستند، پس هیچ جدول یا مایگریشنی عوض نشد؛ `isolation_lock_expires_at` و `RelationCount` و `token_can` دستی و فیلد `two_factor` و struct literalهای کانفیگ (`S3Disk`/`Mail`/`Anthropic`/`Cloud`) و تایپ‌های AI SDK در کد نیستند؛ قانون `distinct` روی فیلدهای لیستی است و معتبر می‌ماند؛ ستون‌های `ip_address` از قبل `string(45)` هستند پس پیش‌فرض تازه‌ی `inet` در Postgres اعمال نمی‌شود. تغییر اصلی رفتاری: throttling ورود در 0.6 پیش‌فرض روشن است — `Auth::attempt`/`validate` پنج تلاش در دقیقه برای هر حساب و شبکه کلاینت می‌شمارند و `validate` هیچ راهی برای تنظیم یا خاموش‌کردن آن ندارد — پس ورود وب دیگر `Auth::validate` صدا نمی‌زند و اعتبارنامه را دقیقاً مثل ورود API دستی چک می‌کند (جستجوی کاربر با کد ملی، `hash::check`، چک dummy-hash برای حساب ناشناخته، رد حساب soft-deleted، ارتقای هش در صورت نیاز) تا همان دو بودجه‌ی خودمان (۵ تلاش ناموفق در دقیقه، جدا برای IP و حساب، پاسخ 429 و رویداد lockout) تنها limiter بمانند و رفتار خارجی ورود وب و API (از جمله `RATE_LIMITED` و `Retry-After` در API) عوض نشود؛ ثبت صریح: رویداد داخلی `CredentialsValidated` فریم‌ورک دیگر صادر نمی‌شود (شنونده‌ای نداشت) و حساب حذف‌شده با رمز درست دیگر ارتقای هش نمی‌گیرد، مثل ورود API. توکن دسترسی شخصی و احراز هویت دو مرحله‌ای 0.6 فعال نشدند: توکن‌های دستی `api_tokens` می‌مانند و 2FA نداریم. `spatie-laravel-permission` روی همان 0.1.5 ماند چون با 0.6 کامپایل می‌شود (محدوده‌اش `>=0.3.0, <1.0` است) و `spatie-laravel-package-tools` هم 0.1.8 ماند؛ برخلاف پله‌های قبل `cargo update` نسخه دوم تازه‌تری برای spatie حل نکرد و در `Cargo.lock` دقیقاً یک نسخه `laravel-rust` ‏(0.6.0) هست. قراردادهای مشترک (f4a3254) درباره throttling داخلی فریم‌ورک ساکت‌اند و این تصمیم صریح ثبت شد؛ endpoint و کد خطا و envelope و scope و OpenAPI و PLANNED=۰ بدون تغییر و هیچ فایل تیکت دست نخورد؛ تیکت‌ها همچنان متوقف‌اند. ۳۶۰ تست سبز، clippy و fmt و بررسی فرانت‌اند (types/check/build) تمیز، ۱۴ مایگریشن از صفر روی Postgres محلی (۳۵ جدول). زیرگام 0.7 تسک جداست و بعد از آن روی 0.7 می‌ایستیم
- [x] ارتقای پله‌ای Laravel Rust، زیرگام ۶ از ۶ — `laravel-rust` از 0.6.0 به 0.7.0 (`Cargo.toml` نسخه `"0.7"`) و توقف روی 0.7 تا پایان برنامه‌ریزی Records + Audit؛ 1.0 تصمیم جداگانه‌ای در آینده است و در این گام انجام نشد. تنها تغییر شکننده‌ی 0.7 در این کد موضوعیت ندارد و با grep بررسی شد: `config::app::App` فیلد تازه‌ی `asset_url` گرفته ولی هیچ struct literalای از `App` در `src/`/`tests/` ساخته نمی‌شود، پس هیچ تطبیق کامپایلی لازم نبود. تغییرات رفتاری 0.7 هم بررسی شدند: `ASSET_URL` در `.env.example` و compose و Dockerfile نیست و تنظیم نشده، پس assetهای Vite مثل قبل از همان مسیر محلی لود می‌شوند (اگر روزی در محیط production تنظیم شود، assetها از آن URL لود خواهند شد — یادداشت صریح برای deploy)؛ `SQS_REGION` تنظیم نشده و در کد/کانفیگ نیست، پس اتصال SQS مثل قبل از `AWS_DEFAULT_REGION` استفاده می‌کند؛ قابلیت‌های AI (فایل در مکالمه، ارسال فایل به providerهای OpenAI-compatible، فیلتر دامنه‌ی web search)، جستجوی Typesense/Meilisearch با فیلتر null و `workflow:recover` در این کد استفاده نمی‌شوند (featureهای `database-postgres,redis,sqs` بدون تغییر؛ مدل `Attachment` تیکت‌ها ربطی به AI ندارد)؛ به‌روزرسانی اختیاری skillهای agent در `.agents/skills` انجام نشد و skillهای فعلی دست‌نخورده ماندند. موارد changelog هم بررسی شدند: `.env` حالا پیش از ساخته‌شدن اپ در محیط پروسه لود می‌شود (در کد خواندن مستقیم env در providerها نیست)، کلاینت HTTP فریم‌ورک HTTP/2 می‌گیرد (کلاینت HTTP خروجی در کد نیست)، `json_contains` و `PreventStaleDatabaseReads` و کش دیتابیس با کلید بلند و اصلاح `belongs_to_many` فیلترشده در مسیرهای فعلی اثری ندارند (تست‌ها سبزند)، و اصلاح‌های MySQL/SQLite موضوعیت ندارند چون دیتابیس Postgres است. `spatie-laravel-permission` روی همان 0.1.5 ماند چون با 0.7 کامپایل می‌شود (محدوده‌اش `>=0.3.0, <1.0` است) و `spatie-laravel-package-tools` هم 0.1.8 ماند؛ `cargo update -p laravel-rust` نسخه دوم تازه‌تری برای spatie حل نکرد و نیازی به pin-back نبود، در `Cargo.lock` دقیقاً یک نسخه `laravel-rust` ‏(0.7.0) هست (`laravel-vite-rust` همراه فریم‌ورک 0.1.1 به 0.1.2 رفت). قراردادهای مشترک (f4a3254) درباره این رفتارهای فریم‌ورک ساکت‌اند و گپ صریح ثبت شد؛ endpoint و کد خطا و envelope و scope و OpenAPI و PLANNED=۰ بدون تغییر و هیچ فایل تیکت دست نخورد؛ تیکت‌ها همچنان متوقف‌اند. ۳۶۰ تست سبز، clippy و fmt و بررسی فرانت‌اند (types/check/build) تمیز، ۱۴ مایگریشن از صفر روی Postgres محلی (۳۵ جدول). روی 0.7 می‌ایستیم تا برنامه‌ریزی Records + Audit تمام شود
- [x] سوابق + ممیزی (Records + Audit)، تسک ۱ از ۱۲ — قرارداد اول: OpenAPI و واژگان (بدون handler و بدون تغییر رفتار خارجی جز صدور واژگان): دقیقاً ۱۱ عملیات PLANNED در `contracts/openapi.yaml` (`GET /api/v1/audit-events` و `/{id}` تسک ۶/۱۲؛ `GET/POST /api/v1/records` و `GET /api/v1/records/{id}` تسک ۹/۱۲؛ `PATCH /api/v1/records/{id}` و `POST .../archive|restore|transfer-ownership|assign` تسک ۱۰/۱۲؛ `GET /api/v1/records/{id}/history` تسک ۱۱/۱۲) با `x-planned`/`x-implementation-task`، schemaهای دقیق رکورد عمومی (نوع مرجع `general`، مالک/ایجادکننده/واحد ثبت/واحد موضوع/مسئول مستقل، نسخه از ۱) و رویداد ممیزی، گیت‌های ability+permission، یک شکل pagination و صفر `n_code` در مسیرها؛ خروجی/نگهداری ممیزی تعویق صریح است و PLANNED هم نیست (شکاف ۹). هشت کد خطای قابل دسترس از این عملیات به فهرست بسته ADR-2 اضافه شد (`RECORD_NOT_FOUND` 404 یکسان خارج از اسکوپ، `RECORD_VERSION_CONFLICT` 409، `RECORD_ARCHIVED` 409، `RECORD_SCOPE_REQUIRED` 422، `RELATED_UNIT_OUT_OF_SCOPE` 403، `AUDIT_EVENT_NOT_FOUND` 404 یکسان، `AUDIT_ACCESS_DENIED` 403، `AUDIT_FILTER_INVALID` 422)؛ `AUDIT_EXPORT_NOT_ALLOWED`/`AUDIT_RETENTION_RESTRICTS_ACCESS` صادر نمی‌شوند و `RECORD_HAS_DEPENDENCIES` (بدون عملیات حذف فیزیکی)، `RECORD_STATE_RESTRICTS_CHANGE` (بدون وضعیت منتشرشده) و `OWNERSHIP_CHANGE_NOT_ALLOWED`/`ASSIGNMENT_CHANGE_NOT_ALLOWED` (رد گیت همان `AUTH_FORBIDDEN` می‌ماند) با تصمیم صریح موکول‌اند. `If-Match` ویرایش رکورد الزامی و نسخه‌محور است (نبودش 422 با `errors.if_match`، کهنه‌اش 409 — انحراف عمدی از 412 نقش‌ها، شکاف ۱۱) و `Idempotency-Key` روی `POST /records` است؛ دید رکورد `manage_records` + یکی از واحد ثبت/موضوع/مالک واحدی داخل واحدهای قابل دسترس است و رکورد بدون واحد فقط برای مالک شخصی/ایجادکننده/مسئول خودش، بدون میان‌بُر admin (شکاف ۱۲). سه مجوز تازه `view_audit`/`manage_records`/`transfer_record_ownership` فقط به نقش admin سید می‌شوند (انحراف صریح از برابری ۱۸ مجوز h-dashboard؛ حالا ۲۱ مجوز) و abilityهای تضعیف‌کننده `audit:read`، `records:read`+`records:write` و `records:transfer` فقط از مجوز متناظر صادر می‌شوند (login/refresh از همان `api_token_abilities`)؛ انتقال مالکیت گیت دوگانه است (`records:write`+`records:transfer` با هر دو مجوز) تا مجوز ویژه جای دید رکورد را نگیرد. تست قرارداد PLANNED را دقیقاً همین ۱۱ عملیات pin می‌کند و مسیرهای PLANNED هنوز 404 پاکت ناشناخته می‌دهند
- [x] سوابق + ممیزی (Records + Audit)، تسک ۲ از ۱۲ — مایگریشن تکامل Audit روی `activity_logs` (فقط schema، بدون handler و بدون تغییر رفتار خارجی جز تضمین append-only): مایگریشن رو به جلوی `000014` همان جدول موجود را درجا به جدول Audit عمومی تکامل می‌دهد (جدول موازی و rename نیست؛ DTO و مسیرهای خواندن فعلی نشکستند) و ستون‌های `actor_type` (`user|system|service`، پیش‌فرض `user`)، `outcome` (`SUCCESS|DENIED|FAILURE`، پیش‌فرض `SUCCESS`)، `request_id` و `authority_context` nullable، `changes` نرمال‌شده `[{field, before, after}]` (پیش‌فرض `[]`؛ `old_values`/`new_values` برای سازگاری ماندند)، `occurred_at`/`recorded_at` (پیش‌فرض `now()`) و snapshot دید `visibility` (`global|units|hidden`، پیش‌فرض fail-closed برابر `hidden`؛ قرارداد Audit مقدارهای visibility را نام نمی‌برد و واژگان ثبت‌شده برنامه‌ریز ماند) + `visibility_unit_ids` را با CHECK و NOT NULL اضافه می‌کند. پیش‌فرض‌های دیتابیس عمدی‌اند تا نویسنده‌های فعلی (listenerهای auth و سرویس کاربر/نقش) تا مهاجرت به نویسنده واحد در تسک ۵ بدون تغییر کار کنند؛ ردیف‌هایی که در این فاصله نوشته شوند `visibility='hidden'` می‌گیرند و این تقریب موقت fail-closed صریح ثبت شده، بدون trigger درج یا منطق پنهان جبران‌کننده. Backfill ردیف‌های قدیمی در همان مایگریشن و قبل از trigger انجام شد: `actor_type='user'` و `outcome='SUCCESS'`، زمان‌ها از `created_at`، `request_id`/`authority_context` برابر null، `changes` فقط وقتی هر دو old/new آبجکت jsonb هستند (اجتماع کلیدها، کلید غایب null، کلیدهای حساس password/token/secret/کد ملی و هم‌خانواده‌های ماسک‌سازی در تمام عمق حذف‌شده، وگرنه `[]`) و snapshot دید با قواعد فعلی `scoped_page` روی داده امروز (Role/Permission سراسری، subject کاربر از `persons.u_id` و `user_units` شامل soft-deleted، بدون subject از actor، ناشناخته/بدون واحد/actor غایب پنهان) — تقریب ردیف‌های قدیمی صریح است. ایندکس‌ها `(type, created_at)` (برنامه آن را `(action, created_at)` نامیده بود ولی ستون `type` است و rename نشد)، `(subject_type, subject_id, created_at)`، `(request_id)` و `(outcome, created_at)` کنار ایندکس موجود `(user_id, created_at)`؛ trigger دیتابیس `BEFORE UPDATE OR DELETE` هر UPDATE/DELETE روی `activity_logs` را رد می‌کند (append-only) و در نتیجه حذف فیزیکی کاربری که ردیف Audit دارد — از جمله پاک‌سازی حساب soft-deleted در حذف پرسنل — هم بسته می‌شود چون `ON DELETE SET NULL` خودش UPDATE روی ردیف Audit می‌خواهد؛ FK برای دورزدن آن عوض نشد. مدل `ActivityLog` فیلدهای تازه را تایپ‌شده دارد (factory ندارد)، PLANNED همچنان دقیقاً ۱۱ است، مایگریشن از صفر (۱۵ مایگریشن، ۳۵ جدول) و ارتقا روی دیتای قدیمی نمونه هر دو روی Postgres محلی اثبات شدند و ۳۶۵ تست سبز است
- [x] سوابق + ممیزی (Records + Audit)، تسک ۳ از ۱۲ — نویسنده واحد Audit در `src/support/audit_writer.rs` (بدون handler/endpoint تازه و بدون مهاجرت نویسنده‌های فعلی؛ آن تسک ۵ است و ردیف‌های نویسنده‌های فعلی تا آن زمان همچنان `visibility='hidden'` پیش‌فرض دیتابیس را می‌گیرند): رجیستری تایپ‌شده `AuditAction` مرجع واحد کدهای `type` است — ۲۱ کد فعلی دقیقاً حفظ شدند (`login`، `logout`، `password_change`، `user.*` شامل انتساب/اعطا، `role.*`، `permission.*`) و ۸ کد تازه با قالب نقطه‌ای در همین تسک تعریف شدند ولی هنوز هیچ نویسنده‌ای آن‌ها را صادر نمی‌کند (`identity.login_failed` تسک ۵، `audit.read` تسک‌های ۶ و ۷، `record.created|updated|archived|restored|ownership_transferred|assigned` تسک‌های ۹ تا ۱۱)؛ Action ناشناخته رد می‌شود و خام نوشته نمی‌شود و توضیح فارسی فقط از رجیستری می‌آید. Actor فقط از زمینه احرازشده داخلی ساخته می‌شود (`authenticated(&User)`؛ هیچ سازنده‌ای از شناسه خام یا ورودی کلاینت نیست و جعل actor ممکن نیست) و `system`/`service` فقط از سازنده‌های داخلی صریح با منشأ لفظی زمان کامپایل می‌آیند؛ `authority_context` فقط نقش/مجوز مؤثر اعتبارسنجی‌شده یا منشأ سیستمی است (تفویض واقعی هنوز نیست، شکاف ۱) و هرگز secret/token در آن نمی‌آید. outcome تایپ‌شده `SUCCESS|DENIED|FAILURE`، `recorded_at` همیشه ساعت خود نویسنده و `request_id` فعلاً فقط ورودی داخلی اختیاری اعتبارسنجی‌شده است (middleware تسک ۴). `changes` به `[{field, before, after}]` نرمال می‌شود با allowlist فیلد در تمام عمق و حذف کلید حساس در تمام عمق (password/token/secret/کد ملی کامل/تلفن/ایمیل/تاریخ شناسایی‌کننده و `settings`؛ استثنای بولی `must_change_password` حفظ شد و فیلدهای پرچمی فقط مقدار بولی نگه می‌دارند) و `old_values`/`new_values` با همان داده پاک‌سازی‌شده برای سازگاری DTO پر می‌شوند. snapshot دید هنگام نوشتن با همان قواعد `scoped_page`/backfill است (Role/Permission سراسری، subject کاربر از `persons.u_id` و `user_units` شامل soft-deleted، بدون subject از واحدهای actor، ناشناخته/بدون واحد/Record تا تعریف قاعده‌اش در تسک‌های ۸ تا ۱۱ پنهان fail-closed) و بعداً بازمحاسبه نمی‌شود. نوشتن در تراکنش فراخواننده و fail-closed است: نویسنده اتصال/کامیت جدا ندارد، rollback فراخواننده ردیف را هم برمی‌گرداند، خطای نویسنده عملیات حساس را متوقف می‌کند و هیچ مسیر update/delete در سرویس نیست. نویسنده‌های فعلی، DTO و مسیرهای خواندن دست‌نخورده‌اند، PLANNED همچنان دقیقاً ۱۱ است و ۳۷۹ تست سبز است (۹ واحد + ۵ یکپارچه تازه در `tests/audit_writer.rs`)
- [x] سوابق + ممیزی (Records + Audit)، تسک ۴ از ۱۲ — شناسه هم‌بستگی درخواست (`X-Request-Id`، قرارداد Audit بند AUD-07): یک middleware سراسری واحد (`add_request_id` در `src/http/middleware/request_id.rs`، بیرونی‌ترین لایه در `src/app.rs`) هم مسیرهای وب و هم `/api/v1/*` را پوشش می‌دهد و ترتیب لایه‌های داخلی (احراز هویت ← محدودیت نرخ ← تغییر اجباری رمز ← گیت ability) دست‌نخورده می‌ماند؛ پاسخ‌های خطا هم هدر را دارند (API: ‏401/403/404/422/429، وب: ریدایرکت مهمان 302 و 403 و 404 و خطای CSRF، و health/readiness). قراردادهای مشترک نام هدر/قالب/سقف را مشخص نمی‌کنند و این‌ها پیش‌فرض محلی ثبت‌شده‌اند: مقدار ارسالی کلاینت فقط وقتی دقیقاً حفظ می‌شود که تنها مقدار هدر و معتبر باشد (۱ تا ۱۲۸ نویسه از `A-Za-z0-9._-` — همان قاعده نویسنده تسک ۳ که حالا یک تعریف واحد در `src/support/request_id.rs` دارد و نویسنده هم از همان استفاده می‌کند)؛ مقدار گمشده/خالی/بیش‌ازحد/نامعتبر/تکراری با UUID v4 تازه از CSPRNG سیستم‌عامل (`laravel::str::uuid`، بدون وابستگی تازه) جایگزین می‌شود و هرگز بازتاب داده نمی‌شود. شناسه فقط در هدر است و در بدنه پاکت خطای ADR-2 نمی‌آید، فقط برای هم‌بستگی است و روی احراز هویت/Idempotency/محدودیت نرخ اثری ندارد و کنار token/رمز/کد ملی کامل لاگ نمی‌شود. شناسه در زمینه پنهان هر درخواست می‌نشیند (`request_id::current()` تایپ‌دار) و نویسنده Audit آن را مصرف می‌کند: شناسه صریح داخلی برنده است، بدون آن شناسه زمینه درخواست و بیرون از درخواست null ثبت می‌شود؛ مهاجرت نویسنده‌های فعلی به نویسنده واحد تسک ۵ است و در این تسک دست نخوردند. در `contracts/openapi.yaml` هر عملیات هدر اختیاری درخواست و هر پاسخ مستند هدر پاسخ را دارد (`info.version` ‏1.3.0)، PLANNED همچنان دقیقاً ۱۱ است و endpoint تازه‌ای نیست. شکاف‌های صریح: فهرست مجاز CORS دست‌نخورده ماند (کلاینت مرورگر cross-origin فعلاً نمی‌تواند این هدر را بفرستد/بخواند). ۳۹۰ تست سبز است (۳ واحد + ۷ ویژگی در `tests/request_id.rs` + ۱ قرارداد تازه)

### نقش‌ها و مجوزها

با [`spatie-laravel-permission`](https://github.com/spatie/laravel-permission-rust)
(نسخه‌ی 0.1.2)؛ همان ۱۸ مجوز و ۴ نقش h-dashboard به‌علاوه سه مجوز سوابق+ممیزی (`view_audit`، `manage_records`، `transfer_record_ownership`؛ مجموع ۲۱ مجوز، فقط نقش admin)
(`PermissionSeeder.php` و `RoleSeeder.php`) با guard ‏`web` و بدون تیم.
سیدر: `laravel db:seed permissions` (یا همراه `laravel db:seed`)؛
اجرای دوباره امن است. کاربرِ سیدرِ تستی هیچ نقشی ندارد (fail-closed).
روت `/admin` پشت مجوز `manage_users` به `/admin/users` ریدایرکت می‌شود؛ مجوز ناشناس رد می‌شود، نه خطا.
جدول‌ها با PHP سازگارند (`label` و `created_at`/`updated_at` هم ساخته می‌شوند)
و `model_type` برابر `App\Models\User` است، پس PHP و Rust گرنت‌های هم را می‌خوانند.

### بخش پرسنلی

- **روت‌ها:** `/kargozini/persons` (لیست، ایجاد، ویرایش)؛ خواندن با مجوز
  `kargozini` یا `manage_personnel`، نوشتن (ایجاد/ویرایش/حذف) فقط با
  `manage_personnel`. مدیر واحد (نقش unit manager) هم به همه‌ی روت‌های
  پرسنلی می‌رسد.
- **مدل:** `Person` در `src/models/person.rs` با فیلدهای `phone`،
  `birth_date`، `hire_date` و `status` (`active` پیش‌فرض، `inactive`،
  `retired`) و رابطه با چهار جدول مرجع `tahsils`/`estekhdams`/`semats`/
  `radifs` (مایگریشن‌های `000005` و `000006`) و رابطه‌ی has-one با
  `User`؛ `PersonPolicy` کنار مدل است.
- **لیست:** جستجو با کد ملی/نام/نام خانوادگی (با نرمال‌سازی ارقام فارسی)،
  فیلتر بر اساس هر چهار مرجع، مرتب‌سازی با allowlist، صفحه‌بندی پیش‌فرض
  ۲۰ با گزینه‌های 10/20/50؛ هر ردیف نشان می‌دهد شخص حساب کاربری دارد یا نه.
- **فرم:** ایجاد/ویرایش با اعتبارسنجی — `n_code` دقیقاً ۱۰ کاراکتر، رقم
  کنترلی معتبر و یکتا؛ `f_name`/`l_name` الزامی؛ FKها باید موجود باشند؛
  `phone` حداکثر ۲۰ کاراکتر؛ تاریخ‌ها معتبر؛ `status` فقط
  `active|inactive|retired`. کد ملی در ویرایش تغییر نمی‌کند. صفحه‌ی
  ویرایش وضعیت حساب کاربری را فقط‌خواندنی نشان می‌دهد.
- **حذف:** حذف سخت است و با گیت `manage_personnel` انجام می‌شود؛ حذف
  شخصی که حساب کاربری فعال دارد به‌خاطر FK restrict ناموفق می‌ماند،
  اما حساب کاربری نرم‌حذف‌شده مانع حذف نمی‌شود.
- **سیدر نمونه:** `laravel db:seed sample_persons` شش شخص نمونه با کد
  ملی معتبر می‌سازد (اجرای دوباره امن است)؛ سیدر پیش‌فرض همان یک کاربر
  تستی لاگین می‌ماند و داده‌ی نمونه opt-in است.
- **تست‌ها:** `tests/personnel.rs` (مدل، policy، روت‌ها، فرم، لیست،
  حذف و سیدر نمونه).

انحراف‌های آگاهانه از h-dashboard:

1. اعتبارسنجی رقم کنترلی کد ملی در فرم پرسنل اعمال می‌شود (برخلاف
   h-dashboard) تا کد ملی‌ای ثبت نشود که صاحبش هرگز نمی‌تواند وارد شود.
2. ستون‌های FK چهار مرجع فعلاً nullable هستند و بعداً با یک مایگریشن
   follow-up به NOT NULL سفت می‌شوند.
3. ستون `u_id` (واحد) به بخش واحدها موکول شده است.

نکته‌ی soft-delete: در Laravel Rust 0.1.4 فیلتر خودکار soft-delete
وجود ندارد؛ بررسی `deleted_at IS NULL` برای حساب کاربری به‌صورت صریح
انجام می‌شود.

### API

فاز API-first (فاز ۴) کامل است: **۱۲ از ۱۲ تسک**. قرارداد منبع حقیقت
`contracts/openapi.yaml` است (OpenAPI 3.1) و کلاینت Dart از روی آن در
CI تولید و کامپایل می‌شود (`bash scripts/generate-api-client.sh` برای
تولید محلی؛ کلاینت فقط artifact است و commit نمی‌شود).

قراردادهای ثابت v1:

- **پاکت خطا:** همه خطاهای v1 دقیقاً `{message, code, errors?}` هستند
  (`errors` فقط در 422) با فهرست بسته codeها: `AUTH_INVALID_CREDENTIALS`،
  `AUTH_UNAUTHENTICATED`، `AUTH_FORBIDDEN`، `RESOURCE_NOT_FOUND`،
  `VALIDATION_FAILED`، `RATE_LIMITED` (با `Retry-After`)،
  `TOKEN_REFRESH_TOO_EARLY`، `CONFLICT`، `PRECONDITION_FAILED`،
  `SERVER_ERROR` (بدون جزئیات داخلی)، به‌علاوه از تسک ۲/۱۲ مدیریت
  کاربران و نقش‌ها: `STEP_UP_REQUIRED` و `PASSWORD_CHANGE_REQUIRED`
  (افزوده محلی rust-health) و `ROLE_NOT_FOUND`، `PERMISSION_NOT_FOUND`،
  `ROLE_ASSIGNMENT_CONFLICT`، `SCOPE_REQUIRED`، `SCOPE_INVALID`،
  `SCOPE_OUT_OF_AUTHORITY` و از تسک ۹/۱۲ `CURRENT_PASSWORD_INVALID` و
  `PASSWORD_POLICY_FAILED` (کدهای قرارداد مشترک identity).
- **صفحه‌بندی یک‌شکل:** `{data, meta:{current_page, per_page, total,
  last_page}, links:{first, last, prev, next}}`؛ `per_page` پیش‌فرض ۲۰،
  سقف ۱۰۰، مقدار نامعتبر 422 بدون clamp خاموش.
- **ماسک کد ملی:** `n_code` هرگز کامل برنمی‌گردد (۳ اول + ۲ آخر) و
  هرگز پارامتر مسیر نیست؛ در persons هم `phone`/`birth_date` عمداً در
  v1 نیست (کمینه‌سازی PII).
- **abilityها:** `units:read` (از `organization`)، `persons:read`
  (از `kargozini`/`manage_personnel`)، `tickets:read`/`tickets:write`
  (از مجوزهای تیکت) و از تسک ۲/۱۲ مدیریت کاربران و نقش‌ها
  `users:read`+`users:write` (فقط از `manage_users`) و
  `roles:read`+`roles:write` (فقط از `manage_roles`)؛ ability فقط
  محدودکننده است و permission اسپاتی تازه هم لازم است (هر دو نیمه؛
  تخصیص امتیاز گیت دوگانه هر دو جفت را می‌خواهد). توکن‌های صادرشده
  پیش از گسترش نگاشت، abilityهای جدید را تا login/refresh بعدی
  ندارند (refresh از permission فعلی بازسازی می‌کند؛ مهاجرت توکن
  نیست). scope سازمانی fail-closed است و خارج از scope همان 404
  یکسان `RESOURCE_NOT_FOUND` برمی‌گردد.
- **Idempotency-Key / If-Match:** `Idempotency-Key` روی
  `POST /users` رعایت می‌شود و با `POST /roles` برنامه‌ریزی‌شده
  است؛ `If-Match` روی `PUT /users/{id}` رعایت می‌شود (ETag کهنه
  412) و با ویرایش‌های نقش برنامه‌ریزی‌شده است.
- **چرخه عمر توکن:** عمر ۲۴ ساعت، refresh فقط در ۶۰ دقیقه آخر (چرخش
  با تشخیص reuse)، سقف ۱۰ توکن زنده برای هر کاربر، prune روزانه با
  grace ‏۲۴ ساعت بعد از انقضا.
- **CORS:** `CORS_ALLOWED_ORIGINS` (جدا با کاما)؛ پیش‌فرض خالی یعنی
  هیچ origin مرورگری مجاز نیست.

معیار خروج فاز (بخش ۷ طرح) — همه برقرار و با تست pin شده‌اند:

- [x] ۱۰۰٪ مسیرهای v1 در `contracts/openapi.yaml` با schema پاسخ و
  خطاهای قابل وقوع مستندند (تست قرارداد، بدون استثنا)
- [x] صفر پارامتر `n_code` در مسیرها
- [x] صفر عملیات بدون متادیتای دسترسی (`x-access` یا
  `x-required-abilities` + `x-required-permissions`)
- [x] تست منفی scope برای هر دو گروه units و persons موجود و سبز
- [x] invariant ‏abilities↔permissions برای ۱۰۰٪ مسیرها
- [x] کلاینت Dart تولیدشده از spec فعلی (شامل persons) در CI کامپایل
  می‌شود و spec هیچ exampleای با داده واقعی ندارد
- [x] همه تست‌ها سبز و clippy/fmt تمیز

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

### نصب با Docker (PostGIS + Nginx)

راهنمای کامل نصب **rust-health** روی سرور اوبونتو با
[PostGIS](https://postgis.net/) و Redis و Nginx — **همه در Docker**.
بر اساس
[راهنمای نصب h-dashboard (`install-guid.md`)](https://github.com/hiroshi-nakasaki/h-dashboard/blob/beta/install-guid.md)
و
[`docker-compose-pgsql-.yml`](https://github.com/hiroshi-nakasaki/h-dashboard/blob/beta/docker-compose-pgsql-.yml)
همان ریپو، با یک تفاوت مهم: در پروژه‌ی قبلی Nginx و PHP-FPM روی هاست
اوبونتو بودند و فقط PostGIS و Redis در Docker بودند؛ در rust-health چون
PHP-FPM نیست، **Nginx هم در Docker است و reverse proxy به اپ Rust
(باینری کامپایل‌شده، نه fastcgi) می‌کند**، و خود اپ هم یک کانتینر است.

تست‌شده روی: Ubuntu 22.04 / 24.04 با Docker Engine و Compose v2.

#### ۱. پیش‌نیازها

| جزء | نسخه |
|---|---|
| Docker Engine + Compose | v2 |
| Git | — |
| PostgreSQL | 16 **با PostGIS 3.4** (در Docker، ایمیج `postgis/postgis:16-3.4`) |
| Redis | 8.12.0 (در Docker، با رمز) |

روی هاست نیازی به Rust، Node یا PHP نیست — بیلد داخل Docker انجام
می‌شود.

#### ۲. دریافت کد

```shell
sudo adduser --disabled-password --gecos "" dashboard
sudo usermod -aG docker dashboard   # تا کاربر سرویس compose را مدیریت کند
sudo su - dashboard
git clone https://github.com/hiroshi-nakasaki/rust-health.git rust-health
cd rust-health
```

#### ۳. تنظیم محیط (`.env`)

```shell
cp .env.example .env
nano .env
```

مقادیر کلیدی:

```ini
APP_NAME=rust-health
APP_ENV=local            # برای نصب واقعی: production
APP_DEBUG=false          # در production حتماً false
APP_URL=http://127.0.0.1
APP_KEY=                 # در مرحله‌ی ۴ ساخته می‌شود

DB_DATABASE=rust_health
DB_USERNAME=rust_health
DB_PASSWORD=<redacted>

REDIS_PASSWORD=<redacted>
```

> **رمزها را قبل از اولین `up` عوض کنید.** `.env.example` یک قالب
> است: `DB_PASSWORD` و `REDIS_PASSWORD` با مقدار جای‌دار
> `change-me-before-first-up` در این ریپوی عمومی کامیت شده‌اند — آن‌ها
> را عمومی بدانید، نه رمز. هر دو را با مقدار خودتان جایگزین کنید.
>
> **دام Postgres:** مقدار `POSTGRES_PASSWORD` (همان `DB_PASSWORD`)
> فقط در **اولین init** والیوم `postgis_data` اعمال می‌شود. برای عوض
> کردن رمز روی والیوم موجود:
>
> ```shell
> docker compose exec postgis psql -U <user> -d <db> \
>   -c "ALTER USER <user> WITH PASSWORD '<new>';"
> ```
>
> همه‌ی پورت‌ها فقط روی **127.0.0.1** منتشر می‌شوند: Postgres،
> Redis، pgAdmin و خود Nginx از همین هاست در دسترس‌اند، نه از LAN.
> برای expose کردن عمدی یکی از آن‌ها، مپینگ را در کپی محلی خودتان به
> `0.0.0.0:<host>:<container>` تغییر دهید — آن تغییر را کامیت نکنید.

#### ۴. ساخت ایمیج و ساخت `APP_KEY`

```shell
docker compose build
docker compose run --rm --no-deps app ./rust-health key:generate --show
```

خروجی (`base64:...`) را در `.env` جلوی `APP_KEY` بگذارید. بدون کلید،
سشن و کوکی رمزگذاری‌شده کار نمی‌کنند.

#### ۵. بالا آوردن سرویس‌ها

```shell
docker compose up -d
docker compose ps   # صبر کنید تا rust-health-postgis بشود (healthy)
```

سرویس‌ها (`docker-compose.yml`):

| سرویس | چیست | پورت (فقط 127.0.0.1) |
|---|---|---|
| `app` | باینری Rust (`./rust-health`، روی `:8000`) | — (فقط Nginx به آن می‌رسد) |
| `nginx` | reverse proxy به `app:8000` (پیکربندی در `nginx.conf`) | `80` |
| `postgis` | `postgis/postgis:16-3.4` با healthcheck با `pg_isready` | `5432` |
| `redis` | `redis:8.12.0` با رمز | `6379` |
| `worker` | اختیاری (`--profile worker`) — `queue:work` | — |
| `pgadmin` | اختیاری (`--profile tools`) | `8082` |

#### ۶. مایگریشن و سید کاربر تستی

```shell
docker compose exec app ./rust-health migrate --force
docker compose exec app ./rust-health db:seed --force
```

`migrate --force` اگر دیتابیس `DB_DATABASE` هنوز ساخته نشده باشد،
خودش آن را می‌سازد. سیدر (`database/seeders/mod.rs`) یک شخص و یک کاربر
تستی می‌سازد:

| فیلد | مقدار |
|---|---|
| کد ملی (`n_code`) | `0012345679` |
| رمز عبور | `password` |

> این‌ها **فقط برای نصب غیر production** هستند و مقدارشان در ریپوی
> عمومی آمده است — هرگز با آن‌ها production را سید نکنید و آن رمز را
> جای دیگری استفاده نکنید. در نصب production (`APP_ENV=production`)
> سید را اجرا نکنید؛ مدیر سیستم را از قبل، خارج از باند، بسازید.

#### ۷. بررسی

```shell
curl -I http://127.0.0.1/login   # انتظار 200 — صفحه‌ی لاگین
curl -I http://127.0.0.1/up      # انتظار 200 — health check اپ
curl -I http://127.0.0.1/        # انتظار 302 به /login — مهمان به لاگین می‌رود
docker compose ps                # postgis باید healthy باشد، redis بالا باشد
docker compose logs -f app       # لاگ را هنگام لاگین از مرورگر ببینید
```

بعد با مرورگر به `http://127.0.0.1/login` بروید و با کد ملی تستی
(`0012345679`) و رمز `password` وارد شوید. فرم لاگین کد ملی می‌خواهد،
نه ایمیل: جدول `users` ستون ایمیل ندارد و لاگین با `n_code` + رمز عبور
است.

> نکته: مثل h-dashboard مسیر `/` پشت `auth` است: مهمان ۳۰۲ به
> `/login` می‌گیرد و کاربر لاگین‌شده صفحه‌ی Welcome را می‌بیند (مقصد
> بعد از لاگین). در h-dashboard کاربر لاگین‌شده از `/` به `/dashboard`
> می‌رود؛ وقتی داشبورد اضافه شد، این ریدایرکت هم اضافه می‌شود.

#### ۸. Queue worker و زمان‌بند (اختیاری در فاز ۱)

در فاز ۱ جاب صف‌شده‌ای نیست — لیسنر قفل لاگین فقط لاگ می‌نویسد — پس
worker به‌صورت پیش‌فرض خاموش است. وقتی فاز بعدی جاب صف کرد:

```shell
docker compose --profile worker up -d
```

زمان‌بند (در حال حاضر فقط `inspire` ساعتی) با یک کرون روی هاست:

```cron
* * * * * cd /home/dashboard/rust-health && docker compose exec -T app ./rust-health schedule:run >> /dev/null 2>&1
```

#### ۹. پیش از production

- `APP_ENV=production` و `APP_DEBUG=false` را در `.env` تأیید کنید —
  با debug روشن، خطاهای سرور جزئیاتشان را به همه نشان می‌دهند.
- رمزها (`DB_PASSWORD`، `REDIS_PASSWORD`، `APP_KEY`) را از مقدار
  قالب عوض کنید (مرحله‌ی ۳).
- **Trust proxies:** پشت Nginx، آدرس IP کلاینت که لاگین می‌بیند فعلاً
  IP کانتینر Nginx است، نه کاربر واقعی — پس محدودیت ۵ تلاش ناموفق در
  دقیقه، به‌جای هر IP، روی یک IP مشترک حساب می‌شود. پیش از production
  در `src/app.rs` این را اضافه کنید (شبکه‌ی Docker معمولاً
  `172.16.0.0/12` است):
  ```rust
  .with_middleware(|middleware, _| {
      middleware.trust_proxies(["172.16.0.0/12"]);
  })
  ```
- این راهنما TLS ندارد: پیش از expose کردن اپ به بیرون از localhost،
  TLS را جلوی این سرور terminate کنید (یا یک بلاک 443 به `nginx.conf`
  اضافه کنید).

#### عیب‌یابی

| علامت | علت | راه‌حل |
|---|---|---|
| `postgis` هیچ‌وقت healthy نمی‌شود | رمز یا والیوم خراب | `docker compose logs postgis`؛ اگر رمز را بعد از اولین init عوض کرده‌اید، `ALTER USER` مرحله‌ی ۳ را بزنید |
| خطای سشن/رمزگذاری بعد از لاگین | `APP_KEY` خالی یا اشتباه | مرحله‌ی ۴ را دوباره انجام دهید و `docker compose restart app` بزنید |
| `Vite manifest not found` | فرانت بیلد نشده | `docker compose build --no-cache app` و سپس `up -d` |
| خطای اتصال به دیتابیس | PostGIS هنوز بالا نیامده | صبر کنید تا healthy شود؛ `DATABASE_URL` در compose از روی `postgis` ساخته می‌شود |
| پورت 80 اشغال است | سرویس دیگری روی 80 است | مپینگ nginx را در کپی محلی به `127.0.0.1:<port>:80` تغییر دهید |

---

## English

**rust-health** is the Rust version of the health dashboard, based on
[h-dashboard](https://github.com/hiroshi-nakasaki/h-dashboard) (fork of
[asgarimehdi/h-dashboard](https://github.com/asgarimehdi/h-dashboard)),
built with [Laravel Rust](https://laravel.com/rust).

**Phase 1 scope: authentication with national code (کد ملی) only.**
Login uses a 10-digit `n_code` + password; there is no public registration.
Units, the mobile API and all other modules are out of scope for this
phase and come later (see the
[gradual migration RFC, Discussion #2069](https://github.com/asgarimehdi/h-dashboard/discussions/2069)).

**The next phase — roles and permissions — is done too** (see "Roles and
permissions" below).

### Status

- [x] Laravel Rust evaluation — suitable (`laravel-rust 0.1.4` beta)
- [x] Project skeleton and repository setup
- [x] Data model with national code
- [x] Login with national code + password
- [x] Login rate limiting and security
- [x] Session, logout and password change
- [x] Password-hash compatibility with existing h-dashboard users
- [x] Persian RTL login page
- [x] Tests + documentation
- [x] Roles and permissions with spatie/laravel-permission-rust (post-auth phase)
- [x] Personnel section (10 tasks) — persons migration (phone, birth_date, hire_date, status + indexes), tahsils/estekhdams/semats/radifs reference tables with seeders, Person model with relations, PersonPolicy and /kargozini/persons routes, list with search/filter/sort/pagination, create/edit form with validation, hard delete behind manage_personnel, account-link display, sample seeder + feature tests
- [x] Units section, steps 1–11 of 11 — unit tables + models (unit_types, unit_type_relationships, regions, units, hierarchy via recursive CTE), seeders (23 types, 30 relationships, 9 regions, 834 units), `persons.u_id` with the unit column/filter/search/sort in the personnel list and the tree picker in the form, `UnitPolicy` + the seven `/units` routes (list, create, store, edit, update, destroy, chart) behind `organization`, the units list handler + `units/Index` page (name search, type / region / parent / status filters, allowlisted sorting incl. `parent_name` via an aliased correlated subquery, pagination 20 with 10/20/50 options), the create/edit form with validation mirroring `saveUnit()` (required parent unless the root type, parent-type matrix, no cycles, root only for admins, ticket flag only with `manage_unit_tickets`), the `user_units` pivot (`role` responsible|staff, `is_primary`, partial unique index for one primary per user) with `User::units()` / `primary_unit()` / `set_primary_unit()` and the seeder derived from `persons.u_id`; saving a person with a unit sets that unit as the primary unit of their login account; organizational scope (step 8: memberships + active descendants, scoped lists/pickers, 403 scope checks, decision-12 region rule); delete + deactivate + ticket toggle (step 9: impact service counting children/persons/accounts, hard delete refused with the impact message, `set_inactive`, ticket toggle gated by `manage_unit_tickets`, list buttons with confirm); the org chart (step 10: scoped tree, search expanding the ancestors of its matches, detail panel with direct/descendant user counts and a 20-row roster); feature-test completion + documentation (step 11: personnel-list scope exclusion incl. NULL `u_id`, moving a unit to the root on update refused for non-admins, full checklist coverage in `tests/units.rs` / `tests/personnel.rs`)
- [x] API-first phase, task 1 of 12 — the `/api/v1` route skeleton (only the public `GET /api/v1/health`; no real endpoint yet) and the ADR-2 error envelope: every v1 error is exactly `{message, code, errors?}` (`errors` only on 422) with the closed code list (`AUTH_INVALID_CREDENTIALS`, `AUTH_UNAUTHENTICATED`, `AUTH_FORBIDDEN`, `RESOURCE_NOT_FOUND`, `VALIDATION_FAILED`, `RATE_LIMITED` with `Retry-After`, `TOKEN_REFRESH_TOO_EARLY`, `CONFLICT`, `PRECONDITION_FAILED`, `SERVER_ERROR` with no internal detail); web/Inertia errors and `/api/version` are untouched. Error type and renderer in `src/support/api_error.rs`, tests in `tests/api.rs`
- [x] API-first phase, task 2 of 12 — the `api_tokens` table and model (migration `000010`): only the SHA-256 hash is stored (`token_hash` unique, no plaintext column), `abilities` jsonb, `family_id` uuid for refresh rotation, required `expires_at` and nullable `last_used_at`/`rotated_at`/`revoked_at`, deleting a user cascades to their tokens. `ApiToken` model + factory in `src/models/api_token.rs`. Tests in `tests/api_tokens.rs`
- [x] API-first phase, task 3 of 12 — token service + guard (`src/support/api_tokens.rs`): issuing a 64-character opaque token from the OS CSPRNG (≈381 bits), plaintext returned once and never stored or logged, only its SHA-256 in the database; default 24-hour expiry and a fresh `family_id` per issue. Resolve checks expiry, revocation (`revoked_at`) and soft-deleted users explicitly; every failure (no header, malformed, unknown, expired, revoked, deleted user) is the same indistinguishable 401 `AUTH_UNAUTHENTICATED`; `last_used_at` is stamped on a successful resolve. The `RequestGuard` mounts via `Authenticate::via` on the `/api/v1` group and the current token (id + abilities) reaches handlers/middleware through the hidden request context (`api_tokens::current()`) — proven with the testing-only `GET /api/v1/_probe/authenticated` route and a real token; no real endpoint yet (login/me is task 5). Tests in `tests/api_token_guard.rs`
- [x] API-first phase, task 4 of 12 — ability + permission gate middleware: `api_token_abilities(user)` in `src/support/api_tokens.rs` is the single permission-to-ability mapping and issues only the v1 read abilities (`organization` -> `units:read`; `kargozini` or `manage_personnel` -> `persons:read`; no write abilities, no `notifications:*`), deterministically and without duplicates. The `require_api_access(ability, permissions)` middleware in `src/http/middleware/api_access.rs` requires BOTH the current token's ability and any one of the named Spatie permissions — an ability only attenuates, it never grants access by itself; missing either (including no current token under `acting_as`) is a 403 in the ADR-2 envelope with code `AUTH_FORBIDDEN`, and a wildcard (`*`) ability is not supported. The self-scoped routes (me/logout/refresh) do not use this gate. Proven end to end through the testing-only `GET /api/v1/_probe/gated/{units,persons}-read` routes with real tokens; no new production endpoint yet (login/me is task 5, units task 8). Tests in `tests/api_ability_gate.rs`
- [x] API-first phase, task 5 of 12 — the first real v1 endpoints in `src/http/handlers/api.rs`: public `POST /api/v1/login` (national code + password, Persian/Arabic digits normalized; throttle of 5 failed attempts a minute per IP and per account under keys separate from the web login, 429 with `Retry-After`; wrong password, unknown account — dummy hash for constant time — and soft-deleted account are all the same 401 `AUTH_INVALID_CREDENTIALS`; success is `{token, token_type: Bearer, expires_at, expires_in, abilities}` with abilities exactly the projection of current permissions, read-only, token name from optional `device_name` capped at 100 chars with default `api`, and a cap of 10 live tokens per user pruning the oldest in the issuing transaction), self-scoped `POST /api/v1/logout` (only the current token is revoked via `revoked_at`, answering `200 {message}`) and self-scoped `GET /api/v1/me` (exactly `{id, name, n_code masked to first three + last two digits, abilities of the current token, units with every user_units membership's role/is_primary}`; no raw roles/permissions and no full national code). The task-1 error probe and task-3 authenticated probe are removed and their envelope tests moved to the real endpoints; the gated probes stay until tasks 8 and 11 and 404 outside testing. Tests in `tests/api_auth.rs`
- [x] API-first phase, task 6 of 12 — refresh + reuse detection: self-scoped `POST /api/v1/token/refresh` with no ability gate, only in the last 60 minutes of the token's life (earlier: 400 `TOKEN_REFRESH_TOO_EARLY` and the current token stays valid; expired/invalid/missing: the same generic 401 `AUTH_UNAUTHENTICATED`). Rotation runs in one transaction locked on the current token's row: the replacement keeps the same `family_id` and `name`, its abilities are rebuilt from current permissions (never copied from the old row, v1 read abilities only), it expires in 24 hours, and the response is exactly login's shape; the old row is stamped `rotated_at` + `revoked_at` and kept. The live-token count is unchanged, the cap of 10 holds, and no other token is pruned. Presenting a rotated token again to any `/api/v1/*` route (detected in the guard's resolve, like h-dashboard #2176) is reuse: every still-active token of that family is revoked, the answer is the same generic 401 with no hint, and the structured log carries only token_id/user_id/family_id/timestamp; other families stay valid, and a logged-out token (only `revoked_at`) or an expired rotated token is not reuse. Two concurrent refreshes: one wins, the loser gets a clean 401 and the winner's token stays valid (the loser finds the row rotated only after taking the row lock, not at the guard; no grace window, no Idempotency-Key). A soft-deleted user and `acting_as` with no current token fail closed with 401. Tests in `tests/api_auth.rs`
- [x] API-first phase, task 7 of 12 — token lifecycle revocations + the general v1 rate limit: a successful web password change hard-deletes all of the user's API tokens (like h-dashboard's `tokens()->delete()`, not a `revoked_at` stamp) — immediately after `update_password`, which exposes no transaction hook to join; a failed change (wrong current password or a validation error) revokes nothing, the web session is untouched, and other users' tokens stay valid. The public `revoke_all_for_access_change(user)` in `src/support/api_tokens.rs` is the same hard delete, returns the deleted count, and is idempotent; there is no user/role management UI yet, so it stands ready and tested for future effective role/permission changes and permission delete/rename to call (neutral edits such as a role rename or a unit-only change must not). General rate limit: 60 requests a minute per user on authenticated `/api/v1/*` routes via the `require_api_rate_limit` middleware in `src/http/middleware/api_rate_limit.rs`, ordered auth -> rate limit -> ability gate (a 403 still counts; no token stays the generic 401, never a 429), keyed by user id so devices/tokens share one budget; login (its own throttle) and `GET /api/v1/health` are exempt. The 61st request is a 429 in the ADR-2 envelope with code `RATE_LIMITED` plus `Retry-After` and `X-RateLimit-*` headers, and allowed responses carry `X-RateLimit-Limit/Remaining` too (the framework token bucket: burst to 60, then capacity returns steadily). Tests in `tests/api_lifecycle.rs`
- [x] API-first phase, task 8 of 12 — read-only units (the end of the server-side walking skeleton): `GET /api/v1/units` and `GET /api/v1/units/{id}` in `src/http/handlers/api.rs`, behind the token guard, the general rate limit and the `units:read` + `organization` gate (both required; an ability alone never grants access; missing either is 403 `AUTH_FORBIDDEN`, no token is the generic 401, `acting_as` with no current token fails closed). Organizational scope is fail-closed via the existing `accessible_unit_ids` (the `user_units` memberships plus active descendants, no admin shortcut): the list holds only in-scope units and an empty scope is an empty list; an out-of-scope unit, a missing id and a non-numeric id are all the exact same 404 `RESOURCE_NOT_FOUND` (no existence leak, no separate code). Pagination is the one v1 shape `{data, meta:{current_page, per_page, total, last_page}, links:{first, last, prev, next}}` with `per_page` defaulting to 20 and capped at 100; invalid `page`/`per_page` is 422 with `errors.<field>`, never a silent clamp; the default order is `id` ascending. Search in `name` (every word must match), filters `unit_type_id`/`region_id`/`parent_id`/`is_active`, and sorting only from the allowlist (`id`, `name`, `unit_type_name`, `region_name`, `parent_name`) with `direction` `asc`/`desc` — the web list's pattern; an invalid sort, direction or filter is 422 and filters never widen the scope. Responses are an explicit DTO with exactly 15 keys `{id, name, description, unit_type_id, unit_type_name, region_id, region_name, parent_id, parent_name, lat, lng, is_active, can_receive_tickets, created_at, updated_at}` (relation names nullable, timestamps ISO-8601 UTC), and show returns the same DTO in `{data:{...}}`. Task 4's gated units probe is removed and its tests moved to the real route; the persons probe stays until task 11. Writing units, the OpenAPI contract (task 9) and persons (task 11) are out of scope here. Tests in `tests/api_units.rs`
- [x] API-first phase, task 9 of 12 — the OpenAPI contract in `contracts/openapi.yaml` (OpenAPI 3.1, `info.version` tracking v1): every production v1 route (`GET /health` and `POST /login` public, `POST /logout`, `POST /token/refresh` and `GET /me` with `x-access: self`, `GET /units` and `GET /units/{id}` with `x-required-abilities: [units:read]` and `x-required-permissions: [organization]`) with exact schemas taken from the task 5–8 implementation, the ADR-2 error envelope as a shared schema with the closed 10-code enum, `Retry-After` on every 429, http bearer security only on authenticated routes, and the documented-but-unimplemented `Idempotency-Key`/`If-Match` and 409/412 reservation until the first write endpoint. The spec carries no examples, so no real or personal data can leak through it; `/api/version` stays outside v1 and outside the contract. The contract test in `tests/api_contract.rs` parses the spec and compares it with the framework's own route table (100% path+method coverage; the one named exclusion is the testing-only persons probe, 404 outside testing and removed in task 11), pins zero `n_code` path parameters, zero operations without access metadata, the abilities↔permissions invariant from the `ABILITY_PERMISSIONS` table, and the error enum against the closed ADR-2 list; deleting a path from the spec turns it red (verified by hand). No new endpoint, no behavior change; the generated client is task 10 and persons task 11. Parsing uses the `serde_yaml_ng` dev-dependency
- [x] API-first phase, task 10 of 12 — generated client in CI (the end of the walking skeleton): the `API client (Dart)` job in `.github/workflows/ci.yml` generates a Dart client (package `rust_health_api`, the plain `dart` generator on package:http) from `contracts/openapi.yaml` on every push/PR with OpenAPI Generator pinned to 7.28.0 (SHA-256-verified jar from Maven Central, never latest; Temurin Java 21 and Dart SDK 3.14.3 pinned), validates the spec and compile-checks the client (`dart analyze` with fatal errors and the three known upstream warnings in `lib/api_client.dart` non-fatal, plus an AOT-compiled smoke program constructing every API class); a spec change that breaks generation or the generated Dart fails CI. The client is a CI artifact only (`rust-health-api-dart-client`) and is never committed — the contract is the source of truth and `build/` is git-ignored; regenerate locally with `bash scripts/generate-api-client.sh` (see `contracts/README.md`, including setting `basePath` explicitly because the contract server is `/` and the generator default is `http://localhost`). No new endpoint and no semantic spec change (the spec was only reformatted with the repo formatter `vp fmt` so the Frontend job, red since task 9 on `contracts/openapi.yaml` formatting, goes green; semantic equality verified by parsing both versions); read-only persons is task 11
- [x] API-first phase, task 11 of 12 — read-only persons: `GET /api/v1/persons` and `GET /api/v1/persons/{id}` behind the token guard, the general rate limit and the `persons:read` + `kargozini`/`manage_personnel` gate (any-of; both halves required, the ability only attenuates, and no current token under `acting_as` is 403 `AUTH_FORBIDDEN`), scoped fail-closed on `persons.u_id` (memberships plus active descendants, no admin shortcut; a null `u_id` is never listed and an empty scope is an empty list; show of an out-of-scope, unit-less, missing or non-numeric id are all the exact same 404 `RESOURCE_NOT_FOUND`). The list uses the one v1 pagination shape (`per_page` default 20, cap 100, invalid values 422 with no silent clamp, default order `id` ascending); search matches `n_code`/`f_name`/`l_name` with Persian digits normalized, the `t_id`/`e_id`/`s_id`/`r_id`/`u_id`/`status` filters are always ANDed with the scope (a `u_id` filter outside the scope is an empty result, not an error and not a leak), and sorting is the web list's allowlist minus `n_code` (the masked value cannot sort meaningfully and sorting by the full code would leak its order); invalid sort/direction/filter values are 422. Responses are an explicit DTO with exactly 19 keys: `n_code` masked (first three + last two, never the full code), nullable relation names, `hire_date` a plain date, `has_user_account` only for an active account (explicit `deleted_at IS NULL`), and no `phone`/`birth_date` in v1 (PII minimisation); show wraps the DTO in `{data: {...}}`. Both operations are in `contracts/openapi.yaml` (`x-required-abilities: [persons:read]`, `x-required-permissions: [kargozini, manage_personnel]`, the reachable errors and `Retry-After` on 429) and the contract test still counts 100% route coverage; the task-4 persons probe is deleted and replaced by real-endpoint tests (no probe remains) and the Dart client smoke in CI now constructs `PersonsApi` too. Tests in `tests/api_persons.rs` (all with real `.token(...)` requests); 232 tests green, clippy and fmt clean. Hardening/CORS/prune is task 12
- [x] API-first phase, task 12 of 12 — hardening and phase close: CORS went from `Any` to an explicit per-environment list (`CORS_ALLOWED_ORIGINS`, comma-separated, in `src/config/cors.rs`; empty/unset allows no browser origin — fail-closed, because the native Flutter client needs no CORS and the web panel is same-origin; `credentials=false` stays and methods/headers are limited to what v1 uses: `GET`/`POST`/`OPTIONS` and `Authorization`/`Content-Type`/`Accept`; the `api/*` path is kept and the variable is documented in `.env.example`). Daily token prune: `api_tokens::prune_expired` hard-deletes rows expired more than 24 hours ago (the `sanctum:prune-expired` 24-hour grace; in practice deletion about 48 hours after issue), never touches unexpired rows — revoked/rotated included — so reuse detection works for the whole life plus grace, is idempotent, and logs only the deleted count; the `api-tokens:prune-expired` command is scheduled daily (`0 0 * * *`). The numeric exit criteria of plan section 7 were verified one by one with evidence (the API section below). Tests in `tests/api_hardening.rs`; phase 4 is complete (12/12)
- [x] Backlog section 5 — `Clear-Site-Data` header on web logout: the `POST /logout` response sends `Clear-Site-Data: "cache"`, exactly like h-dashboard (#2074; `"cache"` only, not `"cookies"`/`"storage"` — `auth.logout()` already invalidates the session/remember cookies and no DOM storage holds session data), via the `clear_site_data_on_logout` middleware in `src/http/middleware/clear_site_data.rs` mounted only on that route. Ordinary responses (login page, an authenticated page) and `POST /api/v1/logout` carry no such header (the native client has no browser site data to clear), and the redirect/session behavior is unchanged. Tests in `tests/auth.rs` and `tests/api_auth.rs`; 240 tests green, clippy and fmt clean
- [x] Tickets section, task 1 of 14 — migration and models: migration `000011` creates all seven tables (`tickets` with a unique `ticket_code` of `T-` + 8 characters, priority CHECK only `low|normal|urgent`, status CHECK only `created|forwarded|accepted|completed|rejected` defaulting to `created`, `version` starting at 1 for the future If-Match, no `task_id`/`schedule_id` until the todos section; `task_activities` with no CHECK on `action` because h-dashboard's vocabulary is open; `attachments`; tree `ticket_comments` with column-only soft delete and no `body_html`; `ticket_comment_reactions` with the unique triple; `notification_outbox` recording events only; `idempotency_keys` unique on `(user_id, route, key)`) and the `(unit_id, status)`, `(current_assignee_id, status)` and `(ticket_id, parent_id, created_at)` indexes. Models and relations (including the reverse relations on `User`/`Unit`), status/priority constants with the one shared open/closed predicate (archived counts as closed), bounded-retry code generation, factories for all seven models and the separate idempotent `sample_tickets` seeder (five tickets, every status once). No endpoint, route, policy, ability or OpenAPI change in this task (task 2 of 14). Tests in `tests/tickets.rs`; 251 tests green, clippy and fmt clean
- [x] Tickets section, task 2 of 14 — access layer and create preparation: two abilities join the single `ABILITY_PERMISSIONS` mapping (`tickets:read` from any of the four ticket permissions — including `create_ticket` alone, a deliberate deviation from h-dashboard so the `user` role sees its own tickets — and `tickets:write` from `create_ticket|manage_unit_tickets`; abilities only attenuate and login/refresh mint them through the same `api_token_abilities`). `TicketPolicy` beside the model: view = creator/current assignee or (destination in scope + `view_assigned_tickets|view_all_tickets`), manage = `manage_unit_tickets` + destination in scope (the creator/assignee exception grants no management), create = `create_ticket` + an eligible destination, cross-unit; no admin shortcut, empty scope fail-closed. The one destination predicate in `src/support/tickets.rs` (`can_receive_tickets` + active + not the creator's own unit; no `u_id` means no exclusion) shared by the picker, the create validator and the web form. Two endpoints behind `tickets:write` + `create_ticket`: `GET /api/v1/tickets/meta` with the exact `{data:{statuses,priorities}}` shape and official Persian labels, and `GET /api/v1/tickets/target-units` with only eligible units (out-of-scope included), name search, the one v1 pagination shape (default 20, cap 100, invalid 422) and an exact 8-key DTO. Both operations are in `contracts/openapi.yaml` with access metadata; the contract invariant is now that an operation's permissions are a subset of the ability's issuing permissions (meta requires only `create_ticket` while `tickets:write` is also issued for `manage_unit_tickets`). No ticket read/create endpoint in this task (tasks 3 and 4). Tests in `tests/api_tickets.rs`; 256 tests green, clippy and fmt clean

- [x] User/role management section, task 2 of 12 — OpenAPI contract and abilities: four abilities join the single `ABILITY_PERMISSIONS` mapping (`users:read` + `users:write` only from `manage_users`, `roles:read` + `roles:write` only from `manage_roles`; neither permission issues the other pair, abilities only attenuate, login/refresh mint through the same `api_token_abilities` and refresh rebuilds from current permissions; tokens issued before the widening carry the new abilities only after their next login/refresh and no token migration is made). The section contract is closed in `contracts/openapi.yaml` before any handler: 26 planned operations marked `x-planned: true` with their implementation task (users read/person-candidates task 4, create 5, full-sync update/reset-password/deactivate/restore 6, roles/permissions, event-sourced assignments and effective-access 7, unit membership 8, activity log 11) beside the 11 implemented ones; privilege assignment is a dual gate (`users:write` + `roles:write` and `manage_users` + `manage_roles`, `x-required-permissions-mode: all`), permission create/delete/rename is admin-only, `Idempotency-Key` sits on `POST /users` and `POST /roles` and `If-Match` on user/role edits, `n_code` is masked only and never in a path, `must_change_password` is in the user DTO and `current_password` is write-only. Eight new error codes join `ApiErrorCode` and the contract enum (`STEP_UP_REQUIRED`/`PASSWORD_CHANGE_REQUIRED` local additions; the six access-control section-10 codes); `ACCESS_DENIED` is not split out and maps to `AUTH_FORBIDDEN`, and the delegation codes are deferred. The contract test accounts exactly: spec operations = implemented + the explicit `PLANNED` list (no gap, extra or overlap), PLANNED routes still answer the same 404 error envelope, and each later task removes its entries from `PLANNED`. No handler, RoleGuard or migration in this task (task 3). Tests in `tests/api_contract.rs` and `tests/api_ability_gate.rs`; 260 tests green, clippy and fmt clean
- [x] User/role management section, task 3 of 12 — service layer and guards (the heart of the section): the shared `src/support/user_role_management.rs` module is the one mutation path for the future web and API surfaces (user create/update, role/direct-permission/unit-membership sync with explicit responsible/staff and primary, password reset, deactivate/restore, role and permission CRUD), and every guard is judged inside the transaction on `FOR UPDATE` locked rows from fresh state: the delegation-ceiling delta (a non-admin may only add privilege they currently hold — a direct or in-role permission in their effective set, a role they hold or whose permissions they all hold; neutral or privilege-removing edits of a user/role above the ceiling stay allowed, any addition above it is refused), the admin reservation (a non-admin cannot create/edit/delete/assign the `admin` role or edit/reset/deactivate/restore its holder), the `admin` role and the `manage_users`/`manage_roles` permissions undeletable and unrenamable by anyone and unstrippable from the `admin` role, permission create/delete/rename for admin-role holders only with Persian label edits under `manage_roles`, no self-edit of one's own access even for an admin, and last-active-admin survival on locked rows (two concurrent deactivations of the two admins have exactly one winner). Refusals are typed (`GuardError` carried in `laravel::Error` with its ADR-2 mapping; guards are 403 `AUTH_FORBIDDEN`) and the step-up decision is a shared pure function, not executed in the service. Every mutation writes exactly one `activity_logs` row in the same transaction (the 14 `user.*`/`role.*`/`permission.*` events with actor, subject and old/new built only from ids and role/permission names; never a password, a full national code, settings or label content; append-only, no log reading), and a no-op sync writes no row and revokes nothing. Effective changes (a user's roles, direct permissions or unit memberships, a held role's permissions, deletion of a held role/permission, a permission rename, password reset, deactivation) delete the affected users' tokens through `revoke_all_for_access_change` in the same transaction; neutral edits (role/permission label, non-reserved role rename, settings) revoke nothing, and restore never revives a token. Migration `000012` adds `users.must_change_password` defaulting to false (model and factory; account creation and password reset set it) with no login enforcement yet (task 9). No new handler, UI or endpoint, and the contract PLANNED list is untouched. Every mutation/helper returns a boxed future and each mutation runs as two boxed phases inside its transaction (guards, then writes), so debug-build poll frames stay small enough for the CI test thread's stack. Tests in `tests/user_role_management.rs` (13 new; 273 total, database tests run on Postgres in CI), clippy and fmt clean
- [x] User/role management section, task 4 of 12 — users read API: three read endpoints behind the token guard, the general rate limit and the `users:read` + `manage_users` gate (both halves required; the ability only attenuates and no current token fails closed 403): `GET /api/v1/users` (name and national-code search with Persian digits normalized, `status` filter `active`/`inactive`/`all` defaulting to all, `role_id` and membership `unit_id` filters, allowlisted sort `id`/`name`/`created_at`/`updated_at`, the one pagination shape with strict 422s), `GET /api/v1/users/person-candidates` (the literal path before `{id}`; persons in scope with no account at all — a soft-deleted account's person is not a candidate either, the account is restored not recreated; name, unit and masked code only) and `GET /api/v1/users/{id}` (the same DTO with an `ETag` header). Scope is decision 4 fail-closed: the target's `persons.u_id` or one of its `user_units` memberships inside the caller's `accessibleUnitIds`, no admin shortcut; an empty scope is an empty list and out-of-scope, missing, soft-deleted (ordinary read) and non-numeric ids are the identical 404 `RESOURCE_NOT_FOUND`. The DTO carries exactly the contracted keys (`n_code` masked 3+2, roles and direct permissions as `{id,name,label}`, memberships as `{id,name,role,is_primary}`, a missing label falls back to the name) and the password and `phone`/`birth_date` never return. The three operations left `x-planned` in the contract and the contract test's `PLANNED` list (26 to 23; a planned operation on a now-routed path, like `POST /users`, answers 405 with the same `RESOURCE_NOT_FOUND` envelope). Tests in `tests/api_users.rs` (6 new, real tokens; 279 total), clippy and fmt clean
- [x] User/role management section, task 5 of 12 — create user API: `POST /api/v1/users` behind the token guard, the general rate limit and BOTH write gates stacked (`users:write` + `manage_users` AND `roles:write` + `manage_roles`; assigning roles/direct permissions is privilege assignment, either gate alone refusing is 403 `AUTH_FORBIDDEN`, no current token fails closed). The handler parses the JSON body by hand (strict `additionalProperties: false`, unique positive ids, password 8–1024, at least one role, no silent clamp/fix; unknown fields are a 422 naming them) because the framework's typed input would trim passwords and ignore unknown fields. Step-up is always required: a missing, empty or wrong `current_password` is 403 `STEP_UP_REQUIRED` (never a 422) and creates nothing, checked before any scope answer. Scope is fail-closed with no admin shortcut: the person's `u_id` must be inside the caller's accessible units, and an out-of-scope, unit-less or missing person is the identical 404 `RESOURCE_NOT_FOUND`; unit memberships beyond the caller's authority are 403 `SCOPE_OUT_OF_AUTHORITY`, an unknown or inactive unit, a duplicate or more than one primary is 422 `SCOPE_INVALID` (unknown and inactive are one identical refusal). The mutation itself is the task-3 service (`create_user`: delegation ceiling, admin reservation, one transaction, one `user.created` audit row with ids/names only, `must_change_password: true`); its typed refusals map to the contract codes (unknown role 404 `ROLE_NOT_FOUND`, unknown permission 404 `PERMISSION_NOT_FOUND`, a person who already has an account — soft-deleted included — 409 `CONFLICT`, ceiling 403). Success is 201 `{data: {...}}` with the exact task-4 DTO and an `ETag`; the initial password is write-only and never returned, logged or audited. `Idempotency-Key` (8–128 chars, 24 hours, scoped to user + route + key, only the SHA-256 of the canonical body stored, in the generic `idempotency_keys` table) replays the same 201 for the same key and body with no second account or audit row, answers 409 for a different body, and a reservation row inserted before creation makes concurrent duplicates collide instead of double-creating (deleted again if creation is refused, so a failed request never burns the key). The operation left `x-planned` in the contract and the contract test's `PLANNED` list (23 to 22; the shared `IdempotencyKey` parameter description now says it is honoured on `POST /users` and still planned with `POST /roles`). Tests in `tests/api_users.rs` (8 new, real tokens; 287 total), clippy and fmt clean
- [x] User/role management section, task 6 of 12 — full-sync edit and account lifecycle API: `PUT /api/v1/users/{id}` behind BOTH write gates stacked like create (assigning roles/direct permissions is privilege assignment), and `POST /api/v1/users/{id}/reset-password`, `.../deactivate`, `.../restore` behind `users:write` + `manage_users` alone; either half of a gate missing (including no current token under `acting_as`) is 403 `AUTH_FORBIDDEN`, no token 401. Scope is fail-closed with no admin shortcut on all four: the target's `persons.u_id` or a `user_units` membership inside the caller's accessible units, and out-of-scope, missing, non-numeric and soft-deleted targets are the identical 404 `RESOURCE_NOT_FOUND` — restore alone reads soft-deleted accounts. The edit's three sets (`role_ids` at least one, `direct_permission_ids`, `units`) are complete and strictly validated by hand like create; the mutation is the service's new one-transaction `sync_user_access` (every guard judged before any write, so a refusal on any aspect — ceiling delta, self-edit, admin target by a non-admin, unknown role/permission — leaves all three untouched; each changed aspect writes its own `user.roles_changed`/`user.permissions_changed`/`user.units_changed` audit row, an effective change revokes the target's tokens once, a neutral edit writes no audit and revokes nothing). Step-up (`current_password`, 403 `STEP_UP_REQUIRED` when missing/wrong, never a 422) is required exactly when the diff adds a role or direct permission; removals, neutral edits and unit-only changes need none. Unit memberships beyond the caller's authority are 403 `SCOPE_OUT_OF_AUTHORITY` — including keeping an existing membership that has fallen outside the caller's scope — and an unknown/inactive/duplicate unit or more than one primary is 422 `SCOPE_INVALID`. `If-Match` is honoured when sent (stale ETag 412 `PRECONDITION_FAILED`, absent proceeds). Reset always needs step-up (checked before any scope answer), sets `must_change_password`, revokes tokens and audits `user.password_reset`; deactivate likewise, soft-deletes with `is_active: false` in the response DTO, and its optional `reason` is validated but deliberately not persisted (the audit trail carries ids/names/booleans only — a recorded gap against the contract's original wording, now stated in the schema). Restore needs no step-up and no request body (absent/empty/`{}` only), never revives old tokens, and restoring an already active user is a no-op success. All four answer `200 {data: {...}}` with the task-4 DTO and an `ETag`. The operations left `x-planned` in the contract and the contract test's `PLANNED` list (22 to 18; the 412 rule now allows the one implemented 412 beside create's 409). Tests in `tests/api_users.rs` (8 new, real tokens; 295 total), clippy and fmt clean
- [x] User/role management section, task 7 of 12 — roles/permissions API plus assignments/grants/effective access: all 16 contract operations (`GET/POST /roles`, `GET/PATCH/DELETE /roles/{role_id}`, `PUT /roles/{role_id}/permissions`, `GET/POST /permissions`, `PATCH/DELETE /permissions/{id}`, role-assignment list/create, assignment end, direct-grant create/end and `GET /users/{user_id}/effective-access`) behind exactly the contract gates (roles/permissions global behind `roles:read|write` + `manage_roles`, permission create/delete/rename admin-role only; assignment/grant create and end behind the dual write gate; assignment list and effective access behind `users:read` + `manage_users`; the target user always scoped fail-closed with no admin shortcut and the identical 404 for out-of-scope/missing/non-numeric). The event model lands with migration `000013`: `role_assignments` and `permission_grants` (grantor, reason, time, ended-by; name/label snapshotted so history survives role/permission deletion; existing pivot rows backfilled), kept in sync with the Spatie pivots in the same transaction by the task-3 service (user creation, the syncs, role/permission deletion). Every mutation goes through that service: delegation-ceiling delta, admin reservation (the `admin` role is unrenameable/unrelabelable, its permission set immutable and undeletable by anyone, and a non-admin cannot delete a role carrying a privilege they do not hold), reserved permissions undeletable/unrenameable, no self access-edit, last active admin survival on locked rows, step-up for adding privilege (`403 STEP_UP_REQUIRED`) and none for removals/neutral edits, the section-10 codes (`ROLE_NOT_FOUND`/`PERMISSION_NOT_FOUND`/`ROLE_ASSIGNMENT_CONFLICT`/`SCOPE_REQUIRED`/`SCOPE_INVALID`) with duplicate names `409 CONFLICT`, `Idempotency-Key` on role creation and `If-Match` on role edits (stale is 412 with nothing applied). An effective change revokes every affected user's tokens in the same transaction and a neutral edit (label, same-set re-sync) revokes nothing; every mutation writes its audit row (ids and role/permission names plus `reason_present` only — the reason itself lives on the event record and returns in the DTO). The operations left `x-planned` and the contract test's `PLANNED` list (18 to 2; only unit membership task 8 and the activity log task 11 remain). Tests in `tests/api_roles.rs` (8 new, real tokens; 303 total), clippy and fmt clean
- [x] User/role management section, task 8 of 12 — user unit membership: `PUT /api/v1/users/{id}/units` (full-sync memberships with an explicit `responsible|staff` role and at most one `is_primary`; with no explicit primary the previous primary stays when it is in the new set, otherwise the first unit becomes primary; an empty list removes every membership) behind `users:write` + `manage_users` alone (membership is scope, not privilege assignment, so no roles half and no step-up — a sent `current_password` is an unknown field and a 422). The target is scoped fail-closed with no admin shortcut (visible only when `persons.u_id` OR a membership is inside the accessible units; out-of-scope/missing/soft-deleted/non-numeric are the identical 404 `RESOURCE_NOT_FOUND`) and the desired units are pre-validated before the service (duplicate/two primaries/unknown/inactive 422 `SCOPE_INVALID`, an active unit beyond the caller's authority 403 `SCOPE_OUT_OF_AUTHORITY`, including keeping a membership that has fallen outside it). The mutation is only the task-3 service (`sync_user_units`; `manage_users` re-checked fresh in the transaction, self-edit refused even for an admin, an admin target only by an admin, primary written only through `User::set_primary_unit`); an effective change revokes every API token of the target in the same transaction, writes one `user.units_changed` audit row (unit ids, roles and primary flags only, with ip/user-agent) and moves the ETag, while a no-op (the resolved set identical) revokes nothing and writes no audit row. The operation left `x-planned` and the contract test's `PLANNED` list (2 to 1; only the activity log task 11 remains). Tests in `tests/api_users.rs` (7 new, real tokens; 310 total), clippy and fmt clean
- [x] User/role management section, task 9 of 12 — `must_change_password` enforcement: an account an admin created or reset must change the handed-over password before using the API beyond `GET /api/v1/me`, `POST /api/v1/auth/password/change` and `POST /api/v1/logout`; refresh and every gated endpoint answer 403 `PASSWORD_CHANGE_REQUIRED` (order auth -> rate limit -> must-change -> ability; the flag is read fresh from the database per request, never from the token; login still mints a restricted token and the flag rides the login/refresh and `/me` answers). The change follows the shared contract (identity v0.8 section 8, codes in section 13): a wrong current password is 422 `CURRENT_PASSWORD_INVALID`, a new password outside the policy (8–1024 characters, different from the current one) is 422 `PASSWORD_POLICY_FAILED`, and success — one service-layer transaction (`change_own_password`) — clears the flag, revokes every token including the current one and writes one `password_change` audit row (the web flow's type, ids and booleans only with ip/user-agent, never a password); the answer is `200 {message}` and the client logs in again. The web throttle (5 wrong current-password guesses in 15 minutes per account, same key) is shared across both surfaces. On the web a flagged user is redirected to `/change-password` from every authenticated page (the form itself and logout excepted, no loop) and a successful web change clears the flag. The shared contracts are silent on the flag and `PASSWORD_CHANGE_REQUIRED` (a deliberate local deviation, recorded in the OpenAPI intro) and the `/auth/password/change` path beside the flat login/logout/me naming is a recorded naming gap. Tests in `tests/api_must_change_password.rs` (9 new; 319 total), clippy, fmt and `npm run check` clean
- [x] User/role management section, task 10 of 12 — web user pages (`/admin/users`): the `/admin` placeholder is replaced by a redirect to the user list and the Inertia pages (list/create/edit plus reset-password/deactivate/restore with confirmation and a step-up modal) sit on the same task-3 service layer, with no parallel security logic and no new API endpoint (PLANNED stays 1, only the task-11 activity log). Gates mirror the task 4–6 and 8 API: list/reset/deactivate/restore behind fresh `manage_users`, create and the full edit behind the dual `manage_users` + `manage_roles` gate; guests get 302 to login, no grant is 403. Scope is fail-closed with no admin shortcut (person unit or a unit membership inside `accessibleUnitIds`) and out-of-scope, missing and non-numeric targets are the identical web 404 (the deliberate deviation from h-dashboard's revealing 403). The list searches multi-word names plus the national code with Persian-digit normalization, filters status `active|inactive|all` (default all), role and unit, sorts by `id|name|created_at|updated_at`, and paginates 20 with 10/20/50 options; the national code is masked 3+2 only (never full in props), with roles, units carrying responsible/staff and primary separate from the security role, active/inactive state and the `must_change_password` badge. Creation is only from the person picker (no account at all — even a soft-deleted one blocks candidacy), a hand-set password min:8 with bcrypt cost 12 and `must_change_password=true`, at least one role, the RoleGuard delegation ceiling; the edit is a full-sync diff (roles/direct permissions/units, at least one role, units a subset of scope, no `n_code`/person change, self-edit banned even for an admin, last-active-admin survival on `FOR UPDATE` rows). Step-up is `current_password` on create, privilege-adding edits, reset and deactivate (the framework has no `auth.password_timeout`; the recorded default), not on removals, neutral edits or restore; a wrong or empty password mutates nothing and shows a clear form error. Every mutation writes one `activity_logs` audit row (ids and role/permission names only, plus ip/user-agent, never a password or full national code) in the same transaction, an effective access change revokes the target's tokens and a neutral edit does not; an error rolls everything back. The app has no global menu yet, so navigation is the section header and the list's permission-gated actions (create/edit only for dual-gate holders). Web role/permission pages and the activity log are task 11. Tests in `tests/admin_users.rs` (8 new; 327 total), clippy, fmt, `npm run check` and `types:check` clean
- [x] User/role management section, task 11 of 12 — web role/permission pages + activity log (web + API): `/admin/roles` and `/admin/permissions` (list with Persian label, holder counts, search and 10/20/50 pagination; create/edit/delete with confirmation) sit on the same task-3 service layer behind fresh `manage_roles` (guests 302 to login, no grant 403), with the task-7 guards judged in the service — delegation-ceiling delta (a non-admin only adds privilege they hold; neutral/removing edits above the ceiling stay allowed), the `admin` role fully reserved for non-admins and undeletable/unrenamable (and immutable) for everyone, `manage_users`/`manage_roles` undeletable/unrenamable, permission create/delete/rename admin-only with label edits under `manage_roles`, effective self-edit refused even for an admin (changing or deleting a held role), last-active-admin survival on `FOR UPDATE` rows. Step-up (`current_password`, the task-10 mechanism) guards privilege addition only: creating a role with permissions, adding a permission to a role, and creating a permission (web-only; the task-7 API create has no step-up, a recorded surface difference); removals and neutral edits need none. An effective change revokes every holder's API tokens in the service transaction, a neutral edit revokes nothing, every mutation writes exactly one audit row (`role.*`/`permission.*`, ids and names only, ip/user-agent) with full rollback on refusal, and a duplicate name is a clear field error (the web form of the API's 409). `GET /api/v1/activity-log` — the last PLANNED operation, now implemented exactly per `contracts/openapi.yaml` (`x-planned` and the PLANNED entry removed, 1 to 0, so the contract covers 100% of v1) — sits behind `users:read` + fresh `manage_users`, fail-closed without a current token (`acting_as` included), inside the task-9 order auth -> rate limit -> must-change -> ability, with the documented filters (`type`, `subject_type`, `subject_id`, `actor_user_id`, `from`, `to`), newest-first order, strict pagination (default 20, cap 100, invalid is 422 `VALIDATION_FAILED`, never a silent clamp) and the exact DTO (ids and role/permission names only; never a password, token or full national code). Visibility is the shared scoped query (`src/support/activity_log.rs`), identical on the read-only web page `/admin/activity-log` (fresh `manage_users`, Persian event labels, same filters, 10/20/50 pagination, no edit/delete affordance): user-subject entries only when that user is in the viewer's scope (person unit or a unit membership in `accessibleUnitIds`, no admin shortcut, empty scope sees no user rows), role/permission-subject entries visible to the `manage_users` holder (the recorded default), subject-less login/logout entries only when their actor is in scope, any other subject type hidden. The audit contract's conceptual fields (outcome, request id, actor type, an independent audit permission, `/audit-events` and export) are recorded gaps deferred behind the implementable OpenAPI operation; no endpoint beyond the documented one was added. Tests in `tests/admin_roles.rs` and `tests/api_activity_log.rs` (7 new, real tokens for the API; 334 total), clippy, fmt, `npm run check` and `types:check` clean
- [x] User/role management section, task 12 of 12 — closing the section (end-to-end parity/security tests + exit criteria): the section is complete (12/12). Existing coverage was audited against the plan's exit criteria (section 6) and the 15 acceptance criteria of the access-control contract v1.0 (section 11), and only the missing scenarios were added in `tests/user_role_parity.rs` (5 tests): responsible/primary membership alone grants no permission (web and API), a direct grant and a role permission are additive and end independently with effect on the next request, a role permission change reaches every holder without re-assignment and revokes their tokens, creating a direct grant without the manager's password is 403 `STEP_UP_REQUIRED`, and identical ALLOW/DENY inputs decide identically on web and API (granting the admin role or an above-ceiling permission as a non-admin is denied, out-of-scope/missing/non-numeric targets are the uniform 404, a neutral edit is allowed and revokes nothing). The section's fixed contracts: abilities only attenuate and every request re-checks the fresh permission; the delegation-ceiling delta (a non-admin adds only privilege they hold, neutral/removing edits above the ceiling stay allowed); the admin role is fully reserved for non-admins and the admin role plus `manage_users`/`manage_roles` are undeletable/unrenamable by anyone; self-editing one's own access is forbidden even for an admin and the last active admin survives on `FOR UPDATE` rows; step-up guards account creation, privilege addition, password reset and deactivation (a stolen token alone is never enough); `must_change_password` closes everything except me/change-password/logout until the user changes the password themselves; every mutation writes exactly one activity-log row in the same transaction (no password, no full national code, with ip and user_agent, full rollback on error); an effective access change revokes the affected tokens on every path and a neutral edit revokes none; fail-closed scope with no admin shortcut and the uniform 404 on web and API; `n_code` always masked and never in a path. Intentional deviations from h-dashboard: full API-first instead of web-only, `must_change_password`, activity logging for every mutation, explicit responsible/staff and primary-unit controls, the full self-edit ban and reserving `manage_users`, not implementing an existing user's `n_code` change, and the uniform 404 instead of the revealing 403. Explicit contract gaps (recorded decisions, never silent divergence): per-grant scoped/time-bounded assignment with automatic expiry (scope is membership-based today, with granter/reason/time in the audit row and API response), general delegation and succession (the Workflow/Delegation contract), the final permission-code list and default role matrix, the audit contract's conceptual fields (outcome/request_id/actor_type, an independent audit permission, export), permission-create step-up being web-only (the task-7 API has none), and PHP-vs-Rust ALLOW/DENY parity verified at scenario-matrix level only, with no live PHP run. No new endpoint was added and the contract test's `PLANNED` stays 0; 339 tests green, clippy, fmt and the frontend check clean
- [x] Upstream sync, task 1 of 6 — API logout revokes the whole token family (h-dashboard PR #2399): `POST /api/v1/logout` no longer revokes only the current token; in one transaction locked on the current token's row (`api_tokens::revoke_family_on_logout`, the same lock refresh serialises on) every still-active row of its `family_id` is stamped `revoked_at`, so a successor minted by a concurrent refresh in the same family does not survive logout (if the refresh committed first its successor is revoked with the rest; if logout takes the lock first the waiting refresh mints nothing). The user's other families (other logins/devices) are untouched, already-revoked/rotated rows keep their original stamps, and `rotated_at` is never written by logout, so replaying a logged-out token is still not reuse. The identity contract v0.8 section 6 already requires every credential of the logged-out session to be unusable while other sessions stay untouched, but the concurrent-refresh successor case is not spelled out in the contracts (unchanged since 2026-12-14) — the gap is recorded explicitly and the behavior follows upstream, no silent divergence. The logout operation description in `contracts/openapi.yaml` is updated to match. Tests in `tests/api_auth.rs` (1 new; 340 total), clippy and fmt clean
- [x] Upstream sync, task 2 of 6 — unit web writes hardened under lock (h-dashboard #2296/#2292/#2385): all four unit web writes (`store`/`update`/`destroy`/`set_inactive`) now run in one locked transaction (`lock_unit_write` in `src/http/handlers/units.rs`, fixed lock order: hierarchy advisory lock, actor user row, actor `user_units` rows in id order, unit rows in id order `FOR UPDATE`). The advisory lock is needed because locking only the edited unit and its new parent cannot stop two concurrent reparents closing a cycle through other rows; unit writes are rare admin operations, so serializing them costs nothing measurable. Organizational scope (`accessible_unit_ids`, fail-closed, no admin shortcut) for the unit and the new parent, the server rules (root reservation, parent-type matrix, cycle guard), region resolution and the ticket flag are all re-judged inside the transaction on fresh rows, so a membership removed or a parent moved between form render and write refuses the write and changes nothing. On delete, the impact count (children/personnel/accounts) and the delete itself are atomic: the unit row lock blocks a dependent landing between count and delete (its FK check needs `FOR KEY SHARE`, which conflicts with `FOR UPDATE`). Population sync (#2356) does not apply — no populations module exists. These fixes are not in the contracts yet (unchanged since 2026-12-14) — the gap is recorded explicitly and the behavior follows upstream. Tests in `tests/units.rs` (3 new; 343 total), clippy and fmt clean
- [x] Upstream sync, task 3 of 6 — personnel web writes re-check scope under row lock (h-dashboard #2400, web equivalent): all three writes (`store`/`update`/`destroy`) now run in one locked transaction (`lock_personnel_write` in `src/http/handlers/personnel.rs`, fixed lock order: hierarchy advisory lock, actor `users` row, actor `user_units` rows in id order — steps 1–3 are the shared `access::lock_scope_write`, which the unit writes now also call, so personnel scope checks serialize with unit reparents — then the person row `FOR UPDATE` and the submitted unit/reference rows `FOR SHARE`). Inside, on fresh rows: the `manage_personnel` gate is re-checked, organizational scope for the stored and submitted units is re-judged with the existing Persian 403 messages (a null `u_id` still passes), national-code uniqueness and reference existence (t/e/s/r/u) are re-judged, and a unique/foreign-key violation from a racing writer maps to the same field validation error, never a 500. Destroy, which previously had no scope check at all, now answers 403 for a person outside the actor's scope (unit-less persons stay deletable), and its account check, soft-deleted-account cleanup and delete are atomic. The `setPrimaryUnit` hook deliberately stays after commit — its own transaction and bounded retry must not nest inside the personnel transaction; scope was already judged and committed there. The personnel API is read-only today; a future personnel write API must carry this pattern from day one. This hardening is not in the contracts yet (unchanged since 2026-12-14) — the gap is recorded explicitly and the behavior follows upstream. Tests in `tests/personnel.rs` (4 new; 347 total), clippy and fmt clean
- [x] Upstream sync, task 4 of 6 — permission names reserved as role names (h-dashboard #2318), symmetric: the shared service (`src/support/user_role_management.rs`, the one mutation path for web `/admin/roles|permissions` and API `/api/v1/roles|permissions`) now refuses creating or renaming a role to an existing permission's name and, since permission create/rename paths exist (admin-role only, not seed-only), creating or renaming a permission to an existing role's name. Comparison is trimmed + ASCII case-insensitive against the live other table (guard `web`), inside the mutation transaction under a shared advisory lock (`pg_advisory_xact_lock(8229238597)`, taken first in all four name mutations) so a concurrent role-create and permission-create with the same new name cannot both pass; a merely similar name stays allowed. The refusal is the new `GuardError::CrossReservedName` (Persian message naming the conflicting stored name): web renders a form error on `name`, API answers 422 `VALIDATION_FAILED`, and the existing `admin`/`manage_users`/`manage_roles` reservations are unchanged (`manage_*` as role names now refuse via this check). Renaming into a collision is refused; a neutral edit keeping a legacy colliding name is grandfathered (no seeded role collides). No migration — a validation-layer rule, like the duplicate-name check. This rule is not in the contracts yet (unchanged since 2026-12-14) — the gap is recorded explicitly and the behavior follows upstream. Tests in `tests/user_role_management.rs`, `tests/admin_roles.rs` and `tests/api_roles.rs` (3 new; 350 total), clippy and fmt clean
- [x] Upstream sync, task 5 of 6 — `autoComplete="off"` on admin search/filter inputs (h-dashboard #2409): all 7 `type="search"` inputs in the Inertia frontend (admin users/roles/permissions, the person-candidate picker on user create, personnel list, units list and chart) and all 4 activity-log filter inputs (subject/actor ids and the date range) now carry `autoComplete="off"`, so browsers do not suggest previously entered search terms (names, national codes and the like) in admin contexts; attribute-only, search behavior, query params and styling unchanged. Ordinary form fields (names, labels, descriptions) keep browser defaults, and credential fields were already correct and are untouched (login: national code `username`, password `current-password`; change-password: `current-password`/`new-password`; user create/reset password: `new-password`; step-up: `current-password`). There is no combobox/select component with a text input (selects are native), so no remainder was recorded. The upstream root cause (an always-rendered step-up modal) does not exist in this React frontend and was not chased. The contracts (unchanged since 2026-12-14) say nothing about HTML autocomplete attributes — the gap is recorded explicitly and the hardening follows upstream. No backend/API/OpenAPI/migration change; verified by grep (11 inputs), `npm run check`, `types:check`, the full 350-test suite, clippy and fmt clean
- [x] Upstream sync, task 6 of 6 — readiness separate from liveness and a production sample-seeder guard (h-dashboard #2279/#2353): `GET /api/v1/health` stays the dependency-free liveness probe and `GET /api/v1/health/ready` is added beside it, public, unauthenticated and rate-limit-exempt, really checking the database with a light `SELECT 1` under a 2-second timeout; a healthy database answers 200 `{status: ok}` and an unreachable, failing or slow one answers 503 with the minimal `{status: unavailable}` body and no connection detail or internal error leak. The route is documented in `contracts/openapi.yaml` and the contract test keeps 100% v1 coverage (PLANNED stays 0). The `sample_persons` and `sample_tickets` sample seeders now run a fail-closed guard before creating any row (`ensure_sample_seeding_allowed` in `database/seeders/mod.rs`): in production it is refused with an explicit error and creates nothing, an unset `APP_ENV` keeps the framework's production default, and a capitalised `Production` still counts as production; other environments keep the previous behavior and the reference seeders (`permissions`/`personnel`/`units` and the like) are exempt and stay runnable in production. The contracts (unchanged since 2026-12-14, f4a3254) are silent on readiness probes and seeder environment guards — the gap is recorded explicitly. `ops:check`/log rotation (#2366/#2283) is recorded out of scope for this task: logs go to stderr and rotating them is the Docker log driver's job on the server, not app code; readiness is the ops probe and no new infrastructure was built. The `sample_tickets` guard was added with Hiroshi's approval (2026-12-25, option 1) as that same one-line guard in `database/seeders/tickets.rs`, with no ticket behavior change; tickets stay paused. Section 9 (upstream sync) is complete and closed with this task: 6 of 6. Tests: readiness in `tests/api.rs` plus unit tests for the 503 shape and the seeder guard (3 new; 353 total), clippy and fmt clean
- [x] Upstream sync follow-up #2448 — session-cookie branch on the API logout (h-dashboard #2448, upstream commit c6a8d009): `POST /api/v1/logout` now also works with the web session cookie beside Bearer, and is the only v1 route with a session stack (no other route becomes cookie-authenticatable). The Bearer branch still revokes the whole token family, with no CSRF and no `Clear-Site-Data` (the native client has no browser site data to clear); a presented-but-invalid/malformed Bearer is the same generic 401 `AUTH_UNAUTHENTICATED`, never falls back to the cookie, and does not close the session. The cookie branch (no Bearer) closes the web session exactly like the web logout (`auth.logout()`, remember invalidation) and the response carries `Clear-Site-Data: "cache"` — the header is sent only when a session was closed. Both credentials together (even from two different accounts) revoke the family and close the session, with one activity-log row per terminated account. CSRF is required whenever a session will be closed (the framework `PreventRequestForgery`; without CSRF proof the answer is 419 with the new `CSRF_TOKEN_MISMATCH` code in the ADR-2 envelope and neither credential is touched); a pure Bearer client sends no session cookie and is never CSRF-blocked. Both branches keep our `200 {message}` shape (upstream answers 204; deliberately not adopted), the rate limit is the same 60/minute per-user budget, and a `must_change_password` user can log out on either branch. Contract gap: the shared contracts at f4a3254 (identity-authentication-and-sessions v0.8) document only Bearer logout, with no cookie branch and no `Clear-Site-Data` — the gap is recorded explicitly and the behavior follows upstream, no silent divergence; `contracts/openapi.yaml` and the contract test are updated. Tests in `tests/api_auth.rs`, `tests/api_must_change_password.rs` and `tests/api_contract.rs` (7 new; 360 total), clippy and fmt clean
- [x] Stepwise Laravel Rust upgrade, step 1 of 4 — `laravel-rust` 0.1.4 to 0.2.0 (`Cargo.toml` version `"0.2"`); the only 0.2 breaking change applied: the `migrations!` macro moved from inside `configure()` to a module-level declaration in `src/app.rs` (`laravel::db::migrations!(fn migrations = "database/migrations");` + `.with_migrations(migrations())`), `schema!` unchanged. No external API/web behavior changed (endpoints, error codes, envelope, scope; PLANNED stays 0); 360 tests green, clippy/fmt/frontend clean, migrations applied from scratch on local Postgres. Steps 0.3 to 0.5 are separate tasks
- [x] Stepwise Laravel Rust upgrade, step 2 of 4 — `laravel-rust` 0.2.0 to 0.3.0 (`Cargo.toml` version `"0.3"`); the 0.3 breaking changes applied: sqlx removal and the unified database API (`AnyTransaction` to `Transaction` in 12 migrations, including the tickets migration mechanically only, with no schema/behavior change; tickets stay paused) and framework CSRF now answering 403 with the `TokenMismatch` error and an `X-CSRF-Error: token-mismatch` header instead of 419. The external API contract is preserved: the cookie branch of `POST /api/v1/logout` still answers 419 `CSRF_TOKEN_MISMATCH` in the ADR-2 envelope (the logout middleware translates the framework error; OpenAPI unchanged, PLANNED stays 0), while a web (non-API) CSRF failure now gets the framework's 403 — a forced framework change; the shared contracts are silent on CSRF status, recorded explicitly as a gap/decision. `spatie-laravel-permission` moved 0.1.2 to 0.1.5 because older releases themselves import the removed `AnyTransaction` and do not compile on 0.3 (0.1.5 is the first 0.3-compatible release; `spatie-laravel-package-tools` moved to its required minimum 0.1.8), and `Cargo.lock` holds exactly one `laravel-rust` (0.3.0). 0.3 behavior changes checked: untyped Postgres parameters (no raw concat pattern in the code; searches use the typed query builder and tests stay green), API JSON 404/405 (fallback and error envelope preserved), idle connections closed after 75 seconds and 413 for huge JSON (noted only, no contract change). 360 tests green, clippy/fmt/frontend clean, 14 migrations from scratch on local Postgres (35 tables). Steps 0.4 and 0.5 are separate tasks
- [x] Stepwise Laravel Rust upgrade, step 3 of 4 — `laravel-rust` 0.3.0 to 0.4.0 (`Cargo.toml` version `"0.4"`); the 0.4 breaking changes applied: the `one_of` validation rule now takes an array (all 13 sites moved to the `one_of([...])` form: `admin.rs` x5, `personnel.rs` x4, `units.rs` x2, `admin_roles.rs` x2, including the `each(one_of([...]))` forms; no `not_one_of`/`contains`/`doesnt_contain`/`required_if` in the code) and `RequestGuard::user` now takes `&mut Request` instead of `&Request` (`ApiTokenGuard` in `src/support/api_tokens.rs`). The rest of the 0.4 guide does not apply here and was grep-checked: ULID (unused; lowercase storage has no effect), `scope_bindings`/scoped nested bindings (none), `S3Disk`/`TypesenseEngine` (unused) and `load_where` (no such model name). One forced framework behavior change: remember-me cookies issued before 0.4 stop working (0.4 checks the expiration date inside the cookie, which older cookies do not carry); a user who ticked "remember me" must sign in again once their session expires — the shared contracts are silent on the remember-cookie format, recorded explicitly as a gap/decision, with no workaround. The new 0.4 features (auth events, built-in login throttling, unique jobs and the like) were not enabled or adopted. `spatie-laravel-permission` stays at 0.1.5 because it compiles on 0.4 (its range is `>=0.3.0, <1.0`; unlike the 0.3 step no bump was forced) and `spatie-laravel-package-tools` stays at 0.1.8; as on earlier steps `cargo update` resolved a second, newer laravel-rust (0.6.0) for spatie, pinned back with `cargo update -p laravel-rust@0.6.0 --precise 0.4.0` so `Cargo.lock` holds exactly one `laravel-rust` (0.4.0). No external API/web behavior changed (endpoints, error codes, envelope, scope; OpenAPI unchanged, PLANNED stays 0) and no tickets files were touched; tickets stay paused. 360 tests green, clippy/fmt/frontend clean, 14 migrations from scratch on local Postgres (35 tables). Step 0.5 is a separate task
- [x] Stepwise Laravel Rust upgrade, sub-step 4 of 6 — `laravel-rust` 0.4.0 to 0.5.0 (`Cargo.toml` version `"0.5"`); none of the three 0.5 breaking changes apply here, grep-verified: `queue::dispatch` now returns an `Option` (no dispatch anywhere in the code), `retry_on_lost_connection` was removed (never used), and `config::app::App` gained `locale`/`fallback_locale` fields (no struct literal of it exists), so no compile adaptation was needed. The new built-in localization was not adopted: there is no `lang/` directory and no `APP_LOCALE`, the default locale stays `en`, and the Persian validation messages remain the existing literal strings, with no translation files added. Two framework behavior changes are recorded: (1) automatic database write retry after a lost connection (outside transactions only; the must-not-repeat writes are either inside transactions — personnel/unit store, the user/role service, token issue/refresh — or unique-index-backed — national code, `token_hash`, the idempotency triple, `user_units` and the like — so no schema change was made; the only non-unique remainder is the login/logout audit rows and the seeder reference names, whose duplication corrupts no domain state, recorded explicitly) and (2) login rate limits now count an IPv6 `/64` network as one visitor: the web and API login keys moved from `request.ip()` to `request.ip_network()` per the upgrade guide (IPv4 unchanged; the full IP stays in the audit log). `spatie-laravel-permission` stays at 0.1.5 because it compiles on 0.5 (its range is `>=0.3.0, <1.0`; no bump to 0.1.9 was forced) and `spatie-laravel-package-tools` stays at 0.1.8; as on earlier steps `cargo update` resolved a second, newer laravel-rust (0.6.0) for spatie, pinned back with `cargo update -p laravel-rust@0.6.0 --precise 0.5.0` so `Cargo.lock` holds exactly one `laravel-rust` (0.5.0). The shared contracts (f4a3254) are silent on both framework behaviors, recorded explicitly as a gap; endpoints, error codes, envelope, scope, OpenAPI and PLANNED=0 are unchanged and no tickets files were touched; tickets stay paused. 360 tests green, clippy/fmt/frontend (types/check/build) clean, 14 migrations from scratch on local Postgres (35 tables). Sub-steps 0.6 and 0.7 are separate tasks
- [x] Stepwise Laravel Rust upgrade, sub-step 5 of 6 — `laravel-rust` 0.5.0 to 0.6.0 (`Cargo.toml` version `"0.6"`); the 0.6 breaking changes were grep-checked: the new English inflection rules (default table names and resource route parameters) change nothing here — every model names its table explicitly except `ActivityLog`, whose regular plural `activity_logs` is the same under both rules, and there is no `.constrained()`, `resource!`, `.plural()` or `.singular()` in the code, so no table or migration changed; no `isolation_lock_expires_at`, `RelationCount`, hand-written `token_can`, `two_factor` field, config struct literals (`S3Disk`/`Mail`/`Anthropic`/`Cloud`) or AI SDK types exist here; the `distinct` rule sits on list fields and stays valid; the `ip_address` columns are already `string(45)`, so the new PostgreSQL `inet` default does not apply. The one real behavior change: login throttling is on by default in 0.6 — `Auth::attempt`/`validate` count five attempts a minute per login and client network, and `validate` offers no way to configure or disable that — so the web login no longer calls `Auth::validate` and checks credentials manually exactly like the API login (user lookup by national code, `hash::check`, a dummy-hash check for unknown accounts, soft-deleted accounts refused, hash upgraded when needed), keeping our own two budgets (five failed attempts a minute, per IP and per account separately, 429 plus the lockout event) as the only limiter and leaving web and API login behavior (including `RATE_LIMITED` with `Retry-After` on the API) unchanged; recorded explicitly: the framework's internal `CredentialsValidated` event is no longer emitted (it had no listeners) and a soft-deleted account presenting the correct password no longer gets its hash upgraded, matching the API login. The new personal access tokens and two-factor authentication were not adopted: the manual `api_tokens` stay and there is no 2FA. `spatie-laravel-permission` stays at 0.1.5 because it compiles on 0.6 (its range is `>=0.3.0, <1.0`) and `spatie-laravel-package-tools` stays at 0.1.8; unlike earlier steps `cargo update` resolved no second, newer laravel-rust for spatie, and `Cargo.lock` holds exactly one `laravel-rust` (0.6.0). The shared contracts (f4a3254) are silent on framework-internal login throttling, recorded explicitly as a decision; endpoints, error codes, envelope, scope, OpenAPI and PLANNED=0 are unchanged and no tickets files were touched; tickets stay paused. 360 tests green, clippy/fmt/frontend (types/check/build) clean, 14 migrations from scratch on local Postgres (35 tables). Sub-step 0.7 is a separate task, and we freeze on 0.7 after it
- [x] Stepwise Laravel Rust upgrade, sub-step 6 of 6 — `laravel-rust` 0.6.0 to 0.7.0 (`Cargo.toml` version `"0.7"`), freezing on 0.7 until Records + Audit planning ends; 1.0 is a separate, later decision and was not taken in this step. The only 0.7 breaking change does not apply here, grep-verified: `config::app::App` gained an `asset_url` field, but no `App` struct literal is built anywhere in `src/`/`tests/`, so no compile adaptation was needed. The 0.7 behavioral changes were checked too: `ASSET_URL` appears in neither `.env.example`, compose nor the Dockerfile and is not set, so the Vite assets keep loading from the local path exactly as before (if it is ever set in production, the assets will load from that URL instead — recorded explicitly for deploy); `SQS_REGION` is not set and appears nowhere in code/config, so the SQS connection keeps using `AWS_DEFAULT_REGION`; the AI features (files in conversations, files to OpenAI-compatible providers, web-search domain filters), Typesense/Meilisearch null filters and `workflow:recover` are not used here (features stay `database-postgres,redis,sqs`; the tickets `Attachment` model is unrelated to AI); the optional agent-skills refresh under `.agents/skills` was not done and the current skills are untouched. Changelog items checked as well: `.env` is now loaded into the process environment before the app is built (no direct env reads in providers here), the framework HTTP client gains HTTP/2 (no outbound HTTP client in the code), `json_contains`, `PreventStaleDatabaseReads`, long database-cache keys and the filtered `belongs_to_many` fix change nothing on current paths (tests green), and the MySQL/SQLite fixes do not apply because the database is PostgreSQL. `spatie-laravel-permission` stays at 0.1.5 because it compiles on 0.7 (its range is `>=0.3.0, <1.0`) and `spatie-laravel-package-tools` stays at 0.1.8; `cargo update -p laravel-rust` resolved no second, newer laravel-rust for spatie, so no pin-back was needed, and `Cargo.lock` holds exactly one `laravel-rust` (0.7.0) (`laravel-vite-rust` moved 0.1.1 to 0.1.2 with the framework). The shared contracts (f4a3254) are silent on these framework behaviors, recorded explicitly as a gap; endpoints, error codes, envelope, scope, OpenAPI and PLANNED=0 are unchanged and no tickets files were touched; tickets stay paused. 360 tests green, clippy/fmt/frontend (types/check/build) clean, 14 migrations from scratch on local Postgres (35 tables). We freeze on 0.7 until Records + Audit planning ends
- [x] Records + Audit, task 1 of 12 — contracts first: OpenAPI and vocabulary (no handler, no external behavior change beyond minting the vocabulary): exactly 11 PLANNED operations in `contracts/openapi.yaml` (`GET /api/v1/audit-events` and `/{id}` task 6/12; `GET/POST /api/v1/records` and `GET /api/v1/records/{id}` task 9/12; `PATCH /api/v1/records/{id}` and `POST .../archive|restore|transfer-ownership|assign` task 10/12; `GET /api/v1/records/{id}/history` task 11/12) with `x-planned`/`x-implementation-task`, exact schemas for the general record envelope (reference type `general`; owner/creator/recording unit/subject unit/assignee independent; version from 1) and the audit event, ability+permission gates, the one pagination shape and zero `n_code` in paths; audit export/retention is an explicit deferral and not even PLANNED (gap 9). The eight error codes reachable from these operations joined the closed ADR-2 list (`RECORD_NOT_FOUND` 404 identical out of scope, `RECORD_VERSION_CONFLICT` 409, `RECORD_ARCHIVED` 409, `RECORD_SCOPE_REQUIRED` 422, `RELATED_UNIT_OUT_OF_SCOPE` 403, `AUDIT_EVENT_NOT_FOUND` 404 identical, `AUDIT_ACCESS_DENIED` 403, `AUDIT_FILTER_INVALID` 422); `AUDIT_EXPORT_NOT_ALLOWED`/`AUDIT_RETENTION_RESTRICTS_ACCESS` are not issued, and `RECORD_HAS_DEPENDENCIES` (no physical-delete operation), `RECORD_STATE_RESTRICTS_CHANGE` (no published lifecycle state) and `OWNERSHIP_CHANGE_NOT_ALLOWED`/`ASSIGNMENT_CHANGE_NOT_ALLOWED` (the gate refusal stays `AUTH_FORBIDDEN`) are deferred with explicit decisions. The record edit's `If-Match` is required and version-based (missing 422 naming `if_match`, stale 409 — a deliberate deviation from the roles 412, gap 11) and `Idempotency-Key` sits on `POST /records`; record visibility is `manage_records` plus one of recording/subject/unit-owner inside the accessible units, a unit-less record only for its personal owner/creator/assignee, no admin shortcut (gap 12). The three new permissions `view_audit`/`manage_records`/`transfer_record_ownership` seed to `admin` only (a recorded deviation from the 18-permission h-dashboard parity; 21 permissions now) and the attenuation-only abilities `audit:read`, `records:read`+`records:write` and `records:transfer` issue only from their own permission (login/refresh through the same `api_token_abilities`); ownership transfer is a dual gate (`records:write`+`records:transfer` with both permissions) so the special permission never substitutes for record visibility. The contract test pins PLANNED to exactly these 11 operations and the planned routes still answer the unknown-route 404 envelope
- [x] Records + Audit, task 2 of 12 — Audit schema evolution migration on `activity_logs` (schema only, no handler, no external behavior change beyond the append-only guarantee): forward migration `000014` evolves the existing table in place into the general Audit table (no parallel table, no rename; the current DTO and read paths did not break) and adds `actor_type` (`user|system|service`, default `user`), `outcome` (`SUCCESS|DENIED|FAILURE`, default `SUCCESS`), nullable `request_id` and `authority_context`, normalized `changes` (`[{field, before, after}]`, default `[]`; `old_values`/`new_values` stay for compatibility), `occurred_at`/`recorded_at` (default `now()`) and the visibility snapshot `visibility` (`global|units|hidden`, fail-closed default `hidden`; the audit contract names no visibility values, so the planner-recorded vocabulary stands) + `visibility_unit_ids`, with CHECKs and NOT NULL. The database defaults are deliberate so the current writers (auth listeners, user/role service) keep working unchanged until they migrate onto the single writer in task 5; rows written in the meantime get `visibility='hidden'`, the recorded temporary fail-closed approximation, with no insert trigger or hidden compensating logic. Legacy rows were backfilled in the same migration, before the trigger: `actor_type='user'`, `outcome='SUCCESS'`, times from `created_at`, `request_id`/`authority_context` null, `changes` only when both old/new are jsonb objects (union of keys, missing key null, sensitive password/token/secret/national-code and masking-family keys removed at every depth, otherwise `[]`) and the visibility snapshot by the current `scoped_page` rules over today's data (Role/Permission global, User subject from `persons.u_id` union `user_units` including soft-deleted, no subject from the actor, unknown/no-unit/missing actor hidden) — the legacy-row approximation is explicit. Indexes `(type, created_at)` (the plan called it `(action, created_at)`, but the column is `type` and is not renamed), `(subject_type, subject_id, created_at)`, `(request_id)` and `(outcome, created_at)` beside the existing `(user_id, created_at)`; a `BEFORE UPDATE OR DELETE` database trigger rejects every update/delete of `activity_logs` (append-only), which also blocks hard-deleting a user who has audit rows — including the soft-deleted-account cleanup in personnel destroy — because `ON DELETE SET NULL` would itself update the audit row; the FK was not changed to work around it. The `ActivityLog` model carries the new fields typed (it has no factory), PLANNED stays exactly 11, fresh migrations (15 migrations, 35 tables) and upgrade over sample legacy data were both proven on local Postgres, and 365 tests are green
- [x] Records + Audit, task 3 of 12 — the single Audit writer in `src/support/audit_writer.rs` (no new handler/endpoint and no migration of the current writers yet; that is task 5, and interim rows from the current writers still get the database-default `visibility='hidden'`): the typed `AuditAction` registry is the one source of allowed `type` codes — the 21 current codes are preserved exactly (`login`, `logout`, `password_change`, `user.*` including assignment/grant, `role.*`, `permission.*`) and 8 new grouped dotted codes are defined in this task but emitted by no writer yet (`identity.login_failed` task 5, `audit.read` tasks 6-7, `record.created|updated|archived|restored|ownership_transferred|assigned` tasks 9-11); an unknown action is rejected, never written raw, and the Persian description comes from the registry only. The actor is built only from the internal authenticated context (`authenticated(&User)`; there is no constructor from a raw id or client input, so actor forgery is impossible by API design) and `system`/`service` come only from explicit internal constructors with a compile-time literal origin; `authority_context` holds only a validated effective role/permission name or the system origin (no real delegation yet, gap 1) and never a secret/token. Outcome is typed `SUCCESS|DENIED|FAILURE`, `recorded_at` is always the writer's own clock and `request_id` is for now only an optional validated internal input (middleware is task 4). `changes` is normalized to `[{field, before, after}]` behind a field allowlist at every depth with sensitive keys removed at every depth (password/token/secret/full national code/phone/email/identifying dates and `settings`; the boolean `must_change_password` exception is preserved and flag fields keep only booleans), and `old_values`/`new_values` are filled with the same sanitized data for DTO compatibility. The visibility snapshot is taken at write time with the same rules as `scoped_page`/the backfill (Role/Permission global, User subject from `persons.u_id` union `user_units` including soft-deleted, no subject from the actor's units, unknown/no-unit/Record — until its rule lands in tasks 8-11 — hidden fail-closed) and is never recomputed later. Writing is atomic in the caller's transaction and fail-closed: the writer has no separate connection/commit, a caller rollback rolls the row back too, a writer error stops the sensitive operation, and there is no update/delete path in the service. Current writers, the DTO and the read paths are untouched, PLANNED stays exactly 11, and 379 tests are green (9 new unit + 5 new integration tests in `tests/audit_writer.rs`)
- [x] Records + Audit, task 4 of 12 — request correlation id (`X-Request-Id`, audit contract AUD-07): one global middleware (`add_request_id` in `src/http/middleware/request_id.rs`, prepended as the outermost layer in `src/app.rs`) covers the web routes and `/api/v1/*` alike, with every inner layer's order unchanged (auth -> rate limit -> must-change -> ability gate), so error responses carry the header too (API 401/403/404/422/429, web guest 302, 403, 404 and CSRF failure, health/readiness). The shared contracts name no header, format or cap, so these are recorded local defaults: a client-supplied value is preserved exactly only when it is the single header value and valid (1-128 characters from `A-Za-z0-9._-` — the task-3 writer's rule, now one shared definition in `src/support/request_id.rs` that the writer also uses); a missing, empty, oversized, malformed or duplicated value is replaced with a fresh UUID v4 from the OS CSPRNG (`laravel::str::uuid`, no new dependency) and never reflected. The id is header-only (never in the ADR-2 error envelope body), correlation only (never authentication, idempotency or rate limiting), and never logged alongside tokens, passwords or a full national code. It sits in the hidden per-request context (typed `request_id::current()`) and the audit writer consumes it: an explicit internal id wins, otherwise the request context's id, otherwise null outside a request; migrating the current writers onto the single writer is task 5 and they are untouched here. Every operation in `contracts/openapi.yaml` documents the optional request header and every documented response the response header (`info.version` 1.3.0), PLANNED stays exactly 11 and there is no new endpoint. Recorded gaps: the CORS allowlist is unchanged (a cross-origin browser client cannot yet send or read this header). 390 tests green (3 new unit + 7 feature in `tests/request_id.rs` + 1 contract)

### Roles and permissions

With [`spatie-laravel-permission`](https://github.com/spatie/laravel-permission-rust)
(version 0.1.5): the same 18 permissions and 4 roles as h-dashboard, plus the three Records + Audit permissions (`view_audit`, `manage_records`, `transfer_record_ownership`; 21 total, `admin` only)
(`PermissionSeeder.php` and `RoleSeeder.php`), guard `web`, no teams.
Seed with `laravel db:seed permissions` (or with `laravel db:seed`);
re-running is safe. The seeded test user has no role (fail-closed).
The `/admin` route requires `manage_users` and redirects to
`/admin/users`; an unknown permission denies instead of erroring. Tables are PHP-compatible (`label` and
`created_at`/`updated_at` are created too) and `model_type` is
`App\Models\User`, so PHP and Rust read each other's grants.

### Personnel

- **Routes:** `/kargozini/persons` (list, create, edit); reading needs
  `kargozini` or `manage_personnel`, writing (create/edit/delete) needs
  `manage_personnel` only. Unit managers reach all personnel routes too.
- **Model:** `Person` in `src/models/person.rs` with `phone`,
  `birth_date`, `hire_date` and `status` (`active` default, `inactive`,
  `retired`), relations to the four reference tables
  `tahsils`/`estekhdams`/`semats`/`radifs` (migrations `000005` and
  `000006`), the `unit` relation (`persons.u_id`, migration `000008`)
  and a has-one relation to `User`; `PersonPolicy` lives
  beside the model.
- **List:** search by national code / first / last name (with Persian
  digit normalization) and by unit name, filter by each of the four
  references and by unit, sorting through an allowlist (including
  `unit_name`), pagination default 20 with 10/20/50 options; each row
  shows the unit name and whether the person has an active account.
- **Form:** create/edit with validation — `n_code` exactly 10
  characters, valid check digit and unique; `f_name`/`l_name` required;
  FKs must exist; `u_id` nullable and existing when given, picked from
  the unit tree (`UnitTreePicker.tsx`, indented by depth); `phone` at
  most 20 characters; dates valid; `status` only
  `active|inactive|retired`. The national code never changes on
  edit. The edit page shows the account status read-only.
- **Delete:** hard delete behind the `manage_personnel` gate; deleting
  a person with an active user account fails on the FK restrict, while
  a soft-deleted account does not block the delete.
- **Sample seeder:** `laravel db:seed sample_persons` creates six
  sample persons with valid national codes (re-running is safe); the
  default seeder still creates only the test login user, and sample
  data is opt-in.
- **Tests:** `tests/personnel.rs` (model, policy, routes, form, list,
  delete and the sample seeder).

Deliberate deviations from h-dashboard:

1. The national-code check digit is validated in the personnel form
   (unlike h-dashboard), so no national code can be registered whose
   owner could never log in.
2. The four reference FK columns are nullable for now and are tightened
   to NOT NULL later by a follow-up migration.
3. `persons.u_id` is nullable in the form (unlike h-dashboard, where it
   is required) — people seeded without a unit must stay editable; the
   column itself is nullable with `ON DELETE SET NULL`, so deleting a
   unit orphans its people instead of blocking the delete.

Soft-delete note: Laravel Rust 0.1.4 has no automatic soft-delete
filtering; the `deleted_at IS NULL` check on the user account is done
explicitly.

### Units

- **Tables and models (step 1):** `unit_types`, `unit_type_relationships`,
  `regions` and `units` (migrations `000007`), with `Unit` hierarchy via
  recursive CTE (`ancestor_ids` / `descendant_ids`, depth cap 100).
- **Seeders (step 2):** 23 unit types, 30 type relationships, 9 regions
  and 834 units copied from h-dashboard, idempotent, with the Postgres
  sequences reset past the seeded max id (`laravel db:seed units`).
- **`persons.u_id` (step 3):** nullable `u_id` on `persons` with the FK
  to `units` (`ON DELETE SET NULL`, `ON UPDATE CASCADE`, migration
  `000008`); `Person::unit` (BelongsTo) and `Unit::persons` (HasMany);
  the unit column, filter, name search and `unit_name` sorting in the
  personnel list; the shared `UnitTreePicker.tsx` in the personnel
  form and the list filter. Organizational scope comes with step 8
  (below).
- **`UnitPolicy` + routes (step 4):** `UnitPolicy` beside `Unit`
  (read and write: `organization`; ticket toggle:
  `manage_unit_tickets`); the seven `/units` routes in
  `src/routes/web.rs` behind `PermissionMiddleware` (`organization`),
  with stub handlers in `src/http/handlers/units.rs` that return a
  placeholder string — step 9 filled in delete / deactivate /
  ticket-toggle, step 10 filled the chart in.
  Tests in `tests/units.rs` (policy per role, guest redirect, 403
  without the grant, 200 on all seven routes with it).
- **List handler + page (step 5):** `units::index` in
  `src/http/handlers/units.rs` and `resources/js/pages/units/Index.tsx`
  — search in `name` (LIKE, every word must match), filters for unit
  type / region / parent / status, allowlisted sorting (`id`, `name`,
  `unit_type_name`, `region_name`, `parent_name`; the relation names
  come from eager-loaded `BelongsTo` relations and correlated
  subqueries, the parent one aliased since the table is `units`
  itself), pagination 20 with 10/20/50 options; columns like
  h-dashboard (name, description, unit type, region, parent unit,
  ticket acceptance, status). Organizational scope comes with step 8
  (below); the ticket toggle and delete come with step 9 (below).
- **Create/edit form (step 6):** `units::create` / `store` / `edit` /
  `update` in `src/http/handlers/units.rs` with `StoreUnit` /
  `UpdateUnit` (`Valid<T>`, mirroring `saveUnit()` in h-dashboard:
  `name` required, `unit_type_id` required and existing, `region_id`
  nullable and existing, `parent_id` required unless the type is the
  ministry root type, `description` at most 20000 characters) plus
  the three server rules the attributes cannot express — the
  parent's type must be allowed by the `unit_type_relationships`
  matrix (including the intentional self-edges `[22, 22]` and
  `[17, 17]`), no moving under itself or a descendant (via
  `structural_descendant_ids`), and root units only for admins (a
  unit that is already a root stays editable by anyone with
  `organization`); `can_receive_tickets` is `#[fill(skip)]` and is
  only written for holders of `manage_unit_tickets` — otherwise the
  submitted value is dropped, never overwritten. The shared
  `resources/js/components/UnitForm.tsx` (with `UnitTreePicker.tsx`
  for `parent_id`, which is required unless the root type is
  selected) backs `resources/js/pages/units/Create.tsx` and
  `Edit.tsx`.
- **`user_units` pivot + primary unit (step 7):** `user_units`
  (migration `000009`) — `user_id`, `unit_id` (indexed), `role`
  enum (`responsible | staff`, default `staff`), `is_primary`
  boolean (default `false`), timestamps, `unique(user_id,
  unit_id)`, both FKs `cascade` on delete, plus the partial unique
  index `user_units_one_primary_per_user` (at most one primary unit
  per user); `User::units()` (BelongsToMany with the `role` /
  `is_primary` pivot), `primary_unit()` and `set_primary_unit()`
  — the only sanctioned writer of `is_primary`, serialized per
  user with row locks like h-dashboard (#2052); the seeder
  (`laravel db:seed user_units`, also run by the default seeder)
  derives the pivot from `persons.u_id` like `UserUnitSeeder.php`;
  after a person is stored/updated with a `u_id`, that unit becomes
  the primary unit of the person's login account (no account, no
  error). The legacy `User::unit()` BelongsTo is not carried over —
  the `users` table has no `unit_id` column.
- **Organizational scope (step 8):** `access::accessible_unit_ids`
  in `src/support/access.rs` (the equivalent of h-dashboard's
  `AccessService::accessibleUnitIds()`) — the user's `user_units`
  memberships plus all active descendants via
  `Unit::descendant_ids` (recursive CTE, depth cap 100); no admin
  shortcut, like PHP: an admin with no memberships sees nothing, and
  an admin sees all units only when their memberships include the
  root. The units list and the personnel list show only accessible
  rows (a person with no unit is never listed — PHP's `whereIn`
  never matches NULL); the unit pickers offer only accessible units;
  the personnel form refuses a stored or submitted unit outside the
  set (403, PHP's transfer message), and the unit form refuses an
  edited unit or a new parent outside the set (403). Region rule
  (plan decision 12): an admin's `region_id ?: province_id`, anyone
  else's primary unit's region — the `province_id` field only
  reaches the form for admins. Tests in `tests/units.rs` and
  `tests/personnel.rs`.
- **Delete + deactivate + ticket toggle (step 9):**
  `unit_deletion::impact` in `src/support/unit_deletion.rs` (the
  equivalent of h-dashboard's `UnitDeletionService::impact()` and
  `describeImpact()`) counts only what exists in rust-health —
  child units (`units.parent_id`), personnel (`persons.u_id`) and
  accounts (`user_units.unit_id`, only users with `deleted_at IS
  NULL`, plan decision 11); tickets, disease cases, populations,
  hardware and todos are not counted yet and join the service when
  those modules land. `units::destroy` (hard delete, no soft
  delete — plan decision 11) is gated by `organization` plus the
  step-8 scope check, refuses with the impact message when a child,
  person or account is attached (an explicit children guard first,
  then the impact service; the `parent_id` FK is `restrict` as a
  backstop), and otherwise deletes — the person's `u_id` stays set
  exactly because the delete was refused. `units::set_inactive`
  writes `is_active` directly (deactivation keeps `persons.u_id`
  and `user_units` intact, unlike a delete); `units::toggle_tickets`
  needs `manage_unit_tickets` on top of the scope check and flips
  `can_receive_tickets` in one transaction with the row locked
  (#1849). The list page (`resources/js/pages/units/Index.tsx`)
  has delete / deactivate-or-reactivate / ticket-toggle buttons,
  with a confirm before delete and deactivation. Tests in
  `tests/units.rs` (impact counts incl. the soft-deleted account
  not counting, destroy refused with child / person / account,
  clean delete, `set_inactive` both ways, toggle gate and flip,
  403 for all three outside the scope).
- **Chart handler + page (step 10):** `units::chart` in
  `src/http/handlers/units.rs` and
  `resources/js/pages/units/Chart.tsx` — the org chart
  (`units/chart.blade.php` in h-dashboard, as an Inertia page).
  The tree holds only the caller's accessible units (step 8, no
  admin shortcut), nested in memory from one name-ordered query
  with the depth capped at `Unit::MAX_DEPTH` (100), so a
  `parent_id` cycle can never loop the page; orphans and
  cycle leftovers list as roots rather than being dropped. The
  first three levels open by default; a search term longer than
  2 characters expands the ancestors of its matches (at most 50,
  `SEARCH_MATCH_LIMIT`, id-ordered — the tree itself is never
  filtered). `?selected=<id>` fills the sticky detail panel:
  type and parent names, the direct and descendant user counts
  (both joining `users` with `deleted_at IS NULL`, plan decision
  11) and at most 20 roster rows (`ROSTER_LIMIT`, in `users.id`
  order, full name from `person`); a selected unit outside the
  scope is 403 with h-dashboard's message. The page is RTL
  Persian with a GET search form, client-side expand/collapse,
  `Link`-based selection that keeps the search, and a «و N کاربر
  دیگر در این واحد» line when the direct count exceeds the
  roster. The HR org chart (`/hr/org-chart`) stays out of scope.
  Tests in `tests/units.rs` (scoped tree, search expansion and
  the 50-match cap, counts + 20-row roster, 403 outside the
  scope, soft-deleted accounts not counted).

- **Feature tests + documentation (step 11, closing the section):**
  the plan checklist is covered end to end — access 302/403 with and
  without `organization`, form validation, the parent-type matrix
  (incl. the self-edges `[22, 22]` and `[17, 17]`), cycle rejection
  (under itself / a descendant), root creation and moving a unit to
  the root on update as admin-only (a unit that is already a root
  stays editable), organizational scope in the units list *and* the
  personnel list (out-of-scope persons and persons with NULL `u_id`
  are not listed), delete refused with the impact message when a
  child, person or account is connected, pagination and search, and
  the chart. Deliberate deviations carried through the section: the
  national-code check digit is validated in the personnel form, the
  reference-table FKs are nullable for now, `persons.u_id` is
  nullable in the personnel form, there is no admin shortcut in the
  organizational scope, persons with NULL `u_id` are excluded from
  the personnel list, and `unit_populations` / `boundaries` / `geom`
  stay deferred to the GIS phase.

### API

The API-first phase (phase 4) is complete: **12 of 12 tasks**. The
contract of record is `contracts/openapi.yaml` (OpenAPI 3.1) and the
Dart client is generated from it and compile-checked in CI
(`bash scripts/generate-api-client.sh` locally; the client is an
artifact only, never committed).

Fixed v1 contracts:

- **Error envelope:** every v1 error is exactly
  `{message, code, errors?}` (`errors` only on 422) with the closed
  code list: `AUTH_INVALID_CREDENTIALS`, `AUTH_UNAUTHENTICATED`,
  `AUTH_FORBIDDEN`, `RESOURCE_NOT_FOUND`, `VALIDATION_FAILED`,
  `RATE_LIMITED` (with `Retry-After`), `TOKEN_REFRESH_TOO_EARLY`,
  `CONFLICT`, `PRECONDITION_FAILED`, `SERVER_ERROR` (no internals),
  plus, from user/role management task 2 of 12, `STEP_UP_REQUIRED`
  and `PASSWORD_CHANGE_REQUIRED` (rust-health local additions) and
  `ROLE_NOT_FOUND`, `PERMISSION_NOT_FOUND`,
  `ROLE_ASSIGNMENT_CONFLICT`, `SCOPE_REQUIRED`, `SCOPE_INVALID`,
  `SCOPE_OUT_OF_AUTHORITY`, plus, from task 9 of 12,
  `CURRENT_PASSWORD_INVALID` and `PASSWORD_POLICY_FAILED` (the
  shared identity contract's codes).
- **One pagination shape:** `{data, meta:{current_page, per_page,
  total, last_page}, links:{first, last, prev, next}}`; `per_page`
  default 20, cap 100, invalid values 422 with no silent clamp.
- **Masked national code:** `n_code` is never returned in full
  (first three + last two) and is never a path parameter; persons
  deliberately omits `phone`/`birth_date` in v1 (PII minimisation).
- **Abilities:** `units:read` (from `organization`), `persons:read`
  (from `kargozini`/`manage_personnel`), `tickets:read`/
  `tickets:write` (from the ticket permissions) and, from user/role
  management task 2 of 12, `users:read` + `users:write` (only from
  `manage_users`) and `roles:read` + `roles:write` (only from
  `manage_roles`); an ability only attenuates and the fresh Spatie
  permission is also required (both halves; privilege assignment
  is a dual gate needing both pairs). Tokens issued before the
  mapping widened do not carry the new abilities until their next
  login or refresh (refresh rebuilds from current permissions; no
  token migration). Organizational scope is fail-closed and
  out-of-scope is the same uniform 404 `RESOURCE_NOT_FOUND`.
- **Idempotency-Key / If-Match:** `Idempotency-Key` is
  honoured on `POST /users` and planned with `POST /roles`;
  `If-Match` is honoured on `PUT /users/{id}` (stale ETag
  412) and planned with the role edits.
- **Token lifecycle:** 24-hour lifetime, refresh only in the last
  60 minutes (rotation with reuse detection), cap of 10 live
  tokens per user, daily prune with a 24-hour post-expiry grace.
- **CORS:** `CORS_ALLOWED_ORIGINS` (comma-separated); the empty
  default allows no browser origin.

Phase exit criteria (plan section 7) — all met and pinned by tests:

- [x] 100% of v1 routes documented in `contracts/openapi.yaml` with
  response schemas and reachable errors (contract test, no
  exclusions)
- [x] Zero `n_code` path parameters
- [x] Zero operations without access metadata (`x-access`, or
  `x-required-abilities` + `x-required-permissions`)
- [x] Negative scope tests present and green for both units and
  persons
- [x] The abilities↔permissions invariant holds for 100% of routes
- [x] The Dart client generated from the current spec (persons
  included) compiles in CI and the spec carries no examples with
  real data
- [x] All tests green, clippy and fmt clean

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

### Installation with Docker (PostGIS + Nginx)

Full install guide for **rust-health** on an Ubuntu server with
[PostGIS](https://postgis.net/), Redis and Nginx — **all in Docker**.
Based on
[h-dashboard's install guide (`install-guid.md`)](https://github.com/hiroshi-nakasaki/h-dashboard/blob/beta/install-guid.md)
and its
[`docker-compose-pgsql-.yml`](https://github.com/hiroshi-nakasaki/h-dashboard/blob/beta/docker-compose-pgsql-.yml),
with one important difference: in the previous project Nginx and PHP-FPM
ran on the Ubuntu host and only PostGIS and Redis were in Docker; in
rust-health, because there is no PHP-FPM, **Nginx also runs in Docker
as a reverse proxy to the Rust app (the compiled binary, not fastcgi)**,
and the app itself is a container too.

Tested on: Ubuntu 22.04 / 24.04 with Docker Engine and Compose v2.

#### 1. Requirements

| Component | Version |
|---|---|
| Docker Engine + Compose | v2 |
| Git | — |
| PostgreSQL | 16 **with PostGIS 3.4** (in Docker, image `postgis/postgis:16-3.4`) |
| Redis | 8.12.0 (in Docker, password-protected) |

The host needs no Rust, Node or PHP — the build happens inside Docker.

#### 2. Get the code

```shell
sudo adduser --disabled-password --gecos "" dashboard
sudo usermod -aG docker dashboard   # so the service user can manage compose
sudo su - dashboard
git clone https://github.com/hiroshi-nakasaki/rust-health.git rust-health
cd rust-health
```

#### 3. Configure the environment (`.env`)

```shell
cp .env.example .env
nano .env
```

Key values:

```ini
APP_NAME=rust-health
APP_ENV=local            # for a real install: production
APP_DEBUG=false          # must be false in production
APP_URL=http://127.0.0.1
APP_KEY=                 # generated in step 4

DB_DATABASE=rust_health
DB_USERNAME=rust_health
DB_PASSWORD=<redacted>

REDIS_PASSWORD=<redacted>
```

> **Change the passwords before the first `up`.** `.env.example` is a
> template: `DB_PASSWORD` and `REDIS_PASSWORD` ship with the
> placeholder `change-me-before-first-up`, committed to this public
> repository — treat them as public, not as secrets. Replace both with
> values of your own.
>
> **Postgres password gotcha:** `POSTGRES_PASSWORD` (the same
> `DB_PASSWORD`) only applies on the **first init** of the
> `postgis_data` volume. To change it on an existing volume:
>
> ```shell
> docker compose exec postgis psql -U <user> -d <db> \
>   -c "ALTER USER <user> WITH PASSWORD '<new>';"
> ```
>
> Every port is published on **127.0.0.1 only**: Postgres, Redis,
> pgAdmin and Nginx itself are reachable from this host, not from the
> LAN. To expose one on purpose, change its mapping in your local copy
> to `0.0.0.0:<host>:<container>` — do not commit that change.

#### 4. Build the image and generate `APP_KEY`

```shell
docker compose build
docker compose run --rm --no-deps app ./rust-health key:generate --show
```

Put the printed value (`base64:...`) in `.env` as `APP_KEY`. Without a
key, sessions and encrypted cookies do not work.

#### 5. Start the services

```shell
docker compose up -d
docker compose ps   # wait until rust-health-postgis shows (healthy)
```

Services (`docker-compose.yml`):

| Service | What it is | Port (127.0.0.1 only) |
|---|---|---|
| `app` | Rust binary (`./rust-health`, on `:8000`) | — (only Nginx reaches it) |
| `nginx` | reverse proxy to `app:8000` (config in `nginx.conf`) | `80` |
| `postgis` | `postgis/postgis:16-3.4` with a `pg_isready` healthcheck | `5432` |
| `redis` | `redis:8.12.0` with a password | `6379` |
| `worker` | opt-in (`--profile worker`) — `queue:work` | — |
| `pgadmin` | opt-in (`--profile tools`) | `8082` |

#### 6. Migrate and seed the test user

```shell
docker compose exec app ./rust-health migrate --force
docker compose exec app ./rust-health db:seed --force
```

`migrate --force` creates the `DB_DATABASE` database itself if it does
not exist yet. The seeder (`database/seeders/mod.rs`) creates one person
and one test user:

| Field | Value |
|---|---|
| National code (`n_code`) | `0012345679` |
| Password | `password` |

> These are **for non-production installs only**, and their values are
> in the public repository — never seed a production database with
> them, and never reuse that password elsewhere. On a production install
> (`APP_ENV=production`) do not run the seed; provision the
> administrator out of band beforehand.

#### 7. Verify

```shell
curl -I http://127.0.0.1/login   # expect 200 — the login page
curl -I http://127.0.0.1/up      # expect 200 — the app health check
curl -I http://127.0.0.1/        # expect 302 to /login — guests go to login
docker compose ps                # postgis must be healthy, redis up
docker compose logs -f app       # watch the log while you log in via browser
```

Then open `http://127.0.0.1/login` in a browser and sign in with the
test national code (`0012345679`) and password `password`. The login
form asks for the national code, not an email address: the `users` table
has no email column, and login uses `n_code` + password.

> Note: like h-dashboard, `/` sits behind `auth`: a guest gets a 302
> to `/login`, and a signed-in user sees the Welcome page (the
> post-login landing). In h-dashboard a signed-in user is redirected
> from `/` on to `/dashboard`; that redirect is added once a dashboard
> exists.

#### 8. Queue worker and scheduler (optional in phase 1)

Phase 1 has no queued jobs — the login-lockout listener only logs — so
the worker is off by default. When a later phase queues jobs:

```shell
docker compose --profile worker up -d
```

The scheduler (currently only the hourly `inspire`) runs from a host
cron entry:

```cron
* * * * * cd /home/dashboard/rust-health && docker compose exec -T app ./rust-health schedule:run >> /dev/null 2>&1
```

#### 9. Before production

- Confirm `APP_ENV=production` and `APP_DEBUG=false` in `.env` — with
  debug on, server errors show their details to everyone.
- Change the passwords (`DB_PASSWORD`, `REDIS_PASSWORD`, `APP_KEY`)
  away from the template values (step 3).
- **Trust proxies:** behind Nginx, the client IP login sees is
  currently the Nginx container's IP, not the real user — so the
  5-failed-attempts-per-minute limit is counted on one shared IP
  instead of per IP. Before production, add this in `src/app.rs`
  (the Docker network is usually `172.16.0.0/12`):
  ```rust
  .with_middleware(|middleware, _| {
      middleware.trust_proxies(["172.16.0.0/12"]);
  })
  ```
- This guide has no TLS: before exposing the app beyond localhost,
  terminate TLS in front of this server (or add a 443 block to
  `nginx.conf`).

#### Troubleshooting

| Symptom | Cause | Fix |
|---|---|---|
| `postgis` never becomes healthy | Bad password or volume | `docker compose logs postgis`; if you changed the password after the first init, use the `ALTER USER` from step 3 |
| Session/encryption errors after login | `APP_KEY` missing or wrong | Redo step 4, then `docker compose restart app` |
| `Vite manifest not found` | Frontend not built | `docker compose build --no-cache app`, then `up -d` |
| Database connection errors | PostGIS not up yet | Wait until it is healthy; `DATABASE_URL` in compose is built from `postgis` |
| Port 80 already in use | Another service on 80 | Change the nginx mapping in your local copy to `127.0.0.1:<port>:80` |
