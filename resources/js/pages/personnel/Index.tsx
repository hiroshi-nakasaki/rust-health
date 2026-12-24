import { Form, Head, Link, usePage } from '@inertiajs/react';
import UnitTreePicker, { type UnitTreeOption } from '../../components/UnitTreePicker';

// Personnel list, rebuilt from h-dashboard's Livewire list
// (resources/views/livewire/kargozini/person.blade.php in h-dashboard,
// fork branch beta): same columns (#, national code, first/last name,
// education, employment, position, organizational row, unit), text
// search (including the unit name), the four exact-match filters plus
// the unit filter, allowlisted sorting and 10/20/50 pagination.
// Differences from PHP, all deliberate: no organizational scope yet
// (every holder of kargozini|manage_personnel sees every person
// until the units module adds it).
//
// `n_code` always travels as a string so leading zeros survive
// (h-dashboard issue #936); edit/delete work on the numeric `id`.
interface PersonRow {
    id: number;
    n_code: string;
    f_name: string;
    l_name: string;
    tahsil_name: string | null;
    estekhdam_name: string | null;
    semat_name: string | null;
    radif_name: string | null;
    unit_name: string | null;
    // True only for an active login account; a soft-deleted account
    // counts as no account (the handler checks deleted_at explicitly).
    has_account: boolean;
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

interface PersonsPaginator {
    data: PersonRow[];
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
    filter_t_id: number | null;
    filter_e_id: number | null;
    filter_s_id: number | null;
    filter_r_id: number | null;
    filter_u_id: number | null;
    sort: string;
    direction: string;
    per_page: number;
}

interface Props {
    persons: PersonsPaginator;
    filters: AppliedFilters;
    tahsils: ReferenceOption[];
    estekhdams: ReferenceOption[];
    semats: ReferenceOption[];
    radifs: ReferenceOption[];
    units: UnitTreeOption[];
}

const sortColumns: { key: string; label: string }[] = [
    { key: 'id', label: '#' },
    { key: 'n_code', label: 'کد ملی' },
    { key: 'f_name', label: 'نام' },
    { key: 'l_name', label: 'نام خانوادگی' },
    { key: 'tahsil_name', label: 'تحصیلات' },
    { key: 'estekhdam_name', label: 'استخدام' },
    { key: 'semat_name', label: 'سمت' },
    { key: 'radif_name', label: 'ردیف سازمانی' },
    { key: 'unit_name', label: 'واحد' },
];

export default function Index({ persons, filters, tahsils, estekhdams, semats, radifs, units }: Props) {
    const { flash } = usePage<{ flash?: { status?: string; error?: string } }>().props;

    // A sort header keeps the active search and filters and flips the
    // direction when the same column is clicked again.
    function sortHref(sort: string) {
        const params = new URLSearchParams();
        if (filters.search) params.set('search', filters.search);
        if (filters.filter_t_id !== null) params.set('filter_t_id', String(filters.filter_t_id));
        if (filters.filter_e_id !== null) params.set('filter_e_id', String(filters.filter_e_id));
        if (filters.filter_s_id !== null) params.set('filter_s_id', String(filters.filter_s_id));
        if (filters.filter_r_id !== null) params.set('filter_r_id', String(filters.filter_r_id));
        if (filters.filter_u_id !== null) params.set('filter_u_id', String(filters.filter_u_id));
        params.set('sort', sort);
        params.set('direction', filters.sort === sort && filters.direction === 'asc' ? 'desc' : 'asc');
        if (filters.per_page !== 20) params.set('per_page', String(filters.per_page));
        const query = params.toString();
        return query ? `/kargozini/persons?${query}` : '/kargozini/persons';
    }

    const from = persons.from ?? 0;

    return (
        <div dir="rtl" lang="fa" className="min-h-screen bg-zinc-50 font-sans text-zinc-800">
            <Head title="لیست پرسنل" />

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
                        <h1 className="text-2xl font-bold">لیست پرسنل</h1>
                        <p className="mt-1 text-sm text-zinc-500">
                            {persons.total === 0 ? 'هنوز شخصی ثبت نشده است' : `${persons.total} نفر`}
                        </p>
                    </div>
                    <Link
                        href="/kargozini/persons/create"
                        className="rounded-xl bg-gradient-to-l from-[#F8B803] to-[#FF750F] px-4 py-2.5 text-sm font-bold text-white shadow-lg shadow-orange-500/30 transition hover:shadow-xl hover:shadow-orange-500/40"
                    >
                        ایجاد شخص جدید
                    </Link>
                </div>

                {/* Search + filters — a GET form, so the state lives in the URL. */}
                <Form
                    method="get"
                    action="/kargozini/persons"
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
                                placeholder="کد ملی، نام، نام خانوادگی یا نام واحد"
                                className="w-full rounded-xl border border-zinc-300 bg-white px-3 py-2 text-sm transition focus:border-amber-500 focus:ring-2 focus:ring-amber-500/30 focus:outline-none"
                            />
                        </label>

                        <FilterSelect label="تحصیلات" name="filter_t_id" value={filters.filter_t_id} options={tahsils} />
                        <FilterSelect
                            label="استخدام"
                            name="filter_e_id"
                            value={filters.filter_e_id}
                            options={estekhdams}
                        />
                        <FilterSelect label="سمت" name="filter_s_id" value={filters.filter_s_id} options={semats} />
                        <FilterSelect
                            label="ردیف سازمانی"
                            name="filter_r_id"
                            value={filters.filter_r_id}
                            options={radifs}
                        />
                        {/* The unit filter is the same tree picker as
                            the form, with "all units" as the empty
                            option. */}
                        <UnitTreePicker
                            name="filter_u_id"
                            label="واحد"
                            value={filters.filter_u_id}
                            options={units}
                            emptyLabel="همه واحدها"
                        />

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
                            href="/kargozini/persons"
                            className="rounded-xl px-3 py-2 text-sm text-zinc-500 transition hover:text-zinc-800"
                        >
                            پاک‌کردن فیلترها
                        </Link>
                    </div>
                </Form>

                {persons.data.length === 0 ? (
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
                                    {/* The account column is not
                                        sortable — it is a derived flag,
                                        not a column (see sortColumns). */}
                                    <th scope="col" className="px-4 py-3 text-right font-medium whitespace-nowrap">
                                        حساب کاربری
                                    </th>
                                    <th scope="col" className="px-4 py-3 text-right font-medium whitespace-nowrap">
                                        عملیات
                                    </th>
                                </tr>
                            </thead>
                            <tbody>
                                {persons.data.map((person, index) => (
                                    <tr
                                        key={person.id}
                                        className="border-b border-zinc-100 last:border-0 hover:bg-zinc-50/60"
                                    >
                                        <td className="px-4 py-3 text-zinc-500">{from + index}</td>
                                        <td className="px-4 py-3 whitespace-nowrap">
                                            <span dir="ltr">{person.n_code}</span>
                                        </td>
                                        <td className="px-4 py-3 whitespace-nowrap">{person.f_name}</td>
                                        <td className="px-4 py-3 whitespace-nowrap">{person.l_name}</td>
                                        <td className="px-4 py-3 whitespace-nowrap">{person.tahsil_name ?? '—'}</td>
                                        <td className="px-4 py-3 whitespace-nowrap">{person.estekhdam_name ?? '—'}</td>
                                        <td className="px-4 py-3 whitespace-nowrap">{person.semat_name ?? '—'}</td>
                                        <td className="px-4 py-3 whitespace-nowrap">{person.radif_name ?? '—'}</td>
                                        <td className="px-4 py-3 whitespace-nowrap">{person.unit_name ?? '—'}</td>
                                        <td className="px-4 py-3 whitespace-nowrap">
                                            {person.has_account ? (
                                                <span className="rounded-full bg-green-50 px-2.5 py-1 text-xs font-medium text-green-700">
                                                    دارد
                                                </span>
                                            ) : (
                                                <span className="rounded-full bg-zinc-100 px-2.5 py-1 text-xs font-medium text-zinc-500">
                                                    ندارد
                                                </span>
                                            )}
                                        </td>
                                        <td className="px-4 py-3 whitespace-nowrap">
                                            <div className="flex gap-2">
                                                <Link
                                                    href={`/kargozini/persons/${person.id}/edit`}
                                                    className="rounded-lg border border-zinc-300 px-3 py-1.5 text-xs font-medium transition hover:border-amber-500 hover:text-amber-600"
                                                >
                                                    ویرایش
                                                </Link>
                                                {/* Delete asks first: returning false from
                                                    `onBefore` cancels the request. */}
                                                <Form
                                                    action={`/kargozini/persons/${person.id}`}
                                                    method="delete"
                                                    onBefore={() =>
                                                        window.confirm(
                                                            `آیا از حذف ${person.f_name} ${person.l_name} (${person.n_code}) مطمئن هستید؟`,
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

                {persons.last_page > 1 && (
                    <nav aria-label="صفحه‌بندی" className="mt-6 flex flex-wrap items-center justify-center gap-1">
                        {persons.links.map((link, index) =>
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
