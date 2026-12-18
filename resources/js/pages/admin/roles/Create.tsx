// Create-role page (user/role management task 11 of 12):
// name, Persian label and the initial permission set. Step-up
// is asked only when the set is non-empty.
import { Head } from '@inertiajs/react';
import { AdminNav, RoleForm, type NamedOption } from '../../../components/AdminNamedForms';

interface Props {
    permissions: NamedOption[];
    is_admin: boolean;
}

export default function Create({ permissions }: Props) {
    return (
        <div dir="rtl" lang="fa" className="min-h-screen bg-zinc-50 font-sans text-zinc-800">
            <Head title="ایجاد نقش" />

            <div className="mx-auto max-w-3xl px-4 py-8 sm:px-6">
                <AdminNav current="/admin/roles" />
                <h1 className="mb-6 text-2xl font-bold">ایجاد نقش جدید</h1>

                <RoleForm
                    initial={{ name: '', label: '', permission_ids: [], current_password: '' }}
                    permissions={permissions}
                    submitLabel="ایجاد نقش"
                    backHref="/admin/roles"
                    onSubmit={(form) => form.post('/admin/roles')}
                />
            </div>
        </div>
    );
}
