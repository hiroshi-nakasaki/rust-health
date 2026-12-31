// Admin activity log (user/role management task 11 of 12;
// Records + Audit task 7 of 12): read-only, scoped
// fail-closed exactly like the legacy API (the server
// decides visibility; this page only renders what it
// receives). Persian event labels for every registered
// action code (including identity.login_failed, audit.read,
// user.access_changed and the not-yet-emitted record.*
// codes, supplied by the server from the registry), actor,
// subject, outcome, request id, an old/new summary of ids
// and role/permission names only (re-masked on read by the
// server), ip and time. There are deliberately no edit or
// delete buttons.
import { Form, Head, Link } from '@inertiajs/react';
import { AdminNav, Pagination, inputClass, labelClass, type Paginator } from '../../../components/AdminNamedForms';

interface ActivityEntry {
    id: number;
    actor_user_id: number | null;
    actor_name: string | null;
    type: string;
    type_label: string;
    subject_type: string | null;
    subject_id: number | null;
    description: string;
    old_values: Record<string, unknown> | null;
    new_values: Record<string, unknown> | null;
    ip_address: string | null;
    created_at: string;
    outcome: string;
    outcome_label: string;
    request_id: string | null;
}

interface AppliedFilters {
    type: string | null;
    subject_type: string | null;
    subject_id: number | null;
    actor_user_id: number | null;
    from: string | null;
    to: string | null;
    per_page: number;
}

interface TypeOption {
    value: string;
    label: string;
}

interface Props {
    entries: Paginator<ActivityEntry>;
    filters: AppliedFilters;
    type_options: TypeOption[];
}

const subjectLabels: Record<string, string> = {
    User: 'کاربر',
    Role: 'نقش',
    Permission: 'مجوز',
    Record: 'رکورد',
};

// Only ids and role/permission names ever travel in old/new
// values; render them as a compact summary, never raw JSON
// with anything else.
function summarize(values: Record<string, unknown> | null): string {
    if (!values || Object.keys(values).length === 0) {
        return '—';
    }
    const parts: string[] = [];
    for (const [key, value] of Object.entries(values)) {
        if (Array.isArray(value)) {
            parts.push(`${key}: ${value.join('، ')}`);
        } else if (typeof value === 'string' || typeof value === 'number' || typeof value === 'boolean') {
            parts.push(`${key}: ${value}`);
        }
    }
    return parts.length > 0 ? parts.join(' · ') : '—';
}

export default function Index({ entries, filters, type_options }: Props) {
    const from = entries.from ?? 0;

    return (
        <div dir="rtl" lang="fa" className="min-h-screen bg-zinc-50 font-sans text-zinc-800">
            <Head title="لاگ فعالیت" />

            <div className="mx-auto max-w-6xl px-4 py-8 sm:px-6">
                <AdminNav current="/admin/activity-log" />

                <div className="mb-6">
                    <h1 className="text-2xl font-bold">لاگ فعالیت</h1>
                    <p className="mt-1 text-sm text-zinc-500">
                        {entries.total} رویداد در محدوده دسترسی شما · فقط خواندنی
                    </p>
                </div>

                <Form
                    method="get"
                    action="/admin/activity-log"
                    className="mb-6 rounded-2xl border border-zinc-200/70 bg-white p-4 shadow-sm"
                >
                    <div className="flex flex-wrap items-end gap-3">
                        <label>
                            <span className={labelClass}>نوع رویداد</span>
                            <select name="type" defaultValue={filters.type ?? ''} className={inputClass}>
                                <option value="">همه رویدادها</option>
                                {type_options.map((option) => (
                                    <option key={option.value} value={option.value}>
                                        {option.label}
                                    </option>
                                ))}
                            </select>
                        </label>
                        <label>
                            <span className={labelClass}>موضوع</span>
                            <select
                                name="subject_type"
                                defaultValue={filters.subject_type ?? ''}
                                className={inputClass}
                            >
                                <option value="">همه موضوع‌ها</option>
                                <option value="User">کاربر</option>
                                <option value="Role">نقش</option>
                                <option value="Permission">مجوز</option>
                            </select>
                        </label>
                        <label>
                            <span className={labelClass}>شناسه موضوع</span>
                            <input
                                type="number"
                                autoComplete="off"
                                min={1}
                                name="subject_id"
                                defaultValue={filters.subject_id ?? ''}
                                className={inputClass}
                            />
                        </label>
                        <label>
                            <span className={labelClass}>شناسه انجام‌دهنده</span>
                            <input
                                type="number"
                                autoComplete="off"
                                min={1}
                                name="actor_user_id"
                                defaultValue={filters.actor_user_id ?? ''}
                                className={inputClass}
                            />
                        </label>
                        <label>
                            <span className={labelClass}>از تاریخ (UTC)</span>
                            <input
                                type="datetime-local"
                                autoComplete="off"
                                name="from"
                                defaultValue={filters.from ?? ''}
                                className={inputClass}
                            />
                        </label>
                        <label>
                            <span className={labelClass}>تا تاریخ (UTC)</span>
                            <input
                                type="datetime-local"
                                autoComplete="off"
                                name="to"
                                defaultValue={filters.to ?? ''}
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
                            href="/admin/activity-log"
                            className="rounded-xl px-3 py-2 text-sm text-zinc-500 transition hover:text-zinc-800"
                        >
                            پاک‌کردن فیلترها
                        </Link>
                    </div>
                </Form>

                {entries.data.length === 0 ? (
                    <p className="rounded-2xl border border-zinc-200/70 bg-white p-8 text-center text-sm text-zinc-500 shadow-sm">
                        رویدادی در محدوده دسترسی شما یافت نشد.
                    </p>
                ) : (
                    <div className="overflow-x-auto rounded-2xl border border-zinc-200/70 bg-white shadow-sm">
                        <table className="w-full text-sm">
                            <thead>
                                <tr className="border-b border-zinc-200 bg-zinc-50 text-zinc-500">
                                    {[
                                        '#',
                                        'رویداد',
                                        'انجام‌دهنده',
                                        'موضوع',
                                        'نتیجه',
                                        'شناسه درخواست',
                                        'قبل',
                                        'بعد',
                                        'IP',
                                        'زمان',
                                    ].map((label) => (
                                        <th
                                            key={label}
                                            scope="col"
                                            className="px-4 py-3 text-right font-medium whitespace-nowrap"
                                        >
                                            {label}
                                        </th>
                                    ))}
                                </tr>
                            </thead>
                            <tbody>
                                {entries.data.map((entry, index) => (
                                    <tr
                                        key={entry.id}
                                        className="border-b border-zinc-100 last:border-0 hover:bg-zinc-50/60"
                                    >
                                        <td className="px-4 py-3 text-zinc-500">{from + index}</td>
                                        <td className="px-4 py-3 whitespace-nowrap">
                                            <span className="font-medium">{entry.type_label}</span>
                                            <span dir="ltr" className="block text-left text-xs text-zinc-400">
                                                {entry.type}
                                            </span>
                                        </td>
                                        <td className="px-4 py-3 whitespace-nowrap">
                                            {entry.actor_name ?? '—'}
                                            {entry.actor_user_id !== null && (
                                                <span className="block text-xs text-zinc-400">
                                                    #{entry.actor_user_id}
                                                </span>
                                            )}
                                        </td>
                                        <td className="px-4 py-3 whitespace-nowrap">
                                            {entry.subject_type
                                                ? `${subjectLabels[entry.subject_type] ?? entry.subject_type} #${entry.subject_id ?? '—'}`
                                                : '—'}
                                        </td>
                                        <td className="px-4 py-3 whitespace-nowrap">
                                            <span className="font-medium">{entry.outcome_label}</span>
                                            <span dir="ltr" className="block text-left text-xs text-zinc-400">
                                                {entry.outcome}
                                            </span>
                                        </td>
                                        <td
                                            dir="ltr"
                                            className="max-w-48 px-4 py-3 text-left text-xs break-words text-zinc-500"
                                        >
                                            {entry.request_id ?? '—'}
                                        </td>
                                        <td
                                            dir="ltr"
                                            className="max-w-56 px-4 py-3 text-left text-xs break-words text-zinc-500"
                                        >
                                            {summarize(entry.old_values)}
                                        </td>
                                        <td
                                            dir="ltr"
                                            className="max-w-56 px-4 py-3 text-left text-xs break-words text-zinc-500"
                                        >
                                            {summarize(entry.new_values)}
                                        </td>
                                        <td dir="ltr" className="px-4 py-3 text-left whitespace-nowrap text-zinc-500">
                                            {entry.ip_address ?? '—'}
                                        </td>
                                        <td dir="ltr" className="px-4 py-3 text-left whitespace-nowrap text-zinc-500">
                                            {entry.created_at.replace('T', ' ').slice(0, 19)}
                                        </td>
                                    </tr>
                                ))}
                            </tbody>
                        </table>
                    </div>
                )}

                <Pagination page={entries} />
            </div>
        </div>
    );
}
