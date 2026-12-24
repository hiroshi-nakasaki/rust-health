import { useState } from 'react';
import { Form, Head, Link } from '@inertiajs/react';

// Org chart, rebuilt from h-dashboard's Livewire chart
// (resources/views/livewire/units/chart.blade.php in h-dashboard,
// fork branch beta): a nested tree of the caller's accessible units
// (step 8 scope), a search that expands the ancestors of its
// matches, and a sticky detail panel for the selected unit with its
// direct/descendant user counts and a capped roster. Expand/collapse
// is client-side state seeded from the server's `expanded` list;
// the tree itself is never filtered by the search — only branches
// are opened, so the 50-match cap hides no match.
interface ChartNode {
    id: number;
    name: string;
    children: ChartNode[];
}

interface AssignedUserRow {
    id: number;
    name: string;
}

interface SelectedUnit {
    id: number;
    name: string;
    unit_type_name: string | null;
    parent_name: string | null;
    direct_user_count: number;
    descendant_user_count: number;
    assigned_users: AssignedUserRow[];
}

interface Props {
    tree: ChartNode[];
    expanded: number[];
    search: string | null;
    selected: SelectedUnit | null;
}

export default function Chart({ tree, expanded, search, selected }: Props) {
    // Client-side open/closed state, seeded from the server: the
    // first three levels, or the ancestors of the search matches.
    const [open, setOpen] = useState<Set<number>>(() => new Set(expanded));

    function toggle(id: number) {
        setOpen((current) => {
            const next = new Set(current);
            if (next.has(id)) {
                next.delete(id);
            } else {
                next.add(id);
            }
            return next;
        });
    }

    // Selecting a unit keeps the active search in the URL.
    function chartHref(selectedId: number) {
        const params = new URLSearchParams();
        if (search) params.set('search', search);
        params.set('selected', String(selectedId));
        return `/units/chart?${params.toString()}`;
    }

    const extraUsers = selected ? selected.direct_user_count - selected.assigned_users.length : 0;

    return (
        <div dir="rtl" lang="fa" className="min-h-screen bg-zinc-50 font-sans text-zinc-800">
            <Head title="ساختار درختی واحدها" />

            <div className="mx-auto max-w-6xl px-4 py-8 sm:px-6">
                <Link
                    href="/units"
                    className="mb-4 inline-block rounded-lg px-3 py-2 text-sm text-zinc-500 transition hover:text-zinc-800"
                >
                    بازگشت به لیست واحدها ←
                </Link>

                <div className="mb-6">
                    <h1 className="text-2xl font-bold">ساختار درختی واحدها</h1>
                    <p className="mt-1 text-sm text-zinc-500">واحدهای در دسترس شما، به‌صورت درختی</p>
                </div>

                {/* Search — a GET form, so the state lives in the URL;
                    the selected unit rides along so a search does not
                    drop the detail panel. */}
                <Form
                    method="get"
                    action="/units/chart"
                    className="mb-6 rounded-2xl border border-zinc-200/70 bg-white p-4 shadow-sm"
                >
                    <div className="flex flex-wrap items-end gap-3">
                        <label className="grow basis-48">
                            <span className="mb-1 block text-xs font-medium text-zinc-500">جستجو</span>
                            <input
                                type="search"
                                autoComplete="off"
                                name="search"
                                defaultValue={search ?? ''}
                                placeholder="نام واحد"
                                className="w-full rounded-xl border border-zinc-300 bg-white px-3 py-2 text-sm transition focus:border-amber-500 focus:ring-2 focus:ring-amber-500/30 focus:outline-none"
                            />
                        </label>
                        {selected && <input type="hidden" name="selected" value={selected.id} />}
                        <button
                            type="submit"
                            className="rounded-xl bg-zinc-800 px-4 py-2 text-sm font-bold text-white transition hover:bg-zinc-700"
                        >
                            جستجو
                        </button>
                        <Link
                            href="/units/chart"
                            className="rounded-xl px-3 py-2 text-sm text-zinc-500 transition hover:text-zinc-800"
                        >
                            پاک‌کردن جستجو
                        </Link>
                    </div>
                </Form>

                <div className="grid gap-6 lg:grid-cols-4">
                    <div className="lg:col-span-3">
                        {tree.length === 0 ? (
                            <p className="rounded-2xl border border-zinc-200/70 bg-white p-8 text-center text-sm text-zinc-500 shadow-sm">
                                موردی یافت نشد.
                            </p>
                        ) : (
                            <div className="rounded-2xl border border-zinc-200/70 bg-white p-4 shadow-sm">
                                {tree.map((node) => (
                                    <TreeRow
                                        key={node.id}
                                        node={node}
                                        depth={0}
                                        open={open}
                                        onToggle={toggle}
                                        selectedId={selected?.id ?? null}
                                        hrefFor={chartHref}
                                    />
                                ))}
                            </div>
                        )}
                    </div>

                    {/* Detail panel, sticky beside the tree. */}
                    <aside className="lg:col-span-1">
                        <div className="sticky top-4 rounded-2xl border border-zinc-200/70 bg-white p-4 shadow-sm">
                            {!selected ? (
                                <p className="text-sm text-zinc-500">یک واحد را انتخاب کنید</p>
                            ) : (
                                <div>
                                    <h2 className="text-lg font-bold">{selected.name}</h2>
                                    <dl className="mt-3 space-y-2 text-sm">
                                        <div className="flex justify-between gap-2">
                                            <dt className="text-zinc-500">نوع واحد</dt>
                                            <dd>{selected.unit_type_name ?? '---'}</dd>
                                        </div>
                                        <div className="flex justify-between gap-2">
                                            <dt className="text-zinc-500">واحد بالادستی</dt>
                                            <dd>{selected.parent_name ?? '---'}</dd>
                                        </div>
                                        <div className="flex justify-between gap-2">
                                            <dt className="text-zinc-500">کاربران</dt>
                                            <dd>
                                                {selected.direct_user_count} نفر (زیرمجموعه:{' '}
                                                {selected.descendant_user_count} نفر)
                                            </dd>
                                        </div>
                                    </dl>

                                    {selected.assigned_users.length > 0 && (
                                        <ul className="mt-4 space-y-1 border-t border-zinc-100 pt-3 text-sm">
                                            {selected.assigned_users.map((user) => (
                                                <li key={user.id} className="py-1">
                                                    {user.name}
                                                </li>
                                            ))}
                                        </ul>
                                    )}
                                    {extraUsers > 0 && (
                                        <p className="mt-3 text-sm text-zinc-500">
                                            و {extraUsers} کاربر دیگر در این واحد
                                        </p>
                                    )}
                                </div>
                            )}
                        </div>
                    </aside>
                </div>
            </div>
        </div>
    );
}

function TreeRow({
    node,
    depth,
    open,
    onToggle,
    selectedId,
    hrefFor,
}: {
    node: ChartNode;
    depth: number;
    open: Set<number>;
    onToggle: (id: number) => void;
    selectedId: number | null;
    hrefFor: (id: number) => string;
}) {
    const isOpen = open.has(node.id);
    const hasChildren = node.children.length > 0;

    return (
        <div>
            <div className="flex items-center gap-1 py-1" style={{ paddingInlineStart: depth * 28 }}>
                {hasChildren ? (
                    <button
                        type="button"
                        onClick={() => onToggle(node.id)}
                        aria-label={isOpen ? 'بستن' : 'باز کردن'}
                        className="flex h-6 w-6 shrink-0 items-center justify-center rounded-lg border border-zinc-300 text-sm text-zinc-600 transition hover:border-amber-500 hover:text-amber-600"
                    >
                        {isOpen ? '−' : '+'}
                    </button>
                ) : (
                    <span className="h-6 w-6 shrink-0" aria-hidden="true" />
                )}
                <Link
                    href={hrefFor(node.id)}
                    className={
                        selectedId === node.id
                            ? 'rounded-lg bg-amber-50 px-2 py-1 text-sm font-bold text-amber-700'
                            : 'rounded-lg px-2 py-1 text-sm transition hover:bg-zinc-100 hover:text-zinc-900'
                    }
                >
                    {node.name}
                </Link>
            </div>
            {hasChildren &&
                isOpen &&
                node.children.map((child) => (
                    <TreeRow
                        key={child.id}
                        node={child}
                        depth={depth + 1}
                        open={open}
                        onToggle={onToggle}
                        selectedId={selectedId}
                        hrefFor={hrefFor}
                    />
                ))}
        </div>
    );
}
