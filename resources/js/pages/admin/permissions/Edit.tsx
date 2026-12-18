// Edit-permission page (user/role management task 11 of 12):
// the Persian label edits under `manage_roles`; renaming is
// admin-only and never for a reserved permission, so the name
// field is disabled otherwise (the server enforces the same).
import { Head } from '@inertiajs/react';
import { AdminNav, PermissionForm, type AdminPermission } from '../../../components/AdminNamedForms';

interface Props {
    permission: AdminPermission;
    is_admin: boolean;
}

export default function Edit({ permission, is_admin }: Props) {
    const nameDisabled = !is_admin || permission.is_reserved;

    return (
        <div dir="rtl" lang="fa" className="min-h-screen bg-zinc-50 font-sans text-zinc-800">
            <Head title={`ویرایش مجوز ${permission.label}`} />

            <div className="mx-auto max-w-3xl px-4 py-8 sm:px-6">
                <AdminNav current="/admin/permissions" />
                <h1 className="mb-2 text-2xl font-bold">ویرایش مجوز</h1>
                <p className="mb-6 text-sm text-zinc-500">
                    {permission.roles_count} نقش و {permission.users_count} کاربر مستقیم این مجوز را دارند.
                </p>

                <PermissionForm
                    initial={{ name: permission.name, label: permission.label, current_password: '' }}
                    nameDisabled={nameDisabled}
                    submitLabel="ذخیره تغییرات"
                    backHref="/admin/permissions"
                    note={
                        permission.is_reserved
                            ? 'این مجوز رزرو شده است؛ حذف و تغییرنام آن مجاز نیست، فقط برچسب آن ویرایش می‌شود.'
                            : nameDisabled
                              ? 'تغییرنام مجوز فقط برای مدیر کل مجاز است؛ برچسب آن را می‌توانید ویرایش کنید.'
                              : 'تغییرنام مجوز توکن‌های API دارندگان آن را باطل می‌کند؛ ویرایش برچسب هیچ توکنی را باطل نمی‌کند.'
                    }
                    onSubmit={(form) => form.put(`/admin/permissions/${permission.id}`)}
                />
            </div>
        </div>
    );
}
