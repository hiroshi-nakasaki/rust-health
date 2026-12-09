// Shared create/edit unit form, used by units/Create and units/Edit.
// Same fields as h-dashboard's `saveUnit()` form
// (resources/views/livewire/units/index.blade.php in h-dashboard,
// fork branch beta): name, unit type, region, parent unit,
// description, and the ticket-receiving flag. Step 8 of the units
// section adds the province select, shown only to admins (units
// plan, decision 12).
//
// `parent_id` is required unless the selected type is the ministry
// root type — the server enforces this with `required_unless`, and
// the picker mirrors it so the browser blocks the submit early.
// The ticket checkbox is only rendered for actors who hold
// `manage_unit_tickets` (PHP comment #1679); everyone else never
// sees the field, and the server drops a submitted value from them.
import { useState } from 'react';
import { Form, Link } from '@inertiajs/react';
import UnitTreePicker, { type UnitTreeOption } from './UnitTreePicker';

export interface ReferenceOption {
    id: number;
    name: string;
}

export interface UnitFormData {
    id: number;
    name: string;
    unit_type_id: number | null;
    region_id: number | null;
    // The province the stored region belongs to (the region itself
    // when it is a province), prefilled by the edit handler for
    // admins — `null` otherwise.
    province_id: number | null;
    parent_id: number | null;
    description: string | null;
    can_receive_tickets: boolean;
}

interface Props {
    unit?: UnitFormData | null;
    unit_types: ReferenceOption[];
    regions: ReferenceOption[];
    // Provinces (`regions` with `type = 'province'`) for the
    // admin-only province select.
    provinces: ReferenceOption[];
    parents: UnitTreeOption[];
    // True only for holders of `manage_unit_tickets`.
    can_manage_unit_tickets: boolean;
    // True only for the `admin` role (units plan, decision 12):
    // only admins see the province field — for everyone else the
    // stored region comes from their primary unit, so a submitted
    // province would be ignored by the server anyway.
    is_admin: boolean;
    // The ministry type id (`UnitType::ROOT_ID`, 1) — the only type
    // whose units may sit at the root without a parent.
    root_unit_type_id: number;
}

const inputClass =
    'w-full rounded-xl border border-zinc-300 bg-white px-3 py-2 text-sm transition focus:border-amber-500 focus:ring-2 focus:ring-amber-500/30 focus:outline-none';

const labelClass = 'mb-1 block text-xs font-medium text-zinc-500';

export default function UnitForm({
    unit,
    unit_types,
    regions,
    provinces,
    parents,
    can_manage_unit_tickets,
    is_admin,
    root_unit_type_id,
}: Props) {
    const isEdit = unit !== null && unit !== undefined;
    const action = isEdit ? `/units/${unit.id}` : '/units';
    const method: 'put' | 'post' = isEdit ? 'put' : 'post';
    // The selected type decides whether a parent is required: only
    // the root type may sit at the root without one.
    const [unitTypeId, setUnitTypeId] = useState<number | null>(unit?.unit_type_id ?? null);

    return (
        <Form action={action} method={method}>
            {({ errors, processing }) => (
                <div className="space-y-4">
                    <div>
                        <label htmlFor="name" className={labelClass}>
                            نام واحد
                        </label>
                        <input
                            id="name"
                            type="text"
                            name="name"
                            required
                            maxLength={255}
                            defaultValue={unit?.name ?? ''}
                            className={inputClass}
                        />
                        {errors.name && <p className="mt-1 text-sm text-red-600">{errors.name}</p>}
                    </div>

                    <div className="grid gap-4 sm:grid-cols-2">
                        <div>
                            <label htmlFor="unit_type_id" className={labelClass}>
                                نوع واحد
                            </label>
                            <select
                                id="unit_type_id"
                                name="unit_type_id"
                                required
                                defaultValue={unit?.unit_type_id ?? ''}
                                onChange={(event) =>
                                    setUnitTypeId(event.target.value ? Number(event.target.value) : null)
                                }
                                className={inputClass}
                            >
                                <option value="">انتخاب کنید</option>
                                {unit_types.map((option) => (
                                    <option key={option.id} value={option.id}>
                                        {option.name}
                                    </option>
                                ))}
                            </select>
                            {errors.unit_type_id && <p className="mt-1 text-sm text-red-600">{errors.unit_type_id}</p>}
                        </div>

                        <div>
                            <label htmlFor="region_id" className={labelClass}>
                                منطقه
                            </label>
                            <select
                                id="region_id"
                                name="region_id"
                                defaultValue={unit?.region_id ?? ''}
                                className={inputClass}
                            >
                                <option value="">انتخاب نشده</option>
                                {regions.map((option) => (
                                    <option key={option.id} value={option.id}>
                                        {option.name}
                                    </option>
                                ))}
                            </select>
                            {errors.region_id && <p className="mt-1 text-sm text-red-600">{errors.region_id}</p>}
                        </div>
                    </div>

                    {/* Province — admins only (units plan, decision
                        12). The stored region is the selected region
                        when one is picked, else this province. */}
                    {is_admin && (
                        <div>
                            <label htmlFor="province_id" className={labelClass}>
                                استان
                            </label>
                            <select
                                id="province_id"
                                name="province_id"
                                defaultValue={unit?.province_id ?? ''}
                                className={inputClass}
                            >
                                <option value="">انتخاب نشده</option>
                                {provinces.map((option) => (
                                    <option key={option.id} value={option.id}>
                                        {option.name}
                                    </option>
                                ))}
                            </select>
                            {errors.province_id && <p className="mt-1 text-sm text-red-600">{errors.province_id}</p>}
                        </div>
                    )}

                    {/* Parent unit — required for every type except the
                        ministry root type. A unit may not sit under
                        itself or one of its descendants; the server
                        rejects that with a field error. */}
                    <UnitTreePicker
                        name="parent_id"
                        label="واحد بالادستی"
                        value={unit?.parent_id ?? null}
                        options={parents}
                        emptyLabel="واحدی انتخاب نشده"
                        required={unitTypeId !== root_unit_type_id}
                        error={errors.parent_id}
                    />

                    <div>
                        <label htmlFor="description" className={labelClass}>
                            توضیحات
                        </label>
                        <textarea
                            id="description"
                            name="description"
                            rows={4}
                            maxLength={20000}
                            defaultValue={unit?.description ?? ''}
                            className={inputClass}
                        />
                        {errors.description && <p className="mt-1 text-sm text-red-600">{errors.description}</p>}
                    </div>

                    {can_manage_unit_tickets && (
                        <div className="flex items-center gap-2">
                            <input
                                id="can_receive_tickets"
                                type="checkbox"
                                name="can_receive_tickets"
                                defaultChecked={unit?.can_receive_tickets ?? false}
                                className="h-4 w-4 rounded border-zinc-300 accent-amber-600"
                            />
                            <label htmlFor="can_receive_tickets" className="text-sm text-zinc-700">
                                این واحد می‌تواند تیکت دریافت کند
                            </label>
                            {errors.can_receive_tickets && (
                                <p className="mt-1 text-sm text-red-600">{errors.can_receive_tickets}</p>
                            )}
                        </div>
                    )}

                    <div className="flex flex-wrap items-center gap-3 pt-2">
                        <button
                            type="submit"
                            disabled={processing}
                            className="rounded-xl bg-gradient-to-l from-[#F8B803] to-[#FF750F] px-4 py-2.5 text-sm font-bold text-white shadow-lg shadow-orange-500/30 transition hover:shadow-xl hover:shadow-orange-500/40 disabled:opacity-50"
                        >
                            {processing ? 'در حال ذخیره…' : isEdit ? 'ذخیره تغییرات' : 'ایجاد واحد'}
                        </button>
                        <Link
                            href="/units"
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
