// Create-account page (user/role management task 10 of 12):
// the person picker (persons in scope with no account at all —
// a soft-deleted account also blocks candidacy), a hand-set
// initial password, then the shared access sections. Creation
// always needs step-up, so submitting opens the password modal.
import { Form, Head, Link } from '@inertiajs/react';
import UserAccessForm, { type NamedOption } from '../../../components/UserAccessForm';
import UnitTreePicker, { type UnitTreeOption } from '../../../components/UnitTreePicker';

interface CandidateRow {
    person_id: number;
    name: string;
    // Masked by the server (first three + last two).
    n_code: string;
    unit_id: number;
    unit_name: string;
}

interface PaginationLink {
    url: string | null;
    label: string;
    page: number | null;
    active: boolean;
}

interface CandidatesPaginator {
    data: CandidateRow[];
    current_page: number;
    last_page: number;
    total: number;
    per_page: number;
    links: PaginationLink[];
}

interface Props {
    candidates: CandidatesPaginator;
    candidate_search: string | null;
    candidate_unit_id: number | null;
    roles: NamedOption[];
    permissions: NamedOption[];
    units: UnitTreeOption[];
}

const inputClass =
    'w-full rounded-xl border border-zinc-300 bg-white px-3 py-2 text-sm transition focus:border-amber-500 focus:ring-2 focus:ring-amber-500/30 focus:outline-none';
const labelClass = 'mb-1 block text-xs font-medium text-zinc-500';

export default function Create({ candidates, candidate_search, candidate_unit_id, roles, permissions, units }: Props) {
    return (
        <div dir="rtl" lang="fa" className="min-h-screen bg-zinc-50 font-sans text-zinc-800">
            <Head title="ایجاد حساب کاربری" />

            <div className="mx-auto max-w-3xl px-4 py-8 sm:px-6">
                <h1 className="mb-6 text-2xl font-bold">ایجاد حساب کاربری</h1>

                {/* Person picker search — a GET form, so the state
                    lives in the URL. Searching reloads the picker;
                    pick the person after searching. */}
                <Form
                    method="get"
                    action="/admin/users/create"
                    className="mb-4 rounded-2xl border border-zinc-200/70 bg-white p-4 shadow-sm"
                >
                    <div className="flex flex-wrap items-end gap-3">
                        <label className="grow basis-48">
                            <span className={labelClass}>جستجوی شخص</span>
                            <input
                                type="search"
                                autoComplete="off"
                                name="candidate_search"
                                defaultValue={candidate_search ?? ''}
                                placeholder="نام یا کد ملی"
                                className={inputClass}
                            />
                        </label>
                        <UnitTreePicker
                            name="candidate_unit_id"
                            label="واحد"
                            value={candidate_unit_id}
                            options={units}
                            emptyLabel="همه واحدها"
                        />
                        <button
                            type="submit"
                            className="rounded-xl bg-zinc-800 px-4 py-2 text-sm font-bold text-white transition hover:bg-zinc-700"
                        >
                            جستجو
                        </button>
                    </div>
                </Form>

                <UserAccessForm
                    initial={{
                        person_id: null,
                        password: '',
                        role_ids: [],
                        direct_permission_ids: [],
                        unit_ids: [],
                        unit_roles: [],
                        primary_unit_id: null,
                        current_password: '',
                    }}
                    roles={roles}
                    permissions={permissions}
                    units={units}
                    submitLabel="ایجاد حساب"
                    onSubmit={(form) => form.post('/admin/users')}
                >
                    {(form) => {
                        const errors = form.errors as Record<string, string | undefined>;
                        return (
                            <>
                                <section className="rounded-2xl border border-zinc-200/70 bg-white p-4 shadow-sm sm:p-6">
                                    <h2 className="font-bold">شخص</h2>
                                    <p className="mt-1 text-xs text-zinc-500">
                                        فقط اشخاصی که در محدوده دسترسی شما هستند و هنوز حساب کاربری ندارند.
                                    </p>
                                    <div className="mt-3 space-y-2">
                                        {candidates.data.map((candidate) => (
                                            <label
                                                key={candidate.person_id}
                                                className="flex flex-wrap items-center gap-3 rounded-xl border border-zinc-200 px-3 py-2 text-sm transition hover:border-amber-400"
                                            >
                                                <input
                                                    type="radio"
                                                    name="person_id"
                                                    checked={form.data.person_id === candidate.person_id}
                                                    onChange={() => form.setData('person_id', candidate.person_id)}
                                                    className="size-4 accent-amber-500"
                                                />
                                                <span className="font-medium">{candidate.name}</span>
                                                <span dir="ltr" className="text-xs text-zinc-400">
                                                    {candidate.n_code}
                                                </span>
                                                <span className="text-xs text-zinc-500">{candidate.unit_name}</span>
                                            </label>
                                        ))}
                                        {candidates.data.length === 0 && (
                                            <p className="text-sm text-zinc-500">
                                                شخصی بدون حساب در محدوده دسترسی شما یافت نشد.
                                            </p>
                                        )}
                                    </div>
                                    {errors.person_id && (
                                        <p className="mt-2 text-sm text-red-600">{errors.person_id}</p>
                                    )}
                                    {candidates.last_page > 1 && (
                                        <nav
                                            aria-label="صفحه‌بندی اشخاص"
                                            className="mt-4 flex flex-wrap items-center justify-center gap-1"
                                        >
                                            {candidates.links.map((link, index) =>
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
                                </section>

                                <section className="rounded-2xl border border-zinc-200/70 bg-white p-4 shadow-sm sm:p-6">
                                    <div>
                                        <label htmlFor="password" className={labelClass}>
                                            رمز عبور اولیه
                                        </label>
                                        <input
                                            id="password"
                                            type="password"
                                            autoComplete="new-password"
                                            minLength={8}
                                            required
                                            value={form.data.password}
                                            onChange={(event) => form.setData('password', event.target.value)}
                                            className={inputClass}
                                        />
                                        <p className="mt-1 text-xs text-zinc-400">
                                            دست‌کم ۸ نویسه. کاربر در اولین ورود مجبور به تغییر آن می‌شود؛ رمز را بیرون از
                                            سامانه به او برسانید.
                                        </p>
                                        {errors.password && (
                                            <p className="mt-1 text-sm text-red-600">{errors.password}</p>
                                        )}
                                    </div>
                                </section>
                            </>
                        );
                    }}
                </UserAccessForm>
            </div>
        </div>
    );
}
