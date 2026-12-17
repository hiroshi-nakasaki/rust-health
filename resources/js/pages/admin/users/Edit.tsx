// Edit-account page (user/role management task 10 of 12):
// full-sync of roles, direct permissions and unit memberships
// on the shared access form. The person's identity is read-only
// (masked national code, never full; no person change).
// Step-up is asked only when the diff adds privilege.
import { Head } from '@inertiajs/react';
import UserAccessForm, { type AdminUser, type NamedOption } from '../../../components/UserAccessForm';
import type { UnitTreeOption } from '../../../components/UnitTreePicker';

interface Props {
    user: AdminUser;
    roles: NamedOption[];
    permissions: NamedOption[];
    units: UnitTreeOption[];
}

export default function Edit({ user, roles, permissions, units }: Props) {
    const primary = user.units.find((unit) => unit.is_primary);

    return (
        <div dir="rtl" lang="fa" className="min-h-screen bg-zinc-50 font-sans text-zinc-800">
            <Head title={`ویرایش حساب ${user.name}`} />

            <div className="mx-auto max-w-3xl px-4 py-8 sm:px-6">
                <h1 className="mb-6 text-2xl font-bold">ویرایش حساب کاربری</h1>

                <UserAccessForm
                    initial={{
                        person_id: null,
                        password: '',
                        role_ids: user.roles.map((role) => role.id),
                        direct_permission_ids: user.direct_permissions.map((permission) => permission.id),
                        unit_ids: user.units.map((unit) => unit.id),
                        unit_roles: user.units.map((unit) => unit.role),
                        primary_unit_id: primary ? primary.id : null,
                        current_password: '',
                    }}
                    currentRoleIds={user.roles.map((role) => role.id)}
                    currentPermissionIds={user.direct_permissions.map((permission) => permission.id)}
                    roles={roles}
                    permissions={permissions}
                    units={units}
                    submitLabel="ذخیره تغییرات"
                    onSubmit={(form) => form.put(`/admin/users/${user.id}`)}
                >
                    {() => (
                        <section className="rounded-2xl border border-zinc-200/70 bg-white p-4 shadow-sm sm:p-6">
                            <div className="flex flex-wrap items-center justify-between gap-3">
                                <div>
                                    <p className="font-bold">{user.name}</p>
                                    <p dir="ltr" className="mt-1 text-right text-xs text-zinc-400">
                                        {user.n_code}
                                    </p>
                                </div>
                                <div className="flex gap-2">
                                    {user.is_active ? (
                                        <span className="rounded-full bg-green-50 px-2.5 py-1 text-xs font-medium text-green-700">
                                            فعال
                                        </span>
                                    ) : (
                                        <span className="rounded-full bg-zinc-100 px-2.5 py-1 text-xs font-medium text-zinc-500">
                                            غیرفعال
                                        </span>
                                    )}
                                    {user.must_change_password && (
                                        <span className="rounded-full bg-amber-50 px-2.5 py-1 text-xs font-medium text-amber-700">
                                            باید رمز را تغییر دهد
                                        </span>
                                    )}
                                </div>
                            </div>
                            <p className="mt-2 text-xs text-zinc-400">
                                شخص و کد ملی قابل تغییر نیستند. حذف امتیاز و ویرایش خنثی بدون تأیید رمز انجام می‌شود؛
                                افزودن نقش یا مجوز تأیید رمز شما را می‌خواهد.
                            </p>
                        </section>
                    )}
                </UserAccessForm>
            </div>
        </div>
    );
}
