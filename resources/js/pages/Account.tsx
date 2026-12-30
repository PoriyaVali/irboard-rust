import { Form, Link } from '@inertiajs/react';
import { Panel, number } from '../Panel';

interface ApiSession {
    id: number;
    guid: string;
    ip: string;
    ua: string;
    last_used_at: number;
}

interface ReservedPlan {
    id: number;
    order_id: number;
    plan_id: number;
    period: string;
    status: number;
}

const reservedStatusLabel: Record<number, string> = {
    0: 'رزرو شده',
    1: 'فعال شده',
    2: 'لغو/منقضی',
};

interface Notice {
    id: number;
    title: string;
    content: string;
}

interface KnowledgeArticle {
    id: number;
    category: string;
    title: string;
    body: string;
}

interface Props {
    account: {
        id: number;
        name: string;
        email: string;
        verified: boolean;
        telegram_id: number | null;
        auto_renewal: boolean;
        remind_expire: boolean;
        remind_traffic: boolean;
        is_staff: boolean;
    };
    sessions: ApiSession[];
    reserved: ReservedPlan[];
    notices: Notice[];
    articles: KnowledgeArticle[];
    telegram_username: string;
}

export default function Account({ account, sessions, reserved, notices, articles, telegram_username }: Props) {
    return (
        <Panel title="حساب کاربری و آموزش">
            <div className="intro">
                <div>
                    <h1>{account.name}</h1>
                    <p dir="ltr">{account.email}</p>
                </div>
                <div className="flex gap-2 flex-wrap">
                    <span className="badge">شناسه #{number(account.id)}</span>
                    <span className={account.auto_renewal ? 'badge' : 'badge muted'}>
                        تمدید خودکار: {account.auto_renewal ? 'فعال' : 'غیرفعال'}
                    </span>
                </div>
            </div>

            <div className="columns">
                <div className="grid gap-6">
                    <section className="box">
                        <h2>تنظیمات امنیتی و تلگرام</h2>
                        <div className="row">
                            <div>
                                <strong>تمدید خودکار از کیف پول</strong>
                                <p>در صورت داشتن موجودی، اشتراک پیش از انقضا تمدید می‌شود.</p>
                            </div>
                            <Link as="button" method="post" href="/account/auto-renewal" className="quiet">
                                {account.auto_renewal ? 'غیرفعال‌سازی' : 'فعال‌سازی'}
                            </Link>
                        </div>
                        <div className="row">
                            <div>
                                <strong>اتصال به ربات تلگرام</strong>
                                <p>
                                    {account.telegram_id
                                        ? `متصل به شناسه ${number(account.telegram_id)}`
                                        : telegram_username
                                          ? `ابتدا کد یک‌بارمصرف بسازید و به ربات @${telegram_username} ارسال کنید.`
                                          : 'کد یک‌بارمصرف اتصال تلگرام تولید کنید.'}
                                </p>
                            </div>
                            <Link as="button" method="post" href="/account/telegram-code">
                                دریافت کد اتصال
                            </Link>
                        </div>

                        <h2 className="mt-6">تغییر رمز عبور</h2>
                        <Form action="/account/password" method="post" resetOnSuccess>
                            {({ processing, errors, recentlySuccessful }) => (
                                <>
                                    <label>
                                        رمز عبور فعلی
                                        <input type="password" name="old_password" required />
                                    </label>
                                    <label>
                                        رمز عبور جدید (حداقل ۸ کاراکتر)
                                        <input type="password" name="new_password" required minLength={8} />
                                    </label>
                                    {Object.values(errors).map((msg, i) => (
                                        <small key={i} role="alert">
                                            {msg}
                                        </small>
                                    ))}
                                    <button disabled={processing}>ذخیره رمز جدید</button>
                                    {recentlySuccessful && (
                                        <p role="status">رمز عبور تغییر کرد و نشست‌های دیگر لغو شدند.</p>
                                    )}
                                </>
                            )}
                        </Form>
                    </section>

                    <section className="box">
                        <h2>نشست‌های فعال API و اپلیکیشن ({number(sessions.length)})</h2>
                        {!sessions.length && <p className="empty">نشست فعالی برای این حساب ثبت نشده است.</p>}
                        {sessions.map((s) => (
                            <div className="row" key={s.id}>
                                <div>
                                    <strong dir="ltr">{s.ip || 'نامشخص'}</strong>
                                    <p dir="ltr">{s.ua || s.guid}</p>
                                </div>
                                <Link
                                    as="button"
                                    method="post"
                                    className="quiet"
                                    href={`/account/sessions/${encodeURIComponent(s.guid)}/revoke`}
                                >
                                    لغو نشست
                                </Link>
                            </div>
                        ))}
                    </section>

                    <section className="box">
                        <h2>اشتراک‌های رزروشده ({number(reserved.length)})</h2>
                        {!reserved.length && <p className="empty">اشتراک رزروشده‌ای در صف نیست.</p>}
                        {reserved.map((r) => (
                            <div className="row" key={r.id}>
                                <div>
                                    <strong>
                                        پلن #{number(r.plan_id)} · {r.period}
                                    </strong>
                                    <p dir="ltr">سفارش #{number(r.order_id)}</p>
                                </div>
                                <span className={r.status === 2 ? 'badge muted' : 'badge'}>
                                    {reservedStatusLabel[r.status] ?? String(r.status)}
                                </span>
                            </div>
                        ))}
                    </section>
                </div>

                <div className="grid gap-6">
                    <section className="box">
                        <h2>اطلاعیه‌ها</h2>
                        {!notices.length && <p className="empty">اطلاعیه‌ای منتشر نشده است.</p>}
                        {notices.map((n) => (
                            <div className="row" key={n.id}>
                                <div>
                                    <strong>{n.title}</strong>
                                    <p className="whitespace-pre-wrap mt-1">{n.content}</p>
                                </div>
                            </div>
                        ))}
                    </section>

                    <section className="box">
                        <h2>پایگاه دانش و آموزش‌ها</h2>
                        {!articles.length && <p className="empty">هنوز راهنمایی منتشر نشده است.</p>}
                        {articles.map((a) => (
                            <details className="row block" key={a.id}>
                                <summary className="cursor-pointer font-bold">
                                    [{a.category}] {a.title}
                                </summary>
                                <p className="whitespace-pre-wrap mt-2">{a.body}</p>
                            </details>
                        ))}
                    </section>
                </div>
            </div>
        </Panel>
    );
}
