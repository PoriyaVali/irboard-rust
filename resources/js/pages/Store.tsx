import { useState } from 'react';
import { Link } from '@inertiajs/react';
import { Panel, formatBytes, money, number } from '../Panel';

interface ProductItem {
    id: number;
    name: string;
    category: string;
    description: string;
    price: number;
    delivery_mode: string;
    in_stock: boolean;
    stock: number | null;
}

interface DeliveryView {
    id: number;
    order_id: number;
    product_id: number;
    product_name: string;
    status: number;
    delivered_at: number | null;
    data?: Record<string, unknown> | null;
}

interface AppItem {
    id: number;
    name: string;
    description: string;
    download_url: string;
    version: string;
    size: string;
    platforms: string[];
}

interface AppBanner {
    id: number;
    title: string;
    image_url: string;
    link_url?: string | null;
}

interface AppCategory {
    id: string;
    title: string;
    apps: AppItem[];
}

interface MusicTrack {
    id: number;
    title: string;
    artist: string;
    album: string;
    file: string;
    size: number;
    duration: number;
    stream_url?: string | null;
}

interface Props {
    balance: number;
    products: ProductItem[];
    purchases: DeliveryView[];
    appstore: {
        banners?: AppBanner[];
        categories?: AppCategory[];
    };
    music: {
        enabled?: boolean;
        daily_limit?: number;
        remaining_downloads?: number;
        tracks?: MusicTrack[];
    };
}

const deliveryModeLabel: Record<string, string> = {
    stock: 'تحویل آنی از انبار',
    unlimited: 'تحویل آنی نامحدود',
    manual: 'تحویل دستی توسط پشتیبانی',
};

export default function Store({ balance, products, purchases, appstore, music }: Props) {
    const [tab, setTab] = useState<'products' | 'apps' | 'music'>('products');
    const [playing, setPlaying] = useState<MusicTrack | null>(null);
    const categories = appstore.categories ?? [];
    const banners = appstore.banners ?? [];
    const tracks = music.tracks ?? [];

    return (
        <Panel title="فروشگاه و رسانه">
            <div className="intro">
                <div>
                    <h1>فروشگاه دیجیتال، اپ‌استور و موسیقی</h1>
                    <p>خرید محصولات دیجیتال با تحویل امن، دریافت نرم‌افزارهای منتخب و پخش موسیقی</p>
                </div>
                <span className="badge">موجودی کیف پول: {money(balance)}</span>
            </div>

            <div className="tabs">
                <button
                    type="button"
                    className={tab === 'products' ? 'tab-active' : 'quiet'}
                    onClick={() => setTab('products')}
                >
                    محصولات دیجیتال ({number(products.length)})
                </button>
                <button
                    type="button"
                    className={tab === 'apps' ? 'tab-active' : 'quiet'}
                    onClick={() => setTab('apps')}
                >
                    اپ‌استور ({number(categories.reduce((acc, c) => acc + c.apps.length, 0))})
                </button>
                <button
                    type="button"
                    className={tab === 'music' ? 'tab-active' : 'quiet'}
                    onClick={() => setTab('music')}
                >
                    کتابخانه موسیقی ({number(tracks.length)})
                </button>
            </div>

            {tab === 'products' && (
                <div className="columns">
                    <section className="box">
                        <h2>محصولات دیجیتال</h2>
                        {!products.length && <p className="empty">هنوز محصول دیجیتالی ثبت نشده است.</p>}
                        {products.map((p) => (
                            <div className="row" key={p.id}>
                                <div>
                                    <strong>{p.name}</strong>
                                    <p>
                                        {p.category} · {deliveryModeLabel[p.delivery_mode] ?? p.delivery_mode}
                                        {p.stock !== null ? ` · موجودی: ${number(p.stock)}` : ''}
                                    </p>
                                    {p.description && <p>{p.description}</p>}
                                </div>
                                <div className="flex flex-col items-end gap-2">
                                    <strong>{money(p.price)}</strong>
                                    <Link
                                        as="button"
                                        method="post"
                                        href={`/store/products/${p.id}/buy`}
                                        disabled={!p.in_stock}
                                    >
                                        {p.in_stock ? 'خرید محصول' : 'ناموجود'}
                                    </Link>
                                </div>
                            </div>
                        ))}
                    </section>

                    <section className="box">
                        <h2>خریدها و تحویل‌های من</h2>
                        {!purchases.length && <p className="empty">هنوز محصولی خریداری نکرده‌اید.</p>}
                        {purchases.map((d) => (
                            <div className="row" key={d.id}>
                                <div className="w-full">
                                    <div className="flex justify-between items-center gap-2">
                                        <strong>
                                            {d.product_name || `محصول #${number(d.product_id)}`} (سفارش #
                                            {number(d.order_id)})
                                        </strong>
                                        <span className={d.status === 1 ? 'badge' : 'badge muted'}>
                                            {d.status === 1 ? 'تحویل شده' : 'در انتظار تحویل'}
                                        </span>
                                    </div>
                                    {d.status === 1 && d.data && (
                                        <details className="mt-2">
                                            <summary className="cursor-pointer">نمایش اطلاعات تحویل‌شده</summary>
                                            <pre
                                                dir="ltr"
                                                className="mt-2 p-3 rounded bg-[#f1f5f3] text-xs overflow-x-auto"
                                            >
                                                {JSON.stringify(d.data, null, 2)}
                                            </pre>
                                        </details>
                                    )}
                                </div>
                            </div>
                        ))}
                    </section>
                </div>
            )}

            {tab === 'apps' && (
                <section className="box">
                    <h2>فروشگاه اپلیکیشن</h2>
                    {banners.length > 0 && (
                        <div className="stats">
                            {banners.map((b) => (
                                <div className="stat" key={b.id}>
                                    <strong>{b.title}</strong>
                                    {b.link_url && (
                                        <a href={b.link_url} target="_blank" rel="noreferrer">
                                            مشاهده
                                        </a>
                                    )}
                                </div>
                            ))}
                        </div>
                    )}
                    {!categories.length && <p className="empty">هنوز برنامه‌ای در اپ‌استور منتشر نشده است.</p>}
                    {categories.map((cat) => (
                        <div key={cat.id} className="mb-6">
                            <h3 className="font-bold text-base mb-2">{cat.title || cat.id}</h3>
                            {cat.apps.map((app) => (
                                <div className="row" key={app.id}>
                                    <div>
                                        <strong>{app.name}</strong>
                                        <p>
                                            نسخه {app.version || '—'} · {app.size || '—'}
                                            {app.platforms.length ? ` · ${app.platforms.join(', ')}` : ''}
                                        </p>
                                        {app.description && <p>{app.description}</p>}
                                    </div>
                                    {app.download_url && (
                                        <a href={app.download_url} target="_blank" rel="noreferrer" className="badge">
                                            دانلود
                                        </a>
                                    )}
                                </div>
                            ))}
                        </div>
                    ))}
                </section>
            )}

            {tab === 'music' && (
                <section className="box">
                    <div className="flex justify-between items-center flex-wrap gap-2 mb-4">
                        <h2 className="!mb-0">کتابخانه موسیقی</h2>
                        <span className="badge">
                            سهمیه دانلود باقی‌مانده امروز: {number(music.remaining_downloads ?? 0)} /{' '}
                            {number(music.daily_limit ?? 10)}
                        </span>
                    </div>
                    {playing && (
                        <div className="flash">
                            <div className="mb-2">
                                در حال پخش: {playing.title} — {playing.artist}
                            </div>
                            <audio
                                controls
                                autoPlay
                                src={playing.stream_url || `/music/t/${playing.file}`}
                                className="w-full"
                            />
                        </div>
                    )}
                    {!tracks.length && <p className="empty">هنوز قطعه‌ای منتشر نشده است.</p>}
                    {tracks.map((t) => (
                        <div className="row" key={t.id}>
                            <div>
                                <strong>{t.title}</strong>
                                <p>
                                    {t.artist || 'ناشناس'}
                                    {t.album ? ` · ${t.album}` : ''} · {formatBytes(t.size)}
                                </p>
                            </div>
                            <div className="flex gap-2">
                                <button type="button" onClick={() => setPlaying(t)}>
                                    پخش
                                </button>
                                <a
                                    href={t.stream_url || `/music/t/${t.file}`}
                                    target="_blank"
                                    rel="noreferrer"
                                    className="quiet px-3 py-2 rounded-[11px]"
                                >
                                    لینک مستقیم
                                </a>
                            </div>
                        </div>
                    ))}
                </section>
            )}
        </Panel>
    );
}
