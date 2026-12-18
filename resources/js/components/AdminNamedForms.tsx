// Shared pieces of the admin role/permission pages (user/role
// management task 11 of 12): the role form (name, Persian label,
// full-sync permission set), the permission form, the section
// navigation, pagination and the delete confirmation. Step-up
// mirrors the server: creating a role with permissions, adding
// a permission to a role, and creating a permission ask for the
// manager's current password; removals and neutral edits submit
// directly. The server re-decides from the actual diff.
import { Link, useForm } from '@inertiajs/react';
import { useState, type FormEvent, type ReactNode } from 'react';
import { StepUpModal, type NamedOption } from './UserAccessForm';

export type { NamedOption };

export interface AdminRole {
    id: number;
    name: string;
    label: string;
    permissions: NamedOption[];
    permissions_count: number;
    users_count: number;
    is_reserved: boolean;
    held_by_current: boolean;
    created_at: string;
    updated_at: string;
}

export interface AdminPermission {
    id: number;
    name: string;
    label: string;
    roles: NamedOption[];
    roles_count: number;
    users_count: number;
    is_reserved: boolean;
    created_at: string;
    updated_at: string;
}

export interface PaginationLink {
    url: string | null;
    label: string;
    page: number | null;
    active: boolean;
}

export interface Paginator<T> {
    data: T[];
    current_page: number;
    last_page: number;
    total: number;
    per_page: number;
    from: number | null;
    to: number | null;
    links: PaginationLink[];
}

export const inputClass =
    'w-full rounded-xl border border-zinc-300 bg-white px-3 py-2 text-sm transition focus:border-amber-500 focus:ring-2 focus:ring-amber-500/30 focus:outline-none disabled:opacity-50';
export const labelClass = 'mb-1 block text-xs font-medium text-zinc-500';
export const actionClass =
    'rounded-lg border border-zinc-300 px-3 py-1.5 text-xs font-medium transition hover:border-amber-500 hover:text-amber-600';
export const dangerActionClass =
    'rounded-lg border border-red-300 px-3 py-1.5 text-xs font-medium text-red-600 transition hover:border-red-500 hover:text-red-700';
export const primaryButtonClass =
    'rounded-xl bg-gradient-to-l from-[#F8B803] to-[#FF750F] px-4 py-2.5 text-sm font-bold text-white shadow-lg shadow-orange-500/30 transition hover:shadow-xl hover:shadow-orange-500/40 disabled:opacity-50';

const sections = [
    { href: '/admin/users', label: 'کاربران' },
    { href: '/admin/roles', label: 'نقش‌ها' },
    { href: '/admin/permissions', label: 'مجوزها' },
    { href: '/admin/activity-log', label: 'لاگ فعالیت' },
];

export function AdminNav({ current }: { current: string }) {
    return (
        <nav aria-label="بخش‌های مدیریت" className="mb-6 flex flex-wrap gap-2">
            {sections.map((section) => (
                <Link
                    key={section.href}
                    href={section.href}
                    aria-current={section.href === current ? 'page' : undefined}
                    className={
                        section.href === current
                            ? 'rounded-lg bg-zinc-800 px-3 py-1.5 text-sm font-bold text-white'
                            : 'rounded-lg border border-zinc-300 bg-white px-3 py-1.5 text-sm text-zinc-600 transition hover:border-amber-500 hover:text-amber-600'
                    }
                >
                    {section.label}
                </Link>
            ))}
        </nav>
    );
}

export function Pagination<T>({ page }: { page: Paginator<T> }) {
    if (page.last_page <= 1) {
        return null;
    }
    return (
        <nav aria-label="صفحه‌بندی" className="mt-6 flex flex-wrap items-center justify-center gap-1">
            {page.links.map((link, index) =>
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
    );
}

export function ConfirmModal({
    title,
    description,
    confirmLabel,
    processing,
    onCancel,
    onConfirm,
}: {
    title: string;
    description: string;
    confirmLabel: string;
    processing: boolean;
    onCancel: () => void;
    onConfirm: () => void;
}) {
    return (
        <div
            className="fixed inset-0 z-50 flex items-center justify-center bg-zinc-900/50 px-4"
            role="dialog"
            aria-modal="true"
        >
            <div dir="rtl" lang="fa" className="w-full max-w-md rounded-2xl bg-white p-6 shadow-xl">
                <h2 className="text-lg font-bold">{title}</h2>
                <p className="mt-2 text-sm text-zinc-500">{description}</p>
                <div className="mt-6 flex flex-wrap items-center gap-3">
                    <button
                        type="button"
                        disabled={processing}
                        onClick={onConfirm}
                        className="rounded-xl bg-red-600 px-4 py-2.5 text-sm font-bold text-white shadow-lg shadow-red-500/30 transition hover:bg-red-500 disabled:opacity-50"
                    >
                        {processing ? 'در حال انجام…' : confirmLabel}
                    </button>
                    <button
                        type="button"
                        disabled={processing}
                        onClick={onCancel}
                        className="rounded-xl px-3 py-2 text-sm text-zinc-500 transition hover:text-zinc-800"
                    >
                        انصراف
                    </button>
                </div>
            </div>
        </div>
    );
}

interface RoleFormData {
    name: string;
    label: string;
    permission_ids: number[];
    current_password: string;
}

export function RoleForm({
    initial,
    currentPermissionIds = [],
    permissions,
    submitLabel,
    backHref,
    onSubmit,
}: {
    initial: RoleFormData;
    currentPermissionIds?: number[];
    permissions: NamedOption[];
    submitLabel: string;
    backHref: string;
    onSubmit: (form: ReturnType<typeof useForm<RoleFormData>>) => void;
}) {
    const form = useForm<RoleFormData>(initial);
    const [showStepUp, setShowStepUp] = useState(false);
    const errors = form.errors as Record<string, string | undefined>;
    const addsPrivilege = form.data.permission_ids.some((id) => !currentPermissionIds.includes(id));

    function handleSubmit(event: FormEvent) {
        event.preventDefault();
        if (addsPrivilege) {
            setShowStepUp(true);
        } else {
            onSubmit(form);
        }
    }

    return (
        <form onSubmit={handleSubmit} className="space-y-4">
            {errors.current_password && !showStepUp && (
                <p className="rounded-xl bg-red-50 px-4 py-3 text-sm text-red-700">{errors.current_password}</p>
            )}
            <section className="rounded-2xl border border-zinc-200/70 bg-white p-4 shadow-sm sm:p-6">
                <div className="grid gap-4 sm:grid-cols-2">
                    <label>
                        <span className={labelClass}>نام نقش (انگلیسی)</span>
                        <input
                            dir="ltr"
                            required
                            maxLength={100}
                            pattern="[a-z][a-z0-9_-]*"
                            value={form.data.name}
                            onChange={(event) => form.setData('name', event.target.value)}
                            className={`${inputClass} text-left`}
                        />
                        {errors.name && <p className="mt-1 text-sm text-red-600">{errors.name}</p>}
                    </label>
                    <label>
                        <span className={labelClass}>برچسب فارسی</span>
                        <input
                            required
                            maxLength={255}
                            value={form.data.label}
                            onChange={(event) => form.setData('label', event.target.value)}
                            className={inputClass}
                        />
                        {errors.label && <p className="mt-1 text-sm text-red-600">{errors.label}</p>}
                    </label>
                </div>
            </section>

            <section className="rounded-2xl border border-zinc-200/70 bg-white p-4 shadow-sm sm:p-6">
                <h2 className="font-bold">مجوزهای نقش</h2>
                <p className="mt-1 text-xs text-zinc-500">
                    مجموعه کامل مجوزها ذخیره می‌شود. افزودن مجوز تأیید رمز شما را می‌خواهد؛ حذف مجوز و ویرایش نام یا برچسب
                    بدون تأیید انجام می‌شود.
                </p>
                <div className="mt-3 grid gap-2 sm:grid-cols-2">
                    {permissions.map((permission) => (
                        <label key={permission.id} className="flex items-center gap-2 text-sm">
                            <input
                                type="checkbox"
                                checked={form.data.permission_ids.includes(permission.id)}
                                onChange={(event) =>
                                    form.setData(
                                        'permission_ids',
                                        event.target.checked
                                            ? [...form.data.permission_ids, permission.id]
                                            : form.data.permission_ids.filter((id) => id !== permission.id),
                                    )
                                }
                                className="size-4 accent-amber-500"
                            />
                            <span>{permission.label}</span>
                            <span dir="ltr" className="text-xs text-zinc-400">
                                {permission.name}
                            </span>
                        </label>
                    ))}
                </div>
                {errors.permission_ids && <p className="mt-2 text-sm text-red-600">{errors.permission_ids}</p>}
            </section>

            <FormActions submitLabel={submitLabel} backHref={backHref} processing={form.processing} />

            {showStepUp && (
                <StepUpModal
                    title="تأیید رمز عبور"
                    description="این عملیات امتیاز امنیتی اضافه می‌کند؛ برای ادامه رمز عبور فعلی خود را وارد کنید."
                    password={form.data.current_password}
                    error={errors.current_password}
                    processing={form.processing}
                    confirmLabel={submitLabel}
                    onPasswordChange={(value) => form.setData('current_password', value)}
                    onCancel={() => setShowStepUp(false)}
                    onConfirm={() => onSubmit(form)}
                />
            )}
        </form>
    );
}

interface PermissionFormData {
    name: string;
    label: string;
    current_password: string;
}

export function PermissionForm({
    initial,
    nameDisabled = false,
    requireStepUp = false,
    submitLabel,
    backHref,
    note,
    onSubmit,
}: {
    initial: PermissionFormData;
    nameDisabled?: boolean;
    requireStepUp?: boolean;
    submitLabel: string;
    backHref: string;
    note?: ReactNode;
    onSubmit: (form: ReturnType<typeof useForm<PermissionFormData>>) => void;
}) {
    const form = useForm<PermissionFormData>(initial);
    const [showStepUp, setShowStepUp] = useState(false);
    const errors = form.errors as Record<string, string | undefined>;

    function handleSubmit(event: FormEvent) {
        event.preventDefault();
        if (requireStepUp) {
            setShowStepUp(true);
        } else {
            onSubmit(form);
        }
    }

    return (
        <form onSubmit={handleSubmit} className="space-y-4">
            {errors.current_password && !showStepUp && (
                <p className="rounded-xl bg-red-50 px-4 py-3 text-sm text-red-700">{errors.current_password}</p>
            )}
            <section className="rounded-2xl border border-zinc-200/70 bg-white p-4 shadow-sm sm:p-6">
                <div className="grid gap-4 sm:grid-cols-2">
                    <label>
                        <span className={labelClass}>نام مجوز (انگلیسی)</span>
                        <input
                            dir="ltr"
                            required
                            disabled={nameDisabled}
                            maxLength={100}
                            pattern="[a-z][a-z0-9_-]*"
                            value={form.data.name}
                            onChange={(event) => form.setData('name', event.target.value)}
                            className={`${inputClass} text-left`}
                        />
                        {errors.name && <p className="mt-1 text-sm text-red-600">{errors.name}</p>}
                    </label>
                    <label>
                        <span className={labelClass}>برچسب فارسی</span>
                        <input
                            required
                            maxLength={255}
                            value={form.data.label}
                            onChange={(event) => form.setData('label', event.target.value)}
                            className={inputClass}
                        />
                        {errors.label && <p className="mt-1 text-sm text-red-600">{errors.label}</p>}
                    </label>
                </div>
                {note && <p className="mt-3 text-xs text-zinc-400">{note}</p>}
            </section>

            <FormActions submitLabel={submitLabel} backHref={backHref} processing={form.processing} />

            {showStepUp && (
                <StepUpModal
                    title="تأیید رمز عبور"
                    description="ساخت مجوز یک تعریف امتیاز تازه است؛ برای ادامه رمز عبور فعلی خود را وارد کنید."
                    password={form.data.current_password}
                    error={errors.current_password}
                    processing={form.processing}
                    confirmLabel={submitLabel}
                    onPasswordChange={(value) => form.setData('current_password', value)}
                    onCancel={() => setShowStepUp(false)}
                    onConfirm={() => onSubmit(form)}
                />
            )}
        </form>
    );
}

function FormActions({
    submitLabel,
    backHref,
    processing,
}: {
    submitLabel: string;
    backHref: string;
    processing: boolean;
}) {
    return (
        <div className="flex flex-wrap items-center gap-3 pt-2">
            <button type="submit" disabled={processing} className={primaryButtonClass}>
                {processing ? 'در حال ذخیره…' : submitLabel}
            </button>
            <Link href={backHref} className="rounded-xl px-3 py-2 text-sm text-zinc-500 transition hover:text-zinc-800">
                بازگشت به لیست
            </Link>
        </div>
    );
}
