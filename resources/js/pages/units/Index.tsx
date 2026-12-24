import { Form, Head, Link, usePage } from '@inertiajs/react';
import UnitTreePicker, { type UnitTreeOption } from '../../components/UnitTreePicker';

// Units list, rebuilt from h-dashboard's Livewire list
// (resources/views/livewire/units/index.blade.php in h-dashboard,
// fork branch beta): same columns (#, name, description, unit type,
// region, parent unit, ticket acceptance, status), text search in
// the name, exact-match filters for type / region / parent / status,
// allowlisted sorting and 10/20/50 pagination. Step 8 scopes the
// list to the caller's accessible units; step 9 adds the
// delete / deactivate / ticket-toggle buttons, each asking first
// (the confirm texts are PHP's `wire:confirm` texts from the same
// Livewire list).
interface UnitRow {
    id: number;
    name: string;
    description: string | null;
    unit_type_name: string | null;
    region_name: string | null;
    parent_name: string | null;
    can_receive_tickets: boolean;
    is_active: boolean;
}

interface ReferenceOption {
    id: number;
    name: string;
}

interface PaginationLink {
    url: string | null;
    label: string;
    page: number | null;
    active: boolean;
}

interface UnitsPaginator {
    data: UnitRow[];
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
    filter_unit_type_id: number | null;
    filter_region_id: number | null;
    filter_parent_id: number | null;
    filter_is_active: boolean | null;
    sort: string;
    direction: string;
    per_page: number;
}

interface Props {
    units: UnitsPaginator;
    filters: AppliedFilters;
    unit_types: ReferenceOption[];
    regions: ReferenceOption[];
    parents: UnitTreeOption[];
    can_manage_unit_tickets: boolean;
}

const sortColumns: { key: string; label: string }[] = [
    { key: 'id', label: '#' },
    { key: 'name', label: 'نام' },
    { key: 'unit_type_name', label: 'نوع واحد' },
    { key: 'region_name', label: 'منطقه' },
    { key: 'parent_name', label: 'واحد بالادستی' },
];

export default function Index({ units, filters, unit_types, regions, parents, can_manage_unit_tickets }: Props) {
    const { flash } = usePage<{ flash?: { status?: string; error?: string } }>().props;

    // A sort header keeps the active search and filters and flips the
    // direction when the same column is clicked again.
    function sortHref(sort: string) {
        const params = new URLSearchParams();
        if (filters.search) params.set('search', filters.search);
        if (filters.filter_unit_type_id !== null)
            params.set('filter_unit_type_id', String(filters.filter_unit_type_id));
        if (filters.filter_region_id !== null) params.set('filter_region_id', String(filters.filter_region_id));
        if (filters.filter_parent_id !== null) params.set('filter_parent_id', String(filters.filter_parent_id));
        if (filters.filter_is_active !== null) params.set('filter_is_active', filters.filter_is_active ? '1' : '0');
        params.set('sort', sort);
        params.set('direction', filters.sort === sort && filters.direction === 'asc' ? 'desc' : 'asc');
        if (filters.per_page !== 20) params.set('per_page', String(filters.per_page));
        const query = params.toString();
        return query ? `/units?${query}` : '/units';
    }

    const from = units.from ?? 0;

    return (
        <div dir="rtl" lang="fa" className="min-h-screen bg-zinc-50 font-sans text-zinc-800">
            <Head title="لیست واحدها" />

            <div className="mx-auto max-w-6xl px-4 py-8 sm:px-6">
                {/* One-time messages flashed by the create/update/delete handlers. */}
                {flash?.status && (
                    <p className="mb-4 rounded-xl bg-green-50 px-4 py-3 text-sm text-green-700">{flash.status}</p>
                )}
                {flash?.error && (
                    <p className="mb-4 rounded-xl bg-red-50 px-4 py-3 text-sm text-red-700">{flash.error}</p>
                )}

                <div className="mb-6 flex flex-wrap items-center justify-between gap-4">
                    <div>
                        <h1 className="text-2xl font-bold">لیست واحدها</h1>
                        <p className="mt-1 text-sm text-zinc-500">
                            {units.total === 0 ? 'هنوز واحدی ثبت نشده است' : `${units.total} واحد`}
                        </p>
                    </div>
                    <Link
                        href="/units/create"
                        className="rounded-xl bg-gradient-to-l from-[#F8B803] to-[#FF750F] px-4 py-2.5 text-sm font-bold text-white shadow-lg shadow-orange-500/30 transition hover:shadow-xl hover:shadow-orange-500/40"
                    >
                        ایجاد واحد جدید
                    </Link>
                </div>

                {/* Search + filters — a GET form, so the state lives in the URL. */}
                <Form
                    method="get"
                    action="/units"
                    className="mb-6 rounded-2xl border border-zinc-200/70 bg-white p-4 shadow-sm"
                >
                    <div className="flex flex-wrap items-end gap-3">
                        <label className="grow basis-48">
                            <span className="mb-1 block text-xs font-medium text-zinc-500">جستجو</span>
                            <input
                                type="search"
                                autoComplete="off"
                                name="search"
                                defaultValue={filters.search ?? ''}
                                placeholder="نام واحد"
                                className="w-full rounded-xl border border-zinc-300 bg-white px-3 py-2 text-sm transition focus:border-amber-500 focus:ring-2 focus:ring-amber-500/30 focus:outline-none"
                            />
                        </label>

                        <FilterSelect
                            label="نوع واحد"
                            name="filter_unit_type_id"
                            value={filters.filter_unit_type_id}
                            options={unit_types}
                        />
                        <FilterSelect
                            label="منطقه"
                            name="filter_region_id"
                            value={filters.filter_region_id}
                            options={regions}
                        />
                        {/* The parent filter is the same tree picker as
                            the form, with "all units" as the empty
                            option. */}
                        <UnitTreePicker
                            name="filter_parent_id"
                            label="واحد بالادستی"
                            value={filters.filter_parent_id}
                            options={parents}
                            emptyLabel="همه واحدها"
                        />

                        <label>
                            <span className="mb-1 block text-xs font-medium text-zinc-500">وضعیت</span>
                            <select
                                name="filter_is_active"
                                defaultValue={
                                    filters.filter_is_active === null ? '' : filters.filter_is_active ? '1' : '0'
                                }
                                className="rounded-xl border border-zinc-300 bg-white px-3 py-2 text-sm transition focus:border-amber-500 focus:ring-2 focus:ring-amber-500/30 focus:outline-none"
                            >
                                <option value="">همه</option>
                                <option value="1">فعال</option>
                                <option value="0">غیرفعال</option>
                            </select>
                        </label>

                        <label>
                            <span className="mb-1 block text-xs font-medium text-zinc-500">در هر صفحه</span>
                            <select
                                name="per_page"
                                defaultValue={filters.per_page}
                                className="rounded-xl border border-zinc-300 bg-white px-3 py-2 text-sm transition focus:border-amber-500 focus:ring-2 focus:ring-amber-500/30 focus:outline-none"
                            >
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
                            href="/units"
                            className="rounded-xl px-3 py-2 text-sm text-zinc-500 transition hover:text-zinc-800"
                        >
                            پاک‌کردن فیلترها
                        </Link>
                    </div>
                </Form>

                {units.data.length === 0 ? (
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
                                    {/* Description, ticket acceptance and
                                        status are not sortable — they
                                        are plain columns, not sort keys
                                        (see sortColumns). */}
                                    <th scope="col" className="px-4 py-3 text-right font-medium whitespace-nowrap">
                                        توضیحات
                                    </th>
                                    <th scope="col" className="px-4 py-3 text-right font-medium whitespace-nowrap">
                                        پذیرش تیکت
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
                                {units.data.map((unit, index) => (
                                    <tr
                                        key={unit.id}
                                        className="border-b border-zinc-100 last:border-0 hover:bg-zinc-50/60"
                                    >
                                        <td className="px-4 py-3 text-zinc-500">{from + index}</td>
                                        <td className="px-4 py-3 whitespace-nowrap">{unit.name}</td>
                                        <td className="px-4 py-3 whitespace-nowrap">{unit.unit_type_name ?? '—'}</td>
                                        <td className="px-4 py-3 whitespace-nowrap">{unit.region_name ?? '—'}</td>
                                        <td className="px-4 py-3 whitespace-nowrap">{unit.parent_name ?? '—'}</td>
                                        <td className="max-w-64 px-4 py-3 truncate" title={unit.description ?? ''}>
                                            {unit.description ?? '—'}
                                        </td>
                                        <td className="px-4 py-3 whitespace-nowrap">
                                            {unit.can_receive_tickets ? (
                                                <span className="rounded-full bg-green-50 px-2.5 py-1 text-xs font-medium text-green-700">
                                                    می‌پذیرد
                                                </span>
                                            ) : (
                                                <span className="rounded-full bg-zinc-100 px-2.5 py-1 text-xs font-medium text-zinc-500">
                                                    نمی‌پذیرد
                                                </span>
                                            )}
                                        </td>
                                        <td className="px-4 py-3 whitespace-nowrap">
                                            {unit.is_active ? (
                                                <span className="rounded-full bg-green-50 px-2.5 py-1 text-xs font-medium text-green-700">
                                                    فعال
                                                </span>
                                            ) : (
                                                <span className="rounded-full bg-red-50 px-2.5 py-1 text-xs font-medium text-red-700">
                                                    غیرفعال
                                                </span>
                                            )}
                                        </td>
                                        <td className="px-4 py-3 whitespace-nowrap">
                                            <div className="flex flex-wrap gap-2">
                                                <Link
                                                    href={`/units/${unit.id}/edit`}
                                                    className="rounded-lg border border-zinc-300 px-3 py-1.5 text-xs font-medium transition hover:border-amber-500 hover:text-amber-600"
                                                >
                                                    ویرایش
                                                </Link>
                                                {/* Deactivate / re-activate asks first:
                                                    returning false from `onBefore`
                                                    cancels the request. The target
                                                    state rides as a hidden field —
                                                    "1" to activate, "0" to deactivate. */}
                                                <Form
                                                    action={`/units/${unit.id}/set-inactive`}
                                                    method="post"
                                                    onBefore={() =>
                                                        window.confirm(
                                                            unit.is_active
                                                                ? 'این واحد و تمام زیرمجموعه‌های فعال آن از دید مدیران بالادستی حذف می‌شود. اطلاعات آن حفظ می‌شود و هر زمان می‌توانید دوباره آن را فعال کنید. مطمئن هستید؟'
                                                                : 'این واحد دوباره در دسترس مدیران بالادستی و در مسیرهای تیکت قرار می‌گیرد. مطمئن هستید؟',
                                                        )
                                                    }
                                                >
                                                    <input
                                                        type="hidden"
                                                        name="active"
                                                        value={unit.is_active ? '0' : '1'}
                                                    />
                                                    <button
                                                        type="submit"
                                                        className="rounded-lg border border-zinc-300 px-3 py-1.5 text-xs font-medium transition hover:border-amber-500 hover:text-amber-600"
                                                    >
                                                        {unit.is_active ? 'غیرفعال کردن' : 'فعال کردن'}
                                                    </button>
                                                </Form>
                                                {/* The ticket toggle is only offered
                                                    to holders of `manage_unit_tickets`
                                                    — the handler enforces the same
                                                    gate. Toggling needs no confirm:
                                                    it flips a flag, it destroys
                                                    nothing. */}
                                                {can_manage_unit_tickets && (
                                                    <Form action={`/units/${unit.id}/toggle-tickets`} method="post">
                                                        <button
                                                            type="submit"
                                                            title="تغییر وضعیت پذیرش تیکت"
                                                            className="rounded-lg border border-zinc-300 px-3 py-1.5 text-xs font-medium transition hover:border-amber-500 hover:text-amber-600"
                                                        >
                                                            {unit.can_receive_tickets ? 'قطع پذیرش تیکت' : 'پذیرش تیکت'}
                                                        </button>
                                                    </Form>
                                                )}
                                                {/* Delete asks first: returning false from
                                                    `onBefore` cancels the request. */}
                                                <Form
                                                    action={`/units/${unit.id}`}
                                                    method="delete"
                                                    onBefore={() =>
                                                        window.confirm(
                                                            'حذف واحد تنها وقتی انجام می‌شود که هیچ پرسنل، سخت‌افزار، وظیفه، تیکت یا حساب کاربری‌ای به آن وابسته نباشد؛ در غیر این صورت حذف رد می‌شود و دلیل آن اعلام می‌گردد. اگر قصد بازنشستگی واحد را دارید، به‌جای حذف آن را غیرفعال کنید. مطمئن هستید؟',
                                                        )
                                                    }
                                                >
                                                    <button
                                                        type="submit"
                                                        className="rounded-lg border border-red-300 px-3 py-1.5 text-xs font-medium text-red-600 transition hover:border-red-500 hover:text-red-700"
                                                    >
                                                        حذف
                                                    </button>
                                                </Form>
                                            </div>
                                        </td>
                                    </tr>
                                ))}
                            </tbody>
                        </table>
                    </div>
                )}

                {units.last_page > 1 && (
                    <nav aria-label="صفحه‌بندی" className="mt-6 flex flex-wrap items-center justify-center gap-1">
                        {units.links.map((link, index) =>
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
        </div>
    );
}

function FilterSelect({
    label,
    name,
    value,
    options,
}: {
    label: string;
    name: string;
    value: number | null;
    options: ReferenceOption[];
}) {
    return (
        <label>
            <span className="mb-1 block text-xs font-medium text-zinc-500">{label}</span>
            <select
                name={name}
                defaultValue={value ?? ''}
                className="rounded-xl border border-zinc-300 bg-white px-3 py-2 text-sm transition focus:border-amber-500 focus:ring-2 focus:ring-amber-500/30 focus:outline-none"
            >
                <option value="">همه</option>
                {options.map((option) => (
                    <option key={option.id} value={option.id}>
                        {option.name}
                    </option>
                ))}
            </select>
        </label>
    );
}
