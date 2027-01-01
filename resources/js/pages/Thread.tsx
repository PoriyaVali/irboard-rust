import { Form, Link } from '@inertiajs/react';
import { Panel, number, priority, type Ticket } from '../Panel';

interface Message {
    id: number;
    user_id: number;
    message: string;
}
interface ThreadProps {
    ticket: Ticket;
    messages: Message[];
    viewer: number;
    /** Support has answered, or the viewer is support. */
    may_write: boolean;
}
export default function Thread({ ticket, messages, viewer, may_write }: ThreadProps) {
    const path = '/tickets/' + ticket.id;
    return (
        <Panel title={ticket.subject}>
            <Link href="/dashboard">بازگشت به درخواست‌ها</Link>
            <div className="intro">
                <div>
                    <p>
                        درخواست {number(ticket.id)} · اولویت {priority[ticket.level]}
                    </p>
                    <h1>{ticket.subject}</h1>
                </div>
                {ticket.closed ? (
                    <span className="badge muted">بسته</span>
                ) : (
                    <Link
                        as="button"
                        className="quiet"
                        href={path + '/close'}
                        method="post"
                        onBefore={() => window.confirm('این گفتگو بسته شود؟ پس از بستن امکان پاسخ وجود ندارد.')}
                    >
                        بستن درخواست
                    </Link>
                )}
            </div>
            <section className="box">
                {messages.map((m) => (
                    <article key={m.id} className={viewer === m.user_id ? 'mine' : ''}>
                        <strong>
                            {viewer === m.user_id ? 'شما' : ticket.user_id === m.user_id ? 'کاربر' : 'پشتیبانی'}
                        </strong>
                        <div dir="auto">{m.message}</div>
                    </article>
                ))}
                {!may_write && !ticket.closed && <p>پیام شما رسیده است؛ پس از پاسخ پشتیبانی می‌توانید ادامه دهید.</p>}
                {may_write && (
                    <Form action={path + '/reply'} method="post" resetOnSuccess>
                        {({ processing, errors }) => (
                            <>
                                <label>
                                    پاسخ
                                    <textarea name="message" rows={3} required maxLength={4000} />
                                </label>
                                {errors.message && <small role="alert">{errors.message}</small>}
                                <button disabled={processing}>ارسال پاسخ</button>
                            </>
                        )}
                    </Form>
                )}
            </section>
        </Panel>
    );
}
