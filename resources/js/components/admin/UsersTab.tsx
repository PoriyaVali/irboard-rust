import { Form, Link } from '@inertiajs/react';
import { useMemo, useState } from 'react';
import { formatBytes, money, number } from '../../Panel';
import type { AdminPlan, AdminUser, StaffRow } from './AdminTypes';

interface Props {
    basePath: string;
    currency: string;
    users: AdminUser[];
    staffTree: StaffRow[];
    plans: AdminPlan[];
}

export function UsersTab({ basePath, currency, users, staffTree, plans }: Props) {
    const [search, setSearch] = useState('');
    const [roleFilter, setRoleFilter] = useState<'all' | 'staff' | 'admin' | 'banned'>('all');
    const [selectedId, setSelectedId] = useState<number | null>(null);

    const filtered = useMemo(() => {
        const q = search.trim().toLowerCase();
        return users.filter((u) => {
            if (roleFilter === 'staff' && !u.is_staff) return false;
            if (roleFilter === 'admin' && !u.is_admin) return false;
            if (roleFilter === 'banned' && !u.banned) return false;
            if (!q) return true;
            return u.email.toLowerCase().includes(q) || u.name.toLowerCase().includes(q) || String(u.id).includes(q);
        });
    }, [users, search, roleFilter]);

    const selected = useMemo(() => users.find((u) => u.id === selectedId) ?? null, [users, selectedId]);

    return (
        <div className="grid gap-6">
            <section className="box">
                <div className="flex justify-between items-center flex-wrap gap-2 mb-4">
                    <h2 className="!mb-0">مدیریت کاربران ({number(filtered.length)})</h2>
                    <a href={`${basePath}/users/export.csv`} className="badge">
                        خروجی CSV کاربران
                    </a>
                </div>
                <div className="filter-bar">
                    <label>
                        جستجو (ایمیل، نام یا شناسه)
                        <input
                            value={search}
                            onChange={(e) => setSearch(e.target.value)}
                            placeholder="مثلاً user@example.com"
                        />
                    </label>
                    <label>
                        فیلتر نقش / وضعیت
                        <select value={roleFilter} onChange={(e) => setRoleFilter(e.target.value as typeof roleFilter)}>
                            <option value="all">همه کاربران</option>
                            <option value="admin">مدیران</option>
                            <option value="staff">نمایندگان</option>
                            <option value="banned">مسدودشده‌ها</option>
                        </select>
                    </label>
                </div>

                <div className="table-wrap">
                    <table className="admin-table">
                        <thead>
                            <tr>
                                <th>#</th>
                                <th>کاربر</th>
                                <th>موجودی</th>
                                <th>حجم مصرفی</th>
                                <th>امتیاز</th>
                                <th>وضعیت</th>
                                <th>عملیات</th>
                            </tr>
                        </thead>
                        <tbody>
                            {filtered.map((u) => (
                                <tr key={u.id}>
                                    <td>{number(u.id)}</td>
                                    <td>
                                        <strong>{u.name}</strong>
                                        <div dir="ltr" className="text-xs text-[#5b716b]">
                                            {u.email}
                                        </div>
                                    </td>
                                    <td>{money(u.balance, currency)}</td>
                                    <td>
                                        {formatBytes(u.used_bytes ?? 0)} / {formatBytes(u.quota_bytes ?? 0)}
                                    </td>
                                    <td>{number(u.loyalty_points)}</td>
                                    <td>
                                        <div className="flex flex-wrap gap-1">
                                            {u.is_admin && <span className="badge badge-info">مدیر</span>}
                                            {u.is_staff && <span className="badge">نماینده</span>}
                                            {u.banned && <span className="badge badge-error">مسدود</span>}
                                            {!u.banned && !u.is_admin && !u.is_staff && (
                                                <span className="badge muted">عادی</span>
                                            )}
                                        </div>
                                    </td>
                                    <td>
                                        <div className="flex flex-wrap gap-1">
                                            <button
                                                type="button"
                                                className="quiet !px-2 !py-1 text-xs"
                                                onClick={() => setSelectedId(u.id === selectedId ? null : u.id)}
                                            >
                                                ویرایش
                                            </button>
                                            <Link
                                                as="button"
                                                method="post"
                                                className="quiet !px-2 !py-1 text-xs"
                                                href={`${basePath}/users/${u.id}/ban`}
                                            >
                                                {u.banned ? 'رفع مسدودیت' : 'مسدود'}
                                            </Link>
                                            <Link
                                                as="button"
                                                method="post"
                                                className="quiet !px-2 !py-1 text-xs"
                                                href={`${basePath}/users/${u.id}/staff`}
                                            >
                                                {u.is_staff ? 'لغو نمایندگی' : 'نماینده'}
                                            </Link>
                                        </div>
                                    </td>
                                </tr>
                            ))}
                        </tbody>
                    </table>
                </div>
                {!filtered.length && <p className="empty mt-4">کاربری با این فیلتر یافت نشد.</p>}
            </section>

            {selected && (
                <section className="box">
                    <div className="flex justify-between items-center flex-wrap gap-2 mb-4">
                        <h2 className="!mb-0">
                            ویرایش کاربر #{number(selected.id)} ({selected.email})
                        </h2>
                        <div className="flex flex-wrap gap-2">
                            <Link
                                as="button"
                                method="post"
                                className="quiet"
                                href={`${basePath}/users/${selected.id}/reset-secret`}
                            >
                                بازنشانی لینک اشتراک / UUID
                            </Link>
                            <Link
                                as="button"
                                method="post"
                                className="quiet"
                                href={`${basePath}/users/${selected.id}/admin`}
                            >
                                {selected.is_admin ? 'لغو مدیریت' : 'ارتقا به مدیر'}
                            </Link>
                            <Link
                                as="button"
                                method="post"
                                className="danger-btn"
                                href={`${basePath}/users/${selected.id}/drop`}
                            >
                                حذف کاربر
                            </Link>
                        </div>
                    </div>
                    <div className="grid-2">
                        <Form action={`${basePath}/users/${selected.id}/update`} method="post">
                            {({ processing }) => (
                                <>
                                    <label>
                                        تغییر موجودی (مثبت = شارژ، منفی = کسر)
                                        <input name="balance_delta" type="number" defaultValue={0} />
                                    </label>
                                    <label>
                                        درصد تخفیف (۰ تا ۱۰۰)
                                        <input
                                            name="discount"
                                            type="number"
                                            min={0}
                                            max={100}
                                            defaultValue={selected.discount ?? 0}
                                        />
                                    </label>
                                    <label>
                                        سقف دستگاه / سقف سرعت (Mbps)
                                        <div className="flex gap-2">
                                            <input
                                                name="device_limit"
                                                type="number"
                                                min={0}
                                                defaultValue={selected.device_limit ?? 0}
                                                placeholder="دستگاه"
                                            />
                                            <input
                                                name="speed_limit"
                                                type="number"
                                                min={0}
                                                defaultValue={selected.speed_limit ?? 0}
                                                placeholder="سرعت"
                                            />
                                        </div>
                                    </label>
                                    <label>
                                        حجم جدید (GB، اختیاری) / مدت از امروز (روز، اختیاری)
                                        <div className="flex gap-2">
                                            <input name="quota_gb" type="number" min={0} placeholder="حجم GB" />
                                            <input name="expired_days" type="number" min={0} placeholder="روز" />
                                        </div>
                                    </label>
                                    <label>
                                        یادداشت مدیر
                                        <input name="remarks" defaultValue={selected.remarks ?? ''} maxLength={500} />
                                    </label>
                                    <label>
                                        تغییر رمز عبور (اختیاری، حداقل ۸ کاراکتر)
                                        <input name="new_password" type="password" minLength={8} />
                                    </label>
                                    <button disabled={processing}>ذخیره تغییرات کاربر</button>
                                </>
                            )}
                        </Form>

                        <div className="grid gap-6">
                            <Form action={`${basePath}/users/${selected.id}/loyalty`} method="post" resetOnSuccess>
                                {({ processing }) => (
                                    <>
                                        <h3>تنظیم امتیاز وفاداری (فعلی: {number(selected.loyalty_points)})</h3>
                                        <label>
                                            تغییر امتیاز (مثبت یا منفی)
                                            <input name="delta" type="number" required defaultValue={10} />
                                        </label>
                                        <label>
                                            توضیح
                                            <input name="reason" maxLength={200} defaultValue="پاداش مدیر" />
                                        </label>
                                        <button disabled={processing}>اعمال امتیاز</button>
                                    </>
                                )}
                            </Form>

                            <Form action={`${basePath}/users/${selected.id}/mail`} method="post" resetOnSuccess>
                                {({ processing }) => (
                                    <>
                                        <h3>ارسال ایمیل (در صف Redis)</h3>
                                        <label>
                                            موضوع
                                            <input name="subject" required maxLength={200} />
                                        </label>
                                        <label>
                                            متن پیام
                                            <textarea name="body" required rows={3} maxLength={8000} />
                                        </label>
                                        <button disabled={processing}>ارسال ایمیل</button>
                                    </>
                                )}
                            </Form>
                        </div>
                    </div>
                </section>
            )}

            <div className="grid-2">
                <section className="box">
                    <h2>ساخت دسته‌ای / تکی کاربر</h2>
                    <Form action={`${basePath}/users/generate`} method="post" resetOnSuccess>
                        {({ processing }) => (
                            <>
                                <label>
                                    پیشوند ایمیل / دامنه
                                    <div className="flex gap-2">
                                        <input name="email_prefix" defaultValue="user" dir="ltr" />
                                        <input name="email_suffix" defaultValue="irboard.local" dir="ltr" />
                                    </div>
                                </label>
                                <label>
                                    تعداد (۱ تا ۵۰) / رمز عبور (اختیاری)
                                    <div className="flex gap-2">
                                        <input name="generate_count" type="number" min={1} max={50} defaultValue={1} />
                                        <input name="password" type="text" dir="ltr" placeholder="خودکار" />
                                    </div>
                                </label>
                                <label>
                                    پلن اولیه (اختیاری) / مدت (روز)
                                    <div className="flex gap-2">
                                        <select name="plan_id" defaultValue="">
                                            <option value="">بدون اشتراک</option>
                                            {plans.map((p) => (
                                                <option key={p.id} value={p.id}>
                                                    {p.name}
                                                </option>
                                            ))}
                                        </select>
                                        <input name="days" type="number" min={1} defaultValue={30} />
                                    </div>
                                </label>
                                <button disabled={processing}>ایجاد کاربران</button>
                            </>
                        )}
                    </Form>
                </section>

                <section className="box">
                    <h2>ساختار نمایندگان و مدیران ({number(staffTree.length)})</h2>
                    {!staffTree.length && <p className="empty">نماینده‌ای ثبت نشده است.</p>}
                    {staffTree.map((s) => (
                        <div className="row" key={s.id}>
                            <div>
                                <strong>
                                    #{number(s.id)} · {s.name}
                                </strong>
                                <p dir="ltr">{s.email}</p>
                                <p>
                                    زیرمجموعه: {number(s.sub_users)} · تخفیف: {number(s.discount)}٪
                                </p>
                            </div>
                            <div className="flex flex-col items-end gap-1">
                                <span className="badge">{money(s.balance, currency)}</span>
                                <span className={s.is_admin ? 'badge badge-info' : 'badge muted'}>
                                    {s.is_admin ? 'مدیر کل' : 'نماینده'}
                                </span>
                            </div>
                        </div>
                    ))}
                </section>
            </div>
        </div>
    );
}
