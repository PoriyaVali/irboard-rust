import { Form, Link } from '@inertiajs/react';
import { useState } from 'react';
import { money, number } from '../../Panel';
import type { AdminPlan, CustomPlanConfig, ServerGroup } from './AdminTypes';

interface Props {
    basePath: string;
    currency: string;
    plans: AdminPlan[];
    groups: ServerGroup[];
    customPlan: CustomPlanConfig;
}

export function PlansTab({ basePath, currency, plans, groups, customPlan }: Props) {
    const [editing, setEditing] = useState<AdminPlan | null>(null);

    return (
        <div className="grid gap-6">
            <section className="box">
                <h2>فهرست پلن‌ها ({number(plans.length)})</h2>
                {!plans.length && <p className="empty">هنوز پلنی تعریف نشده است.</p>}
                <div className="table-wrap">
                    <table className="admin-table">
                        <thead>
                            <tr>
                                <th>#</th>
                                <th>نام پلن</th>
                                <th>حجم / مدت</th>
                                <th>قیمت ماهانه / پایه</th>
                                <th>مشترکین</th>
                                <th>وضعیت</th>
                                <th>عملیات</th>
                            </tr>
                        </thead>
                        <tbody>
                            {plans.map((p) => (
                                <tr key={p.id}>
                                    <td>{number(p.id)}</td>
                                    <td>
                                        <strong>{p.name}</strong>
                                    </td>
                                    <td>
                                        {number(p.quota_gib ?? p.transfer_enable ?? 0)} GB / {number(p.months ?? 1)} ماه
                                    </td>
                                    <td>{money(p.month_price ?? p.price ?? 0, currency)}</td>
                                    <td>{number(p.subscriber_count ?? 0)}</td>
                                    <td>
                                        <span className={p.enabled || p.show ? 'badge' : 'badge muted'}>
                                            {p.enabled || p.show ? 'فعال' : 'غیرفعال'}
                                        </span>
                                    </td>
                                    <td>
                                        <div className="flex flex-wrap gap-1">
                                            <button
                                                type="button"
                                                className="quiet !px-2 !py-1 text-xs"
                                                onClick={() => setEditing(p)}
                                            >
                                                ویرایش
                                            </button>
                                            <Link
                                                as="button"
                                                method="post"
                                                className="quiet !px-2 !py-1 text-xs"
                                                href={`${basePath}/plans/${p.id}/toggle`}
                                            >
                                                {p.enabled || p.show ? 'مخفی' : 'فعال'}
                                            </Link>
                                            <Link
                                                as="button"
                                                method="post"
                                                className="danger-btn !px-2 !py-1 text-xs"
                                                href={`${basePath}/plans/${p.id}/drop`}
                                            >
                                                حذف
                                            </Link>
                                        </div>
                                    </td>
                                </tr>
                            ))}
                        </tbody>
                    </table>
                </div>
            </section>

            <div className="grid-2">
                <section className="box">
                    <div className="flex justify-between items-center mb-2">
                        <h2 className="!mb-0">{editing ? `ویرایش پلن #${number(editing.id)}` : 'ایجاد پلن جدید'}</h2>
                        {editing && (
                            <button type="button" className="quiet" onClick={() => setEditing(null)}>
                                لغو ویرایش
                            </button>
                        )}
                    </div>
                    <Form
                        key={editing?.id ?? 'new'}
                        action={`${basePath}/plans`}
                        method="post"
                        resetOnSuccess={!editing}
                    >
                        {({ processing }) => (
                            <>
                                {editing && <input type="hidden" name="id" value={editing.id} />}
                                <label>
                                    نام پلن
                                    <input name="name" required defaultValue={editing?.name ?? ''} maxLength={120} />
                                </label>
                                <label>
                                    حجم (GB) / مدت پیش‌فرض (ماه)
                                    <div className="flex gap-2">
                                        <input
                                            name="quota_gib"
                                            type="number"
                                            min={0}
                                            defaultValue={editing?.quota_gib ?? editing?.transfer_enable ?? 100}
                                        />
                                        <input
                                            name="months"
                                            type="number"
                                            min={1}
                                            defaultValue={editing?.months ?? 1}
                                        />
                                    </div>
                                </label>
                                <label>
                                    قیمت ماهانه / سه‌ماهه
                                    <div className="flex gap-2">
                                        <input
                                            name="month_price"
                                            type="number"
                                            min={0}
                                            defaultValue={editing?.month_price ?? editing?.price ?? ''}
                                            placeholder="ماهانه"
                                        />
                                        <input
                                            name="quarter_price"
                                            type="number"
                                            min={0}
                                            defaultValue={editing?.quarter_price ?? ''}
                                            placeholder="۳ ماهه"
                                        />
                                    </div>
                                </label>
                                <label>
                                    قیمت شش‌ماهه / سالانه
                                    <div className="flex gap-2">
                                        <input
                                            name="half_year_price"
                                            type="number"
                                            min={0}
                                            defaultValue={editing?.half_year_price ?? ''}
                                            placeholder="۶ ماهه"
                                        />
                                        <input
                                            name="year_price"
                                            type="number"
                                            min={0}
                                            defaultValue={editing?.year_price ?? ''}
                                            placeholder="سالانه"
                                        />
                                    </div>
                                </label>
                                <label>
                                    قیمت یک‌باره / ریست حجم
                                    <div className="flex gap-2">
                                        <input
                                            name="onetime_price"
                                            type="number"
                                            min={0}
                                            defaultValue={editing?.onetime_price ?? ''}
                                            placeholder="یک‌باره"
                                        />
                                        <input
                                            name="reset_price"
                                            type="number"
                                            min={0}
                                            defaultValue={editing?.reset_price ?? ''}
                                            placeholder="ریست حجم"
                                        />
                                    </div>
                                </label>
                                <label>
                                    سقف ظرفیت / سرعت (Mbps) / دستگاه
                                    <div className="flex gap-2">
                                        <input
                                            name="capacity_limit"
                                            type="number"
                                            min={0}
                                            defaultValue={editing?.capacity_limit ?? ''}
                                            placeholder="ظرفیت"
                                        />
                                        <input
                                            name="speed_limit"
                                            type="number"
                                            min={0}
                                            defaultValue={editing?.speed_limit ?? ''}
                                            placeholder="سرعت"
                                        />
                                        <input
                                            name="device_limit"
                                            type="number"
                                            min={0}
                                            defaultValue={editing?.device_limit ?? ''}
                                            placeholder="دستگاه"
                                        />
                                    </div>
                                </label>
                                <label>
                                    گروه سرور
                                    <select name="group_id" defaultValue={editing?.group_id ?? ''}>
                                        <option value="">همه / پیش‌فرض</option>
                                        {groups.map((g) => (
                                            <option key={g.id} value={g.id}>
                                                {g.name}
                                            </option>
                                        ))}
                                    </select>
                                </label>
                                <label>
                                    توضیحات پلن
                                    <textarea name="content" rows={2} defaultValue={editing?.content ?? ''} />
                                </label>
                                <button disabled={processing}>{editing ? 'به‌روزرسانی پلن' : 'ایجاد پلن'}</button>
                            </>
                        )}
                    </Form>
                </section>

                <section className="box">
                    <h2>تنظیمات پلن سفارشی (Custom Plan)</h2>
                    <Form action={`${basePath}/plans/custom`} method="post">
                        {({ processing }) => (
                            <>
                                <label>
                                    وضعیت فروش پلن سفارشی
                                    <select name="enable" defaultValue={customPlan.enabled ? '1' : '0'}>
                                        <option value="1">فعال</option>
                                        <option value="0">غیرفعال</option>
                                    </select>
                                </label>
                                <label>
                                    قیمت پایه دلاری (Base USD)
                                    <input
                                        name="base_usd"
                                        dir="ltr"
                                        defaultValue={String(customPlan.model?.base_usd ?? 2.5)}
                                    />
                                </label>
                                <label>
                                    حداقل / حداکثر حجم (GB)
                                    <div className="flex gap-2">
                                        <input name="min_gb" type="number" min={1} defaultValue={customPlan.min_gb} />
                                        <input name="max_gb" type="number" min={1} defaultValue={customPlan.max_gb} />
                                    </div>
                                </label>
                                <label>
                                    حداقل / حداکثر مدت (روز)
                                    <div className="flex gap-2">
                                        <input
                                            name="min_days"
                                            type="number"
                                            min={1}
                                            defaultValue={customPlan.min_days}
                                        />
                                        <input
                                            name="max_days"
                                            type="number"
                                            min={1}
                                            defaultValue={customPlan.max_days}
                                        />
                                    </div>
                                </label>
                                <label>
                                    گروه سرور اختصاصی
                                    <select name="group_id" defaultValue={customPlan.cohort?.group_id ?? 0}>
                                        <option value={0}>پیش‌فرض</option>
                                        {groups.map((g) => (
                                            <option key={g.id} value={g.id}>
                                                {g.name}
                                            </option>
                                        ))}
                                    </select>
                                </label>
                                <button disabled={processing}>ذخیره تنظیمات سفارشی</button>
                            </>
                        )}
                    </Form>
                </section>
            </div>
        </div>
    );
}
