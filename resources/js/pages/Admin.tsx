import { Form, Link } from '@inertiajs/react';
import { useState } from 'react';
import { formatBytes, money, number, Panel } from '../Panel';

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
    network?: string;
    tls?: number;
    rate?: string;
    show?: boolean;
}

interface ServerGroup {
    id: number;
    name: string;
    addon_enabled: boolean;
    price_per_gb: number;
}

interface ServerRoute {
    id: number;
    remarks: string;
    match_rules: string;
    action: string;
    action_value: string | null;
}

interface TunnelRow {
    id: number;
    name: string;
    host: string;
    port: number;
    protocol: string;
    detected: boolean;
    is_on: boolean;
    direct: string | null;
    tunnel: string | null;
}

interface CardPayment {
    id: number;
    trade_no: string;
    user_id: number;
    expected_amount: number;
    paid_amount: number | null;
    status: string;
    tracking_number: string | null;
}

interface PaymentGateway {
    id: number;
    uuid: string;
    payment: string;
    name: string;
    enable: boolean;
}

interface PaymentHealth {
    pending_tracks: number;
    stale_tracks: number;
    pending_cards: number;
    healthy: boolean;
}

interface PaymentProxyInfo {
    enabled: boolean;
    url: string;
    has_secret: boolean;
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

interface ProductDeliveryRow {
    id: number;
    order_id: number;
    user_id: number;
    product_id: number;
    status: number;
}

interface AppRow {
    id: number;
    name: string;
    category: string;
    version: string;
    download_url: string;
}

interface BannerRow {
    id: number;
    title: string;
    image_url: string;
}

interface MusicSectionRow {
    id: number;
    name: string;
    icon: string;
}

interface MusicTrackRow {
    id: number;
    title: string;
    artist: string;
    format: string;
}

interface AgentSourceRow {
    id: number;
    kind: string;
    name: string;
    address: string;
    auto: boolean;
    last_error: string | null;
}

interface AgentItemRow {
    id: number;
    kind: string;
    name: string;
    artist_or_pkg: string;
    version: string;
    state: string;
    score: number;
    note: string;
}

interface AgentModelStatus {
    state: string;
    model: string;
    endpoint: string;
    ready: boolean;
    resources?: {
        mem_total_mb?: number;
        mem_avail_mb?: number;
        arch?: string;
        recommended_model?: string;
    };
    brain?: {
        music?: { yes: number; no: number };
        apps?: { yes: number; no: number };
    };
}

interface BotChannelRow {
    id: number;
    chat_id: string;
    title: string;
    invite_link: string;
    enabled: boolean;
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

interface DeviceBanRow {
    id: number;
    device_hash: string;
    reason: string;
    reverted_at: number | null;
}

interface ServerRankRow {
    server_id: number;
    server_name: string;
    server_type: string;
    total: number;
}

interface OrderRow {
    id: number;
    user_id: number;
    amount: number;
    status: string;
}

interface ProtocolEntry {
    type: string;
    label: string;
    category?: string;
}

interface Props {
    overview: Overview;
    users: AdminUser[];
    nodes: AdminNode[];
    groups: ServerGroup[];
    routes: ServerRoute[];
    tunnels: TunnelRow[];
    card_payments: CardPayment[];
    payments: PaymentGateway[];
    payment_health: PaymentHealth;
    payment_proxy: PaymentProxyInfo;
    coupons: Coupon[];
    giftcards: Giftcard[];
    products: Product[];
    stock_counts: Record<string, number>;
    deliveries: ProductDeliveryRow[];
    apps: AppRow[];
    banners: BannerRow[];
    music_sections: MusicSectionRow[];
    music_tracks: MusicTrackRow[];
    agent_sources: AgentSourceRow[];
    agent_items: AgentItemRow[];
    agent_model: AgentModelStatus;
    bot_channels: BotChannelRow[];
    notices: Notice[];
    articles: Article[];
    shared_devices: SharedDevice[];
    device_bans: DeviceBanRow[];
    server_rank: ServerRankRow[];
    secure_path: string;
    orders: OrderRow[];
    exchange_rate: number;
    protocol_list: ProtocolEntry[];
}

type AdminTab = 'overview' | 'users' | 'nodes' | 'finance' | 'store' | 'agents' | 'content' | 'settings';

export default function Admin({
    overview,
    users,
    nodes,
    groups,
    routes,
    tunnels,
    card_payments,
    payments,
    payment_health,
    payment_proxy,
    coupons,
    giftcards,
    products,
    stock_counts,
    deliveries,
    apps,
    banners,
    music_sections,
    music_tracks,
    agent_sources,
    agent_items,
    agent_model,
    bot_channels,
    notices,
    articles,
    shared_devices,
    device_bans,
    server_rank,
    secure_path,
    orders,
    exchange_rate,
    protocol_list,
}: Props) {
    const [tab, setTab] = useState<AdminTab>('overview');
    const activeTunnels = tunnels.filter((t) => t.detected);
    const pendingDeliveries = deliveries.filter((d) => d.status === 0);

    return (
        <Panel title="مدیریت کل ایربورد">
            <div className="intro">
                <div>
                    <h1>پنل مدیریت جامع ایربورد</h1>
                    <p>
                        مدیریت کاربران، ۲۵ پروتکل سرور و تانل، درگاه‌ها و پروکسی پرداخت، فروشگاه، اپ‌استور، موسیقی، هوش
                        مصنوعی و امنیت
                    </p>
                </div>
                <div className="flex gap-2 items-center flex-wrap">
                    <span className="badge">نرخ دلار: {money(exchange_rate)}</span>
                    <span className="badge" dir="ltr">
                        /api/v1/{secure_path}/*
                    </span>
                    <Link as="button" method="post" className="quiet" href="/admin/backup">
                        پشتیبان‌گیری فوری
                    </Link>
                </div>
            </div>

            <div className="tabs">
                {(
                    [
                        ['overview', 'نمای کلی'],
                        ['users', `کاربران (${number(users.length)})`],
                        ['nodes', `سرور، مسیر و تانل (${number(nodes.length)})`],
                        ['finance', `مالی و درگاه (${number(overview.pending_card_payments)})`],
                        ['store', `فروشگاه، اپ و موسیقی`],
                        ['agents', `هوش مصنوعی (${number(agent_items.length)})`],
                        ['content', 'اطلاعیه و آموزش'],
                        ['settings', 'تنظیمات، ربات و امنیت'],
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
                            <p>سلامت پرداخت</p>
                            <strong>{payment_health.healthy ? 'سالم' : 'نیاز به بررسی'}</strong>
                        </div>
                    </div>
                    <div className="grid-2">
                        <section className="box">
                            <h2>آخرین سفارش‌ها</h2>
                            {!orders.length && <p className="empty">سفارشی ثبت نشده است.</p>}
                            {orders.slice(0, 12).map((o) => (
                                <div className="row" key={o.id}>
                                    <strong>
                                        سفارش #{number(o.id)} · کاربر #{number(o.user_id)}
                                    </strong>
                                    <div className="flex gap-2 items-center">
                                        <strong>{money(o.amount)}</strong>
                                        <span className="badge">{o.status}</span>
                                    </div>
                                </div>
                            ))}
                        </section>
                        <section className="box">
                            <h2>پرمصرف‌ترین سرورهای امروز</h2>
                            {!server_rank.length && <p className="empty">امروز ترافیکی گزارش نشده است.</p>}
                            {server_rank.map((s) => (
                                <div className="row" key={s.server_id}>
                                    <div>
                                        <strong>{s.server_name || `سرور #${s.server_id}`}</strong>
                                        <p dir="ltr">{s.server_type}</p>
                                    </div>
                                    <span className="badge">{formatBytes(s.total)}</span>
                                </div>
                            ))}
                        </section>
                    </div>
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
                    <div className="grid gap-6">
                        <section className="box">
                            <h2>نودهای شبکه ({number(nodes.length)})</h2>
                            {!nodes.length && <p className="empty">نودی ثبت نشده است.</p>}
                            {nodes.map((n) => (
                                <div className="row" key={n.id}>
                                    <div>
                                        <strong>
                                            #{number(n.id)} · {n.name}
                                        </strong>
                                        <p dir="ltr">
                                            {n.protocol || n.type} · {n.host}:{n.port} · {n.network || 'tcp'} · ضریب{' '}
                                            {n.rate || '1'}x
                                        </p>
                                    </div>
                                    <div className="flex gap-2 items-center">
                                        <span className="badge">
                                            {n.tls === 2 ? 'REALITY' : n.tls === 1 ? 'TLS' : 'Plain'}
                                        </span>
                                        <Link
                                            as="button"
                                            method="post"
                                            className="quiet"
                                            href={`/admin/nodes/${n.id}/drop`}
                                        >
                                            حذف
                                        </Link>
                                    </div>
                                </div>
                            ))}
                        </section>

                        <section className="box">
                            <h2>گروه‌های سرور ({number(groups.length)})</h2>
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
                                    <Link
                                        as="button"
                                        method="post"
                                        className="quiet"
                                        href={`/admin/groups/${g.id}/drop`}
                                    >
                                        حذف
                                    </Link>
                                </div>
                            ))}

                            <h2 className="mt-6">قوانین مسیریابی و ACL ({number(routes.length)})</h2>
                            {!routes.length && <p className="empty">قانون مسیریابی ثبت نشده است.</p>}
                            {routes.map((r) => (
                                <div className="row" key={r.id}>
                                    <div>
                                        <strong>
                                            #{number(r.id)} · {r.remarks}
                                        </strong>
                                        <p dir="ltr">
                                            {r.action} {r.action_value ? `→ ${r.action_value}` : ''} · {r.match_rules}
                                        </p>
                                    </div>
                                    <Link
                                        as="button"
                                        method="post"
                                        className="quiet"
                                        href={`/admin/routes/${r.id}/drop`}
                                    >
                                        حذف
                                    </Link>
                                </div>
                            ))}

                            <h2 className="mt-6">تانل‌های Hedioum ({number(activeTunnels.length)})</h2>
                            {!activeTunnels.length && <p className="empty">تانلی ثبت نشده است.</p>}
                            {activeTunnels.map((t) => (
                                <div className="row" key={t.id}>
                                    <div>
                                        <strong>
                                            #{number(t.id)} · {t.name}
                                        </strong>
                                        <p dir="ltr">
                                            {t.direct} ↔ {t.tunnel}:{t.port}
                                        </p>
                                    </div>
                                    <div className="flex gap-2 items-center">
                                        <span className="badge">{t.is_on ? 'روی رله' : 'مستقیم'}</span>
                                        <Link
                                            as="button"
                                            method="post"
                                            className="quiet"
                                            href={`/admin/tunnels/${t.id}/toggle`}
                                        >
                                            تغییر مسیر
                                        </Link>
                                        <Link
                                            as="button"
                                            method="post"
                                            className="quiet"
                                            href={`/admin/tunnels/${t.id}/drop`}
                                        >
                                            لغو
                                        </Link>
                                    </div>
                                </div>
                            ))}
                        </section>
                    </div>

                    <div className="grid gap-6">
                        <section className="box">
                            <h2>افزودن نود پیشرفته (۲۵ پروتکل)</h2>
                            <Form action="/admin/nodes" method="post" resetOnSuccess>
                                {({ processing }) => (
                                    <>
                                        <label>
                                            پروتکل
                                            <select name="protocol" defaultValue={protocol_list[0]?.type || 'vless'}>
                                                {protocol_list.map((p) => (
                                                    <option key={p.type} value={p.type}>
                                                        {p.label} ({p.type})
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
                                            شناسه پلن پیش‌فرض
                                            <input name="plan_id" type="number" min={1} defaultValue={1} required />
                                        </label>
                                        <label>
                                            ترنسپورت (network)
                                            <select name="network" defaultValue="tcp">
                                                <option value="tcp">TCP</option>
                                                <option value="ws">WebSocket</option>
                                                <option value="grpc">gRPC</option>
                                                <option value="xhttp">XHTTP</option>
                                                <option value="httpupgrade">HTTPUpgrade</option>
                                            </select>
                                        </label>
                                        <label>
                                            امنیت TLS / REALITY
                                            <select name="tls" defaultValue="1">
                                                <option value="0">بدون TLS</option>
                                                <option value="1">TLS استاندارد</option>
                                                <option value="2">REALITY</option>
                                            </select>
                                        </label>
                                        <label>
                                            SNI / Server Name
                                            <input name="sni" dir="ltr" maxLength={253} />
                                        </label>
                                        <label>
                                            کلید عمومی REALITY (اختیاری)
                                            <input name="public_key" dir="ltr" maxLength={255} />
                                        </label>
                                        <label>
                                            Short ID (اختیاری)
                                            <input name="short_id" dir="ltr" maxLength={64} />
                                        </label>
                                        <label>
                                            Flow (مثلاً xtls-rprx-vision)
                                            <input name="flow" dir="ltr" maxLength={64} />
                                        </label>
                                        <label>
                                            ضریب ترافیک
                                            <input name="rate" dir="ltr" defaultValue="1" maxLength={32} />
                                        </label>
                                        <label>
                                            شناسه‌های گروه (با کاما جدا شود، مثلاً 1,2)
                                            <input name="group_ids" dir="ltr" maxLength={200} />
                                        </label>
                                        <label>
                                            تنظیمات اختصاصی پروتکل (JSON اختیاری)
                                            <textarea name="protocol_settings" dir="ltr" rows={2} maxLength={4000} />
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

                            <h2 className="mt-6">افزودن قانون مسیریابی</h2>
                            <Form action="/admin/routes" method="post" resetOnSuccess>
                                {({ processing }) => (
                                    <>
                                        <label>
                                            عنوان قانون
                                            <input name="remarks" required maxLength={120} />
                                        </label>
                                        <label>
                                            الگوهای دامنه/آی‌پی (خط به خط یا با کاما)
                                            <textarea
                                                name="match_rules"
                                                dir="ltr"
                                                rows={2}
                                                placeholder="geosite:ir,*.ir"
                                                required
                                                maxLength={2000}
                                            />
                                        </label>
                                        <label>
                                            عملیات
                                            <select name="action" defaultValue="block">
                                                <option value="block">مسدودسازی (block)</option>
                                                <option value="dns">تغییر DNS (dns)</option>
                                                <option value="direct">مستقیم (direct)</option>
                                            </select>
                                        </label>
                                        <label>
                                            مقدار عملیات (اختیاری)
                                            <input name="action_value" dir="ltr" maxLength={255} />
                                        </label>
                                        <button disabled={processing}>ثبت قانون</button>
                                    </>
                                )}
                            </Form>

                            <h2 className="mt-6">ثبت تانل رله روی نود</h2>
                            <Form action="/admin/tunnels" method="post" resetOnSuccess>
                                {({ processing }) => (
                                    <>
                                        <label>
                                            شناسه نود
                                            <input
                                                name="node_id"
                                                type="number"
                                                min={1}
                                                defaultValue={nodes[0]?.id || 1}
                                                required
                                            />
                                        </label>
                                        <label>
                                            آدرس مستقیم سرور خارج
                                            <input name="direct_host" dir="ltr" required maxLength={253} />
                                        </label>
                                        <label>
                                            آی‌پی یا دامنه تانل ایران
                                            <input name="tunnel_ip" dir="ltr" required maxLength={253} />
                                        </label>
                                        <button disabled={processing}>اتصال تانل</button>
                                    </>
                                )}
                            </Form>
                        </section>
                    </div>
                </div>
            )}

            {tab === 'finance' && (
                <div className="columns">
                    <div className="grid gap-6">
                        <section className="box">
                            <div className="row">
                                <div>
                                    <h2>سلامت پرداخت و پروکسی ایران</h2>
                                    <p>
                                        پروکسی: {payment_proxy.enabled ? `فعال (${payment_proxy.url})` : 'غیرفعال'} ·
                                        معلق: {number(payment_health.pending_tracks)} · فرسوده:{' '}
                                        {number(payment_health.stale_tracks)}
                                    </p>
                                </div>
                                <div className="flex gap-2 flex-wrap">
                                    <Link
                                        as="button"
                                        method="post"
                                        className="quiet"
                                        href="/admin/payments/proxy-check"
                                    >
                                        تست پروکسی پرداخت
                                    </Link>
                                    <Link
                                        as="button"
                                        method="post"
                                        className="quiet"
                                        href="/admin/payments/check-pending"
                                    >
                                        استعلام معلق‌ها
                                    </Link>
                                </div>
                            </div>

                            <h2 className="mt-6">رسیدهای کارت‌به‌کارت ({number(card_payments.length)})</h2>
                            {!card_payments.length && <p className="empty">تراکنش کارت‌به‌کارتی ثبت نشده است.</p>}
                            {card_payments.map((cp) => (
                                <div className="row" key={cp.id}>
                                    <div>
                                        <strong dir="ltr">{cp.trade_no}</strong>
                                        <p>
                                            کاربر #{number(cp.user_id)} · مبلغ مورد انتظار: {money(cp.expected_amount)}{' '}
                                            {cp.paid_amount ? ` · واریزی: ${money(cp.paid_amount)}` : ''}
                                            {cp.tracking_number ? ` · پیگیری: ${cp.tracking_number}` : ''}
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

                            <h2 className="mt-6">درگاه‌های پرداخت ({number(payments.length)})</h2>
                            {!payments.length && <p className="empty">درگاهی تعریف نشده است.</p>}
                            {payments.map((pm) => (
                                <div className="row" key={pm.id}>
                                    <div>
                                        <strong>{pm.name}</strong>
                                        <p dir="ltr">
                                            {pm.payment} · {pm.uuid}
                                        </p>
                                    </div>
                                    <Link
                                        as="button"
                                        method="post"
                                        className="quiet"
                                        href={`/admin/payments/${pm.id}/drop`}
                                    >
                                        حذف
                                    </Link>
                                </div>
                            ))}
                        </section>
                    </div>

                    <div className="grid gap-6">
                        <section className="box">
                            <h2>افزودن درگاه پرداخت</h2>
                            <Form action="/admin/payments" method="post" resetOnSuccess>
                                {({ processing }) => (
                                    <>
                                        <label>
                                            نام نمایشی
                                            <input name="name" defaultValue="زیبال" required maxLength={80} />
                                        </label>
                                        <label>
                                            نوع درگاه
                                            <select name="payment" defaultValue="ZibalPayment">
                                                <option value="ZibalPayment">زیبال (ZibalPayment)</option>
                                                <option value="Card2Card">کارت‌به‌کارت (Card2Card)</option>
                                            </select>
                                        </label>
                                        <label>
                                            تنظیمات JSON (مثلاً {'{"merchant":"zibal"}'})
                                            <input
                                                name="config_json"
                                                dir="ltr"
                                                defaultValue='{"merchant":"zibal"}'
                                                maxLength={2000}
                                            />
                                        </label>
                                        <label>
                                            دامنه بازگشت (اختیاری)
                                            <input name="notify_domain" dir="ltr" maxLength={253} />
                                        </label>
                                        <button disabled={processing}>ثبت درگاه</button>
                                    </>
                                )}
                            </Form>
                        </section>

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
                            {coupons.slice(0, 6).map((c) => (
                                <div className="row" key={c.id}>
                                    <span dir="ltr">
                                        {c.code} ({number(c.value)}%)
                                    </span>
                                    <Link
                                        as="button"
                                        method="post"
                                        className="quiet"
                                        href={`/admin/coupons/${c.id}/drop`}
                                    >
                                        حذف
                                    </Link>
                                </div>
                            ))}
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
                            {giftcards.slice(0, 6).map((g) => (
                                <div className="row" key={g.id}>
                                    <strong dir="ltr">{g.code}</strong>
                                    <div className="flex gap-2 items-center">
                                        <span className="badge">
                                            {g.name} ({number(g.used_count)})
                                        </span>
                                        <Link
                                            as="button"
                                            method="post"
                                            className="quiet"
                                            href={`/admin/giftcards/${g.id}/drop`}
                                        >
                                            حذف
                                        </Link>
                                    </div>
                                </div>
                            ))}
                        </section>
                    </div>
                </div>
            )}

            {tab === 'store' && (
                <div className="columns">
                    <div className="grid gap-6">
                        <section className="box">
                            <h2>محصولات دیجیتال ({number(products.length)})</h2>
                            {!products.length && <p className="empty">محصولی ثبت نشده است.</p>}
                            {products.map((p) => (
                                <div className="row" key={p.id}>
                                    <div>
                                        <strong>
                                            #{number(p.id)} · {p.name}
                                        </strong>
                                        <p>
                                            {p.category} · {p.delivery_mode} · موجودی انبار:{' '}
                                            {number(stock_counts[String(p.id)] ?? 0)}
                                        </p>
                                    </div>
                                    <strong>{money(p.price)}</strong>
                                </div>
                            ))}

                            {pendingDeliveries.length > 0 && (
                                <>
                                    <h2 className="mt-6">
                                        تحویل‌های دستی در انتظار ({number(pendingDeliveries.length)})
                                    </h2>
                                    {pendingDeliveries.map((d) => (
                                        <div className="box mt-3" key={d.id}>
                                            <p>
                                                تحویل #{number(d.id)} · سفارش #{number(d.order_id)} · کاربر #
                                                {number(d.user_id)}
                                            </p>
                                            <Form action={`/admin/deliveries/${d.id}/deliver`} method="post">
                                                {({ processing }) => (
                                                    <>
                                                        <label>
                                                            اطلاعات تحویل (ایمیل / کد)
                                                            <input name="account" dir="ltr" required maxLength={2000} />
                                                        </label>
                                                        <label>
                                                            رمز یا کلید محرمانه (اختیاری)
                                                            <input name="secret" dir="ltr" maxLength={2000} />
                                                        </label>
                                                        <button disabled={processing}>
                                                            ارسال رمزنگاری‌شده به کاربر
                                                        </button>
                                                    </>
                                                )}
                                            </Form>
                                        </div>
                                    ))}
                                </>
                            )}
                        </section>

                        <section className="box">
                            <h2>
                                اپ‌استور ({number(apps.length)} اپ / {number(banners.length)} بنر)
                            </h2>
                            {apps.map((a) => (
                                <div className="row" key={a.id}>
                                    <div>
                                        <strong>{a.name}</strong>
                                        <p dir="ltr">
                                            {a.category} · v{a.version || '1.0'}
                                        </p>
                                    </div>
                                    <Link as="button" method="post" className="quiet" href={`/admin/apps/${a.id}/drop`}>
                                        حذف
                                    </Link>
                                </div>
                            ))}
                            {banners.map((b) => (
                                <div className="row" key={b.id}>
                                    <span>بنر: {b.title}</span>
                                    <Link
                                        as="button"
                                        method="post"
                                        className="quiet"
                                        href={`/admin/banners/${b.id}/drop`}
                                    >
                                        حذف
                                    </Link>
                                </div>
                            ))}

                            <h2 className="mt-6">
                                کتابخانه موسیقی ({number(music_sections.length)} بخش / {number(music_tracks.length)}{' '}
                                قطعه)
                            </h2>
                            {music_tracks.slice(0, 12).map((t) => (
                                <div className="row" key={t.id}>
                                    <div>
                                        <strong>{t.title}</strong>
                                        <p>
                                            {t.artist || 'ناشناس'} · {t.format}
                                        </p>
                                    </div>
                                    <Link
                                        as="button"
                                        method="post"
                                        className="quiet"
                                        href={`/admin/music/tracks/${t.id}/drop`}
                                    >
                                        حذف
                                    </Link>
                                </div>
                            ))}
                        </section>
                    </div>

                    <div className="grid gap-6">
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
                                            <textarea name="description" rows={2} maxLength={1000} />
                                        </label>
                                        <button disabled={processing}>ثبت محصول</button>
                                    </>
                                )}
                            </Form>

                            <h2 className="mt-6">ورود گروهی موجودی انبار (رمزنگاری AES)</h2>
                            <Form action="/admin/products/stock" method="post" resetOnSuccess>
                                {({ processing }) => (
                                    <>
                                        <label>
                                            شناسه محصول
                                            <input
                                                name="product_id"
                                                type="number"
                                                min={1}
                                                defaultValue={products[0]?.id || 1}
                                                required
                                            />
                                        </label>
                                        <label>
                                            آیتم‌ها (هر خط یک مورد؛ جداشده با | یا :)
                                            <textarea
                                                name="raw"
                                                dir="ltr"
                                                rows={3}
                                                placeholder="user1@ex.com|pass123"
                                                required
                                                maxLength={20000}
                                            />
                                        </label>
                                        <button disabled={processing}>افزودن به انبار</button>
                                    </>
                                )}
                            </Form>
                        </section>

                        <section className="box">
                            <h2>افزودن اپلیکیشن به اپ‌استور</h2>
                            <Form action="/admin/apps" method="post" resetOnSuccess>
                                {({ processing }) => (
                                    <>
                                        <label>
                                            نام اپلیکیشن
                                            <input name="name" required maxLength={80} />
                                        </label>
                                        <label>
                                            پلتفرم
                                            <select name="category" defaultValue="android">
                                                <option value="android">اندروید</option>
                                                <option value="windows">ویندوز</option>
                                                <option value="ios">آیفون</option>
                                                <option value="macos">مک</option>
                                            </select>
                                        </label>
                                        <label>
                                            لینک دانلود HTTPS
                                            <input name="download_url" dir="ltr" required maxLength={1000} />
                                        </label>
                                        <label>
                                            نسخه
                                            <input name="version" dir="ltr" defaultValue="1.0.0" maxLength={40} />
                                        </label>
                                        <label>
                                            توضیحات
                                            <input name="description" maxLength={1000} />
                                        </label>
                                        <button disabled={processing}>ثبت اپلیکیشن</button>
                                    </>
                                )}
                            </Form>

                            <h2 className="mt-6">افزودن بنر اپ‌استور</h2>
                            <Form action="/admin/banners" method="post" resetOnSuccess>
                                {({ processing }) => (
                                    <>
                                        <label>
                                            عنوان بنر
                                            <input name="title" required maxLength={120} />
                                        </label>
                                        <label>
                                            آدرس تصویر
                                            <input name="image_url" dir="ltr" required maxLength={1000} />
                                        </label>
                                        <label>
                                            لینک کلیک (اختیاری)
                                            <input name="link_url" dir="ltr" maxLength={1000} />
                                        </label>
                                        <button disabled={processing}>ثبت بنر</button>
                                    </>
                                )}
                            </Form>

                            <h2 className="mt-6">بخش جدید موسیقی و استریم خارجی</h2>
                            <Form action="/admin/music/sections" method="post" resetOnSuccess>
                                {({ processing }) => (
                                    <>
                                        <label>
                                            نام بخش موسیقی
                                            <input name="name" required maxLength={80} />
                                        </label>
                                        <label>
                                            آیکون (اختیاری)
                                            <input name="icon" dir="ltr" defaultValue="music" maxLength={32} />
                                        </label>
                                        <button disabled={processing}>ایجاد بخش</button>
                                    </>
                                )}
                            </Form>

                            <Form action="/admin/music/stream" method="post" resetOnSuccess className="mt-4">
                                {({ processing }) => (
                                    <>
                                        <label>
                                            عنوان قطعه استریم
                                            <input name="title" required maxLength={120} />
                                        </label>
                                        <label>
                                            خواننده
                                            <input name="artist" maxLength={120} />
                                        </label>
                                        <label>
                                            لینک استریم HTTPS (MP3/M4A)
                                            <input name="stream_url" dir="ltr" required maxLength={1000} />
                                        </label>
                                        <button disabled={processing}>افزودن قطعه</button>
                                    </>
                                )}
                            </Form>
                        </section>
                    </div>
                </div>
            )}

            {tab === 'agents' && (
                <div className="columns">
                    <div className="grid gap-6">
                        <section className="box">
                            <h2>منابع خزش هوشمند ({number(agent_sources.length)})</h2>
                            {!agent_sources.length && <p className="empty">منبعی تعریف نشده است.</p>}
                            {agent_sources.map((src) => (
                                <div className="row" key={src.id}>
                                    <div>
                                        <strong>
                                            {src.name} ({src.kind})
                                        </strong>
                                        <p dir="ltr">{src.address}</p>
                                        {src.last_error && <p>{src.last_error}</p>}
                                    </div>
                                    <Link
                                        as="button"
                                        method="post"
                                        className="quiet"
                                        href={`/admin/agents/sources/${src.id}/run`}
                                    >
                                        اسکن اکنون
                                    </Link>
                                </div>
                            ))}

                            <h2 className="mt-6">صف بررسی موارد کشف‌شده ({number(agent_items.length)})</h2>
                            {!agent_items.length && <p className="empty">موردی در صف نیست.</p>}
                            {agent_items.slice(0, 20).map((it) => (
                                <div className="row" key={it.id}>
                                    <div>
                                        <strong>
                                            {it.name} {it.version ? `v${it.version}` : ''}
                                        </strong>
                                        <p>
                                            {it.kind} · امتیاز مغز: {number(it.score)} · {it.note || it.artist_or_pkg}
                                        </p>
                                    </div>
                                    <div className="flex gap-2 items-center flex-wrap">
                                        <span className="badge">{it.state}</span>
                                        {it.state === 'waiting' && (
                                            <>
                                                <Link
                                                    as="button"
                                                    method="post"
                                                    href={`/admin/agents/items/${it.id}/accept`}
                                                >
                                                    تأیید و انتشار
                                                </Link>
                                                <Link
                                                    as="button"
                                                    method="post"
                                                    className="quiet"
                                                    href={`/admin/agents/items/${it.id}/refuse`}
                                                >
                                                    رد
                                                </Link>
                                            </>
                                        )}
                                    </div>
                                </div>
                            ))}
                        </section>
                    </div>

                    <div className="grid gap-6">
                        <section className="box">
                            <h2>مدل محلی هوش مصنوعی (Qwen3 / llama-server)</h2>
                            <p>
                                وضعیت: <strong>{agent_model.state}</strong> · مدل: <strong>{agent_model.model}</strong>{' '}
                                · رم میزبان: {number(agent_model.resources?.mem_avail_mb ?? 0)} /{' '}
                                {number(agent_model.resources?.mem_total_mb ?? 0)} MB (پیشنهاد:{' '}
                                {agent_model.resources?.recommended_model ?? 'qwen3-0.6b'})
                            </p>
                            <p>
                                یادگیری مغز موسیقی: +{number(agent_model.brain?.music?.yes ?? 0)} / -
                                {number(agent_model.brain?.music?.no ?? 0)} · اپ‌ها: +
                                {number(agent_model.brain?.apps?.yes ?? 0)} / -
                                {number(agent_model.brain?.apps?.no ?? 0)}
                            </p>
                            <Form action="/admin/agents/model" method="post">
                                {({ processing }) => (
                                    <>
                                        <label>
                                            عملیات
                                            <select name="action" defaultValue="configure">
                                                <option value="configure">پیکربندی و فعال‌سازی</option>
                                                <option value="ready">آماده (ready)</option>
                                                <option value="disable">غیرفعال‌سازی</option>
                                            </select>
                                        </label>
                                        <label>
                                            مدل Qwen3
                                            <select name="model" defaultValue={agent_model.model || 'auto'}>
                                                <option value="auto">خودکار (auto)</option>
                                                <option value="qwen3-0.6b">qwen3-0.6b</option>
                                                <option value="qwen3-1.7b">qwen3-1.7b</option>
                                                <option value="qwen3-4b">qwen3-4b</option>
                                            </select>
                                        </label>
                                        <label>
                                            آدرس OpenAI-compatible Endpoint (مثلاً
                                            http://127.0.0.1:8080/v1/chat/completions)
                                            <input
                                                name="endpoint"
                                                dir="ltr"
                                                defaultValue={agent_model.endpoint || ''}
                                                maxLength={500}
                                            />
                                        </label>
                                        <button disabled={processing}>ذخیره تنظیمات مدل</button>
                                    </>
                                )}
                            </Form>
                        </section>

                        <section className="box">
                            <h2>افزودن منبع خزش جدید</h2>
                            <Form action="/admin/agents/sources" method="post" resetOnSuccess>
                                {({ processing }) => (
                                    <>
                                        <label>
                                            نوع منبع
                                            <select name="kind" defaultValue="apps">
                                                <option value="apps">اپ‌استور (APK/EXE/MSI)</option>
                                                <option value="music">موسیقی (MP3/M4A)</option>
                                            </select>
                                        </label>
                                        <label>
                                            نام منبع
                                            <input name="name" required maxLength={120} />
                                        </label>
                                        <label>
                                            نشانی اینترنتی صفحه یا فید HTTPS
                                            <input name="address" dir="ltr" required maxLength={1000} />
                                        </label>
                                        <label>
                                            کلمات کلیدی مورد نظر (اختیاری)
                                            <input name="wanted" maxLength={255} />
                                        </label>
                                        <button disabled={processing}>ثبت منبع</button>
                                    </>
                                )}
                            </Form>
                        </section>
                    </div>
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
                        {notices.slice(0, 8).map((n) => (
                            <div className="row mt-3" key={n.id}>
                                <strong>{n.title}</strong>
                                <Link as="button" method="post" className="quiet" href={`/admin/notices/${n.id}/drop`}>
                                    حذف
                                </Link>
                            </div>
                        ))}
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
                        {articles.slice(0, 8).map((a) => (
                            <div className="row mt-3" key={a.id}>
                                <span>
                                    {a.category} · {a.title}
                                </span>
                                <Link
                                    as="button"
                                    method="post"
                                    className="quiet"
                                    href={`/admin/knowledge/${a.id}/drop`}
                                >
                                    حذف
                                </Link>
                            </div>
                        ))}
                    </section>
                </div>
            )}

            {tab === 'settings' && (
                <div className="grid-2">
                    <section className="box">
                        <h2>تنظیمات سیستم و مسیر امن ادمین</h2>
                        <p>
                            مسیر فعال API مدیریت: <strong dir="ltr">/api/v1/{secure_path}/*</strong> (کلید{' '}
                            <code>secure_path</code>)
                        </p>
                        <Form action="/admin/settings" method="post" resetOnSuccess>
                            {({ processing, recentlySuccessful }) => (
                                <>
                                    <label>
                                        کلید تنظیم (secure_path، payment_proxy_enable، payment_proxy_url، mirror_secret،
                                        telegram_bot_token، app_name، loyalty_enable)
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

                        <h2 className="mt-6">کانال‌های عضویت اجباری ربات تلگرام ({number(bot_channels.length)})</h2>
                        {!bot_channels.length && <p className="empty">کانال اجباری تعریف نشده است.</p>}
                        {bot_channels.map((ch) => (
                            <div className="row" key={ch.id}>
                                <div>
                                    <strong>{ch.title}</strong>
                                    <p dir="ltr">{ch.chat_id}</p>
                                </div>
                                <Link
                                    as="button"
                                    method="post"
                                    className="quiet"
                                    href={`/admin/bot-channels/${ch.id}/drop`}
                                >
                                    حذف
                                </Link>
                            </div>
                        ))}
                        <Form action="/admin/bot-channels" method="post" resetOnSuccess className="mt-3">
                            {({ processing }) => (
                                <>
                                    <label>
                                        شناسه کانال (مثلاً @mychannel یا -100123456)
                                        <input name="chat_id" dir="ltr" required maxLength={80} />
                                    </label>
                                    <label>
                                        عنوان نمایشی
                                        <input name="title" required maxLength={120} />
                                    </label>
                                    <label>
                                        لینک دعوت (اختیاری)
                                        <input name="invite_link" dir="ltr" maxLength={500} />
                                    </label>
                                    <button disabled={processing}>افزودن کانال اجباری</button>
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

                        <h2 className="mt-6">مسدودسازی دستگاه</h2>
                        <Form action="/admin/devices/ban" method="post" resetOnSuccess>
                            {({ processing }) => (
                                <>
                                    <label>
                                        هش شناسه دستگاه
                                        <input name="hash" dir="ltr" required maxLength={128} />
                                    </label>
                                    <label>
                                        دلیل مسدودی
                                        <input name="reason" defaultValue="اشتراک‌گذاری غیرمجاز" maxLength={255} />
                                    </label>
                                    <button disabled={processing}>مسدود کردن دستگاه و حساب‌ها</button>
                                </>
                            )}
                        </Form>

                        <h2 className="mt-6">تاریخچه مسدودی دستگاه ({number(device_bans.length)})</h2>
                        {device_bans.slice(0, 10).map((b) => (
                            <div className="row" key={b.id}>
                                <div>
                                    <strong dir="ltr">{b.device_hash}</strong>
                                    <p>{b.reason}</p>
                                </div>
                                {b.reverted_at ? (
                                    <span className="badge">لغوشده</span>
                                ) : (
                                    <Link
                                        as="button"
                                        method="post"
                                        className="quiet"
                                        href={`/admin/devices/bans/${b.id}/revert`}
                                    >
                                        بازگردانی
                                    </Link>
                                )}
                            </div>
                        ))}
                    </section>
                </div>
            )}
        </Panel>
    );
}
