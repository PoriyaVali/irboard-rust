import { Form, Link } from '@inertiajs/react';
import { number } from '../../Panel';
import type { AgentItem, AgentModel, AgentSource } from './AdminTypes';

interface Props {
    basePath: string;
    agentModel: AgentModel;
    agentSources: AgentSource[];
    agentItems: AgentItem[];
}

export function AgentsTab({ basePath, agentModel, agentSources, agentItems }: Props) {
    return (
        <div className="grid gap-6">
            <div className="grid-2">
                <section className="box">
                    <h2>تنظیمات مدل هوش مصنوعی</h2>
                    <p className="mb-3">
                        مدل فعلی: <strong dir="ltr">{String(agentModel.selected ?? 'none')}</strong> · وضعیت:{' '}
                        <span className="badge">{String(agentModel.status ?? 'ready')}</span>
                    </p>
                    <Form action={`${basePath}/agents/model`} method="post">
                        {({ processing }) => (
                            <>
                                <label>
                                    عملیات / مدل
                                    <div className="flex gap-2">
                                        <select name="action" defaultValue="select">
                                            <option value="select">انتخاب مدل</option>
                                            <option value="endpoint">تنظیم آدرس</option>
                                        </select>
                                        <input
                                            name="model"
                                            dir="ltr"
                                            required
                                            defaultValue={String(agentModel.selected ?? 'heuristic')}
                                        />
                                    </div>
                                </label>
                                <label>
                                    Endpoint سفارشی (اختیاری)
                                    <input name="endpoint" dir="ltr" defaultValue={String(agentModel.endpoint ?? '')} />
                                </label>
                                <button disabled={processing}>به‌روزرسانی مدل</button>
                            </>
                        )}
                    </Form>
                </section>

                <section className="box">
                    <h2>تنظیمات عمومی ایجنت</h2>
                    <Form action={`${basePath}/agents/settings`} method="post">
                        {({ processing }) => (
                            <>
                                <label>
                                    اجرای خودکار زمان‌بندی‌شده
                                    <select name="auto_enabled" defaultValue="1">
                                        <option value="1">فعال</option>
                                        <option value="0">غیرفعال</option>
                                    </select>
                                </label>
                                <label>
                                    سقف کشف روزانه
                                    <input name="per_day" type="number" min={1} max={500} defaultValue={20} />
                                </label>
                                <button disabled={processing}>ذخیره تنظیمات ایجنت</button>
                            </>
                        )}
                    </Form>
                </section>
            </div>

            <div className="grid-2">
                <section className="box">
                    <h2>منابع کشف خودکار ({number(agentSources.length)})</h2>
                    <Form action={`${basePath}/agents/sources`} method="post" resetOnSuccess>
                        {({ processing }) => (
                            <>
                                <label>
                                    نوع / نام منبع
                                    <div className="flex gap-2">
                                        <select name="kind" defaultValue="music">
                                            <option value="music">موسیقی</option>
                                            <option value="apps">اپلیکیشن</option>
                                        </select>
                                        <input name="name" required placeholder="نام منبع" />
                                    </div>
                                </label>
                                <label>
                                    آدرس منبع (HTTPS)
                                    <input name="address" dir="ltr" required placeholder="https://..." />
                                </label>
                                <label>
                                    کلیدواژه هدف (اختیاری)
                                    <input name="wanted" />
                                </label>
                                <button disabled={processing}>افزودن منبع</button>
                            </>
                        )}
                    </Form>
                    <div className="mt-4">
                        {agentSources.map((s) => (
                            <div className="row" key={s.id}>
                                <div>
                                    <strong>
                                        #{number(s.id)} · {s.name} ({s.kind})
                                    </strong>
                                    <p dir="ltr" className="text-xs break-all">
                                        {s.address}
                                    </p>
                                    {s.last_error && <small>{s.last_error}</small>}
                                </div>
                                <div className="flex flex-wrap gap-1">
                                    <Link
                                        as="button"
                                        method="post"
                                        className="quiet !px-2 !py-1 text-xs"
                                        href={`${basePath}/agents/sources/${s.id}/test`}
                                    >
                                        تست
                                    </Link>
                                    <Link
                                        as="button"
                                        method="post"
                                        className="!px-2 !py-1 text-xs"
                                        href={`${basePath}/agents/sources/${s.id}/run`}
                                    >
                                        اجرا
                                    </Link>
                                    <Link
                                        as="button"
                                        method="post"
                                        className="danger-btn !px-2 !py-1 text-xs"
                                        href={`${basePath}/agents/sources/${s.id}/drop`}
                                    >
                                        حذف
                                    </Link>
                                </div>
                            </div>
                        ))}
                    </div>
                </section>

                <section className="box">
                    <h2>موارد کشف‌شده ({number(agentItems.length)})</h2>
                    {!agentItems.length && <p className="empty">موردی در صف بررسی نیست.</p>}
                    {agentItems.map((it) => (
                        <div className="row" key={it.id}>
                            <div>
                                <strong>{it.name}</strong>
                                <p dir="ltr" className="text-xs break-all">
                                    {it.kind} · امتیاز {number(it.score)} · {it.state}
                                </p>
                            </div>
                            <div className="flex flex-wrap gap-1">
                                {it.state !== 'published' && (
                                    <Link
                                        as="button"
                                        method="post"
                                        className="!px-2 !py-1 text-xs"
                                        href={`${basePath}/agents/items/${it.id}/accept`}
                                    >
                                        انتشار
                                    </Link>
                                )}
                                {it.state !== 'refused' && (
                                    <Link
                                        as="button"
                                        method="post"
                                        className="quiet !px-2 !py-1 text-xs"
                                        href={`${basePath}/agents/items/${it.id}/refuse`}
                                    >
                                        رد
                                    </Link>
                                )}
                                {it.state === 'refused' && (
                                    <Link
                                        as="button"
                                        method="post"
                                        className="quiet !px-2 !py-1 text-xs"
                                        href={`${basePath}/agents/items/${it.id}/again`}
                                    >
                                        بازگشت به صف
                                    </Link>
                                )}
                            </div>
                        </div>
                    ))}
                </section>
            </div>
        </div>
    );
}
