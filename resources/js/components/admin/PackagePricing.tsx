import { router } from '@inertiajs/react';
import { useState } from 'react';
import { money, number } from '../../Panel';
import { packagePrice } from '../../packages';
import type { CustomPlanConfig, PackageOffer, PackagePeriod, QuotaType } from './AdminTypes';

interface Props {
    basePath: string;
    currency: string;
    customPlan: CustomPlanConfig;
    /** What the admin reads about a reason the server gives. */
    reasons: Record<string, string>;
}

const quotaTypes: Record<QuotaType, string> = {
    unknown: 'تعیین‌نشده — خارج از محاسبه',
    finite_total: 'حجم کلِ محدود، بدون شارژ مجدد',
    unlimited_fup: 'نامحدود / مصرف منصفانه — خارج از محاسبه',
};

const periods: Record<PackagePeriod, string> = {
    month_price: '۳۰ روز',
    quarter_price: '۹۰ روز',
    half_year_price: '۱۸۰ روز',
    year_price: '۳۶۵ روز',
};

const samples = [
    [20, 30],
    [50, 30],
    [100, 30],
    [100, 90],
    [200, 180],
] as const;

const usd = (value: number) => `$${value.toFixed(2)}`;

export function PackagePricing({ basePath, currency, customPlan, reasons }: Props) {
    const { configuration, candidates, validation, preview } = customPlan;
    const [enabled, setEnabled] = useState(configuration.enabled);
    const [types, setTypes] = useState(
        () => new Map<number, QuotaType>(candidates.map((plan) => [plan.plan_id, plan.quota_type])),
    );
    // A deleted plan has no row to untick: its references go with the next save.
    const [references, setReferences] = useState(() =>
        configuration.references.filter((row) => candidates.some((plan) => plan.plan_id === row.plan_id)),
    );
    const [saving, setSaving] = useState(false);

    const isReference = (plan: number, period: PackagePeriod) =>
        references.some((row) => row.plan_id === plan && row.period === period);

    const setReference = (plan: number, period: PackagePeriod, on: boolean) =>
        setReferences((rows) => [
            ...rows.filter((row) => row.plan_id !== plan || row.period !== period),
            ...(on ? [{ plan_id: plan, period }] : []),
        ]);

    const setType = (plan: number, type: QuotaType) => {
        setTypes((all) => new Map(all).set(plan, type));
        if (type !== 'finite_total') setReferences((rows) => rows.filter((row) => row.plan_id !== plan));
    };

    /** What speaks against a price, whatever type of traffic the form says. */
    const against = (offer: PackageOffer) => offer.reasons.filter((why) => why !== 'not_finite_total');

    const save = () =>
        router.post(
            `${basePath}/plans/custom`,
            {
                settings_revision: customPlan.settings_revision,
                source_revision: customPlan.source_revision,
                configuration: {
                    enabled,
                    classifications: [...types]
                        .filter(([, type]) => type !== 'unknown')
                        .map(([plan_id, quota_type]) => ({ plan_id, quota_type })),
                    references,
                },
            },
            { preserveScroll: true, onStart: () => setSaving(true), onFinish: () => setSaving(false) },
        );

    return (
        <section className="box">
            <h2>تعرفه دست‌دوز</h2>
            <p>
                مشتری حجم و مدت را خودش انتخاب می‌کند. قیمت از روی دوره‌هایی حساب می‌شود که این‌جا مرجع می‌کنید: فقط پلن‌هایی
                که حجم کلِ محدود دارند و گروه، تعداد دستگاه و سرعتشان یکی است. قیمت پلن‌ها همان است که در فهرست بالا ویرایش
                می‌کنید.
            </p>

            {validation.errors.map((error, i) => (
                <p key={i} role="alert">
                    <span className="badge-warn">
                        {error.plan_id && `پلن #${number(error.plan_id)}`}
                        {error.period && ` (${periods[error.period]})`}
                        {error.plan_id && ': '}
                        {reasons[error.code] ?? error.code}
                    </span>
                </p>
            ))}

            <div className="table-wrap">
                <table className="admin-table">
                    <thead>
                        <tr>
                            <th>پلن</th>
                            <th>نوع حجم</th>
                            <th>دوره‌های مرجع</th>
                        </tr>
                    </thead>
                    <tbody>
                        {candidates.map((plan) => {
                            const offers = plan.periods.filter((offer) => !offer.reasons.includes('missing_price'));
                            const why = [...new Set(offers.flatMap(against))];
                            const type = types.get(plan.plan_id) ?? 'unknown';
                            return (
                                <tr key={plan.plan_id}>
                                    <td>
                                        <strong>{plan.plan_name}</strong>
                                        <br />
                                        {number(plan.volume_gb)} GB
                                    </td>
                                    <td>
                                        <select
                                            aria-label={`نوع حجم ${plan.plan_name}`}
                                            value={type}
                                            onChange={(e) => setType(plan.plan_id, e.target.value as QuotaType)}
                                        >
                                            {Object.entries(quotaTypes).map(([key, label]) => (
                                                <option key={key} value={key}>
                                                    {label}
                                                </option>
                                            ))}
                                        </select>
                                    </td>
                                    <td>
                                        {!offers.length && reasons.missing_price}
                                        {offers.map((offer) => {
                                            const on = isReference(plan.plan_id, offer.period);
                                            const fit = type === 'finite_total' && !against(offer).length;
                                            return (
                                                <label key={offer.period} className="!flex items-center gap-2">
                                                    <input
                                                        type="checkbox"
                                                        className="!w-auto"
                                                        checked={on}
                                                        disabled={!on && !fit}
                                                        onChange={(e) =>
                                                            setReference(plan.plan_id, offer.period, e.target.checked)
                                                        }
                                                    />
                                                    {periods[offer.period]} — {money(offer.price_toman ?? 0, currency)}
                                                    {offer.price_usd !== null && ` (${usd(offer.price_usd)})`}
                                                </label>
                                            );
                                        })}
                                        {why.map((code) => (
                                            <small key={code} className="block">
                                                {reasons[code] ?? code}
                                            </small>
                                        ))}
                                    </td>
                                </tr>
                            );
                        })}
                    </tbody>
                </table>
            </div>

            {preview.enabled && (
                <p>
                    قیمت پایه از روی مرجع‌های ذخیره‌شده: <strong>{usd(preview.model.base_usd)}</strong> · نرخ دلار:{' '}
                    {money(preview.exchange_rate, currency)}
                    {samples.map(([gb, days]) => (
                        <span key={`${gb}-${days}`} className="block">
                            {number(gb)} گیگابایت، {number(days)} روز:{' '}
                            <strong>
                                {money(packagePrice(preview.model, preview.exchange_rate, gb, days), currency)}
                            </strong>
                        </span>
                    ))}
                </p>
            )}

            <label className="!flex items-center gap-2">
                <input
                    type="checkbox"
                    className="!w-auto"
                    checked={enabled}
                    onChange={(e) => setEnabled(e.target.checked)}
                />
                فروش تعرفه دست‌دوز فعال باشد
            </label>
            <small>
                اول با فروش خاموش ذخیره کنید تا قیمت‌های نمونه را ببینید. اگر بعداً یکی از مرجع‌ها مخفی یا حذف شود یا قیمتش
                را از دست بدهد، فروش تا بررسی دوبارهٔ شما متوقف می‌شود.
            </small>
            <button type="button" disabled={saving} onClick={save}>
                ذخیره تعرفه دست‌دوز
            </button>
        </section>
    );
}
