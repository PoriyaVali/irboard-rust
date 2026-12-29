# Irboard Rust

بازسازی کامل پنل **Irboard** بر پایهٔ [Laravel for Rust نسخهٔ ۰٫۷٫۰](https://github.com/laravel/rust/tree/v0.7.0)، SQLite، React 19 و Inertia (رابط فارسی راست‌به‌چپ). این نسخه تمام قابلیت‌های کلیدی نسخهٔ PHP را به‌صورت بومی، بدون وابستگی به PHP یا MySQL/Redis خارجی و با سازگاری کامل API نسخه‌های V1/V2 برای اپلیکیشن موبایل (`drmobile`)، نودهای `V2bX` و رلهٔ آینهٔ ایران (`drmobjay`) پیاده‌سازی می‌کند.

## قابلیت‌های پیاده‌سازی‌شده

### ۱. احراز هویت، امنیت و هویت دستگاه
- احراز هویت سشن وب (`/register`، `/login`، `/logout`) و API کامل Passport (`/api/v1/passport/auth/*`) با توکن JWT امضاشده (HS256) و مدیریت چنددستگاهی نشست‌ها (`getActiveSession`، `removeActiveSession`، `logout`).
- تأیید ایمیل و بازیابی رمز عبور ۶رقمی (`sendEmailVerify`، `forget`) با محدودسازی نرخ خطا و ثبت `mail_logs`.
- ورود سریع (`getQuickLoginUrl` / `token2Login`)، ورود با Google OAuth، ورود یکپارچه با تلگرام (HMAC SSO) و بازیابی ایمیل از توکن (`email-by-token`).
- سرویس تشخیص هویت دستگاه (`X-Device-Ids` با فرمت `kind:sha256` و `X-Network`)، کشف دستگاه‌های مشترک میان چند حساب، مسدودسازی دسته‌ای و بازگردانی (`device-identity/shared|ban|revert|forget`).

### ۲. ۲۵ پروتکل سرور، UniProxy و تانل Hedioum
- پشتیبانی کامل از ۱۱ پروتکل هسته (`shadowsocks`, `vmess`, `vless`, `trojan`, `hysteria`, `hysteria2`, `tuic`, `anytls`, `shadowtls`, `wireguard`, `v2node`) و ۱۵ پروتکل بومی Mihomo (`socks5`, `http`, `mieru`, `snell`, `ssh`, `masque`, `sudoku`, `trusttunnel`, `amneziawg`, `naive`, `http2`, `juicity`, `xray_vless`, `xray_vmess`, `xray_trojan`).
- گروه‌بندی سرورها (`ServerGroup`)، قوانین مسیریابی (`ServerRoute`)، ارث‌بری کلیدهای REALITY/رمزنگاری از سرور والد برای نودهای رله.
- API کامل `UniProxy` (و مسیر `/api/v2/server/config`): `config` (با ETag)، `user`، `push` (همراه با ضریب مصرف `rate`، ثبت `X-Report-Id` تکرارناپذیر و محاسبهٔ مصرف افزونه‌های پولی)، `status`، `alive` و `alivelist`.
- خروجی اشتراک هوشمند برای همهٔ کلاینت‌ها (`/api/v1/client/subscribe`): `raw`، `general` (Base64)، `singbox`، `hiddify`، `clash`/`clashmeta`/`mihomo`/`stash` (YAML با قالب‌های `resources/rules/*`)، `surge`، `surfboard`، `loon` و `quantumultx` به‌همراه گره‌های اطلاع‌رسانی تاریخ شمسی و هدر `dm-config-url`.
- مدیریت تانل‌های Hedioum (`/api/v1/admin/tunnel/*`) با بررسی تداخل پورت، ثبت، فعال/غیرفعال‌سازی و حذف.

### ۳. پلن‌ها، خرید، پرداخت، وفاداری و افزونه‌های مصرفی
- پلن‌های چنددوره‌ای (ماهانه، سه‌ماهه، شش‌ماهه، سالانه، دوساله، سه‌ساله، یک‌بارمصرف، ریست حجم) با همگام‌سازی خودکار نرخ دلار (`exchange:sync`) و تمدید با تقویم شمسی (تهران).
- پلن سفارشی (Tailored Plan) با محاسبهٔ پویا، توکن قیمت رمزنگاری‌شده (`quote_token`) و خرید به‌صورت کد هدیه (`saveGift` / `saveCustomGift`).
- صف اشتراک‌های رزروشده (`ReservedPlan`) با فعال‌سازی خودکار پس از پایان اشتراک فعلی (`reserved:activate`).
- درگاه آنلاین زیبال (`Zibal`) با بازگشت خودکار وجه به کیف پول در پرداخت‌های دیرهنگام پس از لغو سفارش، و سامانهٔ کارت‌به‌کارت (`card-payment/info|claim|receipt|verify-full|verify-different|reject`) با محاسبهٔ خودکار مابه‌التفاوت در کیف پول.
- کدهای تخفیف (`Coupon`)، کارت‌های هدیه ۵حالته (`Giftcard`)، دعوت دوستان و پورسانت سه‌سطحی (L1/L2/L3) و انتقال پورسانت به کیف پول.
- باشگاه وفاداری (`Loyalty`): کسب امتیاز از خریدها و جایزهٔ خریدهای متوالی، تبدیل امتیاز به گیگابایت، روز یا کد تخفیف و پرداخت بخشی از سفارش با امتیاز.
- گروه‌های افزونه‌ای مصرفی (Pay-As-You-Go Add-ons): فعال/غیرفعال‌سازی توسط کاربر و کسر دقیق از کیف پول بر اساس مصرف واقعی گزارش‌شده از نود.

### ۴. فروشگاه دیجیتال، اپ‌استور، کتابخانه موسیقی و عامل‌های هوش مصنوعی
- فروشگاه محصولات دیجیتال با سه حالت تحویل (`stock` رمزنگاری‌شده با `laravel::crypt`، `unlimited` و `manual`)، ورود گروهی موجودی (`|` / Tab / JSON) و تحویل امن به خریدار.
- اپ‌استور مدیریت‌شده و بنرها با ادغام زنده در خروجی `guest/comm/appConfig` (با ETag و تنظیمات اختصاصی هر اپراتور) و بررسی لینک‌ها با محافظت SSRF (`probe-url`).
- کتابخانهٔ موسیقی با همگام‌سازی بر پایهٔ `rev`، پخش استریم خارجی بدون اشغال دیسک (`/music/t/{file}` با ریدایرکت ۳۰۲)، آپلود تکه‌ای، سهمیهٔ روزانهٔ دانلود (تنظیم به نیمه‌شب تهران) و علاقه‌مندی‌ها.
- عامل‌های هوشمند کشف محتوا (`music` و `app` AI Agents) برای پایش منابع، بررسی و تأیید/انتشار خودکار یا رد.
- اطلاعیه‌ها (`Notice`) و پایگاه دانش (`KnowledgeArticle`).

### ۵. ربات تلگرام، پنل نمایندگی، رلهٔ آینهٔ ایران و مهاجرت از PHP
- ربات تلگرام (وب‌هوک محافظت‌شده، فقط چت خصوصی): دستورات `/start`، `/bind`، `/unbind`، `/menu`، `/plans`، `/traffic`، `/getlatesturl`، `/ticket`، پاسخ به تیکت کاربران با Reply و تأیید/رد کارت‌به‌کارت با دکمه‌های شیشه‌ای.
- پنل نمایندگی (`/reseller` و `/api/v1/staff/reseller/*`): ساخت کاربر زیرمجموعه، تخصیص پلن با تخفیف نماینده، داشبورد و گزارش عملیات.
- API رلهٔ آینهٔ ایران (`/api/v1/mirror/*`) با ساخت اسنپ‌شات (`mirror:build`) و خروجی صفحه‌بندی‌شده با کرسر (`X-Mirror-Secret`).
- ابزار مهاجرت مستقیم از خروجی JSON نسخهٔ PHP (`irboard:import`) با حفظ کامل هش رمز عبورهای `$2y$` بدون نیاز به تغییر رمز کاربران.

## صفحات وب (Inertia + React)

| مسیر | کاربرد |
| --- | --- |
| `/` و `/register` | ورود و ثبت‌نام فارسی |
| `/dashboard` و `/tickets/{id}` | پشتیبانی و گفتگوی تیکت‌ها |
| `/shop` | اشتراک، کیف پول، لینک اتصال و نمودار مصرف |
| `/store` | فروشگاه دیجیتال، اپ‌استور و کتابخانه موسیقی |
| `/invites` | کدهای دعوت، پورسانت، کارت هدیه، وفاداری، افزونه‌ها و محاسبه‌گر پلن سفارشی |
| `/account` | تغییر رمز، تمدید خودکار، اتصال تلگرام، نشست‌های فعال، اشتراک‌های رزروشده، اطلاعیه‌ها و پایگاه دانش |
| `/reseller` | پنل نمایندگی (برای نماینده و مدیر) |
| `/admin` | پنل مدیریت جامع (کاربران، ۲۵ پروتکل نود و تانل، کارت‌به‌کارت، تخفیف و هدیه، فروشگاه، هوش مصنوعی، امنیت و تنظیمات) |

## دستورهای خط فرمان (CLI)

```bash
cargo run --locked -- admin:access operator@example.org            # اعطای دسترسی مدیر
cargo run --locked -- admin:access operator@example.org --revoke   # لغو دسترسی مدیر
cargo run --locked -- staff:access reseller@example.org --discount 20
cargo run --locked -- node:add 1 vless "DE-1" de1.example.org 443
cargo run --locked -- node:key 1                                   # تعویض کلید نود
cargo run --locked -- server:token                                 # نمایش/ساخت توکن سراسری نودها
cargo run --locked -- setting:set loyalty_enable 1                 # تنظیم کلید سیستم
cargo run --locked -- reserved:activate                            # فعال‌سازی اشتراک‌های رزروشده
cargo run --locked -- orders:expire                                # لغو سفارش‌های منقضی‌شده
cargo run --locked -- renewal:check                                # بررسی تمدید خودکار از کیف پول
cargo run --locked -- exchange:sync                                # همگام‌سازی نرخ دلار و قیمت پلن‌ها
cargo run --locked -- mirror:build                                 # ساخت اسنپ‌شات رلهٔ آینهٔ ایران
cargo run --locked -- stats:aggregate                              # تجمیع آمار روزانه
cargo run --locked -- agent:run                                    # اجرای منابع عامل‌های هوش مصنوعی
cargo run --locked -- user:reset-password user@example.org NewPass123
cargo run --locked -- irboard:import dump.json --dry-run           # شبیه‌سازی مهاجرت از PHP
cargo run --locked -- irboard:import dump.json                     # اجرای مهاجرت از نسخهٔ PHP
cargo run --locked -- irboard:status                               # وضعیت کلی سامانه
```

زمان‌بند داخلی (`src/app.rs`) وظایف `reserved:activate`، `orders:expire`، `renewal:check`، `exchange:sync`، `mirror:build` و `stats:aggregate` را به‌صورت خودکار اجرا می‌کند.

## اجرای محلی

به Rust نسخهٔ ۱٫۹۹ یا بالاتر و Node.js نسخهٔ ۲۲/۲۴ نیاز دارید. PHP و سرویس دیتابیس جداگانه لازم نیستند.

```bash
cp -n .env.example .env
npm ci
npm run build
cargo run --locked -- key:generate
cargo run --locked -- migrate
cargo run --locked
```

صفحهٔ اصلی در [آدرس محلی](http://localhost:8000) باز می‌شود. مسیر `/up` سلامت سرویس و `/api/version` نسخهٔ فریم‌ورک را نشان می‌دهد.

## ساختار پروژه

| مسیر | کاربرد |
| --- | --- |
| `src/app.rs` | راه‌اندازی لاراول، احراز هویت، مسیریابی، زمان‌بند و میان‌افزارها |
| `src/config/` | تنظیمات برنامه و اتصال SQLite |
| `src/routes/` | مسیرهای وب، API (بیش از ۳۰۰ مسیر V1/V2) و کانال‌ها |
| `src/http/handlers/` | پردازشگرهای وب (Inertia) و API (مهمان، کاربر، نماینده، آینه، نود و مدیر) |
| `src/services/` | منطق کسب‌وکار (تنظیمات، احراز هویت، دستگاه، ۲۵ پروتکل، تجارت، محتوا/AI، تلگرام/آینه/مهاجرت) |
| `src/console/` | فرمان‌های CLI و ابزار مهاجرت از PHP |
| `src/models/` | مدل‌های ORM |
| `database/migrations/` | مهاجرت‌های ساختار دیتابیس (SQLite) |
| `resources/` | صفحات React/Inertia، CSS و قالب‌های کلاینت (`resources/rules/`) |
| `tests/` | تست‌های یکپارچهٔ لاراول با SQLite در حافظه و HTTP Fake آفلاین |

## بررسی تغییرات

```bash
cargo fmt --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
cargo run --locked -- route:list
npm run check
npm run build
```

کد پروژه و قالب رسمی تحت مجوز MIT منتشر شده‌اند. متن مجوزها در [LICENSE](LICENSE) و [LICENSE.laravel](LICENSE.laravel) موجود است.
