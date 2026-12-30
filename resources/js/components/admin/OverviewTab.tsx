import { Link } from '@inertiajs/react';
import { formatBytes, money, number } from '../../Panel';
import type { Overview, RankRow, SystemStatus } from './AdminTypes';

interface Props {
    basePath: string;
    currency: string;
    overview: Overview;
    systemStatus: SystemStatus;
    exchangeRate: number;
    serverRank: RankRow[];
    serverLastRank: RankRow[];
    userRank: RankRow[];
}

export function OverviewTab({
    basePath,
    currency,
    overview,
    systemStatus,
    exchangeRate,
    serverRank,
    serverLastRank,
    userRank,
}: Props) {
    const stack = systemStatus.stack;
    const logging = systemStatus.logging;

    return (
        <div className="grid gap-6">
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
                    <p>کاربران آنلاین (۵ دقیقه اخیر)</p>
                    <strong>{number(overview.online_user ?? 0)}</strong>
                </div>
                <div className="stat">
                    <p>ثبت‌نام امروز / این ماه</p>
                    <strong>
                        {number(overview.day_register_total ?? 0)} / {number(overview.month_register_total)}
                    </strong>
                </div>
                <div className="stat">
                    <p>درآمد امروز</p>
                    <strong>{money(overview.day_income, currency)}</strong>
                </div>
                <div className="stat">
                    <p>درآمد ماه جاری / ماه قبل</p>
                    <strong>{money(overview.month_income, currency)}</strong>
                    <p className="text-xs mt-1">ماه قبل: {money(overview.last_month_income ?? 0, currency)}</p>
                </div>
                <div className="stat">
                    <p>تیکت‌های باز</p>
                    <strong>{number(overview.open_tickets)}</strong>
                </div>
                <div className="stat">
                    <p>رسیدهای کارت‌به‌کارت معلق</p>
                    <strong>{number(overview.pending_card_payments)}</strong>
                </div>
            </div>

            <div className="grid-2">
                <section className="box">
                    <h2>وضعیت هسته، صف و زیرساخت</h2>
                    <div className="row">
                        <span>موتور اجرایی</span>
                        <span className="badge" dir="ltr">
                            {systemStatus.engine} v{systemStatus.version}
                        </span>
                    </div>
                    <div className="row">
                        <span>پایگاه داده / ژورنال SQLite</span>
                        <span className="badge" dir="ltr">
                            {stack.database} ({stack.sqlite_journal_mode})
                        </span>
                    </div>
                    <div className="row">
                        <span>کش / نشست / صف</span>
                        <span className="badge" dir="ltr">
                            {stack.cache} / {stack.session} / {stack.queue}
                        </span>
                    </div>
                    <div className="row">
                        <span>اتصال Redis</span>
                        <span
                            className={
                                stack.redis_ok === false
                                    ? 'badge badge-error'
                                    : stack.redis_ok === true
                                      ? 'badge'
                                      : 'badge muted'
                            }
                        >
                            {stack.redis_ok === true
                                ? 'متصل'
                                : stack.redis_ok === false
                                  ? 'قطع / خطا'
                                  : 'غیرفعال (محلی)'}
                        </span>
                    </div>
                    <div className="row">
                        <span>زمان‌بند (Scheduler Heartbeat)</span>
                        <span className={systemStatus.schedule ? 'badge' : 'badge badge-warn'}>
                            {systemStatus.schedule ? 'فعال' : 'بدون ضربان اخیر'}
                        </span>
                    </div>
                    <div className="row">
                        <span>عمق صف (default / high) و ناموفق</span>
                        <span className="badge" dir="ltr">
                            {number(systemStatus.queue_depths.default)} / {number(systemStatus.queue_depths.high)} ·
                            failed: {number(systemStatus.failed_jobs)}
                        </span>
                    </div>
                    <div className="row">
                        <span>لاگینگ فعال</span>
                        <span className="badge badge-info" dir="ltr">
                            {logging.channels.join(', ')} | {logging.level} | {logging.format} ({number(logging.days)}d)
                        </span>
                    </div>
                    <div className="row">
                        <span>رکوردهای لاگ (ممیزی / ایمیل)</span>
                        <span className="badge muted">
                            {number(systemStatus.log_counts.audit_logs)} / {number(systemStatus.log_counts.mail_logs)}
                        </span>
                    </div>
                </section>

                <section className="box">
                    <h2>عملیات سریع مدیریت</h2>
                    <p className="mb-4">
                        نرخ ارز فعلی: <strong>{money(exchangeRate, currency)}</strong> · پورسانت در انتظار:{' '}
                        <strong>{money(overview.commission_pending_total ?? 0, currency)}</strong> · پرداختی ماه:{' '}
                        <strong>{money(overview.commission_month_payout ?? 0, currency)}</strong>
                    </p>
                    <div className="flex flex-wrap gap-3">
                        <Link as="button" method="post" href={`${basePath}/cache/clear`}>
                            پاک کردن کش (Redis)
                        </Link>
                        <Link as="button" method="post" href={`${basePath}/exchange-rate/refresh`} className="quiet">
                            به‌روزرسانی نرخ ارز
                        </Link>
                        <Link as="button" method="post" href={`${basePath}/backup`} className="quiet">
                            پشتیبان‌گیری فوری
                        </Link>
                        <Link as="button" method="post" href={`${basePath}/logs/prune`} className="quiet">
                            پاکسازی لاگ‌های قدیمی
                        </Link>
                    </div>
                </section>
            </div>

            <div className="grid-2">
                <section className="box">
                    <h2>پرمصرف‌ترین سرورهای امروز</h2>
                    {!serverRank.length && <p className="empty">هنوز مصرفی برای امروز ثبت نشده است.</p>}
                    {serverRank.slice(0, 10).map((r, i) => (
                        <div className="row" key={i}>
                            <strong>{String(r.server_name ?? r.name ?? `#${i + 1}`)}</strong>
                            <span className="badge">{formatBytes(Number(r.total ?? (r.u ?? 0) + (r.d ?? 0)))}</span>
                        </div>
                    ))}
                </section>

                <section className="box">
                    <h2>پرمصرف‌ترین سرورهای دیروز</h2>
                    {!serverLastRank.length && <p className="empty">آمار دیروز موجود نیست.</p>}
                    {serverLastRank.slice(0, 10).map((r, i) => (
                        <div className="row" key={i}>
                            <strong>{String(r.server_name ?? r.name ?? `#${i + 1}`)}</strong>
                            <span className="badge muted">
                                {formatBytes(Number(r.total ?? (r.u ?? 0) + (r.d ?? 0)))}
                            </span>
                        </div>
                    ))}
                </section>
            </div>

            <section className="box">
                <h2>پرمصرف‌ترین کاربران امروز</h2>
                {!userRank.length && <p className="empty">هنوز گزارشی ثبت نشده است.</p>}
                {userRank.slice(0, 10).map((r, i) => (
                    <div className="row" key={i}>
                        <span dir="ltr">{String(r.email ?? `User #${r.user_id ?? i + 1}`)}</span>
                        <span className="badge">{formatBytes(Number(r.total ?? (r.u ?? 0) + (r.d ?? 0)))}</span>
                    </div>
                ))}
            </section>
        </div>
    );
}
