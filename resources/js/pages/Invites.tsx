import { useState } from 'react';
import { Form, Link } from '@inertiajs/react';
import { Panel, money, number } from '../Panel';

interface InviteCode {
    id: number;
    code: string;
    pv: number;
    status: boolean;
}

interface CommissionLog {
    id: number;
    order_amount: number;
    get_amount: number;
    level: number;
    trade_no: string;
}

interface LoyaltyLog {
    id: number;
    points: number;
    balance_after: number;
    reason: string;
    reference: string;
}

interface Addon {
    group_id: number;
    name: string;
    price_per_gb: number;
    note: string;
    enabled: boolean;
}

interface Props {
    commission_balance: number;
    codes: InviteCode[];
    commissions: CommissionLog[];
    loyalty: {
        enabled: boolean;
        points: number;
        streak: number;
        gb_points: number;
        day_points: number;
        packs?: { gb?: number[]; day?: number[]; coupon?: number[] };
    };
    loyalty_logs: LoyaltyLog[];
    addons: Addon[];
    custom_plan: {
        enabled: boolean;
        exchange_rate: number;
        min_gb: number;
        max_gb: number;
        min_days: number;
        max_days: number;
        model?: { base_usd?: number };
    };
}

export default function Invites({
    commission_balance,
    codes,
    commissions,
    loyalty,
    loyalty_logs,
    addons,
    custom_plan,
}: Props) {
    const [gb, setGb] = useState(Math.max(50, custom_plan.min_gb || 10));
    const [days, setDays] = useState(Math.max(30, custom_plan.min_days || 30));
    const baseUsd = custom_plan.model?.base_usd ?? 0.03;
    const estIrr =
        Math.floor(
            (baseUsd *
                Math.pow((gb + 150) / 185, 1.13) *
                Math.pow(days / 30, 0.2) *
                (custom_plan.exchange_rate || 600000)) /
                1000,
        ) * 1000;

    return (
        <Panel title="دعوت، وفاداری و افزونه‌ها">
            <div className="intro">
                <div>
                    <h1>دعوت دوستان، باشگاه وفاداری و کارت هدیه</h1>
                    <p>مدیریت کدهای معرف، پورسانت سه‌سطحی، امتیاز وفاداری و سرورهای افزونه‌ای</p>
                </div>
                <span className="badge">پورسانت قابل انتقال: {money(commission_balance)}</span>
            </div>

            <div className="stats">
                <div className="stat">
                    <p>موجودی پورسانت</p>
                    <strong>{money(commission_balance)}</strong>
                </div>
                <div className="stat">
                    <p>امتیاز وفاداری</p>
                    <strong>{number(loyalty.points)} امتیاز</strong>
                </div>
                <div className="stat">
                    <p>زنجیره خرید متوالی</p>
                    <strong>{number(loyalty.streak)} خرید</strong>
                </div>
                <div className="stat">
                    <p>کدهای دعوت فعال</p>
                    <strong>{number(codes.length)}</strong>
                </div>
            </div>

            <div className="columns">
                <section className="box">
                    <div className="flex justify-between items-center gap-2 mb-4">
                        <h2 className="!mb-0">کدهای دعوت من</h2>
                        <Link as="button" method="post" href="/invites/generate">
                            ساخت کد جدید
                        </Link>
                    </div>
                    {!codes.length && <p className="empty">هنوز کد دعوتی نساخته‌اید.</p>}
                    {codes.map((c) => (
                        <div className="row" key={c.id}>
                            <div>
                                <strong dir="ltr">{c.code}</strong>
                                <p>بازدید: {number(c.pv)}</p>
                            </div>
                            <span className="badge">{c.status ? 'فعال' : 'غیرفعال'}</span>
                        </div>
                    ))}

                    <h2 className="mt-6">انتقال پورسانت به کیف پول</h2>
                    <Form action="/invites/transfer" method="post" resetOnSuccess>
                        {({ processing }) => (
                            <>
                                <label>
                                    مبلغ
                                    <input
                                        name="amount"
                                        type="number"
                                        min={1}
                                        max={Math.max(1, commission_balance)}
                                        defaultValue={commission_balance > 0 ? commission_balance : ''}
                                        required
                                    />
                                </label>
                                <button disabled={processing || commission_balance <= 0}>انتقال به کیف پول</button>
                            </>
                        )}
                    </Form>

                    <h2 className="mt-6">تاریخچه پورسانت‌ها</h2>
                    {!commissions.length && <p className="empty">هنوز پورسانتی ثبت نشده است.</p>}
                    {commissions.map((log) => (
                        <div className="row" key={log.id}>
                            <div>
                                <strong>سطح {number(log.level)}</strong>
                                <p dir="ltr">{log.trade_no}</p>
                            </div>
                            <span className="badge">+{money(log.get_amount)}</span>
                        </div>
                    ))}
                </section>

                <div className="grid gap-6">
                    <section className="box">
                        <h2>ثبت کارت هدیه یا کد اشتراک هدیه</h2>
                        <Form action="/invites/redeem" method="post" resetOnSuccess>
                            {({ processing, recentlySuccessful }) => (
                                <>
                                    <label>
                                        کد هدیه
                                        <input name="code" dir="ltr" required maxLength={80} placeholder="GC-XXXX" />
                                    </label>
                                    <button disabled={processing}>اعمال کد هدیه</button>
                                    {recentlySuccessful && <p role="status">کد هدیه با موفقیت اعمال شد.</p>}
                                </>
                            )}
                        </Form>
                    </section>

                    <section className="box">
                        <h2>باشگاه وفاداری</h2>
                        {!loyalty.enabled ? (
                            <p className="empty">باشگاه وفاداری در حال حاضر غیرفعال است.</p>
                        ) : (
                            <>
                                <p>
                                    هر گیگابایت حجم: {number(loyalty.gb_points)} امتیاز · هر روز اشتراک:{' '}
                                    {number(loyalty.day_points)} امتیاز
                                </p>
                                <Form action="/invites/loyalty/redeem" method="post" resetOnSuccess>
                                    {({ processing }) => (
                                        <>
                                            <label>
                                                نوع جایزه
                                                <select name="kind" defaultValue="gb">
                                                    <option value="gb">افزایش حجم (گیگابایت)</option>
                                                    <option value="day">افزایش مدت (روز)</option>
                                                    <option value="coupon">کد تخفیف خرید</option>
                                                </select>
                                            </label>
                                            <label>
                                                مقدار بسته (مثلاً 1، 5، 10 برای حجم یا 250 برای کد تخفیف)
                                                <input name="pack" type="number" min={1} defaultValue={1} required />
                                            </label>
                                            <button disabled={processing}>تبدیل امتیاز</button>
                                        </>
                                    )}
                                </Form>
                            </>
                        )}
                        {loyalty_logs.length > 0 && (
                            <div className="mt-4">
                                {loyalty_logs.slice(0, 8).map((l) => (
                                    <div className="row" key={l.id}>
                                        <div>
                                            <strong>{l.reason || l.reference || 'امتیاز وفاداری'}</strong>
                                            <p>موجودی پس از تراکنش: {number(l.balance_after)}</p>
                                        </div>
                                        <span className={l.points >= 0 ? 'badge' : 'badge muted'}>
                                            {l.points >= 0 ? `+${number(l.points)}` : number(l.points)}
                                        </span>
                                    </div>
                                ))}
                            </div>
                        )}
                    </section>

                    <section className="box">
                        <h2>گروه‌های افزونه‌ای (مصرفی / Pay-As-You-Go)</h2>
                        {!addons.length && <p className="empty">گروه افزونه‌ای فعالی تعریف نشده است.</p>}
                        {addons.map((a) => (
                            <div className="row" key={a.group_id}>
                                <div>
                                    <strong>{a.name}</strong>
                                    <p>
                                        تعرفه: {money(a.price_per_gb)} به ازای هر گیگابایت
                                        {a.note ? ` · ${a.note}` : ''}
                                    </p>
                                </div>
                                <Link
                                    as="button"
                                    method="post"
                                    className={a.enabled ? 'quiet' : ''}
                                    href={`/invites/addons/${a.group_id}/${a.enabled ? 'disable' : 'enable'}`}
                                >
                                    {a.enabled ? 'غیرفعال‌سازی' : 'فعال‌سازی'}
                                </Link>
                            </div>
                        ))}
                    </section>

                    {custom_plan.enabled && (
                        <section className="box">
                            <h2>سفارش اشتراک سفارشی</h2>
                            <p>
                                بازه حجم: {number(custom_plan.min_gb)} تا {number(custom_plan.max_gb)} گیگابایت · بازه
                                مدت: {number(custom_plan.min_days)} تا {number(custom_plan.max_days)} روز
                            </p>
                            <Form action="/invites/custom-order" method="post" className="grid gap-3 mt-3">
                                {({ processing, errors }) => (
                                    <>
                                        <label>
                                            حجم (گیگابایت): {number(gb)}
                                            <input
                                                name="volume_gb"
                                                type="range"
                                                min={custom_plan.min_gb || 10}
                                                max={custom_plan.max_gb || 1000}
                                                value={gb}
                                                onChange={(e) => setGb(Number(e.target.value))}
                                            />
                                        </label>
                                        <label>
                                            مدت (روز): {number(days)}
                                            <input
                                                name="days"
                                                type="range"
                                                min={custom_plan.min_days || 7}
                                                max={custom_plan.max_days || 365}
                                                value={days}
                                                onChange={(e) => setDays(Number(e.target.value))}
                                            />
                                        </label>
                                        <p>
                                            برآورد تقریبی: <strong>{money(estIrr)}</strong>
                                        </p>
                                        {Object.values(errors).map((msg, i) => (
                                            <small key={i} role="alert">
                                                {msg}
                                            </small>
                                        ))}
                                        <button disabled={processing}>ثبت سفارش سفارشی</button>
                                    </>
                                )}
                            </Form>
                        </section>
                    )}
                </div>
            </div>
        </Panel>
    );
}
