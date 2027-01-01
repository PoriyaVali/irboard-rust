import type { PackageModel } from '../../packages';

export type AdminTabKey =
    | 'overview'
    | 'users'
    | 'plans'
    | 'nodes'
    | 'finance'
    | 'store'
    | 'agents'
    | 'content'
    | 'logs'
    | 'settings';

export interface Overview {
    total_users: number;
    active_subscriptions: number;
    online_user?: number;
    day_register_total?: number;
    month_register_total: number;
    month_income: number;
    last_month_income?: number;
    day_income: number;
    paid_orders: number;
    open_tickets: number;
    pending_card_payments: number;
    commission_pending_total?: number;
    commission_month_payout?: number;
}

export interface SystemStatus {
    schedule: boolean;
    schedule_last_heartbeat: number | null;
    horizon: boolean;
    engine: string;
    version: string;
    time: number;
    failed_jobs: number;
    queue_depths: { default: number; high: number };
    log_counts: { audit_logs: number; mail_logs: number };
    logging: {
        level: string;
        format: string;
        channels: string[];
        days: number;
        path: string;
    };
    stack: {
        database: string;
        sqlite_journal_mode: string;
        cache: string;
        session: string;
        queue: string;
        redis_connections: string[];
        redis_ok: boolean | null;
    };
}

export interface AdminUser {
    id: number;
    name: string;
    email: string;
    balance: number;
    banned: boolean;
    is_staff: boolean;
    is_admin?: boolean;
    discount?: number;
    device_limit?: number;
    speed_limit?: number;
    remarks?: string;
    loyalty_points: number;
    device_count: number;
    plan_id?: number | null;
    quota_bytes?: number;
    used_bytes?: number;
    expired_at?: number | null;
    created_at?: number;
}

export interface StaffRow {
    id: number;
    name: string;
    email: string;
    is_admin: boolean;
    is_staff: boolean;
    discount: number;
    sub_users: number;
    balance: number;
}

export interface AdminPlan {
    id: number;
    name: string;
    quota_gib?: number;
    transfer_enable?: number;
    months?: number;
    price?: number;
    enabled?: boolean;
    show?: boolean;
    renew?: boolean;
    month_price?: number | null;
    quarter_price?: number | null;
    half_year_price?: number | null;
    year_price?: number | null;
    onetime_price?: number | null;
    reset_price?: number | null;
    capacity_limit?: number | null;
    speed_limit?: number | null;
    device_limit?: number | null;
    group_id?: number | null;
    content?: string;
    subscriber_count?: number;
}

export type QuotaType = 'unknown' | 'finite_total' | 'unlimited_fup';
export type PackagePeriod = 'month_price' | 'quarter_price' | 'half_year_price' | 'year_price';

/** The price of a plan for one period, and why it cannot be a reference for packages. */
export interface PackageOffer {
    period: PackagePeriod;
    price_usd: number | null;
    price_toman: number | null;
    reasons: string[];
}

/** What tailored packages are priced by. */
export interface CustomPlanConfig {
    settings_revision: string;
    source_revision: string;
    configuration: {
        enabled: boolean;
        references: Array<{ plan_id: number; period: PackagePeriod }>;
    };
    candidates: Array<{
        plan_id: number;
        plan_name: string;
        volume_gb: number;
        quota_type: QuotaType;
        periods: PackageOffer[];
    }>;
    validation: { errors: Array<{ code: string; plan_id?: number; period?: PackagePeriod }> };
    preview: { enabled: false } | { enabled: true; model: PackageModel; exchange_rate: number };
}

export interface AdminNode {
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
    online_count?: number;
    load_status?: string;
}

export interface ServerGroup {
    id: number;
    name: string;
    addon_enabled: boolean;
    price_per_gb: number;
    addon_note?: string;
}

export interface GroupUsageRow {
    id: number;
    user_id: number;
    email: string;
    group_name: string;
    bytes: number;
    charged: number;
    day: number;
}

export interface ServerRoute {
    id: number;
    remarks: string;
    match_rules: string;
    action: string;
    action_value: string | null;
}

export interface TunnelRow {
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

export interface AdminOrder {
    id: number;
    user_id: number;
    email: string;
    plan_id: number;
    name: string;
    trade_no: string;
    period: string;
    amount: number;
    status: string;
    created_at: number;
}

export interface CardPayment {
    id: number;
    trade_no: string;
    user_id: number;
    email?: string;
    expected_amount: number;
    paid_amount: number | null;
    status: string;
    status_label: string;
    duplicate_warning: boolean;
    tracking_number: string | null;
    reject_reason?: string | null;
    has_receipt?: boolean;
}

export interface CardStats {
    pending: number;
    claimed: number;
    verified: number;
    rejected: number;
    total_verified_amount: number;
}

export interface PaymentGateway {
    id: number;
    uuid: string;
    payment: string;
    name: string;
    enable: boolean;
    handling_fee_fixed: number | null;
    handling_fee_percent: string | null;
    notify_domain: string | null;
    notify_url?: string;
    /** Missing for a gateway this panel cannot use. */
    form: PaymentForm | null;
}

export type PaymentForm = Record<string, { label: string; description: string; value?: string | number }>;

export interface PaymentHealth {
    pending_tracks: number;
    stale_tracks: number;
    pending_cards: number;
    healthy: boolean;
}

export interface PaymentProxyInfo {
    enabled: boolean;
    url: string;
    has_secret: boolean;
}

export interface Coupon {
    id: number;
    code: string;
    name: string;
    value: number;
    used_count: number;
    show?: boolean;
}

export interface Giftcard {
    id: number;
    code: string;
    name: string;
    card_type: number;
    value: number;
    used_count: number;
}

export interface AdminProduct {
    id: number;
    name: string;
    price: number;
    delivery: 'stock' | 'unlimited' | 'manual';
    stock: { available: number };
    /** Buyers who have paid and not received anything yet. */
    waiting: number;
    show: boolean;
}

/** A paid order that waits for an administrator to fill it in. */
export interface AdminDelivery {
    id: number;
    trade_no: string | null;
    email: string | null;
    product_id: number;
    product: string | null;
    fields: { key: string; label: string }[];
}

export interface AdminAppItem {
    id: number;
    name: string;
    category: string;
    version: string;
    download_url: string;
}

export interface AdminBanner {
    id: number;
    title: string;
    image_url: string;
    link_url: string | null;
}

export interface MusicSettings {
    enabled: boolean;
    daily_limit: number;
    active_only: boolean;
    hosts: string[];
    rev: string;
}

export interface MusicSection {
    id: number;
    name: string;
    icon: string;
}

export interface MusicSectionLink {
    id: number;
    section_id: number;
    track_id: number;
}

export interface MusicTrack {
    id: number;
    title: string;
    artist: string;
    format: string;
    play_count: number;
}

export interface AgentSource {
    id: number;
    kind: string;
    name: string;
    address: string;
    enabled: boolean;
    auto: boolean;
    every: number;
    last_error: string | null;
}

export interface AgentItem {
    id: number;
    source_id: number;
    kind: string;
    name: string;
    url: string;
    state: string;
    score: number;
}

export interface AgentModel {
    selected?: string;
    endpoint?: string;
    status?: string;
    [key: string]: unknown;
}

export interface AdminNotice {
    id: number;
    title: string;
    content: string;
    show: boolean;
}

export interface AdminArticle {
    id: number;
    category: string;
    title: string;
    body: string;
    show: boolean;
}

export interface AdminTicket {
    id: number;
    user_id: number;
    email: string;
    subject: string;
    level: number;
    closed: boolean;
    message_count: number;
    last_message: string;
    created_at: number;
}

export interface BotTextRow {
    id: number;
    platform: string;
    title: string;
    body: string;
    download_url?: string | null;
}

export interface SmartBotInfo {
    send_credentials: boolean;
    notify_all_admins: boolean;
    backup_all_admins: boolean;
    texts: BotTextRow[];
}

export interface BotChannel {
    id: number;
    chat_id: string;
    title: string;
    invite_link: string;
    enabled: boolean;
}

export interface SharedDevice {
    hash: string;
    count: number;
    users?: Array<{ user_id: number; email?: string }>;
}

export interface DeviceBan {
    id: number;
    hash: string;
    reason: string;
    reverted_at: number | null;
}

export interface UserNetworkRow {
    id: number;
    user_id: number;
    device_hash: string;
    transport: string;
    operator: string;
    network_name: string;
    asn: string;
    seen_at: number;
}

export interface RankRow {
    name?: string;
    server_name?: string;
    email?: string;
    user_id?: number;
    u?: number;
    d?: number;
    total?: number;
    [key: string]: unknown;
}

export interface SystemLogRow {
    id: number;
    user_id: number | null;
    level: string;
    channel: string;
    title: string;
    host: string;
    method: string;
    uri: string;
    ip: string;
    status: number;
    detail: string;
    data: string;
    context: string;
    created_at: number;
    created_at_iso: string;
}

export interface MailLogRow {
    id: number;
    email: string;
    subject: string;
    template: string;
    error: string | null;
    created_at: number;
    created_at_iso: string;
}

export interface PagedResult<T> {
    data: T[];
    total: number;
    current: number;
    page_size: number;
}

export interface LogFilesInfo {
    directory: string;
    files: Array<{ name: string; size: number; modified: number }>;
    active: string | null;
    lines: string[];
}

export interface LogFilters {
    level: string;
    channel: string;
    search: string;
    mail_status: string;
    mail_search: string;
    log_file: string;
}

export interface ProtocolInfo {
    name?: string;
    key?: string;
    label?: string;
    [key: string]: unknown;
}

export interface AdminProps {
    active_tab?: string;
    overview: Overview;
    system_status: SystemStatus;
    users: AdminUser[];
    staff_tree: StaffRow[];
    plans: AdminPlan[];
    custom_plan: CustomPlanConfig;
    custom_plan_reasons: Record<string, string>;
    nodes: AdminNode[];
    groups: ServerGroup[];
    group_usage: GroupUsageRow[];
    routes: ServerRoute[];
    tunnels: TunnelRow[];
    card_payments: CardPayment[];
    card_stats: CardStats;
    coupons: Coupon[];
    giftcards: Giftcard[];
    products: AdminProduct[];
    deliveries: AdminDelivery[];
    apps: AdminAppItem[];
    banners: AdminBanner[];
    music_settings: MusicSettings;
    music_sections: MusicSection[];
    music_section_links: MusicSectionLink[];
    music_tracks: MusicTrack[];
    agent_sources: AgentSource[];
    agent_items: AgentItem[];
    agent_model: AgentModel;
    notices: AdminNotice[];
    articles: AdminArticle[];
    payments: PaymentGateway[];
    payment_forms: Record<string, PaymentForm>;
    payment_health: PaymentHealth;
    payment_proxy: PaymentProxyInfo;
    bot_channels: BotChannel[];
    smartbot: SmartBotInfo;
    shared_devices: SharedDevice[];
    device_bans: DeviceBan[];
    user_networks: UserNetworkRow[];
    server_rank: RankRow[];
    server_last_rank: RankRow[];
    user_rank: RankRow[];
    secure_path: string;
    orders: AdminOrder[];
    tickets: AdminTicket[];
    system_logs: PagedResult<SystemLogRow>;
    mail_logs: PagedResult<MailLogRow>;
    log_files: LogFilesInfo;
    log_filters: LogFilters;
    config: Record<string, unknown>;
    exchange_rate: number;
    protocol_list: ProtocolInfo[] | { protocols?: ProtocolInfo[] };
}

export function extractProtocols(input: AdminProps['protocol_list']): Array<{ value: string; label: string }> {
    const raw = Array.isArray(input) ? input : (input?.protocols ?? []);
    if (!raw.length) {
        return [
            { value: 'vless', label: 'VLESS' },
            { value: 'vmess', label: 'VMess' },
            { value: 'trojan', label: 'Trojan' },
            { value: 'shadowsocks', label: 'Shadowsocks' },
            { value: 'hysteria2', label: 'Hysteria2' },
            { value: 'tuic', label: 'TUIC' },
        ];
    }
    return raw.map((p) => {
        const val = String(p.key ?? p.name ?? 'vless');
        const lbl = String(p.label ?? p.name ?? val);
        return { value: val, label: lbl };
    });
}
