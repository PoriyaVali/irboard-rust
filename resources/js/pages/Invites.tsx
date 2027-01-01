import { useState } from 'react';
import { Form, Link } from '@inertiajs/react';
import { Panel, money, number } from '../Panel';
import { packagePrice, type PackageModel } from '../packages';

interface InviteCode {
    id: number;
    code: string;
    pv: number;
    /** 0 while the code can be used. */
    status: number;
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
    balance: number;
    type: string;
    detail: string;
}

interface Reward {
    type: 'gb' | 'day' | 'coupon';
    size: number;
    cost: number;
    value?: number;
}

interface Addon {
    group_id: number;
    name: string;
    price_per_gb: number;
    note: string | null;
    /** The customer pays for this group by the gigabyte. */
    active: boolean;
    /** The customer may use it without paying for it. */
    granted: boolean;
    can_enable: boolean;
    /** Why it cannot be switched on now. */
    reason: string | null;
}

interface Props {
    commission_balance: number;
    codes: InviteCode[];
    commissions: CommissionLog[];
    loyalty: {
        enabled: boolean;
        points: number;
        toman_per_point: number;
        rewards: Reward[];
        daily_limit: number;
        redeemed_today: number;
        coupon_days: number;
        streak: { count: number; remaining: number; next_bonus: number; gap_days: number } | null;
    };
    loyalty_logs: LoyaltyLog[];
    addons: Addon[];
    custom_plan: { enabled: false } | PackageOffer;
}

/** What tailored packages cost now, and how large and long they can be. */
interface PackageOffer {
    enabled: true;
    exchange_rate: number;
    pricing_revision: string;
    model: PackageModel;
    bounds: Record<'volume_gb' | 'duration_days', { min: number; max: number }>;
}

function PackageOrder({ offer }: { offer: PackageOffer }) {
    const { volume_gb: volume, duration_days: duration } = offer.bounds;
    const [gb, setGb] = useState(50);
    const [days, setDays] = useState(30);

    return (
        <section className="box">
            <h2>تعرفه دست‌دوز</h2>
            <p>
                حجم از {number(volume.min)} تا {number(volume.max)} گیگابایت · مدت از {number(duration.min)} تا{' '}
                {number(duration.max)} روز
            </p>
            <Form action="/invites/custom-order" method="post" className="grid gap-3 mt-3">
                {({ processing, errors }) => (
                    <>
                        <input type="hidden" name="pricing_revision" value={offer.pricing_revision} />
                        <label>
                            حجم (گیگابایت): {number(gb)}
                            <input
                                name="volume_gb"
                                type="range"
                                min={volume.min}
                                max={volume.max}
                                value={gb}
                                onChange={(e) => setGb(Number(e.target.value))}
                            />
                        </label>
                        <label>
                            مدت (روز): {number(days)}
                            <input
                                name="duration_days"
                                type="range"
                                min={duration.min}
                                max={duration.max}
                                value={days}
                                onChange={(e) => setDays(Number(e.target.value))}
                            />
                        </label>
                        <p>
                            قیمت: <strong>{money(packagePrice(offer.model, offer.exchange_rate, gb, days))}</strong>
                            <br />
                            <small>تخفیف شما و موجودی کیف پول هنگام ثبت سفارش حساب می‌شود.</small>
                        </p>
                        {Object.values(errors).map((msg, i) => (
                            <small key={i} role="alert">
                                {msg}
                            </small>
                        ))}
                        <button disabled={processing}>ثبت سفارش</button>
                    </>
                )}
            </Form>
        </section>
    );
}

const rewardName = (r: Reward) =>
    r.type === 'gb'
        ? `${number(r.size)} گیگابایت حجم`
        : r.type === 'day'
          ? `${number(r.size)} روز اشتراک`
          : `کد تخفیف ${money(r.value ?? 0)}`;

const why = (row: LoyaltyLog) => {
    const size = () => number(parseInt(row.detail, 10) || 0);
    switch (row.type) {
        case 'order':
            return row.points > 0 ? 'خرید' : 'برگشت مبلغ سفارش به کیف پول';
        case 'history':
            return row.points > 0 ? 'خرید قبلی' : 'برگشت مبلغ سفارش قبلی به کیف پول';
        case 'gb':
            return `${size()} گیگابایت حجم`;
        case 'day':
            return `${size()} روز اشتراک`;
        case 'coupon':
            return `کد تخفیف ${row.detail}`;
        case 'streak':
            return 'جایزهٔ خرید پشت‌سرهم';
        case 'pay':
            return `پرداخت سفارش ${row.detail}`;
        case 'unpay':
            return 'برگرداندن امتیاز از سفارش';
        case 'refund':
            return 'لغو سفارش';
        default:
            return 'اصلاح توسط پشتیبانی';
    }
};

export default function Invites({
    commission_balance,
    codes,
    commissions,
    loyalty,
    loyalty_logs,
    addons,
    custom_plan,
}: Props) {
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
                    <strong>{number(loyalty.streak?.count ?? 0)} خرید</strong>
                </div>
                <div className="stat">
                    <p>کدهای دعوت فعال</p>
                    <strong>{number(codes.filter((c) => c.status === 0).length)}</strong>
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
                            <span className={c.status === 0 ? 'badge' : 'badge muted'}>
                                {c.status === 0 ? 'فعال' : 'استفاده شده'}
                            </span>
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
                                    هر {money(loyalty.toman_per_point)} خرید یک امتیاز دارد. امروز{' '}
                                    {number(loyalty.redeemed_today)} جایزه از {number(loyalty.daily_limit)} جایزهٔ روزانه
                                    را گرفته‌اید؛ کد تخفیف {number(loyalty.coupon_days)} روز اعتبار دارد.
                                </p>
                                {loyalty.streak && loyalty.streak.next_bonus > 0 && (
                                    <p>
                                        {number(loyalty.streak.remaining)} خرید یا تمدید دیگر تا جایزهٔ{' '}
                                        {number(loyalty.streak.next_bonus)} امتیاز
                                    </p>
                                )}
                                {!loyalty.rewards.length && <p className="empty">فعلاً جایزه‌ای تعریف نشده است.</p>}
                                {loyalty.rewards.map((r) => (
                                    <div className="row" key={r.type + r.size}>
                                        <div>
                                            <strong>{rewardName(r)}</strong>
                                            <p>{number(r.cost)} امتیاز</p>
                                        </div>
                                        <Link
                                            as="button"
                                            method="post"
                                            href="/invites/loyalty/redeem"
                                            data={{ type: r.type, size: r.size }}
                                            disabled={r.cost > loyalty.points}
                                            onBefore={() =>
                                                window.confirm(`${number(r.cost)} امتیاز خرج ${rewardName(r)} شود؟`)
                                            }
                                        >
                                            دریافت
                                        </Link>
                                    </div>
                                ))}
                            </>
                        )}
                        {loyalty_logs.length > 0 && (
                            <div className="mt-4">
                                {loyalty_logs.map((l) => (
                                    <div className="row" key={l.id}>
                                        <div>
                                            <strong>{why(l)}</strong>
                                            <p>موجودی پس از تراکنش: {number(l.balance)}</p>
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
                                    {!a.active && a.reason && <p>{a.reason}</p>}
                                </div>
                                {a.granted ? (
                                    <span className="badge">در اختیار شماست</span>
                                ) : (
                                    <Link
                                        as="button"
                                        method="post"
                                        className={a.active ? 'quiet' : ''}
                                        disabled={!a.active && !a.can_enable}
                                        href={`/invites/addons/${a.group_id}/${a.active ? 'disable' : 'enable'}`}
                                    >
                                        {a.active ? 'غیرفعال‌سازی' : 'فعال‌سازی'}
                                    </Link>
                                )}
                            </div>
                        ))}
                    </section>

                    {custom_plan.enabled && <PackageOrder offer={custom_plan} />}
                </div>
            </div>
        </Panel>
    );
}
