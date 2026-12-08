// Create-person page: the shared personnel form with empty values.
import { Head } from '@inertiajs/react';
import PersonForm, { type ReferenceOption } from '../../components/PersonForm';
import type { UnitTreeOption } from '../../components/UnitTreePicker';

interface Props {
    tahsils: ReferenceOption[];
    estekhdams: ReferenceOption[];
    semats: ReferenceOption[];
    radifs: ReferenceOption[];
    units: UnitTreeOption[];
}

export default function Create({ tahsils, estekhdams, semats, radifs, units }: Props) {
    return (
        <div dir="rtl" lang="fa" className="min-h-screen bg-zinc-50 font-sans text-zinc-800">
            <Head title="ایجاد شخص جدید" />

            <div className="mx-auto max-w-2xl px-4 py-8 sm:px-6">
                <h1 className="mb-6 text-2xl font-bold">ایجاد شخص جدید</h1>

                <div className="rounded-2xl border border-zinc-200/70 bg-white p-4 shadow-sm sm:p-6">
                    <PersonForm
                        tahsils={tahsils}
                        estekhdams={estekhdams}
                        semats={semats}
                        radifs={radifs}
                        units={units}
                    />
                </div>
            </div>
        </div>
    );
}
