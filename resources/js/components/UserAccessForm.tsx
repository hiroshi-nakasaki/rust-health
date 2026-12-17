// Shared access fields of the admin user create/edit forms
// (user/role management task 10 of 12): security roles, direct
// permissions and organizational unit memberships, plus the
// step-up modal. The three sets are deliberately separate
// sections — a unit membership (`responsible`/`staff`) is an
// organizational marker and grants no security permission by
// itself (contracts, access-control principles 3 and 4).
//
// Step-up: account creation and any privilege addition ask for
// the manager's current password in a modal before submitting
// (the framework has no `auth.password_timeout`, so
// `current_password` rides on every privilege mutation);
// removals and neutral edits submit directly. The server
// re-decides from the actual diff — this only mirrors it.
import { Link, useForm } from '@inertiajs/react';
import { useState, type FormEvent, type ReactNode } from 'react';
import type { UnitTreeOption } from './UnitTreePicker';

export interface NamedOption {
    id: number;
    name: string;
    label: string;
}

export interface AdminUserUnit {
    id: number;
    name: string;
    role: string;
    is_primary: boolean;
}

export interface AdminUser {
    id: number;
    person_id: number;
    name: string;
    // Masked by the server (first three + last two); the full
    // national code never reaches the page.
    n_code: string;
    is_active: boolean;
    must_change_password: boolean;
    roles: NamedOption[];
    direct_permissions: NamedOption[];
    units: AdminUserUnit[];
    created_at: string;
    updated_at: string;
}

export interface AccessFormData {
    // Create-only fields; on edit they stay empty and the
    // server's edit input simply does not declare them.
    person_id: number | null;
    password: string;
    role_ids: number[];
    direct_permission_ids: number[];
    unit_ids: number[];
    unit_roles: string[];
    primary_unit_id: number | null;
    current_password: string;
}

const inputClass =
    'w-full rounded-xl border border-zinc-300 bg-white px-3 py-2 text-sm transition focus:border-amber-500 focus:ring-2 focus:ring-amber-500/30 focus:outline-none';
const labelClass = 'mb-1 block text-xs font-medium text-zinc-500';
const sectionClass = 'rounded-2xl border border-zinc-200/70 bg-white p-4 shadow-sm sm:p-6';

export function StepUpModal({
    title,
    description,
    password,
    error,
    processing,
    confirmLabel,
    onPasswordChange,
    onCancel,
    onConfirm,
    children,
}: {
    title: string;
    description: string;
    password: string;
    error?: string;
    processing: boolean;
    confirmLabel: string;
    onPasswordChange: (value: string) => void;
    onCancel: () => void;
    onConfirm: () => void;
    children?: ReactNode;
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
                {children}
                <div className="mt-4">
                    <label htmlFor="step-up-current-password" className={labelClass}>
                        رمز عبور فعلی شما
                    </label>
                    <input
                        id="step-up-current-password"
                        type="password"
                        autoComplete="current-password"
                        value={password}
                        onChange={(event) => onPasswordChange(event.target.value)}
                        className={inputClass}
                    />
                    {error && <p className="mt-1 text-sm text-red-600">{error}</p>}
                </div>
                <div className="mt-6 flex flex-wrap items-center gap-3">
                    <button
                        type="button"
                        disabled={processing}
                        onClick={onConfirm}
                        className="rounded-xl bg-gradient-to-l from-[#F8B803] to-[#FF750F] px-4 py-2.5 text-sm font-bold text-white shadow-lg shadow-orange-500/30 transition hover:shadow-xl hover:shadow-orange-500/40 disabled:opacity-50"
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

interface Props {
    // The page's own fields (person picker + initial password on
    // create, the read-only identity on edit), rendered above
    // the access sections inside the same form.
    children: (form: ReturnType<typeof useForm<AccessFormData>>) => ReactNode;
    initial: AccessFormData;
    // The current role/permission ids on edit, to decide whether
    // the diff adds privilege (step-up). On create every grant
    // is an addition, so this stays empty.
    currentRoleIds?: number[];
    currentPermissionIds?: number[];
    roles: NamedOption[];
    permissions: NamedOption[];
    units: UnitTreeOption[];
    submitLabel: string;
    onSubmit: (form: ReturnType<typeof useForm<AccessFormData>>) => void;
}

export default function UserAccessForm({
    children,
    initial,
    currentRoleIds = [],
    currentPermissionIds = [],
    roles,
    permissions,
    units,
    submitLabel,
    onSubmit,
}: Props) {
    const form = useForm<AccessFormData>(initial);
    const [showStepUp, setShowStepUp] = useState(false);
    const errors = form.errors as Record<string, string | undefined>;

    const addsPrivilege =
        form.data.role_ids.some((id) => !currentRoleIds.includes(id)) ||
        form.data.direct_permission_ids.some((id) => !currentPermissionIds.includes(id));

    function toggleId(field: 'role_ids' | 'direct_permission_ids', id: number, checked: boolean) {
        const current = form.data[field];
        form.setData(field, checked ? [...current, id] : current.filter((value) => value !== id));
    }

    function setMemberships(next: { unitId: number; role: string }[], primaryUnitId: number | null) {
        form.setData({
            ...form.data,
            unit_ids: next.map((membership) => membership.unitId),
            unit_roles: next.map((membership) => membership.role),
            primary_unit_id: primaryUnitId,
        });
    }

    function memberships() {
        return form.data.unit_ids.map((unitId, index) => ({
            unitId,
            role: form.data.unit_roles[index] ?? 'staff',
        }));
    }

    function toggleUnit(unitId: number, checked: boolean) {
        const current = memberships();
        if (checked) {
            setMemberships([...current, { unitId, role: 'staff' }], form.data.primary_unit_id);
        } else {
            setMemberships(
                current.filter((membership) => membership.unitId !== unitId),
                form.data.primary_unit_id === unitId ? null : form.data.primary_unit_id,
            );
        }
    }

    function setUnitRole(unitId: number, role: string) {
        setMemberships(
            memberships().map((membership) => (membership.unitId === unitId ? { unitId, role } : membership)),
            form.data.primary_unit_id,
        );
    }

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
            {errors.form && <p className="rounded-xl bg-red-50 px-4 py-3 text-sm text-red-700">{errors.form}</p>}
            {errors.current_password && !showStepUp && (
                <p className="rounded-xl bg-red-50 px-4 py-3 text-sm text-red-700">{errors.current_password}</p>
            )}

            {children(form)}

            <section className={sectionClass}>
                <h2 className="font-bold">نقش‌های امنیتی</h2>
                <p className="mt-1 text-xs text-zinc-500">دست‌کم یک نقش لازم است.</p>
                <div className="mt-3 grid gap-2 sm:grid-cols-2">
                    {roles.map((role) => (
                        <label key={role.id} className="flex items-center gap-2 text-sm">
                            <input
                                type="checkbox"
                                checked={form.data.role_ids.includes(role.id)}
                                onChange={(event) => toggleId('role_ids', role.id, event.target.checked)}
                                className="size-4 accent-amber-500"
                            />
                            <span>{role.label}</span>
                            <span dir="ltr" className="text-xs text-zinc-400">
                                {role.name}
                            </span>
                        </label>
                    ))}
                </div>
                {errors.role_ids && <p className="mt-2 text-sm text-red-600">{errors.role_ids}</p>}
            </section>

            <section className={sectionClass}>
                <h2 className="font-bold">مجوزهای مستقیم</h2>
                <p className="mt-1 text-xs text-zinc-500">اختیاری؛ جدا از مجوزهایی که از نقش‌ها می‌آیند.</p>
                <div className="mt-3 grid gap-2 sm:grid-cols-2">
                    {permissions.map((permission) => (
                        <label key={permission.id} className="flex items-center gap-2 text-sm">
                            <input
                                type="checkbox"
                                checked={form.data.direct_permission_ids.includes(permission.id)}
                                onChange={(event) =>
                                    toggleId('direct_permission_ids', permission.id, event.target.checked)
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
                {errors.direct_permission_ids && (
                    <p className="mt-2 text-sm text-red-600">{errors.direct_permission_ids}</p>
                )}
            </section>

            <section className={sectionClass}>
                <h2 className="font-bold">عضویت واحدی (سازمانی)</h2>
                <p className="mt-1 text-xs text-zinc-500">
                    مسئول یا کارشناس بودن در یک واحد، عضویت سازمانی است و به‌خودی‌خود هیچ مجوز امنیتی نمی‌سازد. واحد اصلی
                    را مشخص کنید؛ اگر مشخص نشود، اولین واحد انتخاب‌شده اصلی می‌شود.
                </p>
                <div className="mt-3 space-y-2">
                    {units.map((unit) => {
                        const membership = memberships().find((item) => item.unitId === unit.id);
                        const checked = membership !== undefined;
                        return (
                            <div key={unit.id} className="flex flex-wrap items-center gap-3 text-sm">
                                <label className="flex min-w-48 grow items-center gap-2" title={unit.path}>
                                    <input
                                        type="checkbox"
                                        checked={checked}
                                        onChange={(event) => toggleUnit(unit.id, event.target.checked)}
                                        className="size-4 accent-amber-500"
                                    />
                                    <span>
                                        {'— '.repeat(unit.depth)}
                                        {unit.name}
                                    </span>
                                </label>
                                <select
                                    aria-label={`نوع عضویت در ${unit.name}`}
                                    disabled={!checked}
                                    value={membership?.role ?? 'staff'}
                                    onChange={(event) => setUnitRole(unit.id, event.target.value)}
                                    className="rounded-xl border border-zinc-300 bg-white px-3 py-1.5 text-sm transition focus:border-amber-500 focus:ring-2 focus:ring-amber-500/30 focus:outline-none disabled:opacity-40"
                                >
                                    <option value="staff">کارشناس (staff)</option>
                                    <option value="responsible">مسئول (responsible)</option>
                                </select>
                                <label className="flex items-center gap-1.5 text-xs text-zinc-500">
                                    <input
                                        type="radio"
                                        name="primary_unit_id"
                                        disabled={!checked}
                                        checked={form.data.primary_unit_id === unit.id}
                                        onChange={() => form.setData('primary_unit_id', unit.id)}
                                        className="size-4 accent-amber-500"
                                    />
                                    واحد اصلی
                                </label>
                            </div>
                        );
                    })}
                    {units.length === 0 && <p className="text-sm text-zinc-500">واحدی در محدوده دسترسی شما نیست.</p>}
                </div>
                {errors.unit_ids && <p className="mt-2 text-sm text-red-600">{errors.unit_ids}</p>}
                {errors.unit_roles && <p className="mt-2 text-sm text-red-600">{errors.unit_roles}</p>}
                {errors.primary_unit_id && <p className="mt-2 text-sm text-red-600">{errors.primary_unit_id}</p>}
            </section>

            <div className="flex flex-wrap items-center gap-3 pt-2">
                <button
                    type="submit"
                    disabled={form.processing}
                    className="rounded-xl bg-gradient-to-l from-[#F8B803] to-[#FF750F] px-4 py-2.5 text-sm font-bold text-white shadow-lg shadow-orange-500/30 transition hover:shadow-xl hover:shadow-orange-500/40 disabled:opacity-50"
                >
                    {form.processing ? 'در حال ذخیره…' : submitLabel}
                </button>
                <Link
                    href="/admin/users"
                    className="rounded-xl px-3 py-2 text-sm text-zinc-500 transition hover:text-zinc-800"
                >
                    بازگشت به لیست
                </Link>
            </div>

            {showStepUp && (
                <StepUpModal
                    title="تأیید رمز عبور"
                    description="این عملیات امتیاز امنیتی اعطا می‌کند؛ برای ادامه رمز عبور فعلی خود را وارد کنید."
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
