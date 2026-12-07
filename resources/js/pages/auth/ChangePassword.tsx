import { Form, usePage } from '@inertiajs/react';

// Minimal working change-password form, mirroring the login page.
// The Persian RTL rebuild of this page is a separate task; this page
// only needs to submit the form correctly and show the success
// message flashed by the handler.
export default function ChangePassword() {
    const { flash } = usePage<{ flash?: { status?: string } }>().props;

    return (
        <div className="flex min-h-screen flex-col items-center justify-center bg-white px-4">
            <div className="w-full max-w-sm">
                <h1 className="mb-6 text-center text-xl font-semibold text-zinc-800">تغییر رمز عبور</h1>

                {flash?.status && (
                    <p className="mb-4 rounded-md bg-green-50 px-3 py-2 text-sm text-green-700">{flash.status}</p>
                )}

                <Form action="/change-password" method="post">
                    {({ errors, processing }) => (
                        <div className="flex flex-col gap-4">
                            <div>
                                <label
                                    htmlFor="current_password"
                                    className="mb-1 block text-sm font-medium text-zinc-700"
                                >
                                    رمز فعلی
                                </label>
                                <input
                                    id="current_password"
                                    type="password"
                                    name="current_password"
                                    autoComplete="current-password"
                                    required
                                    className="w-full rounded-md border border-zinc-300 px-3 py-2 text-sm focus:border-zinc-500 focus:outline-none"
                                />
                                {errors.current_password && (
                                    <p className="mt-1 text-sm text-red-600">{errors.current_password}</p>
                                )}
                            </div>

                            <div>
                                <label htmlFor="password" className="mb-1 block text-sm font-medium text-zinc-700">
                                    رمز جدید
                                </label>
                                <input
                                    id="password"
                                    type="password"
                                    name="password"
                                    autoComplete="new-password"
                                    required
                                    className="w-full rounded-md border border-zinc-300 px-3 py-2 text-sm focus:border-zinc-500 focus:outline-none"
                                />
                                {errors.password && <p className="mt-1 text-sm text-red-600">{errors.password}</p>}
                            </div>

                            <div>
                                <label
                                    htmlFor="password_confirmation"
                                    className="mb-1 block text-sm font-medium text-zinc-700"
                                >
                                    تکرار رمز جدید
                                </label>
                                <input
                                    id="password_confirmation"
                                    type="password"
                                    name="password_confirmation"
                                    autoComplete="new-password"
                                    required
                                    className="w-full rounded-md border border-zinc-300 px-3 py-2 text-sm focus:border-zinc-500 focus:outline-none"
                                />
                                {errors.password_confirmation && (
                                    <p className="mt-1 text-sm text-red-600">{errors.password_confirmation}</p>
                                )}
                            </div>

                            <button
                                type="submit"
                                disabled={processing}
                                className="rounded-md bg-zinc-900 px-4 py-2 text-sm font-medium text-white transition hover:bg-zinc-700 disabled:opacity-50"
                            >
                                {processing ? 'در حال تغییر…' : 'تغییر رمز عبور'}
                            </button>
                        </div>
                    )}
                </Form>
            </div>
        </div>
    );
}
