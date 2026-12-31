import { Form, Head, Link } from '@inertiajs/react';
import { useEffect, useRef, useState } from 'react';
import { Brand } from '../Panel';

interface RegistrationOptions {
    is_email_verify: number;
    is_invite_force: number;
    is_recaptcha: number;
    recaptcha_site_key?: string;
}

function Captcha({ siteKey }: { siteKey: string }) {
    const element = useRef<HTMLDivElement>(null);
    const [token, setToken] = useState('');
    useEffect(() => {
        const container = element.current;
        if (!container) return;
        const script = document.createElement('script');
        script.src = 'https://www.google.com/recaptcha/api.js?render=explicit';
        script.async = true;
        script.onload = () => {
            const api = (
                window as Window & {
                    grecaptcha?: { render: (el: HTMLElement, options: Record<string, unknown>) => number };
                }
            ).grecaptcha;
            if (container.isConnected)
                api?.render(container, {
                    sitekey: siteKey,
                    callback: setToken,
                    'expired-callback': () => setToken(''),
                });
        };
        document.head.appendChild(script);
        return () => {
            script.onload = null;
            script.remove();
            container.replaceChildren();
        };
    }, [siteKey]);
    return (
        <>
            <div ref={element} />
            <input type="hidden" name="recaptcha_data" value={token} />
        </>
    );
}

function EmailVerification() {
    const [status, setStatus] = useState('');
    const [busy, setBusy] = useState(false);
    return (
        <label>
            کد تأیید ایمیل
            <input name="email_code" inputMode="numeric" autoComplete="one-time-code" required />
            <button
                type="button"
                disabled={busy}
                onClick={async (event) => {
                    const email = event.currentTarget.form?.querySelector<HTMLInputElement>('input[name=email]');
                    if (!email?.reportValidity()) return;
                    setBusy(true);
                    try {
                        const response = await fetch('/api/v1/passport/comm/sendEmailVerify', {
                            method: 'POST',
                            headers: { 'Content-Type': 'application/json', Accept: 'application/json' },
                            body: JSON.stringify({ email: email.value }),
                        });
                        setStatus(response.ok ? 'ایمیل خود را بررسی کنید.' : 'ارسال کد انجام نشد.');
                    } catch {
                        setStatus('ارتباط با سرور برقرار نشد.');
                    } finally {
                        setBusy(false);
                    }
                }}
            >
                ارسال کد تأیید
            </button>
            <small role="status">{status}</small>
        </label>
    );
}

export default function Welcome({
    registering,
    registration,
}: {
    registering: boolean;
    registration?: RegistrationOptions;
}) {
    const title = registering ? 'ایجاد حساب' : 'ورود به حساب';
    return (
        <main className="gate">
            <Head title={title} />
            <div className="gatebox">
                <aside>
                    <Brand />
                    <svg aria-hidden="true" viewBox="0 0 400 320" fill="none">
                        <defs>
                            <linearGradient id="glow" x2="1" y2="1">
                                <stop stopColor="#b7facb" />
                                <stop offset="1" stopColor="#40c098" />
                            </linearGradient>
                        </defs>
                        {Array.from({ length: 14 }, (_, i) => (
                            <rect
                                key={i}
                                x={65 + i * 5}
                                y={35 + i * 2}
                                width={226 - i * 6}
                                height={226 - i * 6}
                                rx={55 - i * 2}
                                transform={`rotate(${i * 6 - 28} 200 160)`}
                                stroke="url(#glow)"
                                strokeWidth="1.5"
                            />
                        ))}
                        <circle cx="280" cy="65" r="9" fill="#cafa90" />
                    </svg>
                    <div>
                        <strong>مرکز پشتیبانی ایربورد</strong>
                        <p>درخواست‌های خود را ثبت کنید و پاسخ‌ها را در حساب‌تان ببینید.</p>
                    </div>
                </aside>
                <section>
                    <h1>{title}</h1>
                    <p>
                        {registering ? 'حساب دارید؟ ' : 'هنوز حساب ندارید؟ '}
                        <Link href={registering ? '/' : '/register'}>{registering ? 'وارد شوید' : 'ثبت‌نام کنید'}</Link>
                    </p>
                    <Form
                        key={title}
                        action={registering ? '/register' : '/login'}
                        method="post"
                        resetOnError={['password', 'password_confirmation']}
                    >
                        {({ processing, errors }) => (
                            <>
                                {registering && (
                                    <label>
                                        نام
                                        <input name="name" autoComplete="name" required maxLength={80} />
                                    </label>
                                )}
                                <label>
                                    ایمیل
                                    <input
                                        name="email"
                                        type="email"
                                        dir="ltr"
                                        placeholder="you@example.com"
                                        autoComplete="email"
                                        required
                                        maxLength={254}
                                    />
                                </label>
                                <label>
                                    رمز عبور
                                    <input
                                        name="password"
                                        dir="ltr"
                                        type="password"
                                        minLength={registering ? 8 : 1}
                                        placeholder={registering ? 'حداقل ۸ نویسه' : ''}
                                        autoComplete={registering ? 'new-password' : 'current-password'}
                                        required
                                    />
                                </label>
                                {registering && (
                                    <label>
                                        تکرار رمز عبور
                                        <input
                                            name="password_confirmation"
                                            type="password"
                                            dir="ltr"
                                            autoComplete="new-password"
                                            required
                                        />
                                    </label>
                                )}
                                {registering && (
                                    <>
                                        <label>
                                            کد دعوت{registration?.is_invite_force ? '' : ' (اختیاری)'}
                                            <input
                                                name="invite_code"
                                                dir="ltr"
                                                required={!!registration?.is_invite_force}
                                            />
                                        </label>
                                        {!!registration?.is_email_verify && <EmailVerification />}
                                        {!!registration?.is_recaptcha && (
                                            <Captcha siteKey={registration.recaptcha_site_key ?? ''} />
                                        )}
                                    </>
                                )}
                                {Object.keys(errors).length > 0 && (
                                    <small role="alert">
                                        {registering
                                            ? errors.password
                                                ? 'رمز عبور و تکرار آن را بررسی کنید.'
                                                : 'نام و ایمیل را بررسی کنید. ممکن است ایمیل قبلاً ثبت شده باشد.'
                                            : 'ورود انجام نشد. ایمیل و رمز عبور را بررسی کنید یا کمی بعد دوباره تلاش کنید.'}
                                    </small>
                                )}
                                <button disabled={processing}>{processing ? 'لطفاً صبر کنید…' : title}</button>
                            </>
                        )}
                    </Form>
                </section>
            </div>
        </main>
    );
}
