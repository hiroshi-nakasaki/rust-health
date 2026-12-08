// Edit-person page: the shared personnel form prefilled with the
// person's values. The national code is shown read-only — it never
// changes on edit (h-dashboard issue #936) — and so is the account
// status: accounts are created in the admin phase, never from here.
import { Head } from '@inertiajs/react';
import PersonForm, { type PersonFormData, type ReferenceOption } from '../../components/PersonForm';
import type { UnitTreeOption } from '../../components/UnitTreePicker';

interface Props {
    person: PersonFormData;
    // True only for an active login account; a soft-deleted account
    // counts as no account.
    has_account: boolean;
    tahsils: ReferenceOption[];
    estekhdams: ReferenceOption[];
    semats: ReferenceOption[];
    radifs: ReferenceOption[];
    units: UnitTreeOption[];
}

export default function Edit({ person, has_account, tahsils, estekhdams, semats, radifs, units }: Props) {
    return (
        <div dir="rtl" lang="fa" className="min-h-screen bg-zinc-50 font-sans text-zinc-800">
            <Head title={`ویرایش ${person.f_name} ${person.l_name}`} />

            <div className="mx-auto max-w-2xl px-4 py-8 sm:px-6">
                <h1 className="mb-6 text-2xl font-bold">ویرایش شخص</h1>

                <div className="mb-4 flex items-center justify-between rounded-2xl border border-zinc-200/70 bg-white px-4 py-3 shadow-sm">
                    <span className="text-sm text-zinc-500">حساب کاربری</span>
                    {has_account ? (
                        <span className="rounded-full bg-green-50 px-2.5 py-1 text-xs font-medium text-green-700">
                            دارد
                        </span>
                    ) : (
                        <span className="rounded-full bg-zinc-100 px-2.5 py-1 text-xs font-medium text-zinc-500">
                            ندارد
                        </span>
                    )}
                </div>

                <div className="rounded-2xl border border-zinc-200/70 bg-white p-4 shadow-sm sm:p-6">
                    <PersonForm
                        person={person}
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
