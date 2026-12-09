// Edit-unit page: the shared unit form prefilled with the unit's
// values. The ticket checkbox only appears for holders of
// `manage_unit_tickets` — everyone else keeps the stored value,
// which the server never overwrites from their submission.
import { Head } from '@inertiajs/react';
import UnitForm, { type ReferenceOption, type UnitFormData } from '../../components/UnitForm';
import type { UnitTreeOption } from '../../components/UnitTreePicker';

interface Props {
    unit: UnitFormData;
    unit_types: ReferenceOption[];
    regions: ReferenceOption[];
    provinces: ReferenceOption[];
    parents: UnitTreeOption[];
    can_manage_unit_tickets: boolean;
    is_admin: boolean;
    root_unit_type_id: number;
}

export default function Edit({
    unit,
    unit_types,
    regions,
    provinces,
    parents,
    can_manage_unit_tickets,
    is_admin,
    root_unit_type_id,
}: Props) {
    return (
        <div dir="rtl" lang="fa" className="min-h-screen bg-zinc-50 font-sans text-zinc-800">
            <Head title={`ویرایش ${unit.name}`} />

            <div className="mx-auto max-w-2xl px-4 py-8 sm:px-6">
                <h1 className="mb-6 text-2xl font-bold">ویرایش واحد</h1>

                <div className="rounded-2xl border border-zinc-200/70 bg-white p-4 shadow-sm sm:p-6">
                    <UnitForm
                        unit={unit}
                        unit_types={unit_types}
                        regions={regions}
                        provinces={provinces}
                        parents={parents}
                        can_manage_unit_tickets={can_manage_unit_tickets}
                        is_admin={is_admin}
                        root_unit_type_id={root_unit_type_id}
                    />
                </div>
            </div>
        </div>
    );
}
