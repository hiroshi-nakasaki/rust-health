// Edit-role page (user/role management task 11 of 12):
// full-sync of name, Persian label and the permission set,
// diffed server-side like the API. Step-up only when a
// permission is added; an effective change revokes holders'
// API tokens.
import { Head } from '@inertiajs/react';
import { AdminNav, RoleForm, type AdminRole, type NamedOption } from '../../../components/AdminNamedForms';

interface Props {
    role: AdminRole;
    permissions: NamedOption[];
    is_admin: boolean;
}

export default function Edit({ role, permissions }: Props) {
    return (
        <div dir="rtl" lang="fa" className="min-h-screen bg-zinc-50 font-sans text-zinc-800">
            <Head title={`ویرایش نقش ${role.label}`} />

            <div className="mx-auto max-w-3xl px-4 py-8 sm:px-6">
                <AdminNav current="/admin/roles" />
                <h1 className="mb-2 text-2xl font-bold">ویرایش نقش</h1>
                <p className="mb-6 text-sm text-zinc-500">
                    {role.users_count} کاربر این نقش را دارند
                    {role.held_by_current
                        ? ' و شما هم یکی از دارندگان آن هستید؛ تغییر مجوزهای آن برای شما مجاز نیست'
                        : ''}
                    .
                </p>

                <RoleForm
                    initial={{
                        name: role.name,
                        label: role.label,
                        permission_ids: role.permissions.map((permission) => permission.id),
                        current_password: '',
                    }}
                    currentPermissionIds={role.permissions.map((permission) => permission.id)}
                    permissions={permissions}
                    submitLabel="ذخیره تغییرات"
                    backHref="/admin/roles"
                    onSubmit={(form) => form.put(`/admin/roles/${role.id}`)}
                />
            </div>
        </div>
    );
}
