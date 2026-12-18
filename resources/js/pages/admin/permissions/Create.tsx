// Create-permission page (user/role management task 11 of
// 12): admin-only, with step-up — a new permission is a new
// privilege definition.
import { Head } from '@inertiajs/react';
import { AdminNav, PermissionForm } from '../../../components/AdminNamedForms';

export default function Create() {
    return (
        <div dir="rtl" lang="fa" className="min-h-screen bg-zinc-50 font-sans text-zinc-800">
            <Head title="ایجاد مجوز" />

            <div className="mx-auto max-w-3xl px-4 py-8 sm:px-6">
                <AdminNav current="/admin/permissions" />
                <h1 className="mb-6 text-2xl font-bold">ایجاد مجوز جدید</h1>

                <PermissionForm
                    initial={{ name: '', label: '', current_password: '' }}
                    requireStepUp
                    submitLabel="ایجاد مجوز"
                    backHref="/admin/permissions"
                    note="ساخت مجوز فقط برای مدیر کل مجاز است و تأیید رمز شما را می‌خواهد."
                    onSubmit={(form) => form.post('/admin/permissions')}
                />
            </div>
        </div>
    );
}
