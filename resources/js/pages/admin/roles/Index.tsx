// Admin roles list (user/role management task 11 of 12):
// Persian label, permission set/count and holder count, with
// search, allowlisted sorting and 10/20/50 pagination like the
// other admin lists. The `admin` role is reserved and offers no
// edit/delete; a role the viewer holds offers no delete (the
// server refuses both the same way — this only hides buttons).
import { Form, Head, Link, useForm, usePage } from '@inertiajs/react';
import { useState } from 'react';
import {
    AdminNav,
    ConfirmModal,
    Pagination,
    actionClass,
    dangerActionClass,
    inputClass,
    labelClass,
    primaryButtonClass,
    type AdminRole,
    type Paginator,
} from '../../../components/AdminNamedForms';

interface AppliedFilters {
    search: string | null;
    sort: string;
    direction: string;
    per_page: number;
}

interface Props {
    roles: Paginator<AdminRole>;
    filters: AppliedFilters;
    is_admin: boolean;
    current_user_id: number;
}

export default function Index({ roles, filters, is_admin }: Props) {
    const { flash } = usePage<{ flash?: { status?: string; error?: string } }>().props;
    const [deleting, setDeleting] = useState<AdminRole | null>(null);
    const deleteForm = useForm({});

    function sortHref(sort: string) {
        const params = new URLSearchParams();
        if (filters.search) params.set('search', filters.search);
        params.set('sort', sort);
        params.set('direction', filters.sort === sort && filters.direction === 'asc' ? 'desc' : 'asc');
        if (filters.per_page !== 20) params.set('per_page', String(filters.per_page));
        return `/admin/roles?${params.toString()}`;
    }

    const from = roles.from ?? 0;

    return (
        <div dir="rtl" lang="fa" className="min-h-screen bg-zinc-50 font-sans text-zinc-800">
            <Head title="مدیریت نقش‌ها" />

            <div className="mx-auto max-w-6xl px-4 py-8 sm:px-6">
                <AdminNav current="/admin/roles" />
                {flash?.status && (
                    <p className="mb-4 rounded-xl bg-green-50 px-4 py-3 text-sm text-green-700">{flash.status}</p>
                )}
                {flash?.error && (
                    <p className="mb-4 rounded-xl bg-red-50 px-4 py-3 text-sm text-red-700">{flash.error}</p>
                )}

                <div className="mb-6 flex flex-wrap items-center justify-between gap-4">
                    <div>
                        <h1 className="text-2xl font-bold">مدیریت نقش‌ها</h1>
                        <p className="mt-1 text-sm text-zinc-500">{roles.total} نقش</p>
                    </div>
                    <Link href="/admin/roles/create" className={primaryButtonClass}>
                        ایجاد نقش جدید
                    </Link>
                </div>

                <Form
                    method="get"
                    action="/admin/roles"
                    className="mb-6 rounded-2xl border border-zinc-200/70 bg-white p-4 shadow-sm"
                >
                    <div className="flex flex-wrap items-end gap-3">
                        <label className="grow basis-48">
                            <span className={labelClass}>جستجو</span>
                            <input
                                type="search"
                                autoComplete="off"
                                name="search"
                                defaultValue={filters.search ?? ''}
                                placeholder="نام یا برچسب نقش"
                                className={inputClass}
                            />
                        </label>
                        <label>
                            <span className={labelClass}>در هر صفحه</span>
                            <select name="per_page" defaultValue={filters.per_page} className={inputClass}>
                                {[10, 20, 50].map((size) => (
                                    <option key={size} value={size}>
                                        {size}
                                    </option>
                                ))}
                            </select>
                        </label>
                        <button
                            type="submit"
                            className="rounded-xl bg-zinc-800 px-4 py-2 text-sm font-bold text-white transition hover:bg-zinc-700"
                        >
                            جستجو
                        </button>
                        <Link
                            href="/admin/roles"
                            className="rounded-xl px-3 py-2 text-sm text-zinc-500 transition hover:text-zinc-800"
                        >
                            پاک‌کردن فیلترها
                        </Link>
                    </div>
                </Form>

                {roles.data.length === 0 ? (
                    <p className="rounded-2xl border border-zinc-200/70 bg-white p-8 text-center text-sm text-zinc-500 shadow-sm">
                        موردی یافت نشد.
                    </p>
                ) : (
                    <div className="overflow-x-auto rounded-2xl border border-zinc-200/70 bg-white shadow-sm">
                        <table className="w-full text-sm">
                            <thead>
                                <tr className="border-b border-zinc-200 bg-zinc-50 text-zinc-500">
                                    {[
                                        { key: 'id', label: '#' },
                                        { key: 'label', label: 'نقش' },
                                        { key: 'name', label: 'نام' },
                                        { key: 'created_at', label: 'تاریخ ساخت' },
                                    ].map(({ key, label }) => (
                                        <th
                                            key={key}
                                            scope="col"
                                            className="px-4 py-3 text-right font-medium whitespace-nowrap"
                                        >
                                            <Link href={sortHref(key)} className="transition hover:text-zinc-800">
                                                {label}
                                                {filters.sort === key && (filters.direction === 'asc' ? ' ↑' : ' ↓')}
                                            </Link>
                                        </th>
                                    ))}
                                    <th scope="col" className="px-4 py-3 text-right font-medium whitespace-nowrap">
                                        مجوزها
                                    </th>
                                    <th scope="col" className="px-4 py-3 text-right font-medium whitespace-nowrap">
                                        دارندگان
                                    </th>
                                    <th scope="col" className="px-4 py-3 text-right font-medium whitespace-nowrap">
                                        عملیات
                                    </th>
                                </tr>
                            </thead>
                            <tbody>
                                {roles.data.map((role, index) => (
                                    <tr
                                        key={role.id}
                                        className="border-b border-zinc-100 last:border-0 hover:bg-zinc-50/60"
                                    >
                                        <td className="px-4 py-3 text-zinc-500">{from + index}</td>
                                        <td className="px-4 py-3 whitespace-nowrap">
                                            <span className="font-medium">{role.label}</span>
                                            {role.is_reserved && (
                                                <span className="mr-2 rounded-full bg-amber-50 px-2 py-0.5 text-xs font-medium text-amber-700">
                                                    رزرو شده
                                                </span>
                                            )}
                                            {role.held_by_current && (
                                                <span className="mr-2 rounded-full bg-zinc-100 px-2 py-0.5 text-xs text-zinc-500">
                                                    نقش شما
                                                </span>
                                            )}
                                        </td>
                                        <td dir="ltr" className="px-4 py-3 text-left whitespace-nowrap text-zinc-500">
                                            {role.name}
                                        </td>
                                        <td className="px-4 py-3 whitespace-nowrap text-zinc-500">
                                            {role.created_at.slice(0, 10)}
                                        </td>
                                        <td className="px-4 py-3">
                                            <div className="flex flex-wrap gap-1">
                                                {role.permissions.map((permission) => (
                                                    <span
                                                        key={permission.id}
                                                        className="rounded-full bg-zinc-100 px-2 py-0.5 text-xs text-zinc-600"
                                                    >
                                                        {permission.label}
                                                    </span>
                                                ))}
                                                {role.permissions_count === 0 && (
                                                    <span className="text-zinc-400">بدون مجوز</span>
                                                )}
                                            </div>
                                            <span className="mt-1 block text-xs text-zinc-400">
                                                {role.permissions_count} مجوز
                                            </span>
                                        </td>
                                        <td className="px-4 py-3 whitespace-nowrap text-zinc-500">
                                            {role.users_count} کاربر
                                        </td>
                                        <td className="px-4 py-3 whitespace-nowrap">
                                            <div className="flex flex-wrap gap-2">
                                                {!role.is_reserved && (
                                                    <Link href={`/admin/roles/${role.id}/edit`} className={actionClass}>
                                                        ویرایش
                                                    </Link>
                                                )}
                                                {!role.is_reserved && !role.held_by_current && (
                                                    <button
                                                        type="button"
                                                        onClick={() => setDeleting(role)}
                                                        className={dangerActionClass}
                                                    >
                                                        حذف
                                                    </button>
                                                )}
                                                {role.is_reserved && (
                                                    <span className="text-xs text-zinc-400">
                                                        {is_admin ? 'حذف و تغییرنام مجاز نیست' : 'فقط مدیر کل'}
                                                    </span>
                                                )}
                                            </div>
                                        </td>
                                    </tr>
                                ))}
                            </tbody>
                        </table>
                    </div>
                )}

                <Pagination page={roles} />
            </div>

            {deleting && (
                <ConfirmModal
                    title={`حذف نقش ${deleting.label}`}
                    description={`این نقش از ${deleting.users_count} کاربر گرفته می‌شود و توکن‌های API دارندگان آن باطل می‌شوند. این عملیات برگشت‌پذیر نیست.`}
                    confirmLabel="حذف نقش"
                    processing={deleteForm.processing}
                    onCancel={() => setDeleting(null)}
                    onConfirm={() =>
                        deleteForm.delete(`/admin/roles/${deleting.id}`, { onSuccess: () => setDeleting(null) })
                    }
                />
            )}
        </div>
    );
}
