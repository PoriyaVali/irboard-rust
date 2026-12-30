import { Form } from '@inertiajs/react';
import { Panel, money, number } from '../Panel';

interface ResellerUser {
    id: number;
    name: string;
    email: string;
    banned: boolean;
    plan_id: number | null;
    expires: number | null;
}

interface PlanOption {
    id: number;
    name: string;
    price: number;
    quota_gib: number;
    months: number;
}

interface ResellerLog {
    id: number;
    action: string;
    user_id: number;
    paid_price: number;
    original_price: number;
    discount_percent: number;
    note: string;
}

interface Props {
    summary: {
        total_users: number;
        active_users: number;
        banned_users: number;
        balance: number;
        commission_balance: number;
        discount: number;
    };
    users: ResellerUser[];
    plans: PlanOption[];
    logs: ResellerLog[];
}

export default function Reseller({ summary, users, plans, logs }: Props) {
    return (
        <Panel title="پنل نمایندگی">
            <div className="intro">
                <div>
                    <h1>پنل نمایندگی و فروشندگان</h1>
                    <p>ساخت زیرمجموعه، تخصیص اشتراک با تخفیف نماینده و پیگیری عملیات</p>
                </div>
                <span className="badge">درصد تخفیف نماینده: {number(summary.discount)}٪</span>
            </div>

            <div className="stats">
                <div className="stat">
                    <p>موجودی کیف پول</p>
                    <strong>{money(summary.balance)}</strong>
                </div>
                <div className="stat">
                    <p>کل کاربران زیرمجموعه</p>
                    <strong>{number(summary.total_users)}</strong>
                </div>
                <div className="stat">
                    <p>کاربران فعال</p>
                    <strong>{number(summary.active_users)}</strong>
                </div>
                <div className="stat">
                    <p>کاربران مسدود</p>
                    <strong>{number(summary.banned_users)}</strong>
                </div>
            </div>

            <div className="grid-2 mb-6">
                <section className="box">
                    <h2>ساخت کاربر جدید</h2>
                    <Form action="/reseller/users" method="post" resetOnSuccess>
                        {({ processing, recentlySuccessful }) => (
                            <>
                                <label>
                                    نام کاربر
                                    <input name="name" required maxLength={80} />
                                </label>
                                <label>
                                    ایمیل
                                    <input name="email" type="email" dir="ltr" required maxLength={254} />
                                </label>
                                <label>
                                    رمز عبور (حداقل ۸ کاراکتر)
                                    <input name="password" type="password" required minLength={8} />
                                </label>
                                <button disabled={processing}>ایجاد حساب کاربری</button>
                                {recentlySuccessful && <p role="status">کاربر زیرمجموعه ایجاد شد.</p>}
                            </>
                        )}
                    </Form>
                </section>

                <section className="box">
                    <h2>تخصیص اشتراک به زیرمجموعه</h2>
                    <Form action="/reseller/assign" method="post" resetOnSuccess>
                        {({ processing, recentlySuccessful }) => (
                            <>
                                <label>
                                    کاربر
                                    <select name="user_id" required>
                                        {users.map((u) => (
                                            <option key={u.id} value={u.id}>
                                                #{number(u.id)} — {u.name} ({u.email})
                                            </option>
                                        ))}
                                    </select>
                                </label>
                                <label>
                                    پلن اشتراک
                                    <select name="plan_id" required>
                                        {plans.map((p) => (
                                            <option key={p.id} value={p.id}>
                                                {p.name} — {money(p.price)} ({number(p.quota_gib)} GiB)
                                            </option>
                                        ))}
                                    </select>
                                </label>
                                <button disabled={processing || !users.length || !plans.length}>
                                    تخصیص و کسر از اعتبار
                                </button>
                                {recentlySuccessful && <p role="status">اشتراک با موفقیت فعال شد.</p>}
                            </>
                        )}
                    </Form>
                </section>
            </div>

            <div className="columns">
                <section className="box">
                    <h2>فهرست زیرمجموعه‌ها</h2>
                    {!users.length && <p className="empty">هنوز کاربری زیرمجموعه شما نیست.</p>}
                    {users.map((u) => (
                        <div className="row" key={u.id}>
                            <div>
                                <strong>
                                    #{number(u.id)} · {u.name}
                                </strong>
                                <p dir="ltr">{u.email}</p>
                            </div>
                            <span className={u.banned ? 'badge muted' : 'badge'}>
                                {u.banned ? 'مسدود' : u.plan_id ? `پلن #${number(u.plan_id)}` : 'بدون اشتراک'}
                            </span>
                        </div>
                    ))}
                </section>

                <section className="box">
                    <h2>گزارش عملیات نمایندگی</h2>
                    {!logs.length && <p className="empty">عملیاتی ثبت نشده است.</p>}
                    {logs.map((l) => (
                        <div className="row" key={l.id}>
                            <div>
                                <strong>
                                    {l.action} — کاربر #{number(l.user_id)}
                                </strong>
                                <p>
                                    {l.note}
                                    {l.discount_percent > 0 ? ` · تخفیف ${number(l.discount_percent)}٪` : ''}
                                </p>
                            </div>
                            {l.paid_price > 0 && (
                                <span className="badge" title={`قیمت اصلی: ${money(l.original_price)}`}>
                                    {money(l.paid_price)}
                                </span>
                            )}
                        </div>
                    ))}
                </section>
            </div>
        </Panel>
    );
}
