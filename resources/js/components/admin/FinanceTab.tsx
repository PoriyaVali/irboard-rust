import { Form, Link } from '@inertiajs/react';
import { money, number } from '../../Panel';
import type {
    AdminOrder,
    AdminPlan,
    CardPayment,
    CardStats,
    Coupon,
    Giftcard,
    PaymentGateway,
    PaymentHealth,
    PaymentProxyInfo,
} from './AdminTypes';

interface Props {
    basePath: string;
    currency: string;
    orders: AdminOrder[];
    plans: AdminPlan[];
    cardPayments: CardPayment[];
    cardStats: CardStats;
    payments: PaymentGateway[];
    paymentHealth: PaymentHealth;
    paymentProxy: PaymentProxyInfo;
    coupons: Coupon[];
    giftcards: Giftcard[];
}

export function FinanceTab({
    basePath,
    currency,
    orders,
    plans,
    cardPayments,
    cardStats,
    payments,
    paymentHealth,
    paymentProxy,
    coupons,
    giftcards,
}: Props) {
    return (
        <div className="grid gap-6">
            <div className="stats">
                <div className="stat">
                    <p>کارت‌به‌کارت منتظر / ادعاشده</p>
                    <strong>
                        {number(cardStats.pending)} / {number(cardStats.claimed)}
                    </strong>
                </div>
                <div className="stat">
                    <p>تأییدشده / ردشده</p>
                    <strong>
                        {number(cardStats.verified)} / {number(cardStats.rejected)}
                    </strong>
                </div>
                <div className="stat">
                    <p>جمع تأییدشده</p>
                    <strong>{money(cardStats.total_verified_amount, currency)}</strong>
                </div>
                <div className="stat">
                    <p>سلامت پرداخت آنلاین</p>
                    <strong>{paymentHealth.healthy ? 'سالم' : 'نیازمند بررسی'}</strong>
                    <p className="text-xs mt-1">
                        معلق: {number(paymentHealth.pending_tracks)} · قدیمی: {number(paymentHealth.stale_tracks)}
                    </p>
                </div>
            </div>

            <div className="grid-2">
                <section className="box">
                    <h2>صف رسیدهای کارت‌به‌کارت</h2>
                    {!cardPayments.length && <p className="empty">رسیدی ثبت نشده است.</p>}
                    {cardPayments.map((cp) => (
                        <div className="row flex-col items-stretch" key={cp.id}>
                            <div className="flex justify-between items-center gap-2 flex-wrap">
                                <div>
                                    <strong dir="ltr">{cp.trade_no}</strong>
                                    <p dir="ltr">
                                        {cp.email || `#${cp.user_id}`} · کد پیگیری: {cp.tracking_number || '—'}
                                    </p>
                                    <p>
                                        مبلغ انتظار: {money(cp.expected_amount, currency)}
                                        {cp.paid_amount !== null
                                            ? ` · پرداختی: ${money(cp.paid_amount, currency)}`
                                            : ''}
                                    </p>
                                </div>
                                <span
                                    className={
                                        cp.status === 'verified'
                                            ? 'badge'
                                            : cp.status === 'rejected'
                                              ? 'badge badge-error'
                                              : 'badge badge-warn'
                                    }
                                >
                                    {cp.status}
                                </span>
                            </div>
                            <div className="flex flex-wrap gap-2 mt-2 items-center">
                                {cp.has_receipt && (
                                    <a
                                        href={`${basePath}/cards/${cp.id}/receipt`}
                                        target="_blank"
                                        rel="noreferrer"
                                        className="badge badge-info"
                                    >
                                        مشاهده رسید
                                    </a>
                                )}
                                {(cp.status === 'pending' || cp.status === 'claimed') && (
                                    <>
                                        <Link
                                            as="button"
                                            method="post"
                                            className="!px-3 !py-1 text-xs"
                                            href={`${basePath}/cards/${cp.id}/approve`}
                                        >
                                            تأیید کامل
                                        </Link>
                                        <Link
                                            as="button"
                                            method="post"
                                            className="danger-btn !px-3 !py-1 text-xs"
                                            href={`${basePath}/cards/${cp.id}/reject`}
                                        >
                                            رد رسید
                                        </Link>
                                        <Form
                                            action={`${basePath}/cards/${cp.id}/verify-different`}
                                            method="post"
                                            className="!mt-0 flex gap-1 items-center"
                                        >
                                            {({ processing }) => (
                                                <>
                                                    <input
                                                        name="paid_amount"
                                                        type="number"
                                                        min={1}
                                                        placeholder="مبلغ دیگر"
                                                        className="!w-32 !py-1 text-xs"
                                                        required
                                                    />
                                                    <button disabled={processing} className="quiet !px-2 !py-1 text-xs">
                                                        تأیید مبلغ
                                                    </button>
                                                </>
                                            )}
                                        </Form>
                                    </>
                                )}
                            </div>
                        </div>
                    ))}
                </section>

                <section className="box">
                    <div className="flex justify-between items-center flex-wrap gap-2 mb-4">
                        <h2 className="!mb-0">سفارش‌های اخیر و تخصیص دستی</h2>
                    </div>
                    <Form action={`${basePath}/orders/assign`} method="post" resetOnSuccess>
                        {({ processing }) => (
                            <>
                                <label>
                                    ایمیل کاربر / پلن
                                    <div className="flex gap-2">
                                        <input
                                            name="email"
                                            type="email"
                                            dir="ltr"
                                            required
                                            placeholder="user@mail.com"
                                        />
                                        <select name="plan_id" required defaultValue={plans[0]?.id ?? 1}>
                                            {plans.map((p) => (
                                                <option key={p.id} value={p.id}>
                                                    {p.name}
                                                </option>
                                            ))}
                                        </select>
                                    </div>
                                </label>
                                <label>
                                    دوره / مبلغ (اختیاری)
                                    <div className="flex gap-2">
                                        <select name="period" defaultValue="month_price">
                                            <option value="month_price">ماهانه</option>
                                            <option value="quarter_price">سه‌ماهه</option>
                                            <option value="half_year_price">شش‌ماهه</option>
                                            <option value="year_price">سالانه</option>
                                            <option value="onetime_price">یک‌باره</option>
                                        </select>
                                        <input name="total_amount" type="number" min={0} placeholder="مبلغ دستی" />
                                    </div>
                                </label>
                                <button disabled={processing}>تخصیص و فعال‌سازی سفارش</button>
                            </>
                        )}
                    </Form>
                    <div className="mt-4 max-h-96 overflow-y-auto">
                        {orders.slice(0, 30).map((o) => (
                            <div className="row" key={o.id}>
                                <div>
                                    <strong dir="ltr">{o.trade_no}</strong>
                                    <p dir="ltr">
                                        {o.email || `#${o.user_id}`} · {o.name}
                                    </p>
                                    <p>{money(o.amount, currency)}</p>
                                </div>
                                <div className="flex flex-wrap gap-1 items-center">
                                    <span className={o.status === 'paid' ? 'badge' : 'badge muted'}>{o.status}</span>
                                    {o.status === 'pending' && (
                                        <>
                                            <Link
                                                as="button"
                                                method="post"
                                                className="!px-2 !py-1 text-xs"
                                                href={`${basePath}/orders/${o.id}/paid`}
                                            >
                                                پرداخت شد
                                            </Link>
                                            <Link
                                                as="button"
                                                method="post"
                                                className="quiet !px-2 !py-1 text-xs"
                                                href={`${basePath}/orders/${o.id}/cancel`}
                                            >
                                                لغو
                                            </Link>
                                        </>
                                    )}
                                </div>
                            </div>
                        ))}
                    </div>
                </section>
            </div>

            <section className="box">
                <div className="flex justify-between items-center flex-wrap gap-2 mb-4">
                    <h2 className="!mb-0">درگاه‌های پرداخت</h2>
                    <div className="flex flex-wrap gap-2">
                        <span className={paymentProxy.enabled ? 'badge' : 'badge muted'}>
                            پروکسی پرداخت: {paymentProxy.enabled ? 'فعال' : 'غیرفعال'}
                        </span>
                        <Link as="button" method="post" className="quiet" href={`${basePath}/payments/proxy-check`}>
                            تست پروکسی
                        </Link>
                        <Link as="button" method="post" className="quiet" href={`${basePath}/payments/check-pending`}>
                            بررسی تراکنش‌های معلق
                        </Link>
                    </div>
                </div>
                <Form action={`${basePath}/payments`} method="post" resetOnSuccess>
                    {({ processing }) => (
                        <>
                            <label>
                                نام نمایشی / نوع (zibal, zarinpal, ...) / دامنه نوتیفای
                                <div className="flex gap-2 flex-wrap">
                                    <input name="name" required placeholder="زیبال اصلی" />
                                    <input name="payment" dir="ltr" required placeholder="zibal" />
                                    <input name="notify_domain" dir="ltr" placeholder="https://pay.example.com" />
                                </div>
                            </label>
                            <label>
                                تنظیمات درگاه (JSON)
                                <input name="config_json" dir="ltr" defaultValue="{}" />
                            </label>
                            <button disabled={processing}>افزودن درگاه</button>
                        </>
                    )}
                </Form>
                <div className="mt-4">
                    {payments.map((p) => (
                        <div className="row" key={p.id}>
                            <div>
                                <strong>
                                    {p.name} ({p.payment})
                                </strong>
                                {p.notify_url && (
                                    <p dir="ltr" className="text-xs break-all">
                                        {p.notify_url}
                                    </p>
                                )}
                            </div>
                            <div className="flex gap-1 items-center">
                                <span className={p.enable ? 'badge' : 'badge muted'}>
                                    {p.enable ? 'فعال' : 'غیرفعال'}
                                </span>
                                <Link
                                    as="button"
                                    method="post"
                                    className="quiet !px-2 !py-1 text-xs"
                                    href={`${basePath}/payments/${p.id}/toggle`}
                                >
                                    تغییر وضعیت
                                </Link>
                                <Link
                                    as="button"
                                    method="post"
                                    className="danger-btn !px-2 !py-1 text-xs"
                                    href={`${basePath}/payments/${p.id}/drop`}
                                >
                                    حذف
                                </Link>
                            </div>
                        </div>
                    ))}
                </div>
            </section>

            <div className="grid-2">
                <section className="box">
                    <h2>کوپن‌های تخفیف</h2>
                    <Form action={`${basePath}/coupons`} method="post" resetOnSuccess>
                        {({ processing }) => (
                            <>
                                <label>
                                    عنوان / کد / درصد تخفیف
                                    <div className="flex gap-2">
                                        <input name="name" required placeholder="تخفیف عید" />
                                        <input name="code" dir="ltr" required placeholder="OFF20" />
                                        <input name="value" type="number" min={1} max={100} defaultValue={10} />
                                    </div>
                                </label>
                                <button disabled={processing}>ساخت کوپن</button>
                            </>
                        )}
                    </Form>
                    {coupons.map((c) => (
                        <div className="row" key={c.id}>
                            <div>
                                <strong dir="ltr">{c.code}</strong>
                                <p>
                                    {c.name} · {number(c.value)}٪ · مصرف: {number(c.used_count)}
                                </p>
                            </div>
                            <div className="flex gap-1">
                                <Link
                                    as="button"
                                    method="post"
                                    className="quiet !px-2 !py-1 text-xs"
                                    href={`${basePath}/coupons/${c.id}/toggle`}
                                >
                                    {c.show !== false ? 'مخفی' : 'فعال'}
                                </Link>
                                <Link
                                    as="button"
                                    method="post"
                                    className="danger-btn !px-2 !py-1 text-xs"
                                    href={`${basePath}/coupons/${c.id}/drop`}
                                >
                                    حذف
                                </Link>
                            </div>
                        </div>
                    ))}
                </section>

                <section className="box">
                    <h2>کارت‌های هدیه</h2>
                    <Form action={`${basePath}/giftcards`} method="post" resetOnSuccess>
                        {({ processing }) => (
                            <>
                                <label>
                                    عنوان / نوع (۱=موجودی، ۲=روز، ۳=حجم) / مقدار
                                    <div className="flex gap-2">
                                        <input name="name" required placeholder="هدیه ویژه" />
                                        <input name="card_type" type="number" min={1} max={5} defaultValue={1} />
                                        <input name="value" type="number" min={1} defaultValue={50000} />
                                    </div>
                                </label>
                                <button disabled={processing}>ساخت کارت هدیه</button>
                            </>
                        )}
                    </Form>
                    {giftcards.map((g) => (
                        <div className="row" key={g.id}>
                            <div>
                                <strong dir="ltr">{g.code}</strong>
                                <p>
                                    {g.name} · مقدار: {number(g.value)} · مصرف: {number(g.used_count)}
                                </p>
                            </div>
                            <Link
                                as="button"
                                method="post"
                                className="danger-btn !px-2 !py-1 text-xs"
                                href={`${basePath}/giftcards/${g.id}/drop`}
                            >
                                حذف
                            </Link>
                        </div>
                    ))}
                </section>
            </div>
        </div>
    );
}
