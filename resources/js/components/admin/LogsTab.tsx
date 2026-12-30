import { Form, Link } from '@inertiajs/react';
import { useState } from 'react';
import { formatBytes, number } from '../../Panel';
import type { LogFilesInfo, LogFilters, MailLogRow, PagedResult, SystemLogRow } from './AdminTypes';

interface Props {
    basePath: string;
    systemLogs: PagedResult<SystemLogRow>;
    mailLogs: PagedResult<MailLogRow>;
    logFiles: LogFilesInfo;
    logFilters: LogFilters;
}

function levelBadge(level: string): string {
    const up = level.toUpperCase();
    if (up === 'ERROR' || up === 'CRITICAL') return 'badge badge-error';
    if (up === 'WARN' || up === 'WARNING') return 'badge badge-warn';
    if (up === 'INFO') return 'badge badge-info';
    return 'badge muted';
}

export function LogsTab({ basePath, systemLogs, mailLogs, logFiles, logFilters }: Props) {
    const [subtab, setSubtab] = useState<'system' | 'mail' | 'files'>('system');

    return (
        <div className="grid gap-6">
            <section className="box">
                <div className="subtabs">
                    <button
                        type="button"
                        className={subtab === 'system' ? 'tab-active' : 'quiet'}
                        onClick={() => setSubtab('system')}
                    >
                        لاگ سیستم و ممیزی ({number(systemLogs.total)})
                    </button>
                    <button
                        type="button"
                        className={subtab === 'mail' ? 'tab-active' : 'quiet'}
                        onClick={() => setSubtab('mail')}
                    >
                        لاگ ایمیل‌ها ({number(mailLogs.total)})
                    </button>
                    <button
                        type="button"
                        className={subtab === 'files' ? 'tab-active' : 'quiet'}
                        onClick={() => setSubtab('files')}
                    >
                        فایل‌های لاگ سرور ({number(logFiles.files.length)})
                    </button>
                </div>

                {subtab === 'system' && (
                    <>
                        <Form action={basePath} method="get" className="filter-bar !mt-0">
                            {({ processing }) => (
                                <>
                                    <input type="hidden" name="tab" value="logs" />
                                    <label>
                                        سطح
                                        <select name="log_level" defaultValue={logFilters.level || 'ALL'}>
                                            <option value="ALL">همه</option>
                                            <option value="ERROR">ERROR</option>
                                            <option value="WARN">WARN</option>
                                            <option value="INFO">INFO</option>
                                            <option value="DEBUG">DEBUG</option>
                                        </select>
                                    </label>
                                    <label>
                                        کانال
                                        <select name="log_channel" defaultValue={logFilters.channel || 'all'}>
                                            <option value="all">همه</option>
                                            <option value="audit">audit</option>
                                            <option value="staff">staff</option>
                                            <option value="security">security</option>
                                            <option value="error">error</option>
                                            <option value="app">app</option>
                                        </select>
                                    </label>
                                    <label>
                                        جستجو
                                        <input
                                            name="log_search"
                                            dir="ltr"
                                            defaultValue={logFilters.search}
                                            placeholder="/api/v1/admin..."
                                        />
                                    </label>
                                    <button disabled={processing}>اعمال فیلتر</button>
                                </>
                            )}
                        </Form>

                        <div className="flex flex-wrap gap-2 mb-4">
                            <Form
                                action={`${basePath}/logs/prune`}
                                method="post"
                                className="!mt-0 flex gap-2 items-center"
                            >
                                {({ processing }) => (
                                    <>
                                        <input
                                            name="log_days"
                                            type="number"
                                            min={1}
                                            defaultValue={30}
                                            className="!w-20 !py-1 text-xs"
                                        />
                                        <button disabled={processing} className="quiet !px-3 !py-1 text-xs">
                                            پاکسازی قدیمی‌تر از N روز
                                        </button>
                                    </>
                                )}
                            </Form>
                            <Form action={`${basePath}/logs/clear`} method="post" className="!mt-0">
                                {({ processing }) => (
                                    <>
                                        <input type="hidden" name="target" value="system" />
                                        <button disabled={processing} className="danger-btn !px-3 !py-1 text-xs">
                                            پاک کردن کل لاگ ممیزی
                                        </button>
                                    </>
                                )}
                            </Form>
                        </div>

                        {!systemLogs.data.length && <p className="empty">لاگی با این فیلتر یافت نشد.</p>}
                        {systemLogs.data.map((row) => (
                            <details className="row block" key={row.id}>
                                <summary className="cursor-pointer flex justify-between items-center gap-2 flex-wrap">
                                    <div className="flex items-center gap-2 flex-wrap">
                                        <span className={levelBadge(row.level)}>{row.level}</span>
                                        <span className="badge muted">{row.channel}</span>
                                        <strong dir="ltr" className="text-xs">
                                            {row.title || `${row.method} ${row.uri}`}
                                        </strong>
                                    </div>
                                    <div className="text-xs text-[#5b716b]" dir="ltr">
                                        HTTP {row.status} · {row.ip} · {row.created_at_iso}
                                    </div>
                                </summary>
                                <div className="mt-2 text-xs grid gap-2">
                                    <p dir="ltr">
                                        URI: {row.uri} | user_id: {row.user_id ?? '—'} | {row.detail}
                                    </p>
                                    {row.context && <pre className="log-pre">{row.context}</pre>}
                                    {row.data && <pre className="log-pre">{row.data}</pre>}
                                </div>
                            </details>
                        ))}
                    </>
                )}

                {subtab === 'mail' && (
                    <>
                        <Form action={basePath} method="get" className="filter-bar !mt-0">
                            {({ processing }) => (
                                <>
                                    <input type="hidden" name="tab" value="logs" />
                                    <label>
                                        وضعیت ارسال
                                        <select name="mail_status" defaultValue={logFilters.mail_status || 'all'}>
                                            <option value="all">همه</option>
                                            <option value="ok">موفق</option>
                                            <option value="error">ناموفق / خطا</option>
                                        </select>
                                    </label>
                                    <label>
                                        جستجو (ایمیل یا موضوع)
                                        <input name="mail_search" defaultValue={logFilters.mail_search} />
                                    </label>
                                    <button disabled={processing}>فیلتر</button>
                                </>
                            )}
                        </Form>
                        <Form action={`${basePath}/logs/clear`} method="post" className="!mt-0 mb-4">
                            {({ processing }) => (
                                <>
                                    <input type="hidden" name="target" value="mail" />
                                    <button disabled={processing} className="danger-btn !px-3 !py-1 text-xs">
                                        پاک کردن لاگ ایمیل‌ها
                                    </button>
                                </>
                            )}
                        </Form>
                        {!mailLogs.data.length && <p className="empty">لاگ ایمیلی ثبت نشده است.</p>}
                        {mailLogs.data.map((m) => (
                            <div className="row" key={m.id}>
                                <div>
                                    <strong dir="ltr">{m.email}</strong>
                                    <p>
                                        {m.subject} · قالب: {m.template}
                                    </p>
                                    {m.error && <small dir="ltr">{m.error}</small>}
                                </div>
                                <div className="flex flex-col items-end gap-1">
                                    <span className={m.error ? 'badge badge-error' : 'badge'}>
                                        {m.error ? 'خطا' : 'ارسال‌شده'}
                                    </span>
                                    <span className="text-xs text-[#5b716b]" dir="ltr">
                                        {m.created_at_iso}
                                    </span>
                                </div>
                            </div>
                        ))}
                    </>
                )}

                {subtab === 'files' && (
                    <>
                        <p className="mb-3 text-xs" dir="ltr">
                            Directory: {logFiles.directory}
                        </p>
                        <div className="flex flex-wrap gap-2 mb-4">
                            {!logFiles.files.length && <p className="empty w-full">فایل لاگی در سرور یافت نشد.</p>}
                            {logFiles.files.map((f) => (
                                <Link
                                    key={f.name}
                                    href={`${basePath}?tab=logs&log_file=${encodeURIComponent(f.name)}`}
                                    className={logFiles.active === f.name ? 'badge' : 'badge muted'}
                                    dir="ltr"
                                >
                                    {f.name} ({formatBytes(f.size)})
                                </Link>
                            ))}
                        </div>
                        {logFiles.active && (
                            <pre className="log-pre">
                                {logFiles.lines.length ? logFiles.lines.join('\n') : '(فایل لاگ خالی است)'}
                            </pre>
                        )}
                    </>
                )}
            </section>
        </div>
    );
}
