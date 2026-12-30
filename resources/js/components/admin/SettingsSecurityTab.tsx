import { Form, Link } from '@inertiajs/react';
import { number } from '../../Panel';
import type { BotChannel, DeviceBan, SharedDevice, SmartBotInfo, UserNetworkRow } from './AdminTypes';

interface Props {
    basePath: string;
    config: Record<string, unknown>;
    securePath: string;
    smartbot: SmartBotInfo;
    botChannels: BotChannel[];
    sharedDevices: SharedDevice[];
    deviceBans: DeviceBan[];
    userNetworks: UserNetworkRow[];
}

function strVal(config: Record<string, unknown>, key: string, fallback = ''): string {
    const v = config[key];
    if (v === null || v === undefined) return fallback;
    if (typeof v === 'string') return v;
    if (typeof v === 'number' || typeof v === 'boolean') return String(v);
    if (typeof v === 'object') return JSON.stringify(v);
    return fallback;
}

function flagVal(config: Record<string, unknown>, key: string, fallback = false): string {
    const v = config[key];
    if (v === undefined || v === null) return fallback ? '1' : '0';
    return v === true || v === 1 || v === '1' || v === 'true' ? '1' : '0';
}

export function SettingsSecurityTab({
    basePath,
    config,
    securePath,
    smartbot,
    botChannels,
    sharedDevices,
    deviceBans,
    userNetworks,
}: Props) {
    return (
        <div className="grid gap-6">
            <section className="box">
                <h2>تنظیمات عمومی، دامنه، ارز و مسیر امن مدیریت</h2>
                <Form action={`${basePath}/settings/bulk`} method="post">
                    {({ processing }) => (
                        <>
                            <div className="grid-2">
                                <label>
                                    نام سایت
                                    <input name="app_name" defaultValue={strVal(config, 'app_name', 'ایربورد')} />
                                </label>
                                <label>
                                    آدرس اصلی (APP URL)
                                    <input name="app_url" dir="ltr" defaultValue={strVal(config, 'app_url')} />
                                </label>
                                <label>
                                    دامنه اشتراک (Subscribe URL)
                                    <input
                                        name="subscribe_url"
                                        dir="ltr"
                                        defaultValue={strVal(config, 'subscribe_url')}
                                    />
                                </label>
                                <label>
                                    مسیر امن پنل مدیریت (Secure Path)
                                    <input name="secure_path" dir="ltr" defaultValue={securePath} />
                                </label>
                                <label>
                                    واحد پول / نماد
                                    <div className="flex gap-2">
                                        <input
                                            name="currency"
                                            dir="ltr"
                                            defaultValue={strVal(config, 'currency', 'IRT')}
                                        />
                                        <input
                                            name="currency_symbol"
                                            defaultValue={strVal(config, 'currency_symbol', 'تومان')}
                                        />
                                    </div>
                                </label>
                                <label>
                                    قیمت‌گذاری دلاری / نرخ دستی دلار
                                    <div className="flex gap-2">
                                        <select
                                            name="usd_pricing_enabled"
                                            defaultValue={flagVal(config, 'usd_pricing_enabled')}
                                        >
                                            <option value="0">غیرفعال</option>
                                            <option value="1">فعال</option>
                                        </select>
                                        <input
                                            name="exchange_rate_manual"
                                            dir="ltr"
                                            defaultValue={strVal(config, 'exchange_rate_manual')}
                                        />
                                    </div>
                                </label>
                            </div>
                            <button disabled={processing}>ذخیره تنظیمات عمومی</button>
                        </>
                    )}
                </Form>
            </section>

            <div className="grid-2">
                <section className="box">
                    <h2>ثبت‌نام، دعوت و تست رایگان</h2>
                    <Form action={`${basePath}/settings/bulk`} method="post">
                        {({ processing }) => (
                            <>
                                <label>
                                    توقف ثبت‌نام / تأیید ایمیل / دعوت اجباری
                                    <div className="flex gap-2">
                                        <select name="stop_register" defaultValue={flagVal(config, 'stop_register')}>
                                            <option value="0">ثبت‌نام باز</option>
                                            <option value="1">متوقف</option>
                                        </select>
                                        <select name="email_verify" defaultValue={flagVal(config, 'email_verify')}>
                                            <option value="0">بدون تأیید</option>
                                            <option value="1">با تأیید ایمیل</option>
                                        </select>
                                        <select name="invite_force" defaultValue={flagVal(config, 'invite_force')}>
                                            <option value="0">دعوت اختیاری</option>
                                            <option value="1">اجباری</option>
                                        </select>
                                    </div>
                                </label>
                                <label>
                                    درصد پورسانت / حداقل برداشت پورسانت
                                    <div className="flex gap-2">
                                        <input
                                            name="invite_commission"
                                            type="number"
                                            defaultValue={strVal(config, 'invite_commission', '10')}
                                        />
                                        <input
                                            name="commission_withdraw_limit"
                                            type="number"
                                            defaultValue={strVal(config, 'commission_withdraw_limit', '100')}
                                        />
                                    </div>
                                </label>
                                <label>
                                    تست رایگان: شناسه پلن / ساعت / حجم (GB)
                                    <div className="flex gap-2">
                                        <input
                                            name="try_out_plan_id"
                                            type="number"
                                            defaultValue={strVal(config, 'try_out_plan_id', '0')}
                                        />
                                        <input
                                            name="test_duration"
                                            type="number"
                                            defaultValue={strVal(config, 'test_duration', '24')}
                                        />
                                        <input
                                            name="test_volume"
                                            type="number"
                                            defaultValue={strVal(config, 'test_volume', '1')}
                                        />
                                    </div>
                                </label>
                                <label>
                                    دامنه‌های مجاز ایمیل (فعال‌سازی / پسوندها)
                                    <div className="flex gap-2">
                                        <select
                                            name="email_whitelist_enable"
                                            defaultValue={flagVal(config, 'email_whitelist_enable')}
                                            className="!w-28"
                                        >
                                            <option value="0">غیرفعال</option>
                                            <option value="1">فعال</option>
                                        </select>
                                        <input
                                            name="email_whitelist_suffix"
                                            dir="ltr"
                                            defaultValue={strVal(config, 'email_whitelist_suffix')}
                                        />
                                    </div>
                                </label>
                                <button disabled={processing}>ذخیره تنظیمات ثبت‌نام</button>
                            </>
                        )}
                    </Form>
                </section>

                <section className="box">
                    <h2>کارت‌به‌کارت و پروکسی پرداخت</h2>
                    <Form action={`${basePath}/settings/bulk`} method="post">
                        {({ processing }) => (
                            <>
                                <label>
                                    وضعیت کارت‌به‌کارت
                                    <select
                                        name="card_to_card_enable"
                                        defaultValue={flagVal(config, 'card_to_card_enable')}
                                    >
                                        <option value="0">غیرفعال</option>
                                        <option value="1">فعال</option>
                                    </select>
                                </label>
                                <label>
                                    شماره کارت / نام صاحب کارت
                                    <div className="flex gap-2">
                                        <input
                                            name="card_number"
                                            dir="ltr"
                                            defaultValue={strVal(config, 'card_number')}
                                        />
                                        <input name="card_holder" defaultValue={strVal(config, 'card_holder')} />
                                    </div>
                                </label>
                                <label>
                                    پروکسی پرداخت / آدرس
                                    <div className="flex gap-2">
                                        <select
                                            name="payment_proxy_enable"
                                            defaultValue={flagVal(config, 'payment_proxy_enable')}
                                            className="!w-28"
                                        >
                                            <option value="0">غیرفعال</option>
                                            <option value="1">فعال</option>
                                        </select>
                                        <input
                                            name="payment_proxy_url"
                                            dir="ltr"
                                            defaultValue={strVal(config, 'payment_proxy_url')}
                                        />
                                    </div>
                                </label>
                                <label>
                                    کلید محرمانه پروکسی پرداخت / Mirror Secret
                                    <div className="flex gap-2">
                                        <input
                                            name="payment_proxy_secret"
                                            type="password"
                                            dir="ltr"
                                            placeholder="برای تغییر وارد کنید"
                                        />
                                        <input
                                            name="mirror_secret"
                                            type="password"
                                            dir="ltr"
                                            placeholder="برای تغییر وارد کنید"
                                        />
                                    </div>
                                </label>
                                <button disabled={processing}>ذخیره تنظیمات پرداخت</button>
                            </>
                        )}
                    </Form>
                </section>
            </div>

            <div className="grid-2">
                <section className="box">
                    <h2>تنظیمات ایمیل (SMTP)</h2>
                    <Form action={`${basePath}/settings/bulk`} method="post">
                        {({ processing }) => (
                            <>
                                <label>
                                    هاست / پورت / رمزنگاری
                                    <div className="flex gap-2">
                                        <input
                                            name="email_host"
                                            dir="ltr"
                                            defaultValue={strVal(config, 'email_host')}
                                            placeholder="smtp.example.com"
                                        />
                                        <input
                                            name="email_port"
                                            dir="ltr"
                                            defaultValue={strVal(config, 'email_port', '587')}
                                            className="!w-24"
                                        />
                                        <input
                                            name="email_encryption"
                                            dir="ltr"
                                            defaultValue={strVal(config, 'email_encryption', 'tls')}
                                            className="!w-24"
                                        />
                                    </div>
                                </label>
                                <label>
                                    نام کاربری / ایمیل فرستنده
                                    <div className="flex gap-2">
                                        <input
                                            name="email_username"
                                            dir="ltr"
                                            defaultValue={strVal(config, 'email_username')}
                                        />
                                        <input
                                            name="email_from_address"
                                            dir="ltr"
                                            defaultValue={strVal(config, 'email_from_address')}
                                        />
                                    </div>
                                </label>
                                <label>
                                    رمز SMTP
                                    <input
                                        name="email_password"
                                        type="password"
                                        dir="ltr"
                                        placeholder="برای تغییر مقدار جدید وارد کنید"
                                    />
                                </label>
                                <button disabled={processing}>ذخیره SMTP</button>
                            </>
                        )}
                    </Form>
                    <Form action={`${basePath}/config/test-mail`} method="post" className="mt-4">
                        {({ processing }) => (
                            <div className="flex gap-2 items-end">
                                <label className="flex-1">
                                    ارسال ایمیل آزمایشی (خالی = ایمیل مدیر)
                                    <input name="email" type="email" dir="ltr" placeholder="admin@example.com" />
                                </label>
                                <button disabled={processing} className="quiet">
                                    تست ایمیل
                                </button>
                            </div>
                        )}
                    </Form>
                </section>

                <section className="box">
                    <div className="flex justify-between items-center mb-2">
                        <h2 className="!mb-0">ربات تلگرام و SmartBot</h2>
                        <Link as="button" method="post" className="quiet" href={`${basePath}/config/telegram-webhook`}>
                            ثبت وب‌هوک
                        </Link>
                    </div>
                    <Form action={`${basePath}/settings/bulk`} method="post">
                        {({ processing }) => (
                            <>
                                <label>
                                    وضعیت ربات / نام کاربری ربات
                                    <div className="flex gap-2">
                                        <select
                                            name="telegram_bot_enable"
                                            defaultValue={flagVal(config, 'telegram_bot_enable')}
                                        >
                                            <option value="0">غیرفعال</option>
                                            <option value="1">فعال</option>
                                        </select>
                                        <input
                                            name="telegram_bot_username"
                                            dir="ltr"
                                            defaultValue={strVal(config, 'telegram_bot_username')}
                                            placeholder="IrboardBot"
                                        />
                                    </div>
                                </label>
                                <label>
                                    توکن ربات تلگرام
                                    <input
                                        name="telegram_bot_token"
                                        type="password"
                                        dir="ltr"
                                        placeholder="برای تغییر مقدار جدید وارد کنید"
                                    />
                                </label>
                                <button disabled={processing}>ذخیره تنظیمات تلگرام</button>
                            </>
                        )}
                    </Form>
                    <Form action={`${basePath}/smartbot`} method="post" className="mt-4">
                        {({ processing }) => (
                            <>
                                <h3>گزینه‌های SmartBot و متن پلتفرم</h3>
                                <div className="flex gap-2">
                                    <select
                                        name="send_credentials"
                                        defaultValue={smartbot.send_credentials ? '1' : '0'}
                                    >
                                        <option value="1">ارسال مشخصات</option>
                                        <option value="0">عدم ارسال</option>
                                    </select>
                                    <select
                                        name="notify_all_admins"
                                        defaultValue={smartbot.notify_all_admins ? '1' : '0'}
                                    >
                                        <option value="0">اعلان مدیر اصلی</option>
                                        <option value="1">همه مدیران</option>
                                    </select>
                                    <select
                                        name="backup_all_admins"
                                        defaultValue={smartbot.backup_all_admins ? '1' : '0'}
                                    >
                                        <option value="0">بکاپ مدیر اصلی</option>
                                        <option value="1">همه مدیران</option>
                                    </select>
                                </div>
                                <div className="flex gap-2">
                                    <input name="platform" dir="ltr" placeholder="android / windows" />
                                    <input name="title" placeholder="عنوان پیام" />
                                </div>
                                <textarea name="body" rows={2} placeholder="متن راهنمای پلتفرم (اختیاری)" />
                                <button disabled={processing} className="quiet">
                                    ذخیره SmartBot
                                </button>
                            </>
                        )}
                    </Form>
                </section>
            </div>

            <div className="grid-2">
                <section className="box">
                    <h2>کانال‌های عضویت اجباری ربات</h2>
                    <Form action={`${basePath}/bot-channels`} method="post" resetOnSuccess>
                        {({ processing }) => (
                            <>
                                <label>
                                    Chat ID / عنوان کانال
                                    <div className="flex gap-2">
                                        <input name="chat_id" dir="ltr" required placeholder="@mychannel" />
                                        <input name="title" required placeholder="کانال رسمی" />
                                    </div>
                                </label>
                                <label>
                                    لینک دعوت (اختیاری)
                                    <input name="invite_link" dir="ltr" />
                                </label>
                                <button disabled={processing}>افزودن کانال</button>
                            </>
                        )}
                    </Form>
                    {botChannels.map((c) => (
                        <div className="row" key={c.id}>
                            <div>
                                <strong>{c.title}</strong>
                                <p dir="ltr">{c.chat_id}</p>
                            </div>
                            <Link
                                as="button"
                                method="post"
                                className="danger-btn !px-2 !py-1 text-xs"
                                href={`${basePath}/bot-channels/${c.id}/drop`}
                            >
                                حذف
                            </Link>
                        </div>
                    ))}
                </section>

                <section className="box">
                    <h2>ویرایش مستقیم کلید تنظیمات (Raw)</h2>
                    <Form action={`${basePath}/settings`} method="post" resetOnSuccess>
                        {({ processing }) => (
                            <>
                                <label>
                                    کلید تنظیم (Key)
                                    <input name="key" dir="ltr" required placeholder="some_setting_key" />
                                </label>
                                <label>
                                    مقدار (Value)
                                    <input name="value" dir="ltr" />
                                </label>
                                <button disabled={processing} className="quiet">
                                    ذخیره کلید
                                </button>
                            </>
                        )}
                    </Form>
                </section>
            </div>

            <div className="grid-2">
                <section className="box">
                    <h2>امنیت دستگاه‌ها و مسدودیت‌ها</h2>
                    <Form action={`${basePath}/devices/ban`} method="post" resetOnSuccess>
                        {({ processing }) => (
                            <>
                                <label>
                                    هش دستگاه / دلیل
                                    <div className="flex gap-2">
                                        <input name="hash" dir="ltr" required placeholder="device hash" />
                                        <input name="reason" placeholder="سوءاستفاده" />
                                    </div>
                                </label>
                                <button disabled={processing} className="danger-btn">
                                    مسدود کردن دستگاه
                                </button>
                            </>
                        )}
                    </Form>
                    <h3 className="mt-4 font-bold">دستگاه‌های مشترک ({number(sharedDevices.length)})</h3>
                    {sharedDevices.slice(0, 10).map((d) => (
                        <div className="row" key={d.hash}>
                            <span dir="ltr" className="text-xs break-all">
                                {d.hash}
                            </span>
                            <span className="badge badge-warn">{number(d.count)} حساب</span>
                        </div>
                    ))}
                    <h3 className="mt-4 font-bold">دستگاه‌های مسدودشده ({number(deviceBans.length)})</h3>
                    {deviceBans.map((b) => (
                        <div className="row" key={b.id}>
                            <div>
                                <strong dir="ltr" className="text-xs break-all">
                                    {b.hash}
                                </strong>
                                <p>{b.reason || 'بدون توضیح'}</p>
                            </div>
                            {!b.reverted_at ? (
                                <Link
                                    as="button"
                                    method="post"
                                    className="quiet !px-2 !py-1 text-xs"
                                    href={`${basePath}/devices/bans/${b.id}/revert`}
                                >
                                    رفع مسدودیت
                                </Link>
                            ) : (
                                <span className="badge muted">لغوشده</span>
                            )}
                        </div>
                    ))}
                </section>

                <section className="box">
                    <h2>شبکه‌های اخیر کاربران ({number(userNetworks.length)})</h2>
                    {!userNetworks.length && <p className="empty">گزارش شبکه‌ای ثبت نشده است.</p>}
                    {userNetworks.slice(0, 15).map((n) => (
                        <div className="row" key={n.id}>
                            <div>
                                <strong>
                                    کاربر #{number(n.user_id)} · {n.operator || n.network_name || 'نامشخص'}
                                </strong>
                                <p dir="ltr" className="text-xs">
                                    {n.transport} {n.asn ? `· AS${n.asn}` : ''}
                                </p>
                            </div>
                            <Form action={`${basePath}/devices/forget`} method="post" className="!mt-0">
                                {({ processing }) => (
                                    <>
                                        <input type="hidden" name="user_id" value={n.user_id} />
                                        <input type="hidden" name="hash" value={n.device_hash} />
                                        <button disabled={processing} className="quiet !px-2 !py-1 text-xs">
                                            فراموشی
                                        </button>
                                    </>
                                )}
                            </Form>
                        </div>
                    ))}
                </section>
            </div>
        </div>
    );
}
