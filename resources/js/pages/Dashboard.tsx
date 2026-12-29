import { Form, Link } from '@inertiajs/react';
import { Panel, number, priority, type Ticket } from '../Panel';

interface Props {
    account: { name: string; email: string; id: number };
    admin: boolean;
    tickets: { data: Ticket[]; current_page: number; last_page: number };
    current: number | null;
}

export default function Dashboard({ account, admin, tickets, current }: Props) {
    const page = tickets.current_page;
    return (
        <Panel title="پشتیبانی">
            <div className="intro">
                <div>
                    <h1>{account.name}، خوش آمدید</h1>
                    <p dir="ltr">{account.email}</p>
                </div>
                <span className="badge">{admin ? 'مدیر پشتیبانی' : 'حساب کاربری'}</span>
            </div>
            <div className="columns">
                <section className="box">
                    <h2>{admin ? 'درخواست‌های کاربران' : 'درخواست‌های من'}</h2>
                    {!tickets.data.length && <p className="empty">هنوز درخواستی ثبت نشده است.</p>}
                    {tickets.data.map((t) => (
                        <Link className="row" href={'/tickets/' + t.id} key={t.id}>
                            <div>
                                <strong>{t.subject}</strong>
                                <p>
                                    شماره {number(t.id)} · اولویت {priority[t.level]}
                                    {admin ? ' · کاربر ' + number(t.user_id) : ''}
                                </p>
                            </div>
                            <span className={t.closed ? 'badge muted' : 'badge'}>{t.closed ? 'بسته' : 'باز'}</span>
                        </Link>
                    ))}
                    {tickets.last_page > 1 && (
                        <div className="row">
                            {page > 1 && <Link href={'/dashboard?page=' + (page - 1)}>قبلی</Link>}
                            <span>
                                {number(page)} از {number(tickets.last_page)}
                            </span>
                            {page < tickets.last_page && <Link href={'/dashboard?page=' + (page + 1)}>بعدی</Link>}
                        </div>
                    )}
                </section>
                <section className="box">
                    <h2>درخواست جدید</h2>
                    {current ? (
                        <p>
                            یک درخواست باز دارید. <Link href={'/tickets/' + current}>ادامهٔ گفتگو</Link>
                        </p>
                    ) : (
                        <Form action="/tickets" method="post">
                            {({ processing, errors }) => (
                                <>
                                    <label>
                                        موضوع
                                        <input required name="subject" maxLength={120} />
                                    </label>
                                    <label>
                                        اولویت
                                        <select name="level" defaultValue="1">
                                            {priority.map((p, i) => (
                                                <option key={p} value={i}>
                                                    {p}
                                                </option>
                                            ))}
                                        </select>
                                    </label>
                                    <label>
                                        پیام
                                        <textarea required name="message" rows={5} maxLength={4000} />
                                    </label>
                                    {Object.keys(errors).length > 0 && (
                                        <small role="alert">
                                            اطلاعات را بررسی کنید. هر حساب فقط یک درخواست باز می‌تواند داشته باشد.
                                        </small>
                                    )}
                                    <button disabled={processing}>ثبت درخواست</button>
                                </>
                            )}
                        </Form>
                    )}
                </section>
            </div>
        </Panel>
    );
}
