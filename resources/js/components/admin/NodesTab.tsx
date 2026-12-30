import { Form, Link } from '@inertiajs/react';
import { formatBytes, money, number } from '../../Panel';
import {
    extractProtocols,
    type AdminNode,
    type AdminPlan,
    type AdminProps,
    type GroupUsageRow,
    type ServerGroup,
    type ServerRoute,
    type TunnelRow,
} from './AdminTypes';

interface Props {
    basePath: string;
    currency: string;
    nodes: AdminNode[];
    plans: AdminPlan[];
    groups: ServerGroup[];
    groupUsage: GroupUsageRow[];
    routes: ServerRoute[];
    tunnels: TunnelRow[];
    protocolList: AdminProps['protocol_list'];
}

export function NodesTab({
    basePath,
    currency,
    nodes,
    plans,
    groups,
    groupUsage,
    routes,
    tunnels,
    protocolList,
}: Props) {
    const protocols = extractProtocols(protocolList);

    return (
        <div className="grid gap-6">
            <div className="grid-2">
                <section className="box">
                    <h2>افزودن نود جدید (۲۶ پروتکل)</h2>
                    <Form action={`${basePath}/nodes`} method="post" resetOnSuccess>
                        {({ processing }) => (
                            <>
                                <label>
                                    پروتکل
                                    <select name="protocol" defaultValue={protocols[0]?.value ?? 'vless'}>
                                        {protocols.map((p) => (
                                            <option key={p.value} value={p.value}>
                                                {p.label}
                                            </option>
                                        ))}
                                    </select>
                                </label>
                                <label>
                                    نام نمایشی
                                    <input name="name" required maxLength={120} />
                                </label>
                                <label>
                                    هاست / پورت
                                    <div className="flex gap-2">
                                        <input name="host" dir="ltr" required placeholder="de1.example.com" />
                                        <input name="port" type="number" min={1} max={65535} defaultValue={443} />
                                    </div>
                                </label>
                                <label>
                                    پلن مرتبط
                                    <select name="plan_id" required defaultValue={plans[0]?.id ?? 1}>
                                        {plans.map((p) => (
                                            <option key={p.id} value={p.id}>
                                                #{number(p.id)} · {p.name}
                                            </option>
                                        ))}
                                    </select>
                                </label>
                                <label>
                                    شبکه (tcp/ws/grpc/xhttp) / TLS (0/1/2 Reality) / ضریب نرخ
                                    <div className="flex gap-2">
                                        <input name="network" dir="ltr" defaultValue="tcp" />
                                        <input name="tls" dir="ltr" defaultValue="1" />
                                        <input name="rate" dir="ltr" defaultValue="1" />
                                    </div>
                                </label>
                                <label>
                                    SNI / Flow (اختیاری)
                                    <div className="flex gap-2">
                                        <input name="sni" dir="ltr" placeholder="SNI" />
                                        <input name="flow" dir="ltr" placeholder="xtls-rprx-vision" />
                                    </div>
                                </label>
                                <label>
                                    Reality Public Key / Short ID (اختیاری)
                                    <div className="flex gap-2">
                                        <input name="public_key" dir="ltr" placeholder="Public Key" />
                                        <input name="short_id" dir="ltr" placeholder="Short ID" />
                                    </div>
                                </label>
                                <label>
                                    شناسه‌های گروه (با کاما جدا شود)
                                    <input name="group_ids" dir="ltr" placeholder="1,2" />
                                </label>
                                <label>
                                    تنظیمات اضافه پروتکل (JSON)
                                    <textarea name="protocol_settings" dir="ltr" rows={2} placeholder="{}" />
                                </label>
                                <button disabled={processing}>ثبت نود</button>
                            </>
                        )}
                    </Form>
                </section>

                <section className="box">
                    <h2>نودهای فعال و غیرفعال ({number(nodes.length)})</h2>
                    {!nodes.length && <p className="empty">نودی ثبت نشده است.</p>}
                    {nodes.map((n) => (
                        <div className="row" key={n.id}>
                            <div>
                                <strong>
                                    #{number(n.id)} · {n.name}
                                </strong>
                                <p dir="ltr">
                                    {(n.protocol ?? n.type ?? '').toUpperCase()} · {n.host}:{n.port} · rate:{' '}
                                    {n.rate ?? '1'}
                                </p>
                            </div>
                            <div className="flex flex-wrap gap-1 items-center">
                                <span className={n.show !== false ? 'badge' : 'badge muted'}>
                                    {n.show !== false ? 'نمایش' : 'مخفی'}
                                </span>
                                <Link
                                    as="button"
                                    method="post"
                                    className="quiet !px-2 !py-1 text-xs"
                                    href={`${basePath}/nodes/${n.id}/toggle`}
                                >
                                    نمایش/مخفی
                                </Link>
                                <Link
                                    as="button"
                                    method="post"
                                    className="quiet !px-2 !py-1 text-xs"
                                    href={`${basePath}/nodes/${n.id}/copy`}
                                >
                                    کپی
                                </Link>
                                <Link
                                    as="button"
                                    method="post"
                                    className="danger-btn !px-2 !py-1 text-xs"
                                    href={`${basePath}/nodes/${n.id}/drop`}
                                >
                                    حذف
                                </Link>
                            </div>
                        </div>
                    ))}
                </section>
            </div>

            <div className="grid-2">
                <section className="box">
                    <h2>گروه‌های سرور و تعرفه افزونه</h2>
                    <Form action={`${basePath}/groups`} method="post" resetOnSuccess>
                        {({ processing }) => (
                            <>
                                <label>
                                    نام گروه / تعرفه هر GB (۰ = غیر افزونه‌ای)
                                    <div className="flex gap-2">
                                        <input name="name" required placeholder="VIP" />
                                        <input name="price_per_gb" type="number" min={0} defaultValue={0} />
                                    </div>
                                </label>
                                <button disabled={processing}>افزودن گروه</button>
                            </>
                        )}
                    </Form>
                    <div className="mt-4">
                        {groups.map((g) => (
                            <details className="row block" key={g.id}>
                                <summary className="cursor-pointer flex justify-between items-center">
                                    <strong>
                                        #{number(g.id)} · {g.name}
                                    </strong>
                                    <span className="badge">
                                        {g.addon_enabled ? money(g.price_per_gb, currency) + '/GB' : 'استاندارد'}
                                    </span>
                                </summary>
                                <Form action={`${basePath}/groups/${g.id}/update`} method="post" className="mt-3">
                                    {({ processing }) => (
                                        <>
                                            <label>
                                                نام گروه
                                                <input name="name" defaultValue={g.name} required />
                                            </label>
                                            <label>
                                                تعرفه هر GB / فعال بودن افزونه
                                                <div className="flex gap-2">
                                                    <input
                                                        name="price_per_gb"
                                                        type="number"
                                                        min={0}
                                                        defaultValue={g.price_per_gb}
                                                    />
                                                    <select
                                                        name="addon_enabled"
                                                        defaultValue={g.addon_enabled ? '1' : '0'}
                                                    >
                                                        <option value="1">فعال</option>
                                                        <option value="0">غیرفعال</option>
                                                    </select>
                                                </div>
                                            </label>
                                            <label>
                                                یادداشت افزونه
                                                <input name="addon_note" defaultValue={g.addon_note ?? ''} />
                                            </label>
                                            <div className="flex gap-2">
                                                <button disabled={processing}>ذخیره گروه</button>
                                                <Link
                                                    as="button"
                                                    method="post"
                                                    className="danger-btn"
                                                    href={`${basePath}/groups/${g.id}/drop`}
                                                >
                                                    حذف گروه
                                                </Link>
                                            </div>
                                        </>
                                    )}
                                </Form>
                            </details>
                        ))}
                    </div>
                </section>

                <section className="box">
                    <div className="flex justify-between items-center flex-wrap gap-2 mb-4">
                        <h2 className="!mb-0">تانل‌ها و مسیریابی</h2>
                        <Link as="button" method="post" className="quiet" href={`${basePath}/tunnels/probe`}>
                            پروب زنده تانل‌ها
                        </Link>
                    </div>
                    <Form action={`${basePath}/tunnels`} method="post" resetOnSuccess>
                        {({ processing }) => (
                            <>
                                <label>
                                    شناسه نود / هاست مستقیم / IP تانل
                                    <div className="flex gap-2">
                                        <input name="node_id" type="number" min={1} required placeholder="ID" />
                                        <input name="direct_host" dir="ltr" required placeholder="direct.host" />
                                        <input name="tunnel_ip" dir="ltr" required placeholder="1.2.3.4" />
                                    </div>
                                </label>
                                <button disabled={processing}>ثبت تانل</button>
                            </>
                        )}
                    </Form>
                    {tunnels.map((t) => (
                        <div className="row" key={t.id}>
                            <div>
                                <strong>{t.name}</strong>
                                <p dir="ltr">
                                    {t.direct || t.host} → {t.tunnel || '—'}
                                </p>
                            </div>
                            <div className="flex gap-1">
                                <Link
                                    as="button"
                                    method="post"
                                    className="quiet !px-2 !py-1 text-xs"
                                    href={`${basePath}/tunnels/${t.id}/toggle`}
                                >
                                    {t.is_on ? 'خاموش' : 'روشن'}
                                </Link>
                                <Link
                                    as="button"
                                    method="post"
                                    className="danger-btn !px-2 !py-1 text-xs"
                                    href={`${basePath}/tunnels/${t.id}/drop`}
                                >
                                    حذف
                                </Link>
                            </div>
                        </div>
                    ))}

                    <h3 className="mt-6 font-bold">قوانین مسیریابی (Server Routes)</h3>
                    <Form action={`${basePath}/routes`} method="post" resetOnSuccess>
                        {({ processing }) => (
                            <>
                                <label>
                                    توضیح / اکشن
                                    <div className="flex gap-2">
                                        <input name="remarks" required placeholder="Block ads" />
                                        <select name="action" defaultValue="block">
                                            <option value="block">block</option>
                                            <option value="direct">direct</option>
                                            <option value="dns">dns</option>
                                        </select>
                                    </div>
                                </label>
                                <label>
                                    قوانین (هر خط یک مورد یا JSON)
                                    <textarea name="match_rules" dir="ltr" rows={2} required />
                                </label>
                                <button disabled={processing}>ثبت قانون</button>
                            </>
                        )}
                    </Form>
                    {routes.map((r) => (
                        <div className="row" key={r.id}>
                            <div>
                                <strong>{r.remarks}</strong>
                                <p dir="ltr">{r.action}</p>
                            </div>
                            <Link
                                as="button"
                                method="post"
                                className="danger-btn !px-2 !py-1 text-xs"
                                href={`${basePath}/routes/${r.id}/drop`}
                            >
                                حذف
                            </Link>
                        </div>
                    ))}
                </section>
            </div>

            {groupUsage.length > 0 && (
                <section className="box">
                    <h2>گزارش مصرف گروه‌های افزونه‌ای</h2>
                    <div className="table-wrap">
                        <table className="admin-table">
                            <thead>
                                <tr>
                                    <th>کاربر</th>
                                    <th>گروه</th>
                                    <th>مصرف</th>
                                    <th>کسرشده</th>
                                </tr>
                            </thead>
                            <tbody>
                                {groupUsage.map((u) => (
                                    <tr key={u.id}>
                                        <td dir="ltr">{u.email || `#${u.user_id}`}</td>
                                        <td>{u.group_name}</td>
                                        <td>{formatBytes(u.bytes)}</td>
                                        <td>{money(u.charged, currency)}</td>
                                    </tr>
                                ))}
                            </tbody>
                        </table>
                    </div>
                </section>
            )}
        </div>
    );
}
