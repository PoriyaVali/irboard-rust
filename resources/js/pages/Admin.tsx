import { useState } from 'react';
import { Form, Link } from '@inertiajs/react';
import { Panel, money, number } from '../Panel';

interface Overview {
    total_users: number;
    active_subscriptions: number;
    month_register_total: number;
    month_income: number;
    day_income: number;
    paid_orders: number;
    open_tickets: number;
    pending_card_payments: number;
}

interface AdminUser {
    id: number;
    name: string;
    email: string;
    balance: number;
    banned: boolean;
    is_staff: boolean;
    loyalty_points: number;
    device_count: number;
}

interface AdminNode {
    id: number;
    name: string;
    protocol?: string;
    type?: string;
    host: string;
    port: number;
    show?: boolean;
}

interface ServerGroup {
    id: number;
    name: string;
    addon_enabled: boolean;
    price_per_gb: number;
}

interface CardPayment {
    id: number;
    trade_no: string;
    user_id: number;
    expected_amount: number;
    claimed_amount: number;
    status: string;
    reference_code: string | null;
}

interface Coupon {
    id: number;
    code: string;
    name: string;
    value: number;
    used_count: number;
}

interface Giftcard {
    id: number;
    code: string;
    name: string;
    card_type: number;
    value: number;
    used_count: number;
}

interface Product {
    id: number;
    name: string;
    category: string;
    price: number;
    delivery_mode: string;
}

interface Notice {
    id: number;
    title: string;
    content: string;
}

interface Article {
    id: number;
    category: string;
    title: string;
}

interface SharedDevice {
    hash: string;
    account_count: number;
}

interface OrderRow {
    id: number;
    user_id: number;
    amount: number;
    status: string;
}

interface ProtocolEntry {
    key: string;
    label: string;
}

interface Props {
    overview: Overview;
    users: AdminUser[];
    nodes: AdminNode[];
    groups: ServerGroup[];
    tunnels: { maps?: { id: number; protocol: string; listen_port: number; enabled: boolean }[] };
    card_payments: CardPayment[];
    coupons: Coupon[];
    giftcards: Giftcard[];
    products: Product[];
    apps: { id: number; name: string; version: string }[];
    music_tracks: { id: number; title: string; artist: string }[];
    agent_sources: { id: number; kind: string; name: string; address: string }[];
    agent_items: { id: number; kind: string; title: string; status: string }[];
    notices: Notice[];
    articles: Article[];
    shared_devices: SharedDevice[];
    orders: OrderRow[];
    exchange_rate: number;
    protocol_list: ProtocolEntry[];
}

type AdminTab = 'overview' | 'users' | 'nodes' | 'finance' | 'store' | 'content' | 'settings';

export default function Admin({
    overview,
    users,
    nodes,
    groups,
    tunnels,
    card_payments,
    coupons,
    giftcards,
    products,
    apps,
    music_tracks,
    agent_sources,
    agent_items,
    notices,
    articles,
    shared_devices,
    orders,
    exchange_rate,
    protocol_list,
}: Props) {
    const [tab, setTab] = useState<AdminTab>('overview');
    const tunnelMaps = tunnels.maps ?? [];

    return (
        <Panel title="مدیریت کل ایربورد">
            <div className="intro">
                <div>
                    <h1>پنل مدیریت جامع ایربورد</h1>
                    <p>مدیریت کاربران، ۲۵ پروتکل سرور و تانل، مالی و کارت‌به‌کارت، فروشگاه، هوش مصنوعی و تنظیمات</p>
                </div>
                <span className="badge">نرخ دلار: {money(exchange_rate)}</span>
            </div>

            <div className="tabs">
                {(
                    [
                        ['overview', 'نمای کلی'],
                        ['users', `کاربران (${number(users.length)})`],
                        ['nodes', `نودها و گروه‌ها (${number(nodes.length)})`],
                        ['finance', `مالی و کارت‌به‌کارت (${number(overview.pending_card_payments)})`],
                        ['store', `فروشگاه، اپ، موسیقی و AI`],
                        ['content', 'اطلاعیه و آموزش'],
                        ['settings', 'تنظیمات و امنیت'],
                    ] as const
                ).map(([key, label]) => (
                    <button
                        key={key}
                        type="button"
                        className={tab === key ? 'tab-active' : 'quiet'}
                        onClick={() => setTab(key)}
                    >
                        {label}
                    </button>
                ))}
            </div>

            {tab === 'overview' && (
                <>
                    <div className="stats">
                        <div className="stat">
                            <p>کل کاربران</p>
                            <strong>{number(overview.total_users)}</strong>
                        </div>
                        <div className="stat">
                            <p>اشتراک‌های فعال</p>
                            <strong>{number(overview.active_subscriptions)}</strong>
                        </div>
                        <div className="stat">
                            <p>درآمد امروز</p>
                            <strong>{money(overview.day_income)}</strong>
                        </div>
                        <div className="stat">
                            <p>درآمد ۳۰ روزه</p>
                            <strong>{money(overview.month_income)}</strong>
                        </div>
                        <div className="stat">
                            <p>تیکت‌های باز</p>
                            <strong>{number(overview.open_tickets)}</strong>
                        </div>
                        <div className="stat">
                            <p>کارت‌به‌کارت در انتظار</p>
                            <strong>{number(overview.pending_card_payments)}</strong>
                        </div>
                    </div>
                    <section className="box">
                        <h2>آخرین سفارش‌ها</h2>
                        {!orders.length && <p className="empty">سفارشی ثبت نشده است.</p>}
                        {orders.slice(0, 15).map((o) => (
                            <div className="row" key={o.id}>
                                <div>
                                    <strong>
                                        سفارش #{number(o.id)} · کاربر #{number(o.user_id)}
                                    </strong>
                                </div>
                                <div className="flex gap-2 items-center">
                                    <strong>{money(o.amount)}</strong>
                                    <span className="badge">{o.status}</span>
                                </div>
                            </div>
                        ))}
                    </section>
                </>
            )}

            {tab === 'users' && (
                <section className="box">
                    <h2>مدیریت کاربران</h2>
                    {users.map((u) => (
                        <div className="row" key={u.id}>
                            <div>
                                <strong>
                                    #{number(u.id)} · {u.name}
                                </strong>
                                <p dir="ltr">
                                    {u.email} · موجودی: {money(u.balance)} · امتیاز: {number(u.loyalty_points)} ·
                                    دستگاه‌ها: {number(u.device_count)}
                                </p>
                            </div>
                            <div className="flex gap-2 flex-wrap">
                                <Link as="button" method="post" className="quiet" href={`/admin/users/${u.id}/staff`}>
                                    {u.is_staff ? 'حذف نماینده' : 'تبدیل به نماینده'}
                                </Link>
                                <Link as="button" method="post" className="quiet" href={`/admin/users/${u.id}/ban`}>
                                    {u.banned ? 'رفع مسدودی' : 'مسدودسازی'}
                                </Link>
                            </div>
                        </div>
                    ))}
                </section>
            )}

            {tab === 'nodes' && (
                <div className="columns">
                    <section className="box">
                        <h2>
                            نودها ({number(nodes.length)}) و تانل‌ها ({number(tunnelMaps.length)})
                        </h2>
                        {!nodes.length && <p className="empty">نودی ثبت نشده است.</p>}
                        {nodes.map((n) => (
                            <div className="row" key={n.id}>
                                <div>
                                    <strong>{n.name}</strong>
                                    <p dir="ltr">
                                        {n.protocol || n.type} · {n.host}:{n.port}
                                    </p>
                                </div>
                                <span className="badge">{n.show === false ? 'مخفی' : 'فعال'}</span>
                            </div>
                        ))}

                        <h2 className="mt-6">گروه‌های سرور ({number(groups.length)})</h2>
                        {groups.map((g) => (
                            <div className="row" key={g.id}>
                                <div>
                                    <strong>
                                        #{number(g.id)} · {g.name}
                                    </strong>
                                    <p>
                                        {g.addon_enabled
                                            ? `افزونه مصرفی: ${money(g.price_per_gb)} / GB`
                                            : 'گروه اشتراک استاندارد'}
                                    </p>
                                </div>
                            </div>
                        ))}
                    </section>

                    <div className="grid gap-6">
                        <section className="box">
                            <h2>افزودن نود جدید (۲۵ پروتکل)</h2>
                            <Form action="/admin/nodes" method="post" resetOnSuccess>
                                {({ processing }) => (
                                    <>
                                        <label>
                                            پروتکل
                                            <select name="protocol" defaultValue={protocol_list[0]?.key || 'vless'}>
                                                {protocol_list.map((p) => (
                                                    <option key={p.key} value={p.key}>
                                                        {p.label} ({p.key})
                                                    </option>
                                                ))}
                                            </select>
                                        </label>
                                        <label>
                                            نام نود
                                            <input name="name" required maxLength={120} />
                                        </label>
                                        <label>
                                            آدرس هاست
                                            <input name="host" dir="ltr" required maxLength={253} />
                                        </label>
                                        <label>
                                            پورت
                                            <input
                                                name="port"
                                                type="number"
                                                min={1}
                                                max={65535}
                                                defaultValue={443}
                                                required
                                            />
                                        </label>
                                        <label>
                                            شناسه پلن
                                            <input name="plan_id" type="number" min={1} defaultValue={1} required />
                                        </label>
                                        <button disabled={processing}>ثبت نود</button>
                                    </>
                                )}
                            </Form>
                        </section>

                        <section className="box">
                            <h2>ساخت گروه سرور جدید</h2>
                            <Form action="/admin/groups" method="post" resetOnSuccess>
                                {({ processing }) => (
                                    <>
                                        <label>
                                            نام گروه
                                            <input name="name" required maxLength={80} />
                                        </label>
                                        <label>
                                            تعرفه افزونه مصرفی به ازای هر GB (۰ برای گروه معمولی)
                                            <input
                                                name="price_per_gb"
                                                type="number"
                                                min={0}
                                                defaultValue={0}
                                                required
                                            />
                                        </label>
                                        <button disabled={processing}>ایجاد گروه</button>
                                    </>
                                )}
                            </Form>
                        </section>
                    </div>
                </div>
            )}

            {tab === 'finance' && (
                <div className="columns">
                    <section className="box">
                        <h2>رسیدهای کارت‌به‌کارت</h2>
                        {!card_payments.length && <p className="empty">تراکنش کارت‌به‌کارتی ثبت نشده است.</p>}
                        {card_payments.map((cp) => (
                            <div className="row" key={cp.id}>
                                <div>
                                    <strong dir="ltr">{cp.trade_no}</strong>
                                    <p>
                                        کاربر #{number(cp.user_id)} · مبلغ مورد انتظار: {money(cp.expected_amount)} ·
                                        اعلام‌شده: {money(cp.claimed_amount)}
                                        {cp.reference_code ? ` · پیگیری: ${cp.reference_code}` : ''}
                                    </p>
                                </div>
                                <div className="flex gap-2 items-center">
                                    <span className="badge">{cp.status}</span>
                                    {cp.status === 'claimed' && (
                                        <>
                                            <Link as="button" method="post" href={`/admin/cards/${cp.id}/approve`}>
                                                تأیید
                                            </Link>
                                            <Link
                                                as="button"
                                                method="post"
                                                className="quiet"
                                                href={`/admin/cards/${cp.id}/reject`}
                                            >
                                                رد
                                            </Link>
                                        </>
                                    )}
                                </div>
                            </div>
                        ))}
                    </section>

                    <div className="grid gap-6">
                        <section className="box">
                            <h2>ساخت کد تخفیف ({number(coupons.length)})</h2>
                            <Form action="/admin/coupons" method="post" resetOnSuccess>
                                {({ processing }) => (
                                    <>
                                        <label>
                                            عنوان
                                            <input name="name" required maxLength={80} />
                                        </label>
                                        <label>
                                            کد تخفیف
                                            <input name="code" dir="ltr" required maxLength={40} />
                                        </label>
                                        <label>
                                            درصد تخفیف (۱ تا ۱۰۰)
                                            <input
                                                name="value"
                                                type="number"
                                                min={1}
                                                max={100}
                                                defaultValue={10}
                                                required
                                            />
                                        </label>
                                        <button disabled={processing}>ایجاد کد تخفیف</button>
                                    </>
                                )}
                            </Form>
                        </section>

                        <section className="box">
                            <h2>ساخت کارت هدیه ({number(giftcards.length)})</h2>
                            <Form action="/admin/giftcards" method="post" resetOnSuccess>
                                {({ processing }) => (
                                    <>
                                        <label>
                                            عنوان
                                            <input name="name" required maxLength={80} />
                                        </label>
                                        <label>
                                            نوع کارت هدیه
                                            <select name="card_type" defaultValue="1">
                                                <option value="1">شارژ کیف پول (ریال)</option>
                                                <option value="2">افزایش روز اشتراک</option>
                                                <option value="3">افزایش حجم (گیگابایت)</option>
                                                <option value="4">ریست حجم مصرفی</option>
                                            </select>
                                        </label>
                                        <label>
                                            مقدار
                                            <input name="value" type="number" min={1} defaultValue={500000} required />
                                        </label>
                                        <button disabled={processing}>تولید کارت هدیه</button>
                                    </>
                                )}
                            </Form>
                            {giftcards.slice(0, 5).map((g) => (
                                <div className="row" key={g.id}>
                                    <strong dir="ltr">{g.code}</strong>
                                    <span className="badge">
                                        {g.name} ({number(g.used_count)})
                                    </span>
                                </div>
                            ))}
                        </section>
                    </div>
                </div>
            )}

            {tab === 'store' && (
                <div className="columns">
                    <section className="box">
                        <h2>محصولات دیجیتال ({number(products.length)})</h2>
                        {products.map((p) => (
                            <div className="row" key={p.id}>
                                <div>
                                    <strong>{p.name}</strong>
                                    <p>
                                        {p.category} · {p.delivery_mode}
                                    </p>
                                </div>
                                <strong>{money(p.price)}</strong>
                            </div>
                        ))}

                        <h2 className="mt-6">
                            اپ‌استور ({number(apps.length)}) · موسیقی ({number(music_tracks.length)}) · عامل‌های هوش
                            مصنوعی ({number(agent_sources.length)} منبع / {number(agent_items.length)} مورد)
                        </h2>
                        {agent_items.slice(0, 10).map((it) => (
                            <div className="row" key={it.id}>
                                <div>
                                    <strong>{it.title}</strong>
                                    <p>{it.kind}</p>
                                </div>
                                <span className="badge">{it.status}</span>
                            </div>
                        ))}
                    </section>

                    <section className="box">
                        <h2>افزودن محصول دیجیتال</h2>
                        <Form action="/admin/products" method="post" resetOnSuccess>
                            {({ processing }) => (
                                <>
                                    <label>
                                        نام محصول
                                        <input name="name" required maxLength={80} />
                                    </label>
                                    <label>
                                        دسته‌بندی
                                        <input name="category" defaultValue="اکانت" required maxLength={40} />
                                    </label>
                                    <label>
                                        قیمت (ریال)
                                        <input name="price" type="number" min={0} defaultValue={1000000} required />
                                    </label>
                                    <label>
                                        حالت تحویل
                                        <select name="delivery_mode" defaultValue="stock">
                                            <option value="stock">انبار رمزنگاری‌شده (تحویل آنی)</option>
                                            <option value="unlimited">تحویل آنی نامحدود</option>
                                            <option value="manual">تحویل دستی توسط پشتیبانی</option>
                                        </select>
                                    </label>
                                    <label>
                                        توضیحات
                                        <textarea name="description" rows={3} maxLength={1000} />
                                    </label>
                                    <button disabled={processing}>ثبت محصول</button>
                                </>
                            )}
                        </Form>
                    </section>
                </div>
            )}

            {tab === 'content' && (
                <div className="grid-2">
                    <section className="box">
                        <h2>اطلاعیه‌ها ({number(notices.length)})</h2>
                        <Form action="/admin/notices" method="post" resetOnSuccess>
                            {({ processing }) => (
                                <>
                                    <label>
                                        عنوان
                                        <input name="title" required maxLength={120} />
                                    </label>
                                    <label>
                                        متن اطلاعیه
                                        <textarea name="content" rows={4} required maxLength={4000} />
                                    </label>
                                    <button disabled={processing}>انتشار اطلاعیه</button>
                                </>
                            )}
                        </Form>
                    </section>

                    <section className="box">
                        <h2>پایگاه دانش ({number(articles.length)})</h2>
                        <Form action="/admin/knowledge" method="post" resetOnSuccess>
                            {({ processing }) => (
                                <>
                                    <label>
                                        دسته‌بندی
                                        <input name="category" defaultValue="آموزش اتصال" required maxLength={80} />
                                    </label>
                                    <label>
                                        عنوان مقاله
                                        <input name="title" required maxLength={120} />
                                    </label>
                                    <label>
                                        متن مقاله
                                        <textarea name="body" rows={4} required maxLength={8000} />
                                    </label>
                                    <button disabled={processing}>ثبت مقاله</button>
                                </>
                            )}
                        </Form>
                    </section>
                </div>
            )}

            {tab === 'settings' && (
                <div className="grid-2">
                    <section className="box">
                        <h2>ذخیره کلید تنظیمات سیستم</h2>
                        <Form action="/admin/settings" method="post" resetOnSuccess>
                            {({ processing, recentlySuccessful }) => (
                                <>
                                    <label>
                                        کلید تنظیم (مثلاً app_name، loyalty_enable، custom_plan_enable، mirror_secret)
                                        <input name="key" dir="ltr" required maxLength={80} />
                                    </label>
                                    <label>
                                        مقدار
                                        <input name="value" dir="ltr" maxLength={500} />
                                    </label>
                                    <button disabled={processing}>ذخیره تنظیم</button>
                                    {recentlySuccessful && <p role="status">تنظیم ذخیره شد.</p>}
                                </>
                            )}
                        </Form>
                    </section>

                    <section className="box">
                        <h2>دستگاه‌های مشترک ({number(shared_devices.length)})</h2>
                        {!shared_devices.length && <p className="empty">دستگاه مشترکی شناسایی نشده است.</p>}
                        {shared_devices.map((d) => (
                            <div className="row" key={d.hash}>
                                <strong dir="ltr">{d.hash}</strong>
                                <span className="badge">{number(d.account_count)} حساب</span>
                            </div>
                        ))}
                    </section>
                </div>
            )}
        </Panel>
    );
}
