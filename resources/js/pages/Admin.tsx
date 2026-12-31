import { usePage } from '@inertiajs/react';
import { useState } from 'react';
import { number, Panel, useAdminBasePath, useCurrency } from '../Panel';
import { AgentsTab } from '../components/admin/AgentsTab';
import { ContentTicketsTab } from '../components/admin/ContentTicketsTab';
import { FinanceTab } from '../components/admin/FinanceTab';
import { LogsTab } from '../components/admin/LogsTab';
import { NodesTab } from '../components/admin/NodesTab';
import { OverviewTab } from '../components/admin/OverviewTab';
import { PlansTab } from '../components/admin/PlansTab';
import { SettingsSecurityTab } from '../components/admin/SettingsSecurityTab';
import { StoreTab } from '../components/admin/StoreTab';
import { UsersTab } from '../components/admin/UsersTab';
import type { AdminProps, AdminTabKey } from '../components/admin/AdminTypes';

const TABS: Array<{ key: AdminTabKey; label: string }> = [
    { key: 'overview', label: 'نمای کلی و زیرساخت' },
    { key: 'users', label: 'کاربران و نمایندگان' },
    { key: 'plans', label: 'پلن‌ها و سفارشی' },
    { key: 'nodes', label: 'نودها و گروه‌ها' },
    { key: 'finance', label: 'مالی، سفارش و کارت' },
    { key: 'store', label: 'فروشگاه، اپ و موزیک' },
    { key: 'agents', label: 'ایجنت هوشمند' },
    { key: 'content', label: 'محتوا و تیکت‌ها' },
    { key: 'logs', label: 'لاگ‌ها و ممیزی' },
    { key: 'settings', label: 'تنظیمات و امنیت' },
];

function resolveInitialTab(propTab?: string): AdminTabKey {
    const valid = new Set<string>(TABS.map((t) => t.key));
    if (propTab && valid.has(propTab)) return propTab as AdminTabKey;
    if (typeof window !== 'undefined') {
        const sp = new URLSearchParams(window.location.search).get('tab');
        if (sp && valid.has(sp)) return sp as AdminTabKey;
    }
    return 'overview';
}

export default function Admin(props: AdminProps) {
    const page = usePage<{ errors?: Record<string, string> }>();
    const validationErrors = Object.values(page.props.errors ?? {});
    const sharedBase = useAdminBasePath();
    const basePath = sharedBase || `/${props.secure_path || 'admin'}`;
    const currency = useCurrency();
    const [tab, setTab] = useState<AdminTabKey>(() => resolveInitialTab(props.active_tab));

    const switchTab = (next: AdminTabKey) => {
        setTab(next);
        if (typeof window !== 'undefined') {
            const url = new URL(window.location.href);
            if (next === 'overview') {
                url.searchParams.delete('tab');
            } else {
                url.searchParams.set('tab', next);
            }
            window.history.replaceState({}, '', url.toString());
        }
    };

    return (
        <Panel title="پنل مدیریت کل">
            <div className="intro">
                <div>
                    <h1>پنل مدیریت کل ایربورد</h1>
                    <p>
                        مدیریت یکپارچه ۱۰ بخش: زیرساخت، کاربران، پلن‌ها، نودها، مالی، فروشگاه، ایجنت، محتوا، لاگ و امنیت
                    </p>
                </div>
                <div className="flex gap-2 flex-wrap">
                    <span className="badge" dir="ltr">
                        {basePath}
                    </span>
                    <span className="badge muted">
                        {number(props.overview.total_users)} کاربر · {number(props.nodes.length)} نود
                    </span>
                </div>
            </div>

            {validationErrors.length > 0 && (
                <div className="flash !bg-[#fde8e8] !border-[#f5b7b7] !text-[#9b1c1c]" role="alert">
                    {validationErrors.map((err, i) => (
                        <div key={i}>{err}</div>
                    ))}
                </div>
            )}

            <div className="tabs" role="tablist">
                {TABS.map((t) => (
                    <button
                        key={t.key}
                        type="button"
                        role="tab"
                        aria-selected={tab === t.key}
                        className={tab === t.key ? 'tab-active' : 'quiet'}
                        onClick={() => switchTab(t.key)}
                    >
                        {t.label}
                    </button>
                ))}
            </div>

            {tab === 'overview' && (
                <OverviewTab
                    basePath={basePath}
                    currency={currency}
                    overview={props.overview}
                    systemStatus={props.system_status}
                    exchangeRate={props.exchange_rate}
                    serverRank={props.server_rank}
                    serverLastRank={props.server_last_rank}
                    userRank={props.user_rank}
                />
            )}

            {tab === 'users' && (
                <UsersTab
                    basePath={basePath}
                    currency={currency}
                    users={props.users}
                    staffTree={props.staff_tree}
                    plans={props.plans}
                />
            )}

            {tab === 'plans' && (
                <PlansTab
                    basePath={basePath}
                    currency={currency}
                    plans={props.plans}
                    groups={props.groups}
                    customPlan={props.custom_plan}
                    packageReasons={props.custom_plan_reasons}
                />
            )}

            {tab === 'nodes' && (
                <NodesTab
                    basePath={basePath}
                    currency={currency}
                    nodes={props.nodes}
                    plans={props.plans}
                    groups={props.groups}
                    groupUsage={props.group_usage}
                    routes={props.routes}
                    tunnels={props.tunnels}
                    protocolList={props.protocol_list}
                />
            )}

            {tab === 'finance' && (
                <FinanceTab
                    basePath={basePath}
                    currency={currency}
                    orders={props.orders}
                    plans={props.plans}
                    cardPayments={props.card_payments}
                    cardStats={props.card_stats}
                    payments={props.payments}
                    paymentForms={props.payment_forms}
                    paymentHealth={props.payment_health}
                    paymentProxy={props.payment_proxy}
                    coupons={props.coupons}
                    giftcards={props.giftcards}
                />
            )}

            {tab === 'store' && (
                <StoreTab
                    basePath={basePath}
                    currency={currency}
                    products={props.products}
                    stockCounts={props.stock_counts}
                    deliveries={props.deliveries}
                    apps={props.apps}
                    banners={props.banners}
                    musicSettings={props.music_settings}
                    musicSections={props.music_sections}
                    musicSectionLinks={props.music_section_links}
                    musicTracks={props.music_tracks}
                />
            )}

            {tab === 'agents' && (
                <AgentsTab
                    basePath={basePath}
                    agentModel={props.agent_model}
                    agentSources={props.agent_sources}
                    agentItems={props.agent_items}
                />
            )}

            {tab === 'content' && (
                <ContentTicketsTab
                    basePath={basePath}
                    notices={props.notices}
                    articles={props.articles}
                    tickets={props.tickets}
                />
            )}

            {tab === 'logs' && (
                <LogsTab
                    basePath={basePath}
                    systemLogs={props.system_logs}
                    mailLogs={props.mail_logs}
                    logFiles={props.log_files}
                    logFilters={props.log_filters}
                />
            )}

            {tab === 'settings' && (
                <SettingsSecurityTab
                    basePath={basePath}
                    config={props.config}
                    securePath={props.secure_path}
                    smartbot={props.smartbot}
                    botChannels={props.bot_channels}
                    sharedDevices={props.shared_devices}
                    deviceBans={props.device_bans}
                    userNetworks={props.user_networks}
                />
            )}
        </Panel>
    );
}
