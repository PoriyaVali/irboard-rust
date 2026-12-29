import { Form, Link, usePage } from '@inertiajs/react';
import { Panel, number } from '../Panel';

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
    status: 'pending' | 'cancelled' | 'paid';
}
interface Props {
    plans: Plan[];
    orders: { data: Order[]; current_page: number; last_page: number };
    ledger: { id: number; amount: number; reference: string }[];
    admin: boolean;
    balance: number;
    subscription: { expires: number; quota_bytes: number; used_bytes: number; plan_id: number } | null;
}
const money = (n: number) => n.toLocaleString('fa-IR') + ' ریال';
const status = { pending: 'در انتظار پرداخت', paid: 'پرداخت شده', cancelled: 'لغو شده' };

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
                                قیمت به ریال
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
                                مبلغ به ریال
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

export default function Shop({ plans, orders, ledger, balance, subscription: sub, admin }: Props) {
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
                                    تاریخ پایان{' '}
                                    {new Date(sub.expires * 1000).toLocaleDateString('fa-IR', {
                                        timeZone: 'Asia/Tehran',
                                    })}
                                </p>
                                <p>
                                    مصرف {number(sub.used_bytes / 2 ** 30)} از {number(sub.quota_bytes / 2 ** 30)}{' '}
                                    گیگابایت
                                </p>
                            </>
                        ) : (
                            <p>هنوز اشتراکی نخریده‌اید.</p>
                        )}
                    </section>
                    <section className="box">
                        <h2>انتخاب پلن</h2>
                        {!plans.length && <p>در حال حاضر پلنی برای خرید وجود ندارد.</p>}
                        {plans.map((p) => (
                            <div key={p.id} className="row flex-wrap">
                                <div>
                                    <strong>{p.name}</strong>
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
                                        سفارش {number(o.id)} · {status[o.status]}
                                    </p>
                                </div>
                                {o.status === 'pending' && (
                                    <div className="flex gap-2 flex-wrap">
                                        <Link
                                            as="button"
                                            method="post"
                                            href={'/orders/' + o.id + '/pay'}
                                            onBefore={() =>
                                                window.confirm('مبلغ ' + money(o.amount) + ' از اعتبار حساب کسر شود؟')
                                            }
                                        >
                                            پرداخت از اعتبار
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
                                <p>{entry.reference.startsWith('order:') ? 'پرداخت سفارش' : 'افزایش اعتبار'}</p>
                                <b>{money(entry.amount)}</b>
                            </div>
                        ))}
                    </section>
                </div>
            </div>
        </Panel>
    );
}
