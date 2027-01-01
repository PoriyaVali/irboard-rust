import { Form, Link } from '@inertiajs/react';
import { money, number } from '../../Panel';
import type {
    AdminAppItem,
    AdminBanner,
    AdminDelivery,
    AdminProduct,
    MusicSection,
    MusicSectionLink,
    MusicSettings,
    MusicTrack,
} from './AdminTypes';

interface Props {
    basePath: string;
    currency: string;
    products: AdminProduct[];
    deliveries: AdminDelivery[];
    apps: AdminAppItem[];
    banners: AdminBanner[];
    musicSettings: MusicSettings;
    musicSections: MusicSection[];
    musicSectionLinks: MusicSectionLink[];
    musicTracks: MusicTrack[];
}

const deliveryLabel = { stock: 'انبار آنی', unlimited: 'نامحدود', manual: 'دستی' };

export function StoreTab({
    basePath,
    currency,
    products,
    deliveries,
    apps,
    banners,
    musicSettings,
    musicSections,
    musicSectionLinks,
    musicTracks,
}: Props) {
    return (
        <div className="grid gap-6">
            <div className="grid-2">
                <section className="box">
                    <h2>محصولات دیجیتال و انبار</h2>
                    <Form action={`${basePath}/products`} method="post" resetOnSuccess>
                        {({ processing }) => (
                            <>
                                <label>
                                    نام محصول / دسته‌بندی
                                    <div className="flex gap-2">
                                        <input name="name" required placeholder="اکانت اپل آیدی" />
                                        <input name="category" defaultValue="digital" />
                                    </div>
                                </label>
                                <label>
                                    قیمت / نحوه تحویل
                                    <div className="flex gap-2">
                                        <input name="price" type="number" min={0} required />
                                        <select name="delivery" defaultValue="stock">
                                            <option value="stock">انبار آنی</option>
                                            <option value="unlimited">نامحدود</option>
                                            <option value="manual">دستی</option>
                                        </select>
                                    </div>
                                </label>
                                <label>
                                    توضیحات
                                    <input name="description" maxLength={1000} />
                                </label>
                                <label>
                                    سقف خرید هر کاربر (خالی یعنی بدون سقف)
                                    <input name="per_user_limit" type="number" min={1} />
                                </label>
                                <label>
                                    محتوای نامحدود (فقط در حالت نامحدود)
                                    <input name="content" placeholder="کد یا دستورالعمل مشترک" />
                                </label>
                                <button disabled={processing}>ثبت محصول</button>
                            </>
                        )}
                    </Form>
                    <div className="mt-4">
                        {products.map((p) => (
                            <div className="row" key={p.id}>
                                <div>
                                    <strong>
                                        #{number(p.id)} · {p.name}
                                    </strong>
                                    <p>
                                        {money(p.price, currency)} · {deliveryLabel[p.delivery]}
                                        {p.delivery === 'stock' && ` · موجودی: ${number(p.stock.available)}`}
                                        {p.waiting > 0 && ` · در انتظار تحویل: ${number(p.waiting)}`}
                                        {!p.show && ' · مخفی'}
                                    </p>
                                </div>
                                <Link
                                    as="button"
                                    method="post"
                                    className="danger-btn !px-2 !py-1 text-xs"
                                    href={`${basePath}/products/${p.id}/drop`}
                                >
                                    حذف
                                </Link>
                            </div>
                        ))}
                    </div>
                </section>

                <section className="box">
                    <h2>شارژ انبار و تحویل‌های دستی</h2>
                    <Form action={`${basePath}/products/stock`} method="post" resetOnSuccess>
                        {({ processing }) => (
                            <>
                                <label>
                                    محصول
                                    <select name="product_id" required defaultValue={products[0]?.id ?? ''}>
                                        {products.map((p) => (
                                            <option key={p.id} value={p.id}>
                                                {p.name}
                                            </option>
                                        ))}
                                    </select>
                                </label>
                                <label>
                                    اقلام (هر خط یک مورد؛ فرمت `account|secret`)
                                    <textarea name="text" dir="ltr" rows={3} required />
                                </label>
                                <button disabled={processing || !products.length}>افزودن به انبار</button>
                            </>
                        )}
                    </Form>
                    <h3 className="mt-6 font-bold">تحویل‌های در انتظار</h3>
                    {!deliveries.length && <p className="empty mt-2">تحویل دستی در انتظاری نیست.</p>}
                    {deliveries.map((d) => (
                        <Form
                            key={d.id}
                            action={`${basePath}/deliveries/${d.id}/deliver`}
                            method="post"
                            className="row block"
                        >
                            {({ processing }) => (
                                <>
                                    <strong>
                                        {d.product ?? `محصول #${number(d.product_id)}`} — {d.email ?? '—'}
                                    </strong>
                                    <p dir="ltr">{d.trade_no}</p>
                                    <div className="flex flex-wrap gap-2 mt-2">
                                        {d.fields.map((field) => (
                                            <input
                                                key={field.key}
                                                name={`data.${field.key}`}
                                                placeholder={field.label}
                                            />
                                        ))}
                                        <input name="note" placeholder="توضیح برای خریدار (اختیاری)" />
                                        <button disabled={processing}>تحویل</button>
                                    </div>
                                </>
                            )}
                        </Form>
                    ))}
                </section>
            </div>

            <div className="grid-2">
                <section className="box">
                    <h2>اپ‌استور و پروب لینک</h2>
                    <Form action={`${basePath}/apps/probe`} method="post" className="mb-4">
                        {({ processing }) => (
                            <div className="flex gap-2 items-end">
                                <label className="flex-1">
                                    بررسی سلامت لینک دانلود (HTTPS)
                                    <input name="url" dir="ltr" required placeholder="https://..." />
                                </label>
                                <button disabled={processing} className="quiet">
                                    پروب URL
                                </button>
                            </div>
                        )}
                    </Form>
                    <Form action={`${basePath}/apps`} method="post" resetOnSuccess>
                        {({ processing }) => (
                            <>
                                <label>
                                    نام اپلیکیشن / دسته‌بندی
                                    <div className="flex gap-2">
                                        <input name="name" required />
                                        <select name="category" defaultValue="android">
                                            <option value="android">اندروید</option>
                                            <option value="windows">ویندوز</option>
                                            <option value="ios">آیفون</option>
                                            <option value="macos">مک</option>
                                        </select>
                                    </div>
                                </label>
                                <label>
                                    لینک دانلود (HTTPS) / نسخه
                                    <div className="flex gap-2">
                                        <input name="download_url" dir="ltr" required />
                                        <input name="version" dir="ltr" placeholder="1.0.0" />
                                    </div>
                                </label>
                                <button disabled={processing}>ثبت اپلیکیشن</button>
                            </>
                        )}
                    </Form>
                    {apps.map((a) => (
                        <div className="row" key={a.id}>
                            <div>
                                <strong>
                                    {a.name} ({a.category})
                                </strong>
                                <p dir="ltr">{a.version || '—'}</p>
                            </div>
                            <Link
                                as="button"
                                method="post"
                                className="danger-btn !px-2 !py-1 text-xs"
                                href={`${basePath}/apps/${a.id}/drop`}
                            >
                                حذف
                            </Link>
                        </div>
                    ))}
                </section>

                <section className="box">
                    <h2>بنرهای اپ‌استور</h2>
                    <Form action={`${basePath}/banners`} method="post" resetOnSuccess>
                        {({ processing }) => (
                            <>
                                <label>
                                    عنوان بنر
                                    <input name="title" required />
                                </label>
                                <label>
                                    آدرس تصویر (HTTPS)
                                    <input name="image_url" dir="ltr" required />
                                </label>
                                <label>
                                    لینک کلیک (اختیاری)
                                    <input name="link_url" dir="ltr" />
                                </label>
                                <button disabled={processing}>افزودن بنر</button>
                            </>
                        )}
                    </Form>
                    {banners.map((b) => (
                        <div className="row" key={b.id}>
                            <strong>{b.title}</strong>
                            <Link
                                as="button"
                                method="post"
                                className="danger-btn !px-2 !py-1 text-xs"
                                href={`${basePath}/banners/${b.id}/drop`}
                            >
                                حذف
                            </Link>
                        </div>
                    ))}
                </section>
            </div>

            <section className="box">
                <h2>کتابخانه موسیقی (نسخه {musicSettings.rev})</h2>
                <div className="grid-2">
                    <Form action={`${basePath}/music/settings`} method="post">
                        {({ processing }) => (
                            <>
                                <h3>تنظیمات بخش موزیک</h3>
                                <label>
                                    وضعیت / محدود به اشتراک فعال / سقف دانلود روزانه
                                    <div className="flex gap-2">
                                        <select name="enabled" defaultValue={musicSettings.enabled ? '1' : '0'}>
                                            <option value="1">فعال</option>
                                            <option value="0">غیرفعال</option>
                                        </select>
                                        <select name="active_only" defaultValue={musicSettings.active_only ? '1' : '0'}>
                                            <option value="0">همه کاربران</option>
                                            <option value="1">فقط اشتراک فعال</option>
                                        </select>
                                        <input
                                            name="daily_limit"
                                            type="number"
                                            min={0}
                                            max={1000}
                                            defaultValue={musicSettings.daily_limit}
                                        />
                                    </div>
                                </label>
                                <label>
                                    هاست‌های مجاز (HTTPS)
                                    <input
                                        name="hosts"
                                        dir="ltr"
                                        defaultValue={(musicSettings.hosts ?? []).join(',')}
                                    />
                                </label>
                                <button disabled={processing}>ذخیره تنظیمات موزیک</button>
                            </>
                        )}
                    </Form>

                    <div className="grid gap-4">
                        <Form action={`${basePath}/music/sections`} method="post" resetOnSuccess>
                            {({ processing }) => (
                                <div className="flex gap-2 items-end">
                                    <label className="flex-1">
                                        بخش جدید
                                        <input name="name" required placeholder="پیشنهاد سردبیر" />
                                    </label>
                                    <button disabled={processing}>ایجاد</button>
                                </div>
                            )}
                        </Form>
                        <Form action={`${basePath}/music/stream`} method="post" resetOnSuccess>
                            {({ processing }) => (
                                <>
                                    <h3>افزودن ترک استریم (HTTPS)</h3>
                                    <div className="flex gap-2">
                                        <input name="title" required placeholder="عنوان ترک" />
                                        <input name="artist" placeholder="هنرمند" />
                                    </div>
                                    <input name="stream_url" dir="ltr" required placeholder="https://.../song.mp3" />
                                    <button disabled={processing}>ثبت ترک</button>
                                </>
                            )}
                        </Form>
                    </div>
                </div>

                <div className="grid-2 mt-6">
                    <div>
                        <h3 className="font-bold mb-2">بخش‌ها ({number(musicSections.length)})</h3>
                        {musicSections.map((sec) => {
                            const linkedCount = musicSectionLinks.filter((l) => l.section_id === sec.id).length;
                            return (
                                <div className="row flex-col items-stretch" key={sec.id}>
                                    <div className="flex justify-between items-center">
                                        <strong>
                                            {sec.name} ({number(linkedCount)} ترک)
                                        </strong>
                                        <Link
                                            as="button"
                                            method="post"
                                            className="danger-btn !px-2 !py-1 text-xs"
                                            href={`${basePath}/music/sections/${sec.id}/drop`}
                                        >
                                            حذف بخش
                                        </Link>
                                    </div>
                                    {musicTracks.length > 0 && (
                                        <Form
                                            action={`${basePath}/music/sections/${sec.id}/tracks`}
                                            method="post"
                                            className="!mt-2 flex gap-2"
                                        >
                                            {({ processing }) => (
                                                <>
                                                    <select name="track_id" defaultValue={musicTracks[0]?.id ?? ''}>
                                                        {musicTracks.map((t) => (
                                                            <option key={t.id} value={t.id}>
                                                                {t.title}
                                                            </option>
                                                        ))}
                                                    </select>
                                                    <select name="action" defaultValue="add" className="!w-28">
                                                        <option value="add">افزودن</option>
                                                        <option value="remove">حذف</option>
                                                    </select>
                                                    <button disabled={processing} className="quiet">
                                                        اعمال
                                                    </button>
                                                </>
                                            )}
                                        </Form>
                                    )}
                                </div>
                            );
                        })}
                    </div>

                    <div>
                        <h3 className="font-bold mb-2">ترک‌ها ({number(musicTracks.length)})</h3>
                        {musicTracks.map((t) => (
                            <div className="row" key={t.id}>
                                <div>
                                    <strong>{t.title}</strong>
                                    <p>
                                        {t.artist || 'ناشناس'} · {t.format} · پخش: {number(t.play_count)}
                                    </p>
                                </div>
                                <Link
                                    as="button"
                                    method="post"
                                    className="danger-btn !px-2 !py-1 text-xs"
                                    href={`${basePath}/music/tracks/${t.id}/drop`}
                                >
                                    حذف
                                </Link>
                            </div>
                        ))}
                    </div>
                </div>
            </section>
        </div>
    );
}
