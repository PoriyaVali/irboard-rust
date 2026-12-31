# Irboard Rust

بازسازی پنل **Irboard** بر پایهٔ [Laravel for Rust نسخهٔ ۰٫۷٫۰](https://github.com/laravel/rust/tree/v0.7.0)، SQLite (حالت WAL)، Redis (مجزا برای کش/نشست/صف)، Nginx، React 19 و Inertia (رابط فارسی راست‌به‌چپ). برنامه برای اجرا به PHP یا MySQL نیاز ندارد. [گزارش تطبیق با نسخهٔ اصلی](docs/php-rust-parity.md) محدودهٔ بررسی API و رفتارهای آزموده‌شده را توضیح می‌دهد.

## قابلیت‌های پیاده‌سازی‌شده

### ۱. احراز هویت، مسیر امن ادمین و هویت دستگاه
- احراز هویت سشن وب (`/register`، `/login`، `/logout`) و API کامل Passport (`/api/v1/passport/auth/*`) با توکن JWT امضاشده (HS256) و مدیریت چنددستگاهی نشست‌ها (`getActiveSession`، `removeActiveSession`، `logout`).
- **مسیر امن پویا و یکپارچه (`secure_path`)**: میان‌افزار سراسری `SecurePathRewrite` امکان تغییر هم‌زمان مسیر API ادمین (`/api/v1/{secure_path}/*`) و پنل وب مدیریت (`/{secure_path}[/*]`) در زمان اجرا با کش ۵دقیقه‌ای (باطل‌سازی آنی هنگام ذخیره) و مخفی‌سازی خودکار `/admin` و `/api/v1/admin/*` با پاسخ `404` را فراهم می‌کند.
- تأیید ایمیل و بازیابی رمز عبور ۶رقمی (`sendEmailVerify`، `forget`) با محدودسازی نرخ خطا، ارسال مستقیم بومی SMTP/TLS (`src/services/smtp.rs` با پشتیبانی implicit TLS، `STARTTLS`، `AUTH PLAIN`/`LOGIN` و هدر/بدنهٔ UTF-8 Base64)، **قالب‌های ایمیل HTML واکنش‌گرا و راست‌چین (`src/services/mail_templates.rs`: `default` و `classic` به‌صورت `multipart/alternative`)** و صف Redis (`SendMailJob`) به‌همراه ثبت `mail_logs`.
- ورود سریع (`getQuickLoginUrl` / `token2Login`)، ورود با Google OAuth، ورود یکپارچه با تلگرام (HMAC SSO) و بازیابی ایمیل از توکن (`email-by-token`).
- سرویس تشخیص هویت دستگاه (`X-Device-Ids` با فرمت `kind:sha256` و `X-Network`)، کشف دستگاه‌های مشترک میان چند حساب، مسدودسازی دسته‌ای و بازگردانی (`device-identity/shared|ban|revert|forget`).
- **اتصال کامل رابط کاربری اصلی Umi آیاربرد (بخش کاربر و ادمین)** از طریق `ApiCompatMiddleware` (تبدیل `application/x-www-form-urlencoded` و آرایه‌های براکتی PHP به JSON، نرمال‌سازی `Accept: application/json` و بدنهٔ خالی POST)، پشتیبانی کامل `1`/`0` برای فیلدهای بولین، `server-config/status|apply`، `appstore/upload-app` (multipart)، `tunnel/save`، `user/comm/getStripePublicKey` و `user/tutorial/fetch` همراه با **پوشش ۲۱۹+/۲۱۹+ مسیر API مدیریت**.

### ۲. ۲۶ پروتکل سرور، UniProxy، ۲۲ فرمت اشتراک کلاینت و تانل Hedioum
- پشتیبانی کامل از ۱۱ پروتکل هسته (`shadowsocks`, `vmess`, `vless`, `trojan`, `hysteria`, `hysteria2`, `tuic`, `anytls`, `v2node`, `mdns`, `trusttunnel`) و ۱۵ پروتکل بومی Mihomo (`ssr`, `socks5`, `http`, `snell`, `wireguard` شامل `amnezia-wg-option`, `shadowquic`, `gostrelay`, `ssh`, `mieru`, `sudoku`, `masque`, `openvpn`, `tailscale`, `zerotier`, `easytier`).
- گروه‌بندی سرورها (`ServerGroup`)، قوانین مسیریابی (`ServerRoute`) و ارث‌بری کلیدهای REALITY/رمزنگاری از سرور والد برای نودهای رله.
- مسیرهای `UniProxy` شامل `config` (با ETag)، `user` (با JSON یا MessagePack)، `push` (همراه با ضریب مصرف `rate`، ثبت `X-Report-Id` تکرارناپذیر و محاسبهٔ مصرف افزونه‌های پولی)، `status`، `alive` و `alivelist`.
- تنظیمات V2 از طریق `/api/v2/server/config` و پشتیبانی از مسیرهای قدیمی `Deepbwork`، `TrojanTidalab` و `ShadowsocksTidalab`.
- خروجی اشتراک هوشمند برای همهٔ ۲۲ کلاینت (`/api/v1/client/subscribe`): `raw`، `shadowrocket` (با هدر `STATUS=` و VMess فشرده)، `shadowsocks` / `sip008` (JSON استاندارد SIP008)، `v2raytun` (با هدرهای `announce` و `Content-Disposition`)، `v2rayng`/`v2rayn`/`sagernet`/`passwall`/`ssrplus`/`general` (همراه با گره‌های اطلاع‌رسانی تاریخ شمسی و حجم باقی‌مانده)، `singbox`/`hiddify` (با پشتیبانی ECH PEM و ترنسپورت‌ها)، `clash`/`clashmeta`/`clashverge`/`clashnyanpasu`/`mihomo`/`stash` و `surge`/`surfboard`/`loon`/`quantumultx` به‌همراه هدر `dm-config-url`.
- مدیریت تانل‌های Hedioum (`/api/v1/admin/tunnel/*`) با بررسی تداخل پورت، ثبت، فعال/غیرفعال‌سازی و حذف.

### ۳. پلن‌ها، خرید، پروکسی پرداخت ایران، وفاداری و افزونه‌های مصرفی
- پلن‌های چنددوره‌ای (ماهانه، سه‌ماهه، شش‌ماهه، سالانه، دوساله، سه‌ساله، یک‌بارمصرف، ریست حجم) با همگام‌سازی خودکار نرخ دلار (`exchange:sync`) و تمدید با تقویم شمسی (تهران).
- پلن سفارشی (Tailored Plan) با محاسبهٔ پویا، توکن قیمت رمزنگاری‌شده (`quote_token`)، سفارش مستقیم از صفحهٔ وب (`/invites/custom-order`) و خرید به‌صورت کد هدیه (`saveGift` / `saveCustomGift`).
- صف اشتراک‌های رزروشده (`ReservedPlan`) با فعال‌سازی خودکار پس از پایان اشتراک فعلی (`reserved:activate`).
- درگاه آنلاین زیبال (`Zibal`) با **پروکسی پرداخت ایران (`PaymentProxy`)** (کلید مشتق‌شده با HMAC-SHA256 از `mirror_secret`، بازگشت امن به کلیدهای پشتیبان و اصل عدم اتصال مستقیم در حالت فعال)، بازگشت خودکار وجه به کیف پول در پرداخت‌های دیرهنگام، استعلام دوره‌ای تراکنش‌های معلق (`payment:check-pending`) و بررسی سلامت پرداخت (`payment:health`).
- سامانهٔ کارت‌به‌کارت (`card-payment/info|claim|receipt|verify-full|verify-different|reject`) با تراکنش اتمی و محاسبهٔ خودکار مابه‌التفاوت در کیف پول.
- کدهای تخفیف (`Coupon`)، کارت‌های هدیه ۵حالته (`Giftcard`)، دعوت دوستان و پورسانت سه‌سطحی (L1/L2/L3)، باشگاه وفاداری (`Loyalty`) و گروه‌های افزونه‌ای مصرفی (Pay-As-You-Go Add-ons).

### ۴. فروشگاه دیجیتال، اپ‌استور، موسیقی (پارسر ID3/MP4) و عامل‌های هوش مصنوعی (APK/PE + AgentBrain + Local LLM)
- فروشگاه محصولات دیجیتال با سه حالت تحویل (`stock` رمزنگاری‌شده با `laravel::crypt`، `unlimited` و `manual`)، ورود گروهی موجودی (`|` / Tab / JSON) و تحویل امن به خریدار.
- اپ‌استور مدیریت‌شده و بنرها با ادغام زنده در خروجی `guest/comm/appConfig` (با ETag و تنظیمات اختصاصی هر اپراتور)، اعتبارسنجی ضد-XSS برای بنرها و بررسی لینک‌ها با محافظت SSRF (`probe-url`).
- کتابخانهٔ موسیقی با همگام‌سازی بر پایهٔ `rev`، استخراج بومی تگ‌های **ID3v2.2–2.4 / ID3v1 / MP3 و M4A/MP4** (عنوان، خواننده، آلبوم، متن ترانه، مدت زمان و بیت‌ریت)، پخش استریم خارجی بدون اشغال دیسک (`/music/t/{file}` با ریدایرکت ۳۰۲)، آپلود تکه‌ای و سهمیهٔ روزانهٔ دانلود.
- عامل‌های هوشمند کشف محتوا (`music` و `apps` AI Agents) با **پارسر بومی Rust برای APK (ZIP + RFC 1951 Inflate + Android Binary XML / AXML + ABI + امضای SHA-256) و EXE/MSI**، مدل یادگیرندهٔ آنلاین **AgentBrain** (Naive Bayes LLR) با مسدودسازی خودکار نسخه‌های Mod/Crack، تشخیص واقعی RAM میزبان از `/proc/meminfo` و اتصال اختیاری به **Local LLM** سازگار با OpenAI (`llama-server` / Qwen3).
- اطلاعیه‌ها (`Notice`) و پایگاه دانش (`KnowledgeArticle`).

### ۵. ربات تلگرام، پنل نمایندگی، رلهٔ آینهٔ ایران و لاگینگ جامع
- ربات تلگرام (وب‌هوک محافظت‌شده، فقط چت خصوصی) با **عضویت اجباری کانال‌ها (`bot_channels` + `getChatMember`)**، **سرویس تست رایگان یک‌بارمصرف (`/trial`)**، **فرایند تعاملی خرید داخل چت (`/buy`)**، اتصال و بازاتصال (`/bind`، `/rebind` با کد یک‌بارمصرف یا توکن اشتراک)، واحد پول پویا (`currency_symbol`)، پاسخ به تیکت کاربران، تأیید/رد کارت‌به‌کارت و دستورات کامل مدیریت: `/admin` (`stats`، `users`، `admins`، `search`، `profile`، `ban`/`unban`، `delete`، `makeadmin`/`removeadmin`، `telegram`، `uuid`/`resetuuid`، `token`/`resettoken`)، `/search`، `/edit` (`count`، `expire` با فرمت `30d`/`1y6m`/`-7d`، `traffic`، `reset`، `plan`، `balance`، `device`، `status`) و `/backup` (`status`/`now`/`0`/`<دقیقه>`).
- پنل نمایندگی (`/reseller` و `/api/v1/staff/reseller/*`) با کنترل سخت‌گیرانهٔ مالکیت زیرمجموعه‌ها (رفع کامل IDOR و جلوگیری از ارتقای دسترسی).
- API رلهٔ آینهٔ ایران (`/api/v1/mirror/*`) با ساخت اسنپ‌شات (`mirror:build`) و خروجی صفحه‌بندی‌شده با کرسر (`X-Mirror-Secret`).
- **سیستم لاگینگ و ممیزی یکپارچه**: کانال دوگانهٔ `stderr,daily` (JSON چرخان ۱۴روزه در `storage/logs/laravel.YYYY-MM-DD.log`)، میان‌افزار `AuditLogMiddleware` با پنهان‌سازی کلیدهای حساس (Redaction) و محدودیت ۶۴ کیلوبایت، لاگ ایمیل (`mail_logs`)، ضربان قلب زمان‌بند (`schedule:heartbeat`) و پاکسازی خودکار (`log:prune` / `reset:log`).

## صفحات وب (Umi اصلی + React Inertia)

| مسیر | کاربرد |
| --- | --- |
| `/` | پنل کاربری **Umi آیاربرد** (پیش‌فرض با `frontend_theme=default` و زبان پیش‌فرض `fa-IR`؛ با `frontend_theme=irboard` به صفحهٔ React/Inertia می‌رود) |
| `/admin` (یا `/{secure_path}`) | پنل مدیریت **Umi آیاربرد** (ورود مستقیم با JWT؛ کاربران غیرمدیر وب `403` می‌گیرند؛ با `frontend_theme=irboard` به پنل React می‌رود) |
| `/panel` و `/register` | ورود و ثبت‌نام مستقیم نسخهٔ React/Inertia فارسی |
| `/admin/react` (یا `/{secure_path}/react`) | پنل مدیریت کل ۱۰تب ماژولار React/Inertia |
| `/dashboard` و `/tickets/{id}` | پشتیبانی و گفتگوی تیکت‌ها (همراه با دسترسی نماینده به زیرمجموعه‌ها) |
| `/shop` | اشتراک، کیف پول، لینک اتصال و نمودار مصرف |
| `/store` | فروشگاه دیجیتال، اپ‌استور و کتابخانه موسیقی |
| `/invites` | کدهای دعوت، پورسانت، کارت هدیه، وفاداری، افزونه‌ها و سفارش پلن سفارشی |
| `/account` | تغییر رمز، تمدید خودکار، اتصال تلگرام، نشست‌های فعال، اشتراک‌های رزروشده، اطلاعیه‌ها و پایگاه دانش |
| `/reseller` | پنل نمایندگی (برای نماینده و مدیر) |

## دستورهای خط فرمان (CLI)

```bash
cargo run --locked -- admin:access operator@example.org            # اعطای دسترسی مدیر
cargo run --locked -- admin:access operator@example.org --revoke   # لغو دسترسی مدیر
cargo run --locked -- staff:access reseller@example.org --discount 20
cargo run --locked -- node:add 1 vless "DE-1" de1.example.org 443  # پشتیبانی از هر ۲۶ پروتکل
cargo run --locked -- node:key 1                                   # تعویض کلید نود
cargo run --locked -- server:token                                 # نمایش/ساخت توکن سراسری نودها
cargo run --locked -- setting:set secure_path my-admin-path        # تغییر مسیر امن API و وب ادمین
cargo run --locked -- reserved:activate                            # فعال‌سازی اشتراک‌های رزروشده
cargo run --locked -- orders:expire                                # لغو سفارش‌های منقضی‌شده
cargo run --locked -- renewal:check                                # بررسی تمدید خودکار از کیف پول
cargo run --locked -- renewal:health                               # پایش سلامت تمدید خودکار و موجودی کاربران
cargo run --locked -- renewal:daily-report                         # گزارش روزانه تمدید خودکار به مدیران
cargo run --locked -- check:commission                             # تسویه پورسانت‌های معوق سفارش‌های پرداخت‌شده
cargo run --locked -- loyalty:backfill --user 1                    # پیش‌نمایش امتیاز وفاداری معوق (با --apply اعمال می‌شود)
cargo run --locked -- device:sample                                # ثبت نمونه روزانه تعداد دستگاه کاربران
cargo run --locked -- exchange:sync                                # همگام‌سازی نرخ دلار و قیمت پلن‌ها
cargo run --locked -- payment:proxy-check                          # بررسی سلامت پروکسی پرداخت ایران
cargo run --locked -- payment:check-pending                        # استعلام و تسویه تراکنش‌های معلق زیبال
cargo run --locked -- payment:health                               # گزارش سلامت درگاه و تراکنش‌ها
cargo run --locked -- payment:audit --hours 48                     # ممیزی سفارش‌های پرداخت‌شده و کارت‌به‌کارت‌های منقضی
cargo run --locked -- traffic:reset                                # بازنشانی ترافیک طبق چرخهٔ میلادی نسخهٔ اصلی
cargo run --locked -- remind:send                                  # ارسال یادآور انقضا و ۸۰٪ حجم (ایمیل + تلگرام)
cargo run --locked -- server:check                                 # پایش نودهای آفلاین و هشدار به مدیران
cargo run --locked -- ticket:check                                 # بستن خودکار تیکت‌های قدیمی بدون پاسخ
cargo run --locked -- music:clean                                  # پاکسازی آپلودها و فایل‌های یتیم موسیقی
cargo run --locked -- backup:send                                  # پشتیبان‌گیری فوری JSON و ارسال اعلان
cargo run --locked -- mirror:build                                 # ساخت اسنپ‌شات رلهٔ آینهٔ ایران
cargo run --locked -- stats:aggregate                              # تجمیع آمار روزانه
cargo run --locked -- log:prune --log-days 30 --stat-days 60       # پاکسازی لاگ‌ها و آمار قدیمی (یا reset:log)
cargo run --locked -- schedule:heartbeat                           # ثبت ضربان سلامت زمان‌بند در کش
cargo run --locked -- agent:run                                    # اجرای منابع عامل‌های هوش مصنوعی
cargo run --locked -- user:reset-password user@example.org NewPass123
cargo run --locked -- user:reset user@example.org --traffic --secret  # ریست ترافیک و/یا توکن اشتراک کاربر
cargo run --locked -- user:clear --days 90                         # پیش‌نمایش حذف کاربران منقضی‌شده (با --apply حذف می‌شوند)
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

زمان‌بند داخلی (`src/app.rs`) تمام **۱۸ وظیفهٔ دوره‌ای** شامل `schedule:heartbeat`، `reserved:activate`، `orders:expire`، `payment:proxy-check`، `payment:check-pending`، `server:check`، `renewal:check`، `exchange:sync`، `mirror:build`، `check:commission`، `remind:send`، `ticket:check`، `traffic:reset`، `stats:aggregate`، `renewal:daily-report`، `music:clean`، `log:prune` و `backup:send` را با `.without_overlapping()` به‌صورت خودکار اجرا می‌کند.

## معماری استقرار تولیدی (Laravel Rust + SQLite + Redis + Nginx)

| لایه | فناوری | پیکربندی |
| --- | --- | --- |
| **Backend** | Laravel Rust (`0.7`) | باینری بومی `irboard-rust` (پشتیبانی `database-sqlite` + `redis` + SMTP/TLS بومی) |
| **Database** | SQLite (WAL) | تنظیم‌شده با `WAL`، `synchronous=NORMAL`، `busy_timeout=15000`، `foreign_keys=ON` و `statement_cache_capacity(256)` در `src/config/database.rs` |
| **Cache** | Redis (DB `1` + قفل در DB `0`) | `CACHE_STORE=redis` و `REDIS_CACHE_CONNECTION=cache` |
| **Session** | Redis (DB `2`) | `SESSION_DRIVER=redis`، `SESSION_CONNECTION=session` و `SESSION_SECURE_COOKIE=true` در تولید (روی HTTPS) |
| **Queue** | Redis (DB `3`) | `QUEUE_CONNECTION=redis`، `REDIS_QUEUE_CONNECTION=queue` با `block_for=5s` و کارگر `queue:work redis` (از جمله `SendMailJob`) |
| **Logging** | `stderr,daily` (JSON) | `LOG_CHANNEL=stderr,daily`، `LOG_LEVEL=info,laravel::request=debug`، `LOG_FORMAT=json`، `LOG_DAILY_DAYS=14` و ممیزی SQLite در `audit_logs` |
| **Web Server** | Nginx | پروکسی معکوس HTTPS/HTTP2 (`deploy/nginx/irboard.conf`، `deploy/nginx/irboard-docker.conf` و `deploy/nginx/aapanel.conf`) با `keepalive 64`، هدر `X-Request-Id`، سرو مستقیم `/build/` و عدم بافرینگ اشتراک/موسیقی |

### نصب و به‌روزرسانی آسان روی aaPanel

- نصب تازه روی aaPanel با Nginx، Redis و systemd: راهنمای کامل در [deploy/aapanel.md](deploy/aapanel.md) و اسکریپت `scripts/setup_aapanel.sh`.
- به‌روزرسانی خودکار با بکاپ SQLite/WAL، بازگردانی خودکار پیش از شروع سرویس و تایمر اختیاری `systemd` (سازگار با نصب آرتیفکتی `.irboard-revision` و Git-checkout): راهنمای کامل در [deploy/update-aapanel.md](deploy/update-aapanel.md) و اسکریپت `scripts/update_aapanel.sh`.

```bash
# نصب تازه روی aaPanel
bash scripts/setup_aapanel.sh --install panel.example.com

# بررسی و به‌روزرسانی
install -o root -g root -m 0755 scripts/update_aapanel.sh /usr/local/sbin/irboard-update
irboard-update --check panel.example.com
irboard-update --apply panel.example.com
```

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

### استقرار با Docker Compose (Nginx + Redis + App + Queue + Scheduler)

```bash
cp -n .env.production.example .env
# تولید APP_KEY بدون نوشتن مستقیم در فایل و قرار دادن در .env:
docker compose run --rm app key:generate --show
docker compose up -d --build
```

## اجرای محلی

به Rust نسخهٔ ۱٫۹۹ یا بالاتر، Node.js نسخهٔ ۲۲/۲۴ و یک سرویس Redis محلی نیاز دارید (یا برای تست سریع بدون Redis می‌توانید در `.env` مقادیر `CACHE_STORE=database`، `SESSION_DRIVER=database`، `SESSION_CONNECTION=sqlite` و `QUEUE_CONNECTION=database` قرار دهید).

```bash
cp -n .env.example .env
npm ci
npm run build
cargo run --locked -- key:generate
cargo run --locked -- migrate --force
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
| `src/app.rs` | راه‌اندازی لاراول، اعتماد به پروکسی Nginx (`TRUSTED_PROXIES`)، احراز هویت، مسیریابی، ۱۸ وظیفهٔ زمان‌بندی‌شده و میان‌افزارها (`SecurePathRewrite` + `AuditLogMiddleware`) |
| `src/config/` | تنظیمات CORS، SQLite (WAL + statement cache)، Redis (۴ دیتابیس مجزا)، صف Redis و لاگینگ (`logging.rs`) |
| `src/jobs/` | کارهای پس‌زمینهٔ صف Redis (`SendMailJob`) |
| `src/routes/` | مسیرهای وب (شامل ۱۰ تب ادمین و `POST /invites/custom-order`) و API (V1/V2 — پوشش ۲۱۹/۲۱۹ مسیر مدیریت) |
| `src/http/handlers/` | پردازشگرهای وب (Inertia) و API (مهمان، کاربر، نماینده، آینه، نود و مدیر) |
| `src/http/middleware/` | میان‌افزارهای سفارشی (`SecurePathRewrite` و `AuditLogMiddleware`) |
| `src/services/` | منطق کسب‌وکار (تنظیمات، احراز هویت، SMTP/TLS بومی `smtp.rs`، لاگینگ، دستگاه، ۲۶ پروتکل و ۲۲ فید کلاینت، تجارت و `PaymentProxy`، محتوا/AI، پارسرهای بومی `media_meta`، تلگرام/آینه/مهاجرت) |
| `src/console/` | فرمان‌های CLI (شامل `check:commission`، `loyalty:backfill`، `payment:audit`، `renewal:daily-report`، `log:prune`، `reset:log` و `schedule:heartbeat`) و ابزار مهاجرت از PHP |
| `src/models/` | مدل‌های ORM |
| `database/migrations/` | مهاجرت‌های ساختار دیتابیس (SQLite) شامل ارتقای `audit_logs` و ایندکس‌ها |
| `deploy/` | تنظیمات آمادهٔ تولید برای Nginx (`deploy/nginx/` شامل `aapanel.conf`)، Redis (`deploy/redis/`)، systemd (`deploy/systemd/` شامل `irboard-update@.service|timer`) و راهنماهای aaPanel |
| `Dockerfile` و `docker-compose.yml` | کانتینرسازی کامل پشتهٔ Laravel Rust + SQLite + Redis + Nginx (شامل stage اختصاصی `nginx`) |
| `scripts/` | اسکریپت خروجی‌گیری از MariaDB/MySQL (`export_php_irboard.py`)، نصب تولیدی (`setup_production.sh`) و نصب/آپدیت/تست aaPanel (`setup_aapanel.sh`، `update_aapanel.sh`، `test_aapanel.sh`، `test_update_aapanel.sh`) |
| `resources/` | صفحات React/Inertia، ۱۰ تب ماژولار مدیریت (`resources/js/components/admin/`)، CSS و قالب‌های کلاینت (`resources/rules/`) |
| `tests/` | تست‌های یکپارچهٔ لاراول با SQLite در حافظه، mock SMTP و HTTP Fake آفلاین |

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
