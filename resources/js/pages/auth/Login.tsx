import { useState } from 'react';
import { Form, Head } from '@inertiajs/react';

// Persian RTL login page, rebuilt from h-dashboard's Livewire login
// (resources/views/livewire/auth/login.blade.php in h-dashboard, fork
// branch beta): same two-column layout, gradient blobs, glass card,
// floating-label fields with icons, password visibility toggle,
// «مرا به خاطر بسپار», and the «برای ثبت‌نام با مدیر سیستم تماس
// بگیرید» footer — with no registration link, like h-dashboard where
// the /register route is commented out.
//
// Frontend choice: an Inertia React page, not a plain HTML page and not
// Livewire/Blade (neither exists in this repo). The login handler already
// returns inertia::render("auth/Login"), and app.html + app.tsx render
// every page through Inertia, so a plain page would bypass that plumbing
// (CSRF, session, shared props) for no benefit. The page stays simple on
// purpose: no theme selector and no art component — this repo has no theme
// system and no brand-art asset yet — and no «فراموشی رمز عبور؟» link,
// because rust-health has no password-reset flow yet and a dead `#` link
// would be misleading. The Alpine `x-data` toggle from h-dashboard is
// plain React state here.
export default function Login() {
    const [showPassword, setShowPassword] = useState(false);

    return (
        <div dir="rtl" lang="fa" className="relative flex min-h-screen overflow-hidden bg-zinc-50 font-sans">
            <Head title="ورود به سیستم" />

            {/* Background blobs — same palette as h-dashboard's login page. */}
            <div aria-hidden="true" className="pointer-events-none fixed inset-0 overflow-hidden">
                <div className="absolute -top-[10%] -right-[8%] h-[45%] w-[45%] rounded-full bg-gradient-to-br from-[#F8B803] to-[#FF750F] opacity-25 blur-3xl" />
                <div className="absolute -bottom-[15%] -left-[8%] h-[40%] w-[40%] rounded-full bg-gradient-to-br from-[#F0304E] to-[#7C3AED] opacity-20 blur-3xl" />
                <div className="absolute top-[35%] left-[35%] h-[35%] w-[35%] rounded-full bg-gradient-to-br from-[#22D3EE] to-[#F8B803] opacity-15 blur-3xl" />
            </div>

            {/* Brand side — desktop only, like h-dashboard. */}
            <div className="relative z-10 hidden w-1/2 flex-col justify-between p-12 lg:flex">
                <p className="text-3xl font-extrabold text-zinc-800">rust-health</p>

                <div className="space-y-6">
                    <h1 className="bg-gradient-to-l from-[#F8B803] via-[#FF750F] to-[#7C3AED] bg-clip-text text-4xl leading-tight font-extrabold text-transparent">
                        داشبورد مدیریت سلامت
                    </h1>
                    <p className="max-w-md text-base leading-8 text-zinc-500">
                        برای ورود به حساب کاربری، کد ملی و رمز عبور خود را وارد کنید.
                    </p>
                    <div className="flex flex-wrap gap-x-6 gap-y-3 text-sm font-medium text-zinc-600">
                        <span className="flex items-center gap-2">
                            <span className="flex size-5 items-center justify-center rounded-full bg-amber-500/20 text-amber-600">
                                <svg className="size-3" fill="none" stroke="currentColor" viewBox="0 0 24 24">
                                    <path
                                        strokeLinecap="round"
                                        strokeLinejoin="round"
                                        strokeWidth="3"
                                        d="M5 13l4 4L19 7"
                                    />
                                </svg>
                            </span>
                            امنیت بالا
                        </span>
                        <span className="flex items-center gap-2">
                            <span className="flex size-5 items-center justify-center rounded-full bg-amber-500/20 text-amber-600">
                                <svg className="size-3" fill="none" stroke="currentColor" viewBox="0 0 24 24">
                                    <path
                                        strokeLinecap="round"
                                        strokeLinejoin="round"
                                        strokeWidth="3"
                                        d="M5 13l4 4L19 7"
                                    />
                                </svg>
                            </span>
                            رابط کاربری مدرن
                        </span>
                    </div>
                </div>

                <p className="text-sm text-zinc-400">ورود با کد ملی — بدون ثبت‌نام عمومی</p>
            </div>

            {/* Login form side */}
            <div className="relative z-10 flex flex-1 items-center justify-center p-6 sm:p-12">
                <div className="w-full max-w-md">
                    {/* Mobile brand */}
                    <div className="mb-8 text-center lg:hidden">
                        <p className="mb-2 text-2xl font-extrabold text-zinc-800">rust-health</p>
                        <p className="text-sm text-zinc-500">داشبورد مدیریت سلامت</p>
                    </div>

                    {/* Glass card */}
                    <div className="space-y-8 rounded-2xl border border-zinc-200/70 bg-white/80 p-8 shadow-xl backdrop-blur sm:p-10">
                        {/* Header */}
                        <div className="space-y-2 text-center">
                            <div className="mx-auto mb-4 flex size-16 items-center justify-center rounded-2xl bg-gradient-to-br from-[#F8B803] to-[#FF750F] shadow-lg shadow-orange-500/30">
                                <svg
                                    className="size-8 text-white"
                                    fill="none"
                                    stroke="currentColor"
                                    viewBox="0 0 24 24"
                                >
                                    <path
                                        strokeLinecap="round"
                                        strokeLinejoin="round"
                                        strokeWidth="2"
                                        d="M16 7a4 4 0 11-8 0 4 4 0 018 0zM12 14a7 7 0 00-7 7h14a7 7 0 00-7-7z"
                                    />
                                </svg>
                            </div>
                            <h2 className="text-2xl font-bold text-zinc-800">ورود به حساب کاربری</h2>
                            <p className="text-sm text-zinc-500">اطلاعات حساب خود را وارد کنید</p>
                        </div>

                        <Form action="/login" method="post">
                            {({ errors, processing }) => (
                                <div className="space-y-5">
                                    {/* Error alert — role="alert" so a failed login is
                                        announced, not just shown (h-dashboard #957). */}
                                    {errors.n_code && (
                                        <div
                                            role="alert"
                                            className="rounded-xl border border-red-200 bg-red-50 px-4 py-3"
                                        >
                                            <p className="text-sm font-medium text-red-700">خطا</p>
                                            <p className="mt-0.5 text-sm text-red-600">{errors.n_code}</p>
                                        </div>
                                    )}

                                    {/* National code field */}
                                    <div className="group relative">
                                        <div className="pointer-events-none absolute inset-y-0 right-0 flex items-center pr-4 text-zinc-400 transition-colors group-focus-within:text-amber-600">
                                            <svg
                                                className="size-5"
                                                fill="none"
                                                stroke="currentColor"
                                                viewBox="0 0 24 24"
                                            >
                                                <path
                                                    strokeLinecap="round"
                                                    strokeLinejoin="round"
                                                    strokeWidth="2"
                                                    d="M16 7a4 4 0 11-8 0 4 4 0 018 0zM12 14a7 7 0 00-7 7h14a7 7 0 00-7-7z"
                                                />
                                            </svg>
                                        </div>
                                        <input
                                            id="n_code"
                                            type="text"
                                            name="n_code"
                                            inputMode="numeric"
                                            autoComplete="username"
                                            maxLength={10}
                                            required
                                            placeholder=" "
                                            className="peer w-full rounded-xl border border-zinc-300 bg-white px-3 py-3 pr-12 text-sm text-zinc-800 transition focus:border-amber-500 focus:bg-white focus:ring-2 focus:ring-amber-500/30 focus:outline-none"
                                        />
                                        <label
                                            htmlFor="n_code"
                                            className="pointer-events-none absolute top-1/2 right-12 -translate-y-1/2 text-sm text-zinc-400 transition-all duration-300 peer-focus:-top-2.5 peer-focus:bg-white peer-focus:px-1 peer-focus:text-xs peer-focus:text-amber-600 peer-[:not(:placeholder-shown)]:-top-2.5 peer-[:not(:placeholder-shown)]:bg-white peer-[:not(:placeholder-shown)]:px-1 peer-[:not(:placeholder-shown)]:text-xs"
                                        >
                                            کد ملی
                                        </label>
                                    </div>

                                    {/* Password field */}
                                    <div className="group relative">
                                        <div className="pointer-events-none absolute inset-y-0 right-0 flex items-center pr-4 text-zinc-400 transition-colors group-focus-within:text-amber-600">
                                            <svg
                                                className="size-5"
                                                fill="none"
                                                stroke="currentColor"
                                                viewBox="0 0 24 24"
                                            >
                                                <path
                                                    strokeLinecap="round"
                                                    strokeLinejoin="round"
                                                    strokeWidth="2"
                                                    d="M15 7a2 2 0 012 2m4 0a6 6 0 01-7.743 5.743L11 17H9v2H7v2H4a1 1 0 01-1-1v-2.586a1 1 0 01.293-.707l5.964-5.964A6 6 0 1121 9z"
                                                />
                                            </svg>
                                        </div>
                                        <input
                                            id="password"
                                            type={showPassword ? 'text' : 'password'}
                                            name="password"
                                            autoComplete="current-password"
                                            required
                                            placeholder=" "
                                            className="peer w-full rounded-xl border border-zinc-300 bg-white px-3 py-3 pr-12 pl-12 text-sm text-zinc-800 transition focus:border-amber-500 focus:bg-white focus:ring-2 focus:ring-amber-500/30 focus:outline-none"
                                        />
                                        <label
                                            htmlFor="password"
                                            className="pointer-events-none absolute top-1/2 right-12 -translate-y-1/2 text-sm text-zinc-400 transition-all duration-300 peer-focus:-top-2.5 peer-focus:bg-white peer-focus:px-1 peer-focus:text-xs peer-focus:text-amber-600 peer-[:not(:placeholder-shown)]:-top-2.5 peer-[:not(:placeholder-shown)]:bg-white peer-[:not(:placeholder-shown)]:px-1 peer-[:not(:placeholder-shown)]:text-xs"
                                        >
                                            رمز عبور
                                        </label>
                                        {/* Toggle password visibility */}
                                        <button
                                            type="button"
                                            onClick={() => setShowPassword((show) => !show)}
                                            aria-label={showPassword ? 'پنهان‌کردن رمز عبور' : 'نمایش رمز عبور'}
                                            className="absolute inset-y-0 left-0 flex items-center pl-4 text-zinc-400 transition-colors hover:text-amber-600"
                                        >
                                            {showPassword ? (
                                                <svg
                                                    className="size-5"
                                                    fill="none"
                                                    stroke="currentColor"
                                                    viewBox="0 0 24 24"
                                                >
                                                    <path
                                                        strokeLinecap="round"
                                                        strokeLinejoin="round"
                                                        strokeWidth="2"
                                                        d="M13.875 18.825A10.05 10.05 0 0112 19c-4.478 0-8.268-2.943-9.543-7a9.97 9.97 0 011.563-3.029m5.858.908a3 3 0 114.243 4.243M9.878 9.878l4.242 4.242M9.88 9.88l-3.29-3.29m7.532 7.532l3.29 3.29M3 3l3.59 3.59m0 0A9.953 9.953 0 0112 5c4.478 0 8.268 2.943 9.543 7a10.025 10.025 0 01-4.132 5.411m0 0L21 21"
                                                    />
                                                </svg>
                                            ) : (
                                                <svg
                                                    className="size-5"
                                                    fill="none"
                                                    stroke="currentColor"
                                                    viewBox="0 0 24 24"
                                                >
                                                    <path
                                                        strokeLinecap="round"
                                                        strokeLinejoin="round"
                                                        strokeWidth="2"
                                                        d="M15 12a3 3 0 11-6 0 3 3 0 016 0z"
                                                    />
                                                    <path
                                                        strokeLinecap="round"
                                                        strokeLinejoin="round"
                                                        strokeWidth="2"
                                                        d="M2.458 12C3.732 7.943 7.523 5 12 5c4.478 0 8.268 2.943 9.542 7-1.274 4.057-5.064 7-9.542 7-4.477 0-8.268-2.943-9.542-7z"
                                                    />
                                                </svg>
                                            )}
                                        </button>
                                    </div>

                                    {/* Remember me */}
                                    <div className="flex items-center text-sm">
                                        <label className="flex cursor-pointer items-center gap-2">
                                            <input
                                                type="checkbox"
                                                name="remember"
                                                value="1"
                                                className="size-4 accent-amber-600"
                                            />
                                            <span className="text-zinc-600">مرا به خاطر بسپار</span>
                                        </label>
                                    </div>

                                    {/* Submit */}
                                    <button
                                        type="submit"
                                        disabled={processing}
                                        className="w-full rounded-xl bg-gradient-to-l from-[#F8B803] to-[#FF750F] px-4 py-3 text-sm font-bold text-white shadow-lg shadow-orange-500/30 transition hover:shadow-xl hover:shadow-orange-500/40 disabled:opacity-50"
                                    >
                                        {processing ? 'در حال ورود…' : 'ورود به سیستم'}
                                    </button>
                                </div>
                            )}
                        </Form>

                        {/* Footer — no registration link, like h-dashboard. */}
                        <p className="text-center text-sm text-zinc-500">برای ثبت‌نام با مدیر سیستم تماس بگیرید</p>
                    </div>
                </div>
            </div>
        </div>
    );
}
