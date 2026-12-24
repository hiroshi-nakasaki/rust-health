// Admin users list (user/role management task 10 of 12):
// search (multi-word name, digit word = national code with
// Persian digits normalized server-side), status/role/unit
// filters, allowlisted sorting and 10/20/50 pagination, like
// the personnel/units lists. The national code is masked by the
// server (3+2) and never arrives in full. Reset-password and
// deactivate ask for the manager's current password in the
// step-up modal; restore only confirms. Create/edit actions
// render only for dual-gate holders (`can_manage_roles`), and
// actions on an admin holder only for an admin — the handlers
// enforce the same gates.
import { Form, Head, Link, useForm, usePage } from '@inertiajs/react';
import { useState } from 'react';
import { AdminNav } from '../../../components/AdminNamedForms';
import { StepUpModal, type AdminUser, type NamedOption } from '../../../components/UserAccessForm';
import UnitTreePicker, { type UnitTreeOption } from '../../../components/UnitTreePicker';

interface PaginationLink {
    url: string | null;
    label: string;
    page: number | null;
    active: boolean;
}

interface UsersPaginator {
    data: AdminUser[];
    current_page: number;
    last_page: number;
    total: number;
    per_page: number;
    from: number | null;
    to: number | null;
    links: PaginationLink[];
}

interface AppliedFilters {
    search: string | null;
    status: string;
    role_id: number | null;
    unit_id: number | null;
    sort: string;
    direction: string;
    per_page: number;
}

interface Props {
    users: UsersPaginator;
    filters: AppliedFilters;
    roles: NamedOption[];
    units: UnitTreeOption[];
    can_manage_roles: boolean;
    is_admin: boolean;
    current_user_id: number;
}

const inputClass =
    'w-full rounded-xl border border-zinc-300 bg-white px-3 py-2 text-sm transition focus:border-amber-500 focus:ring-2 focus:ring-amber-500/30 focus:outline-none';
const labelClass = 'mb-1 block text-xs font-medium text-zinc-500';
const actionClass =
    'rounded-lg border border-zinc-300 px-3 py-1.5 text-xs font-medium transition hover:border-amber-500 hover:text-amber-600';

const sortColumns: { key: string; label: string }[] = [
    { key: 'id', label: '#' },
    { key: 'name', label: 'نام' },
    { key: 'created_at', label: 'تاریخ ساخت' },
    { key: 'updated_at', label: 'آخرین ویرایش' },
];

type Action = { kind: 'reset' | 'deactivate' | 'restore'; user: AdminUser } | null;

export default function Index({ users, filters, roles, units, can_manage_roles, is_admin, current_user_id }: Props) {
    const { flash } = usePage<{ flash?: { status?: string; error?: string } }>().props;
    const [action, setAction] = useState<Action>(null);

    function sortHref(sort: string) {
        const params = new URLSearchParams();
        if (filters.search) params.set('search', filters.search);
        if (filters.status !== 'all') params.set('status', filters.status);
        if (filters.role_id !== null) params.set('role_id', String(filters.role_id));
        if (filters.unit_id !== null) params.set('unit_id', String(filters.unit_id));
        params.set('sort', sort);
        params.set('direction', filters.sort === sort && filters.direction === 'asc' ? 'desc' : 'asc');
        if (filters.per_page !== 20) params.set('per_page', String(filters.per_page));
        return `/admin/users?${params.toString()}`;
    }

    const from = users.from ?? 0;

    return (
        <div dir="rtl" lang="fa" className="min-h-screen bg-zinc-50 font-sans text-zinc-800">
            <Head title="مدیریت کاربران" />

            <div className="mx-auto max-w-6xl px-4 py-8 sm:px-6">
                <AdminNav current="/admin/users" />
                {flash?.status && (
                    <p className="mb-4 rounded-xl bg-green-50 px-4 py-3 text-sm text-green-700">{flash.status}</p>
                )}
                {flash?.error && (
                    <p className="mb-4 rounded-xl bg-red-50 px-4 py-3 text-sm text-red-700">{flash.error}</p>
                )}

                <div className="mb-6 flex flex-wrap items-center justify-between gap-4">
                    <div>
                        <h1 className="text-2xl font-bold">مدیریت کاربران</h1>
                        <p className="mt-1 text-sm text-zinc-500">
                            {users.total === 0 ? 'حسابی در محدوده دسترسی شما نیست' : `${users.total} حساب`}
                        </p>
                    </div>
                    {can_manage_roles && (
                        <Link
                            href="/admin/users/create"
                            className="rounded-xl bg-gradient-to-l from-[#F8B803] to-[#FF750F] px-4 py-2.5 text-sm font-bold text-white shadow-lg shadow-orange-500/30 transition hover:shadow-xl hover:shadow-orange-500/40"
                        >
                            ایجاد حساب جدید
                        </Link>
                    )}
                </div>

                <Form
                    method="get"
                    action="/admin/users"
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
                                placeholder="نام یا کد ملی"
                                className={inputClass}
                            />
                        </label>
                        <label>
                            <span className={labelClass}>وضعیت</span>
                            <select name="status" defaultValue={filters.status} className={inputClass}>
                                <option value="all">همه</option>
                                <option value="active">فعال</option>
                                <option value="inactive">غیرفعال</option>
                            </select>
                        </label>
                        <label>
                            <span className={labelClass}>نقش</span>
                            <select name="role_id" defaultValue={filters.role_id ?? ''} className={inputClass}>
                                <option value="">همه نقش‌ها</option>
                                {roles.map((role) => (
                                    <option key={role.id} value={role.id}>
                                        {role.label}
                                    </option>
                                ))}
                            </select>
                        </label>
                        <UnitTreePicker
                            name="unit_id"
                            label="واحد (عضویت)"
                            value={filters.unit_id}
                            options={units}
                            emptyLabel="همه واحدها"
                        />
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
                            href="/admin/users"
                            className="rounded-xl px-3 py-2 text-sm text-zinc-500 transition hover:text-zinc-800"
                        >
                            پاک‌کردن فیلترها
                        </Link>
                    </div>
                </Form>

                {users.data.length === 0 ? (
                    <p className="rounded-2xl border border-zinc-200/70 bg-white p-8 text-center text-sm text-zinc-500 shadow-sm">
                        موردی یافت نشد.
                    </p>
                ) : (
                    <div className="overflow-x-auto rounded-2xl border border-zinc-200/70 bg-white shadow-sm">
                        <table className="w-full text-sm">
                            <thead>
                                <tr className="border-b border-zinc-200 bg-zinc-50 text-zinc-500">
                                    {sortColumns.map(({ key, label }) => (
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
                                        نقش‌ها
                                    </th>
                                    <th scope="col" className="px-4 py-3 text-right font-medium whitespace-nowrap">
                                        واحدها
                                    </th>
                                    <th scope="col" className="px-4 py-3 text-right font-medium whitespace-nowrap">
                                        وضعیت
                                    </th>
                                    <th scope="col" className="px-4 py-3 text-right font-medium whitespace-nowrap">
                                        عملیات
                                    </th>
                                </tr>
                            </thead>
                            <tbody>
                                {users.data.map((user, index) => {
                                    const targetIsAdmin = user.roles.some((role) => role.name === 'admin');
                                    const mayTouch = is_admin || !targetIsAdmin;
                                    return (
                                        <tr
                                            key={user.id}
                                            className="border-b border-zinc-100 last:border-0 hover:bg-zinc-50/60"
                                        >
                                            <td className="px-4 py-3 text-zinc-500">{from + index}</td>
                                            <td className="px-4 py-3 whitespace-nowrap">
                                                <span className="font-medium">{user.name}</span>
                                                <span dir="ltr" className="block text-xs text-zinc-400">
                                                    {user.n_code}
                                                </span>
                                            </td>
                                            <td className="px-4 py-3 whitespace-nowrap text-zinc-500">
                                                {user.created_at.slice(0, 10)}
                                            </td>
                                            <td className="px-4 py-3 whitespace-nowrap text-zinc-500">
                                                {user.updated_at.slice(0, 10)}
                                            </td>
                                            <td className="px-4 py-3">
                                                <div className="flex flex-wrap gap-1">
                                                    {user.roles.map((role) => (
                                                        <span
                                                            key={role.id}
                                                            className="rounded-full bg-zinc-100 px-2 py-0.5 text-xs text-zinc-600"
                                                        >
                                                            {role.label}
                                                        </span>
                                                    ))}
                                                    {user.roles.length === 0 && (
                                                        <span className="text-zinc-400">—</span>
                                                    )}
                                                </div>
                                            </td>
                                            <td className="px-4 py-3">
                                                <div className="flex flex-wrap gap-1">
                                                    {user.units.map((unit) => (
                                                        <span
                                                            key={unit.id}
                                                            className="rounded-full bg-zinc-100 px-2 py-0.5 text-xs text-zinc-600"
                                                        >
                                                            {unit.name} ·{' '}
                                                            {unit.role === 'responsible' ? 'مسئول' : 'کارشناس'}
                                                            {unit.is_primary ? ' · اصلی' : ''}
                                                        </span>
                                                    ))}
                                                    {user.units.length === 0 && (
                                                        <span className="text-zinc-400">—</span>
                                                    )}
                                                </div>
                                            </td>
                                            <td className="px-4 py-3 whitespace-nowrap">
                                                <div className="flex flex-wrap gap-1">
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
                                            </td>
                                            <td className="px-4 py-3 whitespace-nowrap">
                                                <div className="flex flex-wrap gap-2">
                                                    {can_manage_roles &&
                                                        user.is_active &&
                                                        user.id !== current_user_id &&
                                                        mayTouch && (
                                                            <Link
                                                                href={`/admin/users/${user.id}/edit`}
                                                                className={actionClass}
                                                            >
                                                                ویرایش
                                                            </Link>
                                                        )}
                                                    {user.is_active && mayTouch && (
                                                        <button
                                                            type="button"
                                                            onClick={() => setAction({ kind: 'reset', user })}
                                                            className={actionClass}
                                                        >
                                                            ریست رمز
                                                        </button>
                                                    )}
                                                    {user.is_active && user.id !== current_user_id && mayTouch && (
                                                        <button
                                                            type="button"
                                                            onClick={() => setAction({ kind: 'deactivate', user })}
                                                            className="rounded-lg border border-red-300 px-3 py-1.5 text-xs font-medium text-red-600 transition hover:border-red-500 hover:text-red-700"
                                                        >
                                                            غیرفعال‌سازی
                                                        </button>
                                                    )}
                                                    {!user.is_active && mayTouch && (
                                                        <button
                                                            type="button"
                                                            onClick={() => setAction({ kind: 'restore', user })}
                                                            className={actionClass}
                                                        >
                                                            بازیابی
                                                        </button>
                                                    )}
                                                </div>
                                            </td>
                                        </tr>
                                    );
                                })}
                            </tbody>
                        </table>
                    </div>
                )}

                {users.last_page > 1 && (
                    <nav aria-label="صفحه‌بندی" className="mt-6 flex flex-wrap items-center justify-center gap-1">
                        {users.links.map((link, index) =>
                            link.url ? (
                                <Link
                                    key={index}
                                    href={link.url}
                                    aria-current={link.active ? 'page' : undefined}
                                    className={
                                        link.active
                                            ? 'rounded-lg bg-zinc-800 px-3 py-1.5 text-sm font-bold text-white'
                                            : 'rounded-lg border border-zinc-300 bg-white px-3 py-1.5 text-sm text-zinc-600 transition hover:border-zinc-500'
                                    }
                                    dangerouslySetInnerHTML={{ __html: link.label }}
                                />
                            ) : (
                                <span
                                    key={index}
                                    className="rounded-lg px-3 py-1.5 text-sm text-zinc-400"
                                    dangerouslySetInnerHTML={{ __html: link.label }}
                                />
                            ),
                        )}
                    </nav>
                )}
            </div>

            {action?.kind === 'reset' && <ResetPasswordModal user={action.user} onClose={() => setAction(null)} />}
            {action?.kind === 'deactivate' && <DeactivateModal user={action.user} onClose={() => setAction(null)} />}
            {action?.kind === 'restore' && <RestoreModal user={action.user} onClose={() => setAction(null)} />}
        </div>
    );
}

function ResetPasswordModal({ user, onClose }: { user: AdminUser; onClose: () => void }) {
    const form = useForm({ password: '', current_password: '' });
    const errors = form.errors as Record<string, string | undefined>;
    return (
        <StepUpModal
            title={`ریست رمز ${user.name}`}
            description="رمز جدید دست‌کم ۸ نویسه است؛ کاربر در اولین ورود مجبور به تغییر آن می‌شود و همه توکن‌های API او باطل می‌شوند."
            password={form.data.current_password}
            error={errors.current_password}
            processing={form.processing}
            confirmLabel="ریست رمز"
            onPasswordChange={(value) => form.setData('current_password', value)}
            onCancel={onClose}
            onConfirm={() => form.post(`/admin/users/${user.id}/reset-password`, { onSuccess: onClose })}
        >
            <div className="mt-4">
                <label htmlFor="reset-new-password" className={labelClass}>
                    رمز عبور جدید کاربر
                </label>
                <input
                    id="reset-new-password"
                    type="password"
                    autoComplete="new-password"
                    minLength={8}
                    required
                    value={form.data.password}
                    onChange={(event) => form.setData('password', event.target.value)}
                    className={inputClass}
                />
                {errors.password && <p className="mt-1 text-sm text-red-600">{errors.password}</p>}
            </div>
        </StepUpModal>
    );
}

function DeactivateModal({ user, onClose }: { user: AdminUser; onClose: () => void }) {
    const form = useForm({ current_password: '' });
    const errors = form.errors as Record<string, string | undefined>;
    return (
        <StepUpModal
            title={`غیرفعال‌سازی ${user.name}`}
            description="حساب غیرفعال می‌شود، ورود و همه توکن‌های API او باطل می‌شوند. بازیابی ممکن است، اما توکن‌های قدیمی زنده نمی‌شوند."
            password={form.data.current_password}
            error={errors.current_password}
            processing={form.processing}
            confirmLabel="غیرفعال‌سازی"
            onPasswordChange={(value) => form.setData('current_password', value)}
            onCancel={onClose}
            onConfirm={() => form.post(`/admin/users/${user.id}/deactivate`, { onSuccess: onClose })}
        />
    );
}

function RestoreModal({ user, onClose }: { user: AdminUser; onClose: () => void }) {
    const form = useForm({});
    return (
        <div
            className="fixed inset-0 z-50 flex items-center justify-center bg-zinc-900/50 px-4"
            role="dialog"
            aria-modal="true"
        >
            <div dir="rtl" lang="fa" className="w-full max-w-md rounded-2xl bg-white p-6 shadow-xl">
                <h2 className="text-lg font-bold">بازیابی {user.name}</h2>
                <p className="mt-2 text-sm text-zinc-500">
                    حساب دوباره فعال می‌شود. توکن‌های قدیمی زنده نمی‌شوند و کاربر باید دوباره وارد شود.
                </p>
                <div className="mt-6 flex flex-wrap items-center gap-3">
                    <button
                        type="button"
                        disabled={form.processing}
                        onClick={() => form.post(`/admin/users/${user.id}/restore`, { onSuccess: onClose })}
                        className="rounded-xl bg-gradient-to-l from-[#F8B803] to-[#FF750F] px-4 py-2.5 text-sm font-bold text-white shadow-lg shadow-orange-500/30 transition hover:shadow-xl hover:shadow-orange-500/40 disabled:opacity-50"
                    >
                        {form.processing ? 'در حال انجام…' : 'بازیابی'}
                    </button>
                    <button
                        type="button"
                        disabled={form.processing}
                        onClick={onClose}
                        className="rounded-xl px-3 py-2 text-sm text-zinc-500 transition hover:text-zinc-800"
                    >
                        انصراف
                    </button>
                </div>
            </div>
        </div>
    );
}
