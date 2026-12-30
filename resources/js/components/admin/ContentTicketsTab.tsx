import { Form, Link } from '@inertiajs/react';
import { number, priority } from '../../Panel';
import type { AdminArticle, AdminNotice, AdminTicket } from './AdminTypes';

interface Props {
    basePath: string;
    notices: AdminNotice[];
    articles: AdminArticle[];
    tickets: AdminTicket[];
}

export function ContentTicketsTab({ basePath, notices, articles, tickets }: Props) {
    return (
        <div className="grid gap-6">
            <section className="box">
                <h2>صندوق تیکت‌های پشتیبانی ({number(tickets.length)})</h2>
                {!tickets.length && <p className="empty">تیکتی ثبت نشده است.</p>}
                {tickets.map((t) => (
                    <details className="row block" key={t.id}>
                        <summary className="cursor-pointer flex justify-between items-center gap-2 flex-wrap">
                            <div>
                                <strong>
                                    #{number(t.id)} · {t.subject}
                                </strong>
                                <span className="text-xs text-[#5b716b] mr-2" dir="ltr">
                                    ({t.email || `User #${t.user_id}`} · {number(t.message_count)} پیام)
                                </span>
                            </div>
                            <div className="flex gap-1 items-center">
                                <span className="badge muted">{priority[t.level] ?? 'عادی'}</span>
                                <span className={t.closed ? 'badge muted' : 'badge'}>{t.closed ? 'بسته' : 'باز'}</span>
                            </div>
                        </summary>
                        <div className="mt-3">
                            {t.last_message && <p className="mb-2 whitespace-pre-wrap">{t.last_message}</p>}
                            <div className="flex flex-wrap gap-2 mb-2">
                                <Link href={`/tickets/${t.id}`} className="badge badge-info">
                                    مشاهده گفتگوی کامل
                                </Link>
                                {!t.closed && (
                                    <Link
                                        as="button"
                                        method="post"
                                        className="quiet !px-2 !py-1 text-xs"
                                        href={`${basePath}/tickets/${t.id}/close`}
                                    >
                                        بستن تیکت
                                    </Link>
                                )}
                            </div>
                            {!t.closed && (
                                <Form action={`${basePath}/tickets/${t.id}/reply`} method="post" resetOnSuccess>
                                    {({ processing }) => (
                                        <div className="flex gap-2 items-start">
                                            <textarea
                                                name="message"
                                                required
                                                rows={2}
                                                placeholder="پاسخ مدیریت..."
                                                className="flex-1"
                                            />
                                            <button disabled={processing}>ارسال پاسخ</button>
                                        </div>
                                    )}
                                </Form>
                            )}
                        </div>
                    </details>
                ))}
            </section>

            <div className="grid-2">
                <section className="box">
                    <h2>اطلاعیه‌ها ({number(notices.length)})</h2>
                    <Form action={`${basePath}/notices`} method="post" resetOnSuccess>
                        {({ processing }) => (
                            <>
                                <label>
                                    عنوان اطلاعیه
                                    <input name="title" required maxLength={120} />
                                </label>
                                <label>
                                    متن
                                    <textarea name="content" required rows={3} maxLength={4000} />
                                </label>
                                <button disabled={processing}>انتشار اطلاعیه</button>
                            </>
                        )}
                    </Form>
                    {notices.map((n) => (
                        <div className="row" key={n.id}>
                            <div>
                                <strong>{n.title}</strong>
                                <p className="line-clamp-2">{n.content}</p>
                            </div>
                            <div className="flex gap-1 items-center">
                                <Link
                                    as="button"
                                    method="post"
                                    className="quiet !px-2 !py-1 text-xs"
                                    href={`${basePath}/notices/${n.id}/toggle`}
                                >
                                    {n.show ? 'مخفی' : 'نمایش'}
                                </Link>
                                <Link
                                    as="button"
                                    method="post"
                                    className="danger-btn !px-2 !py-1 text-xs"
                                    href={`${basePath}/notices/${n.id}/drop`}
                                >
                                    حذف
                                </Link>
                            </div>
                        </div>
                    ))}
                </section>

                <section className="box">
                    <h2>پایگاه دانش ({number(articles.length)})</h2>
                    <Form action={`${basePath}/knowledge`} method="post" resetOnSuccess>
                        {({ processing }) => (
                            <>
                                <label>
                                    دسته‌بندی / عنوان
                                    <div className="flex gap-2">
                                        <input name="category" required defaultValue="آموزش" />
                                        <input name="title" required placeholder="عنوان مقاله" />
                                    </div>
                                </label>
                                <label>
                                    متن مقاله
                                    <textarea name="body" required rows={3} maxLength={8000} />
                                </label>
                                <button disabled={processing}>افزودن مقاله</button>
                            </>
                        )}
                    </Form>
                    {articles.map((a) => (
                        <div className="row" key={a.id}>
                            <div>
                                <strong>
                                    [{a.category}] {a.title}
                                </strong>
                            </div>
                            <div className="flex gap-1 items-center">
                                <Link
                                    as="button"
                                    method="post"
                                    className="quiet !px-2 !py-1 text-xs"
                                    href={`${basePath}/knowledge/${a.id}/toggle`}
                                >
                                    {a.show ? 'مخفی' : 'نمایش'}
                                </Link>
                                <Link
                                    as="button"
                                    method="post"
                                    className="danger-btn !px-2 !py-1 text-xs"
                                    href={`${basePath}/knowledge/${a.id}/drop`}
                                >
                                    حذف
                                </Link>
                            </div>
                        </div>
                    ))}
                </section>
            </div>
        </div>
    );
}
