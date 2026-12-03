import { Form } from '@inertiajs/react';

// Minimal working login form. The Persian RTL rebuild of this page
// (h-dashboard styling, "contact the admin to register" line) is a
// separate task; this page only needs to submit the form correctly.
export default function Login() {
    return (
        <div className="flex min-h-screen flex-col items-center justify-center bg-white px-4">
            <div className="w-full max-w-sm">
                <h1 className="mb-6 text-center text-xl font-semibold text-zinc-800">ورود به سیستم</h1>

                <Form action="/login" method="post">
                    {({ errors, processing }) => (
                        <div className="flex flex-col gap-4">
                            <div>
                                <label htmlFor="n_code" className="mb-1 block text-sm font-medium text-zinc-700">
                                    کد ملی
                                </label>
                                <input
                                    id="n_code"
                                    type="text"
                                    name="n_code"
                                    inputMode="numeric"
                                    autoComplete="username"
                                    maxLength={10}
                                    required
                                    className="w-full rounded-md border border-zinc-300 px-3 py-2 text-sm focus:border-zinc-500 focus:outline-none"
                                />
                                {errors.n_code && <p className="mt-1 text-sm text-red-600">{errors.n_code}</p>}
                            </div>

                            <div>
                                <label htmlFor="password" className="mb-1 block text-sm font-medium text-zinc-700">
                                    رمز عبور
                                </label>
                                <input
                                    id="password"
                                    type="password"
                                    name="password"
                                    autoComplete="current-password"
                                    required
                                    className="w-full rounded-md border border-zinc-300 px-3 py-2 text-sm focus:border-zinc-500 focus:outline-none"
                                />
                                {errors.password && <p className="mt-1 text-sm text-red-600">{errors.password}</p>}
                            </div>

                            <label className="flex items-center gap-2 text-sm text-zinc-700">
                                <input type="checkbox" name="remember" value="1" className="size-4" />
                                مرا به خاطر بسپار
                            </label>

                            <button
                                type="submit"
                                disabled={processing}
                                className="rounded-md bg-zinc-900 px-4 py-2 text-sm font-medium text-white transition hover:bg-zinc-700 disabled:opacity-50"
                            >
                                {processing ? 'در حال ورود…' : 'ورود به سیستم'}
                            </button>
                        </div>
                    )}
                </Form>
            </div>
        </div>
    );
}
