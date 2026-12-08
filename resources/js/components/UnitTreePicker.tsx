// Shared unit tree picker (units plan, decision 10): a select whose
// options are indented by depth in the hierarchy, so the org tree
// reads as a tree without a modal. The first version is a plain
// select; the same component is later upgraded to a tree modal, and
// it is reused for the unit filter on the personnel list (where the
// empty option means "all units") and for `parent_id` on the unit
// form (step 6).
//
// `options` come from `Unit::tree_options()` — depth-first order,
// each row carrying its depth and full path from the root.
export interface UnitTreeOption {
    id: number;
    name: string;
    depth: number;
    path: string;
}

interface Props {
    name: string;
    label: string;
    value: number | null;
    options: UnitTreeOption[];
    emptyLabel: string;
    required?: boolean;
    error?: string;
}

const selectClass =
    'w-full rounded-xl border border-zinc-300 bg-white px-3 py-2 text-sm transition focus:border-amber-500 focus:ring-2 focus:ring-amber-500/30 focus:outline-none';

export default function UnitTreePicker({ name, label, value, options, emptyLabel, required, error }: Props) {
    return (
        <div>
            <label htmlFor={name} className="mb-1 block text-xs font-medium text-zinc-500">
                {label}
            </label>
            <select id={name} name={name} required={required} defaultValue={value ?? ''} className={selectClass}>
                <option value="">{emptyLabel}</option>
                {options.map((option) => (
                    <option key={option.id} value={option.id} title={option.path}>
                        {'— '.repeat(option.depth)}
                        {option.name}
                    </option>
                ))}
            </select>
            {error && <p className="mt-1 text-sm text-red-600">{error}</p>}
        </div>
    );
}
