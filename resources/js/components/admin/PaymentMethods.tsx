import { Form, Link } from '@inertiajs/react';
import { useState } from 'react';
import type { PaymentForm, PaymentGateway, PaymentProxyInfo } from './AdminTypes';

const KINDS: Record<string, string> = {
    ZibalPayment: 'زیبال (درگاه آنلاین)',
    Card2Card: 'کارت به کارت',
};

interface Props {
    basePath: string;
    payments: PaymentGateway[];
    forms: Record<string, PaymentForm>;
    proxy: PaymentProxyInfo;
}

export function PaymentMethods({ basePath, payments, forms, proxy }: Props) {
    const [editing, setEditing] = useState<PaymentGateway | null>(null);
    const [kind, setKind] = useState(Object.keys(forms)[0] ?? '');
    const fields = editing?.form ?? forms[kind] ?? {};

    return (
        <section className="box">
            <div className="flex justify-between items-center flex-wrap gap-2 mb-4">
                <h2 className="!mb-0">درگاه‌های پرداخت</h2>
                <div className="flex flex-wrap gap-2">
                    <span className={proxy.enabled ? 'badge' : 'badge muted'}>
                        پروکسی پرداخت: {proxy.enabled ? 'فعال' : 'غیرفعال'}
                    </span>
                    <Link as="button" method="post" className="quiet" href={`${basePath}/payments/proxy-check`}>
                        تست پروکسی
                    </Link>
                    <Link as="button" method="post" className="quiet" href={`${basePath}/payments/check-pending`}>
                        بررسی تراکنش‌های معلق
                    </Link>
                </div>
            </div>

            <Form
                key={editing ? `edit-${editing.id}` : `new-${kind}`}
                action={`${basePath}/payments`}
                method="post"
                resetOnSuccess
                onSuccess={() => setEditing(null)}
                transform={({ field, ...data }) => ({ ...data, config_json: JSON.stringify(field ?? {}) })}
            >
                {({ processing }) => (
                    <>
                        {editing && <input type="hidden" name="id" value={editing.id} />}
                        <label>
                            {editing ? `ویرایش «${editing.name}»` : 'درگاه تازه'}
                            <div className="flex gap-2 flex-wrap">
                                {editing ? (
                                    <input type="hidden" name="payment" value={editing.payment} />
                                ) : (
                                    <select name="payment" value={kind} onChange={(e) => setKind(e.target.value)}>
                                        {Object.keys(forms).map((name) => (
                                            <option key={name} value={name}>
                                                {KINDS[name] ?? name}
                                            </option>
                                        ))}
                                    </select>
                                )}
                                <input
                                    name="name"
                                    required
                                    maxLength={80}
                                    placeholder="نامی که کاربر می‌بیند"
                                    defaultValue={editing?.name}
                                />
                            </div>
                        </label>
                        {Object.entries(fields).map(([name, field]) => (
                            <label key={name}>
                                {field.label}
                                <input
                                    name={`field.${name}`}
                                    placeholder={field.description}
                                    defaultValue={field.value ?? ''}
                                />
                            </label>
                        ))}
                        <label>
                            کارمزدی که به مبلغ اضافه می‌شود: ثابت (تومان) / درصد
                            <div className="flex gap-2">
                                <input
                                    name="handling_fee_fixed"
                                    dir="ltr"
                                    inputMode="numeric"
                                    placeholder="0"
                                    defaultValue={editing?.handling_fee_fixed ?? ''}
                                />
                                <input
                                    name="handling_fee_percent"
                                    dir="ltr"
                                    inputMode="decimal"
                                    placeholder="0"
                                    defaultValue={editing?.handling_fee_percent ?? ''}
                                />
                            </div>
                        </label>
                        <label>
                            دامنهٔ بازگشت از بانک (اختیاری)
                            <input
                                name="notify_domain"
                                dir="ltr"
                                placeholder="https://pay.example.com"
                                defaultValue={editing?.notify_domain ?? ''}
                            />
                        </label>
                        <div className="flex gap-2">
                            <button disabled={processing}>{editing ? 'ذخیره' : 'افزودن درگاه'}</button>
                            {editing && (
                                <button type="button" className="quiet" onClick={() => setEditing(null)}>
                                    انصراف
                                </button>
                            )}
                        </div>
                    </>
                )}
            </Form>

            <div className="mt-4">
                {payments.map((p) => (
                    <div className="row" key={p.id}>
                        <div>
                            <strong>
                                {p.name} ({KINDS[p.payment] ?? p.payment})
                            </strong>
                            {!p.form && <p>این درگاه پشتیبانی نمی‌شود و کاربران نمی‌توانند با آن پرداخت کنند.</p>}
                            {p.notify_url && p.payment !== 'Card2Card' && (
                                <p dir="ltr" className="text-xs break-all">
                                    {p.notify_url}
                                </p>
                            )}
                        </div>
                        <div className="flex gap-1 items-center">
                            <span className={p.enable ? 'badge' : 'badge muted'}>{p.enable ? 'فعال' : 'غیرفعال'}</span>
                            {p.form && (
                                <button
                                    type="button"
                                    className="quiet !px-2 !py-1 text-xs"
                                    onClick={() => setEditing(p)}
                                >
                                    ویرایش
                                </button>
                            )}
                            <Link
                                as="button"
                                method="post"
                                className="quiet !px-2 !py-1 text-xs"
                                href={`${basePath}/payments/${p.id}/toggle`}
                            >
                                تغییر وضعیت
                            </Link>
                            <Link
                                as="button"
                                method="post"
                                className="danger-btn !px-2 !py-1 text-xs"
                                href={`${basePath}/payments/${p.id}/drop`}
                            >
                                حذف
                            </Link>
                        </div>
                    </div>
                ))}
            </div>
        </section>
    );
}
