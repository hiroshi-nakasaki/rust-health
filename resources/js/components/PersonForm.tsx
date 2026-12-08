// Shared create/edit personnel form, used by personnel/Create and
// personnel/Edit. Same fields as h-dashboard's person form
// (resources/views/livewire/kargozini/person.blade.php in h-dashboard,
// fork branch beta) plus `birth_date`, `hire_date` and `status`, which
// h-dashboard leaves out of its form — see the personnel plan.
//
// `n_code` always travels as a string so leading zeros survive
// (h-dashboard issue #936); on edit it is read-only, because the
// national code never changes after creation.
import { Form, Link } from '@inertiajs/react';
import UnitTreePicker, { type UnitTreeOption } from './UnitTreePicker';

export interface ReferenceOption {
    id: number;
    name: string;
}

export interface PersonFormData {
    id: number;
    n_code: string;
    f_name: string;
    l_name: string;
    t_id: number | null;
    e_id: number | null;
    s_id: number | null;
    r_id: number | null;
    u_id: number | null;
    phone: string | null;
    birth_date: string | null;
    hire_date: string | null;
    status: string;
}

interface Props {
    person?: PersonFormData | null;
    tahsils: ReferenceOption[];
    estekhdams: ReferenceOption[];
    semats: ReferenceOption[];
    radifs: ReferenceOption[];
    units: UnitTreeOption[];
}

const inputClass =
    'w-full rounded-xl border border-zinc-300 bg-white px-3 py-2 text-sm transition focus:border-amber-500 focus:ring-2 focus:ring-amber-500/30 focus:outline-none';

const labelClass = 'mb-1 block text-xs font-medium text-zinc-500';

const statusOptions = [
    { value: 'active', label: 'فعال' },
    { value: 'inactive', label: 'غیرفعال' },
    { value: 'retired', label: 'بازنشسته' },
];

export default function PersonForm({ person, tahsils, estekhdams, semats, radifs, units }: Props) {
    const isEdit = person !== null && person !== undefined;
    const action = isEdit ? `/kargozini/persons/${person.id}` : '/kargozini/persons';
    const method: 'put' | 'post' = isEdit ? 'put' : 'post';

    return (
        <Form action={action} method={method}>
            {({ errors, processing }) => (
                <div className="space-y-4">
                    {/* National code — read-only on edit: it never changes. */}
                    <div>
                        <label htmlFor="n_code" className={labelClass}>
                            کد ملی
                        </label>
                        <input
                            id="n_code"
                            type="text"
                            name="n_code"
                            inputMode="numeric"
                            dir="ltr"
                            maxLength={10}
                            required={!isEdit}
                            readOnly={isEdit}
                            defaultValue={person?.n_code ?? ''}
                            placeholder="۱۰ رقم"
                            className={`${inputClass} text-right ${isEdit ? 'bg-zinc-100 text-zinc-500' : ''}`}
                        />
                        {isEdit && <p className="mt-1 text-xs text-zinc-400">کد ملی قابل تغییر نیست.</p>}
                        {errors.n_code && <p className="mt-1 text-sm text-red-600">{errors.n_code}</p>}
                    </div>

                    <div className="grid gap-4 sm:grid-cols-2">
                        <div>
                            <label htmlFor="f_name" className={labelClass}>
                                نام
                            </label>
                            <input
                                id="f_name"
                                type="text"
                                name="f_name"
                                required
                                maxLength={255}
                                defaultValue={person?.f_name ?? ''}
                                className={inputClass}
                            />
                            {errors.f_name && <p className="mt-1 text-sm text-red-600">{errors.f_name}</p>}
                        </div>

                        <div>
                            <label htmlFor="l_name" className={labelClass}>
                                نام خانوادگی
                            </label>
                            <input
                                id="l_name"
                                type="text"
                                name="l_name"
                                required
                                maxLength={255}
                                defaultValue={person?.l_name ?? ''}
                                className={inputClass}
                            />
                            {errors.l_name && <p className="mt-1 text-sm text-red-600">{errors.l_name}</p>}
                        </div>
                    </div>

                    <div className="grid gap-4 sm:grid-cols-2">
                        <ReferenceSelect
                            label="تحصیلات"
                            name="t_id"
                            value={person?.t_id ?? null}
                            options={tahsils}
                            error={errors.t_id}
                        />
                        <ReferenceSelect
                            label="استخدام"
                            name="e_id"
                            value={person?.e_id ?? null}
                            options={estekhdams}
                            error={errors.e_id}
                        />
                        <ReferenceSelect
                            label="سمت"
                            name="s_id"
                            value={person?.s_id ?? null}
                            options={semats}
                            error={errors.s_id}
                        />
                        <ReferenceSelect
                            label="ردیف سازمانی"
                            name="r_id"
                            value={person?.r_id ?? null}
                            options={radifs}
                            error={errors.r_id}
                        />
                    </div>

                    {/* Organizational unit — optional: people seeded
                        without a unit stay editable (units plan,
                        decision 3), so this is the only reference
                        field without `required`. */}
                    <UnitTreePicker
                        name="u_id"
                        label="واحد سازمانی"
                        value={person?.u_id ?? null}
                        options={units}
                        emptyLabel="واحدی انتخاب نشده"
                        error={errors.u_id}
                    />

                    <div>
                        <label htmlFor="phone" className={labelClass}>
                            شماره تماس
                        </label>
                        <input
                            id="phone"
                            type="text"
                            name="phone"
                            dir="ltr"
                            maxLength={20}
                            defaultValue={person?.phone ?? ''}
                            className={`${inputClass} text-right`}
                        />
                        {errors.phone && <p className="mt-1 text-sm text-red-600">{errors.phone}</p>}
                    </div>

                    <div className="grid gap-4 sm:grid-cols-2">
                        <div>
                            <label htmlFor="birth_date" className={labelClass}>
                                تاریخ تولد
                            </label>
                            <input
                                id="birth_date"
                                type="date"
                                name="birth_date"
                                defaultValue={person?.birth_date ?? ''}
                                className={inputClass}
                            />
                            {errors.birth_date && <p className="mt-1 text-sm text-red-600">{errors.birth_date}</p>}
                        </div>

                        <div>
                            <label htmlFor="hire_date" className={labelClass}>
                                تاریخ استخدام
                            </label>
                            <input
                                id="hire_date"
                                type="date"
                                name="hire_date"
                                defaultValue={person?.hire_date ?? ''}
                                className={inputClass}
                            />
                            {errors.hire_date && <p className="mt-1 text-sm text-red-600">{errors.hire_date}</p>}
                        </div>
                    </div>

                    <div>
                        <label htmlFor="status" className={labelClass}>
                            وضعیت
                        </label>
                        <select
                            id="status"
                            name="status"
                            required
                            defaultValue={person?.status ?? 'active'}
                            className={inputClass}
                        >
                            {statusOptions.map((option) => (
                                <option key={option.value} value={option.value}>
                                    {option.label}
                                </option>
                            ))}
                        </select>
                        {errors.status && <p className="mt-1 text-sm text-red-600">{errors.status}</p>}
                    </div>

                    <div className="flex flex-wrap items-center gap-3 pt-2">
                        <button
                            type="submit"
                            disabled={processing}
                            className="rounded-xl bg-gradient-to-l from-[#F8B803] to-[#FF750F] px-4 py-2.5 text-sm font-bold text-white shadow-lg shadow-orange-500/30 transition hover:shadow-xl hover:shadow-orange-500/40 disabled:opacity-50"
                        >
                            {processing ? 'در حال ذخیره…' : isEdit ? 'ذخیره تغییرات' : 'ایجاد شخص'}
                        </button>
                        <Link
                            href="/kargozini/persons"
                            className="rounded-xl px-3 py-2 text-sm text-zinc-500 transition hover:text-zinc-800"
                        >
                            بازگشت به لیست
                        </Link>
                    </div>
                </div>
            )}
        </Form>
    );
}

function ReferenceSelect({
    label,
    name,
    value,
    options,
    error,
}: {
    label: string;
    name: string;
    value: number | null;
    options: ReferenceOption[];
    error?: string;
}) {
    return (
        <div>
            <label htmlFor={name} className={labelClass}>
                {label}
            </label>
            <select id={name} name={name} required defaultValue={value ?? ''} className={inputClass}>
                <option value="">انتخاب کنید</option>
                {options.map((option) => (
                    <option key={option.id} value={option.id}>
                        {option.name}
                    </option>
                ))}
            </select>
            {error && <p className="mt-1 text-sm text-red-600">{error}</p>}
        </div>
    );
}
