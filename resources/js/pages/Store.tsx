import { useState } from 'react';
import { Link } from '@inertiajs/react';
import { Panel, formatBytes, money, number } from '../Panel';

interface ProductItem {
    id: number;
    name: string;
    category: string | null;
    description: string | null;
    price: number;
    delivery: string;
    in_stock: boolean;
    /** Only when they are nearly gone. */
    remaining: number | null;
}

interface Purchase {
    trade_no: string;
    name: string;
    status: 'delivered' | 'waiting';
}

/** What a purchase holds. It is sent only when its owner opens it. */
interface Opened {
    trade_no: string;
    delivery: {
        status: 'delivered' | 'waiting';
        fields: { key: string; label: string; type: string; secret: boolean; value: unknown }[];
        note: string | null;
    } | null;
}

function Contents({ delivery }: { delivery: Opened['delivery'] }) {
    if (!delivery?.fields.length) {
        return <p>هنوز چیزی تحویل نشده است.</p>;
    }
    return (
        <dl className="mt-2 p-3 rounded bg-[#f1f5f3] text-sm overflow-x-auto">
            {delivery.fields.map((field) => (
                <div key={field.key} className="flex justify-between gap-4">
                    <dt>{field.label}</dt>
                    <dd dir="ltr">
                        {field.type === 'link' ? (
                            <a href={String(field.value)} target="_blank" rel="noreferrer">
                                {String(field.value)}
                            </a>
                        ) : (
                            String(field.value)
                        )}
                    </dd>
                </div>
            ))}
            {delivery.note && <p>{delivery.note}</p>}
        </dl>
    );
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
    artist: string | null;
    album: string | null;
    file: string;
    size: number;
    duration: number;
    stream_url?: string | null;
}

interface Props {
    balance: number;
    products: ProductItem[];
    purchases: Purchase[];
    opened: Opened | null;
    appstore: {
        banners?: AppBanner[];
        categories?: AppCategory[];
    };
    music: {
        enabled?: boolean;
        quota?: { limit: number; left: number };
        tracks?: MusicTrack[];
    };
}

const deliveryModeLabel: Record<string, string> = {
    stock: 'تحویل آنی از انبار',
    unlimited: 'تحویل آنی نامحدود',
    manual: 'تحویل دستی توسط پشتیبانی',
};

export default function Store({ balance, products, purchases, opened, appstore, music }: Props) {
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
                                        {p.category && `${p.category} · `}
                                        {deliveryModeLabel[p.delivery] ?? p.delivery}
                                        {p.remaining ? ` · تنها ${number(p.remaining)} عدد مانده` : ''}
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
                        {purchases.map((purchase) => (
                            <div className="row" key={purchase.trade_no}>
                                <div className="w-full">
                                    <div className="flex justify-between items-center gap-2">
                                        <strong>{purchase.name}</strong>
                                        <span className={purchase.status === 'delivered' ? 'badge' : 'badge muted'}>
                                            {purchase.status === 'delivered' ? 'تحویل شده' : 'در انتظار تحویل'}
                                        </span>
                                    </div>
                                    {opened?.trade_no === purchase.trade_no ? (
                                        <Contents delivery={opened.delivery} />
                                    ) : (
                                        purchase.status === 'delivered' && (
                                            <Link
                                                href={`/store?order=${purchase.trade_no}`}
                                                preserveScroll
                                                preserveState
                                            >
                                                نمایش اطلاعات تحویل‌شده
                                            </Link>
                                        )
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
                            سهمیه دانلود باقی‌مانده امروز: {number(music.quota?.left ?? 0)} /{' '}
                            {number(music.quota?.limit ?? 0)}
                        </span>
                    </div>
                    {playing && (
                        <div className="flash">
                            <div className="mb-2">
                                در حال پخش: {playing.title} — {playing.artist || 'ناشناس'}
                            </div>
                            <audio
                                controls
                                autoPlay
                                src={playing.stream_url || `/music/${playing.file}`}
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
                                    href={t.stream_url || `/music/${t.file}`}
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
