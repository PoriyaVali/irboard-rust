import { useState } from 'react';
import { Form, Link, usePage } from '@inertiajs/react';
import { Panel, formatBytes, money, number } from '../Panel';

interface Plan {
    id: number;
    name: string;
    price: number;
    quota_gib: number;
    months: number;
    enabled: boolean;
}
interface Order {
    id: number;
    name: string;
    amount: number;
    status: string;
}
interface Props {
    plans: Plan[];
    orders: { data: Order[]; current_page: number; last_page: number };
    /** What the wallet has paid of each order when it was placed. */
    from_wallet: Record<string, number>;
    ledger: { id: number; amount: number; reference: string }[];
    admin: boolean;
    nodes: {
        id: number;
        name: string;
        plan_id: number;
        protocol: string;
        host: string;
        port: number;
        seen: number;
        enabled: boolean;
    }[];
    link: string | null;
    available: boolean;
    traffic: { id: number; node_id: number; day: number; uploaded: number; downloaded: number }[];
    balance: number;
    subscription: { expires: number; quota_bytes: number; used_bytes: number; plan_id: number } | null;
}
const status: Record<string, string> = {
    pending: 'در انتظار پرداخت',
    processing: 'در حال فعال‌سازی',
    paid: 'پرداخت شده',
    completed: 'پرداخت شده',
    cancelled: 'لغو شده',
    discounted: 'مبلغ آن در سفارش بعدی حساب شد',
    refunded: 'مبلغ به کیف پول برگشت داده شد',
};
/** Why the wallet changed, by the beginning of the entry's reference. */
const movements: [string, string][] = [
    ['order:', 'پرداخت سفارش'],
    ['order_wallet:', 'پرداخت سفارش'],
    ['order_cancel_refund:', 'برگشت مبلغ سفارش لغوشده'],
    ['order_surplus:', 'باقی‌ماندهٔ پلن قبلی'],
    ['late_payment:', 'پرداختی که پس از لغو سفارش رسید'],
    ['deposit:', 'شارژ کیف پول'],
    ['commission', 'پورسانت دعوت'],
    ['giftcard:', 'کارت هدیه'],
    ['renewal:', 'تمدید خودکار'],
    ['reseller:', 'فروش نمایندگی'],
    ['migration:', 'موجودی از پنل پیشین'],
];
const movement = (entry: { amount: number; reference: string }) =>
    movements.find(([start]) => entry.reference.startsWith(start))?.[1] ??
    (entry.amount < 0 ? 'کاهش اعتبار' : 'افزایش اعتبار');

function Access({ link, available }: { link: string | null; available: boolean }) {
    const [status, setStatus] = useState('');
    if (!available)
        return (
            <p className="mt-3">
                برای این اشتراک اتصال فعالی در دسترس نیست. اعتبار زمانی، حجم و وضعیت نود را بررسی کنید.
            </p>
        );
    async function copy() {
        if (!link) return;
        try {
            await navigator.clipboard.writeText(new URL(link, window.location.origin).href);
            setStatus('لینک کپی شد. آن را خصوصی نگه دارید.');
        } catch {
            setStatus('کپی خودکار ممکن نیست. لینک را به صورت دستی کپی کنید.');
        }
    }
    return (
        <div className="mt-4">
            <div className="flex gap-2 flex-wrap">
                {link && <button onClick={() => void copy()}>کپی لینک اشتراک</button>}
                <Link
                    as="button"
                    method="post"
                    className="quiet"
                    href="/subscription/rotate"
                    onBefore={() => !link || window.confirm('لینک قبلی و تنظیمات اتصال همهٔ دستگاه‌ها باطل شوند؟')}
                >
                    {link ? 'تعویض لینک' : 'ساخت لینک'}
                </Link>
            </div>
            <p role="status">{status}</p>
            {link && (
                <details className="mt-3">
                    <summary className="cursor-pointer">نمایش لینک خصوصی</summary>
                    <input
                        readOnly
                        aria-label="لینک اشتراک"
                        dir="ltr"
                        onFocus={(e) => e.target.select()}
                        value={typeof window === 'undefined' ? '' : new URL(link, window.location.origin).href}
                    />
                </details>
            )}
        </div>
    );
}

function Management() {
    return (
        <details className="box mb-6">
            <summary className="cursor-pointer font-bold">مدیریت پلن و اعتبار</summary>
            <div className="columns">
                <Form action="/plans" method="post" resetOnSuccess>
                    {({ processing, recentlySuccessful }) => (
                        <>
                            <h2>پلن تازه</h2>
                            <label>
                                نام پلن
                                <input name="name" required maxLength={80} />
                            </label>
                            <label>
                                مدت به ماه
                                <select name="months">
                                    {[1, 3, 6, 12, 24, 36].map((n) => (
                                        <option key={n} value={n}>
                                            {number(n)}
                                        </option>
                                    ))}
                                </select>
                            </label>
                            <label>
                                حجم (GiB)
                                <input name="quota_gib" type="number" min={1} max={1000000} required />
                            </label>
                            <label>
                                قیمت به تومان
                                <input name="price" type="number" min={0} max={1000000000000} required />
                            </label>
                            <button disabled={processing}>انتشار پلن</button>
                            {recentlySuccessful && <p role="status">پلن منتشر شد.</p>}
                        </>
                    )}
                </Form>
                <Form
                    action="/credit"
                    method="post"
                    resetOnSuccess
                    onBefore={() => window.confirm('ایمیل، مبلغ و مرجع را بررسی کردید؟ اعتبار حساب افزایش می‌یابد.')}
                >
                    {({ processing, recentlySuccessful }) => (
                        <>
                            <h2>افزایش اعتبار حساب</h2>
                            <label>
                                ایمیل کاربر
                                <input name="email" type="email" dir="ltr" required />
                            </label>
                            <label>
                                مبلغ به تومان
                                <input name="amount" type="number" min={1} max={1000000000000} required />
                            </label>
                            <label>
                                شماره مرجع یکتا
                                <input name="reference" maxLength={64} required />
                            </label>
                            <button disabled={processing}>ثبت اعتبار</button>
                            {recentlySuccessful && <p role="status">اعتبار ثبت شد.</p>}
                        </>
                    )}
                </Form>
            </div>
        </details>
    );
}

export default function Shop({
    plans,
    orders,
    from_wallet,
    ledger,
    balance,
    subscription: sub,
    nodes,
    link,
    available,
    traffic,
    admin,
}: Props) {
    const page = orders.current_page;
    const errors = Object.values(usePage().props.errors);
    const pending = orders.data.find((o) => o.status === 'pending');
    return (
        <Panel title="اشتراک و کیف پول">
            <div className="intro">
                <h1>اشتراک و کیف پول</h1>
                <span className="badge">اعتبار {money(balance)}</span>
            </div>
            {errors.length > 0 && (
                <p role="alert" className="mb-4 text-red-800">
                    {errors[0]}
                </p>
            )}
            {admin && <Management />}
            {admin && (
                <details className="box mb-6">
                    <summary className="cursor-pointer font-bold">نودها و آخرین دریافت کاربران</summary>
                    {!nodes.length && <p>هنوز نودی ثبت نشده است. از فرمان node:add روی سرور استفاده کنید.</p>}
                    {nodes.map((n) => (
                        <div className="row flex-wrap" key={n.id}>
                            <div>
                                <strong>
                                    {n.name} · نود {number(n.id)} · پلن {number(n.plan_id)}
                                </strong>
                                <p dir="ltr">
                                    {n.protocol} · {n.host}:{n.port}
                                </p>
                            </div>
                            <p>
                                {!n.enabled
                                    ? 'غیرفعال'
                                    : n.seen
                                      ? new Date(n.seen * 1000).toLocaleString('fa-IR')
                                      : 'بدون گزارش'}
                            </p>
                        </div>
                    ))}
                </details>
            )}
            <div className="columns">
                <div className="grid gap-6 min-w-0">
                    <section className="box">
                        <h2>اشتراک من</h2>
                        {sub ? (
                            <>
                                <strong>
                                    {plans.find((p) => p.id === sub.plan_id)?.name ?? 'پلن ' + number(sub.plan_id)}
                                </strong>
                                <p>
                                    {sub.expires === 0
                                        ? 'بدون محدودیت زمانی'
                                        : 'تاریخ پایان ' +
                                          new Date(sub.expires * 1000).toLocaleDateString('fa-IR', {
                                              timeZone: 'Asia/Tehran',
                                          })}
                                </p>
                                <p>
                                    مصرف {formatBytes(sub.used_bytes)} از {formatBytes(sub.quota_bytes)}
                                </p>
                                <Access key={link} link={link} available={available} />
                            </>
                        ) : (
                            <p>هنوز اشتراکی نخریده‌اید.</p>
                        )}
                    </section>
                    {traffic.length > 0 && (
                        <details className="box">
                            <summary className="cursor-pointer font-bold">مصرف روزانهٔ نودها (UTC)</summary>
                            {traffic.map((row) => (
                                <div className="row flex-wrap" key={row.id}>
                                    <strong>
                                        {new Date(row.day * 1000).toLocaleDateString('fa-IR', { timeZone: 'UTC' })} ·
                                        نود {number(row.node_id)}
                                    </strong>
                                    <p>
                                        ارسال {number(row.uploaded)} و دریافت {number(row.downloaded)} بایت
                                    </p>
                                </div>
                            ))}
                        </details>
                    )}
                    <section className="box">
                        <h2>انتخاب پلن</h2>
                        {!plans.length && <p>در حال حاضر پلنی برای خرید وجود ندارد.</p>}
                        {plans.map((p) => (
                            <div key={p.id} className="row flex-wrap">
                                <div>
                                    <strong>
                                        {p.name}
                                        {admin ? ' · شناسه ' + number(p.id) : ''}
                                    </strong>
                                    <p>
                                        {number(p.months)} ماه · {number(p.quota_gib)} گیگابایت
                                    </p>
                                    <b>{money(p.price)}</b>
                                </div>
                                {p.enabled ? (
                                    <div className="flex gap-2 flex-wrap">
                                        {!pending && (
                                            <Link href={'/plans/' + p.id + '/order'} as="button" method="post">
                                                ثبت سفارش
                                            </Link>
                                        )}
                                        {admin && (
                                            <Link
                                                className="quiet"
                                                as="button"
                                                method="post"
                                                href={'/plans/' + p.id + '/disable'}
                                                onBefore={() => window.confirm('فروش این پلن متوقف شود؟')}
                                            >
                                                توقف فروش
                                            </Link>
                                        )}
                                    </div>
                                ) : (
                                    <span className="badge muted">غیرفعال</span>
                                )}
                            </div>
                        ))}
                    </section>
                </div>
                <div className="grid gap-6 min-w-0">
                    <section className="box">
                        <h2>سفارش‌های من</h2>
                        {!orders.data.length && <p>سفارشی ثبت نشده است.</p>}
                        {orders.data.map((o) => (
                            <div key={o.id} className="row flex-wrap">
                                <div>
                                    <strong>
                                        {o.name} · {money(o.amount)}
                                    </strong>
                                    <p>
                                        سفارش {number(o.id)} · {status[o.status] ?? o.status}
                                    </p>
                                    {from_wallet[o.id] > 0 && <p>از کیف پول: {money(from_wallet[o.id])}</p>}
                                </div>
                                {o.status === 'pending' && (
                                    <div className="flex gap-2 flex-wrap">
                                        <Link
                                            as="button"
                                            method="post"
                                            href={'/orders/' + o.id + '/pay'}
                                            onBefore={() =>
                                                o.amount === 0 ||
                                                window.confirm('مبلغ ' + money(o.amount) + ' از اعتبار حساب کسر شود؟')
                                            }
                                        >
                                            {o.amount === 0 ? 'فعال‌سازی سفارش' : 'پرداخت از اعتبار'}
                                        </Link>
                                        <Link
                                            as="button"
                                            className="quiet"
                                            method="post"
                                            href={'/orders/' + o.id + '/cancel'}
                                        >
                                            لغو سفارش
                                        </Link>
                                    </div>
                                )}
                            </div>
                        ))}
                        {orders.last_page > 1 && (
                            <div className="row">
                                {page > 1 && <Link href={'/shop?page=' + (page - 1)}>قبلی</Link>}
                                <span>
                                    {number(page)} از {number(orders.last_page)}
                                </span>
                                {page < orders.last_page && <Link href={'/shop?page=' + (page + 1)}>بعدی</Link>}
                            </div>
                        )}
                    </section>
                    <section className="box">
                        <h2>گردش اخیر کیف پول</h2>
                        {!ledger.length && <p>تراکنشی ثبت نشده است.</p>}
                        {ledger.map((entry) => (
                            <div className="row" key={entry.id}>
                                <p>{movement(entry)}</p>
                                <b>{money(entry.amount)}</b>
                            </div>
                        ))}
                    </section>
                </div>
            </div>
        </Panel>
    );
}
