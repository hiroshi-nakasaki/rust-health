// Edit-person page: the shared personnel form prefilled with the
// person's values. The national code is shown read-only — it never
// changes on edit (h-dashboard issue #936).
import { Head } from '@inertiajs/react';
import PersonForm, { type PersonFormData, type ReferenceOption } from '../../components/PersonForm';

interface Props {
    person: PersonFormData;
    tahsils: ReferenceOption[];
    estekhdams: ReferenceOption[];
    semats: ReferenceOption[];
    radifs: ReferenceOption[];
}

export default function Edit({ person, tahsils, estekhdams, semats, radifs }: Props) {
    return (
        <div dir="rtl" lang="fa" className="min-h-screen bg-zinc-50 font-sans text-zinc-800">
            <Head title={`ویرایش ${person.f_name} ${person.l_name}`} />

            <div className="mx-auto max-w-2xl px-4 py-8 sm:px-6">
                <h1 className="mb-6 text-2xl font-bold">ویرایش شخص</h1>

                <div className="rounded-2xl border border-zinc-200/70 bg-white p-4 shadow-sm sm:p-6">
                    <PersonForm
                        person={person}
                        tahsils={tahsils}
                        estekhdams={estekhdams}
                        semats={semats}
                        radifs={radifs}
                    />
                </div>
            </div>
        </div>
    );
}
