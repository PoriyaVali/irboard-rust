# Irboard Rust

[راهنمای نصب خودکار روی aaPanel](deploy/aapanel.md) · برای نصب تازه از `--install` و برای بررسی نصب موجود از `--check` استفاده کنید.

بازسازی کامل پنل **Irboard** بر پایهٔ [Laravel for Rust نسخهٔ ۰٫۷٫۰](https://github.com/laravel/rust/tree/v0.7.0)، SQLite، React 19 و Inertia (رابط فارسی راست‌به‌چپ). این نسخه تمام قابلیت‌های نسخهٔ PHP را به‌صورت بومی، بدون وابستگی به PHP یا MySQL/Redis خارجی و با سازگاری کامل API نسخه‌های V1/V2 برای اپلیکیشن موبایل (`drmobile`)، نودهای `V2bX` و رلهٔ آینهٔ ایران (`drmobjay`) پیاده‌سازی می‌کند.

## قابلیت‌های پیاده‌سازی‌شده

### ۱. احراز هویت، مسیر امن ادمین و هویت دستگاه
- احراز هویت سشن وب (`/register`، `/login`، `/logout`) و API کامل Passport (`/api/v1/passport/auth/*`) با توکن JWT امضاشده (HS256) و مدیریت چنددستگاهی نشست‌ها (`getActiveSession`، `removeActiveSession`، `logout`).
- **مسیر امن پویا (`secure_path`)**: میان‌افزار سراسری `SecurePathRewrite` امکان تغییر مسیر API ادمین در زمان اجرا (`/api/v1/{secure_path}/*`) و مخفی‌سازی خودکار `/api/v1/admin/*` با پاسخ `404` را فراهم می‌کند.
- تأیید ایمیل و بازیابی رمز عبور ۶رقمی (`sendEmailVerify`، `forget`) با محدودسازی نرخ خطا و ثبت `mail_logs`.
- ورود سریع (`getQuickLoginUrl` / `token2Login`)، ورود با Google OAuth، ورود یکپارچه با تلگرام (HMAC SSO) و بازیابی ایمیل از توکن (`email-by-token`).
- سرویس تشخیص هویت دستگاه (`X-Device-Ids` با فرمت `kind:sha256` و `X-Network`)، کشف دستگاه‌های مشترک میان چند حساب، مسدودسازی دسته‌ای و بازگردانی (`device-identity/shared|ban|revert|forget`).

### ۲. ۲۵ پروتکل سرور، UniProxy، ۲۲ فرمت اشتراک کلاینت و تانل Hedioum
- پشتیبانی کامل از ۱۱ پروتکل هسته (`shadowsocks`, `vmess`, `vless`, `trojan`, `hysteria`, `hysteria2`, `tuic`, `anytls`, `v2node`, `mdns`, `trusttunnel`) و ۱۵ پروتکل بومی Mihomo (`ssr`, `socks5`, `http`, `snell`, `wireguard` شامل `amnezia-wg-option`, `shadowquic`, `gostrelay`, `ssh`, `mieru`, `sudoku`, `masque`, `openvpn`, `tailscale`, `zerotier`, `easytier`).
- گروه‌بندی سرورها (`ServerGroup`)، قوانین مسیریابی (`ServerRoute`) و ارث‌بری کلیدهای REALITY/رمزنگاری از سرور والد برای نودهای رله.
- API کامل `UniProxy` (و مسیر `/api/v2/server/config`): `config` (با ETag)، `user`، `push` (همراه با ضریب مصرف `rate`، ثبت `X-Report-Id` تکرارناپذیر و محاسبهٔ مصرف افزونه‌های پولی)، `status`، `alive` و `alivelist`.
- خروجی اشتراک هوشمند برای همهٔ ۲۲ کلاینت (`/api/v1/client/subscribe`): `raw`، `shadowrocket` (با هدر `STATUS=` و VMess فشرده)، `shadowsocks` / `sip008` (JSON استاندارد SIP008)، `v2raytun` (با هدرهای `announce` و `Content-Disposition`)، `v2rayng`/`v2rayn`/`sagernet`/`passwall`/`ssrplus`/`general` (همراه با گره‌های اطلاع‌رسانی تاریخ شمسی و حجم باقی‌مانده)، `singbox`/`hiddify` (با پشتیبانی ECH PEM و ترنسپورت‌ها)، `clash`/`clashmeta`/`clashverge`/`clashnyanpasu`/`mihomo`/`stash` و `surge`/`surfboard`/`loon`/`quantumultx` به‌همراه هدر `dm-config-url`.
- مدیریت تانل‌های Hedioum (`/api/v1/admin/tunnel/*`) با بررسی تداخل پورت، ثبت، فعال/غیرفعال‌سازی و حذف.

### ۳. پلن‌ها، خرید، پروکسی پرداخت ایران، وفاداری و افزونه‌های مصرفی
- پلن‌های چنددوره‌ای (ماهانه، سه‌ماهه، شش‌ماهه، سالانه، دوساله، سه‌ساله، یک‌بارمصرف، ریست حجم) با همگام‌سازی خودکار نرخ دلار (`exchange:sync`) و تمدید با تقویم شمسی (تهران).
- پلن سفارشی (Tailored Plan) با محاسبهٔ پویا، توکن قیمت رمزنگاری‌شده (`quote_token`) و خرید به‌صورت کد هدیه (`saveGift` / `saveCustomGift`).
- صف اشتراک‌های رزروشده (`ReservedPlan`) با فعال‌سازی خودکار پس از پایان اشتراک فعلی (`reserved:activate`).
- درگاه آنلاین زیبال (`Zibal`) با **پروکسی پرداخت ایران (`PaymentProxy`)** (کلید مشتق‌شده با HMAC-SHA256 از `mirror_secret`، بازگشت امن به کلیدهای پشتیبان و اصل عدم اتصال مستقیم در حالت فعال)، بازگشت خودکار وجه به کیف پول در پرداخت‌های دیرهنگام، استعلام دوره‌ای تراکنش‌های معلق (`payment:check-pending`) و بررسی سلامت پرداخت (`payment:health`).
- سامانهٔ کارت‌به‌کارت (`card-payment/info|claim|receipt|verify-full|verify-different|reject`) با محاسبهٔ خودکار مابه‌التفاوت در کیف پول.
- کدهای تخفیف (`Coupon`)، کارت‌های هدیه ۵حالته (`Giftcard`)، دعوت دوستان و پورسانت سه‌سطحی (L1/L2/L3)، باشگاه وفاداری (`Loyalty`) و گروه‌های افزونه‌ای مصرفی (Pay-As-You-Go Add-ons).

### ۴. فروشگاه دیجیتال، اپ‌استور، موسیقی (پارسر ID3/MP4) و عامل‌های هوش مصنوعی (APK/PE + AgentBrain + Local LLM)
- فروشگاه محصولات دیجیتال با سه حالت تحویل (`stock` رمزنگاری‌شده با `laravel::crypt`، `unlimited` و `manual`)، ورود گروهی موجودی (`|` / Tab / JSON) و تحویل امن به خریدار.
- اپ‌استور مدیریت‌شده و بنرها با ادغام زنده در خروجی `guest/comm/appConfig` (با ETag و تنظیمات اختصاصی هر اپراتور) و بررسی لینک‌ها با محافظت SSRF (`probe-url`).
- کتابخانهٔ موسیقی با همگام‌سازی بر پایهٔ `rev`، استخراج بومی تگ‌های **ID3v2.2–2.4 / ID3v1 / MP3 و M4A/MP4** (عنوان، خواننده، آلبوم، متن ترانه، مدت زمان و بیت‌ریت)، پخش استریم خارجی بدون اشغال دیسک (`/music/t/{file}` با ریدایرکت ۳۰۲)، آپلود تکه‌ای و سهمیهٔ روزانهٔ دانلود.
- عامل‌های هوشمند کشف محتوا (`music` و `apps` AI Agents) با **پارسر بومی Rust برای APK (ZIP + RFC 1951 Inflate + Android Binary XML / AXML + ABI + امضای SHA-256) و EXE/MSI**، مدل یادگیرندهٔ آنلاین **AgentBrain** (Naive Bayes LLR) با مسدودسازی خودکار نسخه‌های Mod/Crack، تشخیص واقعی RAM میزبان از `/proc/meminfo` و اتصال اختیاری به **Local LLM** سازگار با OpenAI (`llama-server` / Qwen3).
- اطلاعیه‌ها (`Notice`) و پایگاه دانش (`KnowledgeArticle`).

### ۵. ربات تلگرام، پنل نمایندگی، رلهٔ آینهٔ ایران و مهاجرت از MariaDB/PHP
- ربات تلگرام (وب‌هوک محافظت‌شده، فقط چت خصوصی) با **عضویت اجباری کانال‌ها (`bot_channels` + `getChatMember`)**، **سرویس تست رایگان یک‌بارمصرف (`/trial`)**، **فرایند تعاملی خرید داخل چت (`/buy` → انتخاب پلن و دوره → پرداخت با کیف پول، زیبال یا ثبت کد پیگیری کارت‌به‌کارت چندمرحله‌ای)**، دستورات `/start`، `/bind`، `/unbind`، `/menu`، `/plans`، `/traffic`، `/getlatesturl`، `/ticket`، پاسخ به تیکت کاربران با Reply و تأیید/رد کارت‌به‌کارت با دکمه‌های شیشه‌ای.
- پنل نمایندگی (`/reseller` و `/api/v1/staff/reseller/*`): ساخت کاربر زیرمجموعه، تخصیص پلن با تخفیف نماینده، داشبورد و گزارش عملیات.
- API رلهٔ آینهٔ ایران (`/api/v1/mirror/*`) با ساخت اسنپ‌شات (`mirror:build`) و خروجی صفحه‌بندی‌شده با کرسر (`X-Mirror-Secret`).
- اسکریپت آمادهٔ خروجی‌گیری از دیتابیس نسخهٔ PHP (`scripts/export_php_irboard.py` بدون وابستگی خارجی Python) و دستور `irboard:import` برای مهاجرت اتمی تمام جداول (کاربران با حفظ کامل هش‌های `$2y$`، پلن‌ها، ۲۵ جدول سرور، گروه‌ها، قوانین مسیر، تخفیف‌ها، کارت هدیه، محصولات، اپ‌استور، موسیقی، کانال‌های ربات و تنظیمات).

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
| `/admin` | پنل مدیریت جامع عملیاتی (نمای کلی و آمار سرورها، کاربران، فرم پیشرفتهٔ ۲۵ پروتکل نود + گروه + مسیر + تانل، درگاه‌ها و پروکسی پرداخت + کارت‌به‌کارت + تخفیف/هدیه، فروشگاه دیجیتال با ورود انبار و تحویل دستی، اپ‌استور و بنرها، موسیقی، هوش مصنوعی و مدل محلی، اطلاعیه/آموزش، کانال‌های اجباری تلگرام، مسدودسازی دستگاه و پشتیبان‌گیری فوری) |

## دستورهای خط فرمان (CLI)

```bash
cargo run --locked -- admin:access operator@example.org            # اعطای دسترسی مدیر
cargo run --locked -- admin:access operator@example.org --revoke   # لغو دسترسی مدیر
cargo run --locked -- staff:access reseller@example.org --discount 20
cargo run --locked -- node:add 1 vless "DE-1" de1.example.org 443
cargo run --locked -- node:key 1                                   # تعویض کلید نود
cargo run --locked -- server:token                                 # نمایش/ساخت توکن سراسری نودها
cargo run --locked -- setting:set secure_path my-admin-path        # تغییر مسیر امن API مدیریت
cargo run --locked -- reserved:activate                            # فعال‌سازی اشتراک‌های رزروشده
cargo run --locked -- orders:expire                                # لغو سفارش‌های منقضی‌شده
cargo run --locked -- renewal:check                                # بررسی تمدید خودکار از کیف پول
cargo run --locked -- exchange:sync                                # همگام‌سازی نرخ دلار و قیمت پلن‌ها
cargo run --locked -- payment:proxy-check                          # بررسی سلامت پروکسی پرداخت ایران
cargo run --locked -- payment:check-pending                        # استعلام و تسویه تراکنش‌های معلق زیبال
cargo run --locked -- payment:health                               # گزارش سلامت درگاه و تراکنش‌ها
cargo run --locked -- traffic:reset                                # ریست ماهانه ترافیک (تقویم شمسی)
cargo run --locked -- remind:send                                  # ارسال یادآور انقضا و ۸۰٪ حجم (ایمیل + تلگرام)
cargo run --locked -- server:check                                 # پایش نودهای آفلاین و هشدار به مدیران
cargo run --locked -- ticket:check                                 # بستن خودکار تیکت‌های قدیمی بدون پاسخ
cargo run --locked -- music:clean                                  # پاکسازی آپلودها و فایل‌های یتیم موسیقی
cargo run --locked -- backup:send                                  # پشتیبان‌گیری فوری JSON و ارسال اعلان
cargo run --locked -- mirror:build                                 # ساخت اسنپ‌شات رلهٔ آینهٔ ایران
cargo run --locked -- stats:aggregate                              # تجمیع آمار روزانه
cargo run --locked -- agent:run                                    # اجرای منابع عامل‌های هوش مصنوعی
cargo run --locked -- user:reset-password user@example.org NewPass123
cargo run --locked -- irboard:import dump.json --dry-run           # شبیه‌سازی مهاجرت از PHP
cargo run --locked -- irboard:import dump.json                     # اجرای مهاجرت از نسخهٔ PHP
cargo run --locked -- irboard:status                               # وضعیت کلی سامانه
```

### مهاجرت مستقیم از نسخهٔ PHP (MariaDB / MySQL)

```bash
python3 scripts/export_php_irboard.py \
  --env-file /var/www/irboard/.env \
  --php-root /var/www/irboard \
  --output irboard-export.json

cargo run --locked -- irboard:import irboard-export.json --dry-run
cargo run --locked -- irboard:import irboard-export.json
```

زمان‌بند داخلی (`src/app.rs`) تمام وظایف دوره‌ای شامل `reserved:activate`، `orders:expire`، `renewal:check`، `exchange:sync`، `payment:check-pending`، `payment:health`، `traffic:reset`، `remind:send`، `server:check`، `ticket:check`، `music:clean`، `backup:send`، `mirror:build` و `stats:aggregate` را به‌صورت خودکار اجرا می‌کند.

## معماری استقرار تولیدی (Laravel Rust + SQLite + Redis + Nginx)

پشتهٔ تولیدی به‌صورت پیش‌فرض و کامل برای ترکیب زیر پیکربندی شده است:

| لایه | فناوری | پیکربندی |
| --- | --- | --- |
| **Backend** | Laravel Rust (`0.7`) | باینری بومی `irboard-rust` (پشتیبانی `database-sqlite` + `redis` در `Cargo.toml`) |
| **Database** | SQLite (WAL) | تنظیم‌شده با `WAL`، `synchronous=NORMAL`، `busy_timeout=15000`، `foreign_keys=ON` و کش حافظهٔ ۳۲ مگابایتی در `src/config/database.rs` |
| **Cache** | Redis (DB `1` + قفل در DB `0`) | `CACHE_STORE=redis` و `REDIS_CACHE_CONNECTION=cache` |
| **Session** | Redis (DB `2`) | `SESSION_DRIVER=redis` و `SESSION_CONNECTION=session` (جدا از کش؛ `cache:clear` نشست کاربران را پاک نمی‌کند) |
| **Queue** | Redis (DB `3`) | `QUEUE_CONNECTION=redis`، `REDIS_QUEUE_CONNECTION=queue` با `block_for=5s` و کارگر `queue:work redis` |
| **Web Server** | Nginx | پروکسی معکوس HTTPS/HTTP2 (`deploy/nginx/irboard.conf`)، سرو مستقیم فایل‌های `/build/`، پشتیبانی WebSocket و اعتماد به هدرهای `X-Forwarded-*` از `TRUSTED_PROXIES` |

### استقرار روی سرور لینوکس (Ubuntu / Debian با Nginx + Redis + systemd)

```bash
npm ci && npm run build
cargo build --release --locked
sudo DOMAIN=panel.example.com bash scripts/setup_production.sh
```

سپس گواهی TLS را صادر کرده و Nginx را بازخوانی کنید:

```bash
sudo certbot --nginx -d panel.example.com
sudo nginx -t && sudo systemctl reload nginx
```

فایل‌های سرویس آماده در `deploy/systemd/` (`irboard-web.service`، `irboard-queue.service` و `irboard-schedule.service`)، تنظیمات Nginx در `deploy/nginx/irboard.conf` و تنظیمات Redis در `deploy/redis/redis-irboard.conf` قرار دارند.

### استقرار با Docker Compose (Nginx + Redis + App + Queue + Scheduler)

```bash
cp -n .env.production.example .env
# APP_KEY را تولید یا تنظیم کنید (مثلاً: docker compose run --rm app key:generate)
docker compose up -d --build
```

## اجرای محلی

به Rust نسخهٔ ۱٫۹۹ یا بالاتر، Node.js نسخهٔ ۲۲/۲۴ و یک سرویس Redis محلی نیاز دارید (یا برای تست سریع بدون Redis می‌توانید در `.env` مقادیر `CACHE_STORE=database`، `SESSION_DRIVER=database` و `QUEUE_CONNECTION=database` قرار دهید).

```bash
cp -n .env.example .env
npm ci
npm run build
cargo run --locked -- key:generate
cargo run --locked -- migrate
cargo run --locked -- serve
```

در پنجره‌های جداگانه برای صف و زمان‌بند Redis:

```bash
cargo run --locked -- queue:work redis --queue high,default --concurrency 4 --sleep 1
cargo run --locked -- schedule:work
```

صفحهٔ اصلی در [آدرس محلی](http://localhost:8000) باز می‌شود. مسیر `/up` سلامت سرویس و `/api/version` نسخهٔ فریم‌ورک را نشان می‌دهد.

## ساختار پروژه

| مسیر | کاربرد |
| --- | --- |
| `src/app.rs` | راه‌اندازی لاراول، اعتماد به پروکسی Nginx (`TRUSTED_PROXIES`)، احراز هویت، مسیریابی، زمان‌بند کامل و میان‌افزارها (`SecurePathRewrite`) |
| `src/config/` | تنظیمات CORS، SQLite (WAL + PRAGMA)، Redis (۴ دیتابیس مجزا برای قفل/کش/نشست/صف) و صف Redis (`block_for`) |
| `src/routes/` | مسیرهای وب و API (بیش از ۳۵۰ مسیر V1/V2 و Inertia) |
| `src/http/handlers/` | پردازشگرهای وب (Inertia) و API (مهمان، کاربر، نماینده، آینه، نود و مدیر) |
| `src/http/middleware/` | میان‌افزارهای سفارشی شامل `SecurePathRewrite` |
| `src/services/` | منطق کسب‌وکار (تنظیمات، احراز هویت، دستگاه، ۲۵ پروتکل و ۲۲ فید کلاینت، تجارت و `PaymentProxy`، محتوا/AI، پارسرهای بومی `media_meta`، تلگرام/آینه/مهاجرت) |
| `src/console/` | فرمان‌های CLI و ابزار مهاجرت از PHP |
| `src/models/` | مدل‌های ORM |
| `database/migrations/` | مهاجرت‌های ساختار دیتابیس (SQLite) |
| `deploy/` | تنظیمات آمادهٔ تولید برای Nginx (`deploy/nginx/`)، Redis (`deploy/redis/`) و systemd (`deploy/systemd/`) |
| `Dockerfile` و `docker-compose.yml` | کانتینرسازی کامل پشتهٔ Laravel Rust + SQLite + Redis + Nginx |
| `scripts/` | اسکریپت خروجی‌گیری از MariaDB/MySQL (`export_php_irboard.py`) و نصب تولیدی (`setup_production.sh`) |
| `resources/` | صفحات React/Inertia، CSS و قالب‌های کلاینت (`resources/rules/`) |
| `tests/` | تست‌های یکپارچهٔ لاراول با SQLite در حافظه و HTTP Fake آفلاین |

## بررسی تغییرات

```bash
cargo fmt --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
cargo run --locked -- route:list
npm run check
npm run types:check
npm run build
```

کد پروژه و قالب رسمی تحت مجوز MIT منتشر شده‌اند. متن مجوزها در [LICENSE](LICENSE) و [LICENSE.laravel](LICENSE.laravel) موجود است.
