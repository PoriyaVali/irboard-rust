# نصب آیاربرد روی aaPanel

این روش برای نصب تازهٔ یک نمونه روی Debian/Ubuntu با systemd است. برای بررسی نصب موجود از `--check` استفاده کنید. اجرای `--install` روی پوشهٔ حاوی برنامه یا سرویس‌های هم‌نام متوقف می‌شود.

## آماده‌سازی در پنل

- در aaPanel یک سایت Pure Static به نام دامنه بسازید. مسیر سایت باید `/www/wwwroot/panel.example.com` و Running Directory باید `/public` باشد. در صورت نیاز پوشهٔ خالی `public` را بسازید. فایل‌های پیش‌فرض مانند `index.html` و `404.html` را پس از بررسی به خارج سایت منتقل کنید. در ریشه فقط `public` خالی، `.user.ini` و `.well-known` مجازند.
- دامنه و گواهی معتبر HTTPS را در پنل تنظیم کنید و Force HTTPS را روشن کنید. تنظیم پیش‌فرض include برای `extension/<domain>/*.conf` را نگه دارید. برای `/` پروکسی دیگری تعریف نکنید.
- Node.js و npm را از پنل نصب کنید. نسخه‌های قابل قبول Node.js شامل ۲۲ از ۲۲٫۱۸، ۲۴ از ۲۴٫۱۱ و ۲۶ به بالا هستند.
- Redis اختصاصی محلی و اجرای خودکار آن را در پنل فعال کنید. نصاب تنظیمات پیش‌فرض نمونهٔ تولیدی را فرض می‌کند، یعنی دسترسی محلی بدون رمز به `127.0.0.1:6379` و دیتابیس‌های ۰ تا ۳. پورت Redis را عمومی نکنید.
- پورت ۸۰۰۰ باید آزاد باشد.

## اجرای نصب

```bash
apt-get update && apt-get install -y git ca-certificates iproute2
git clone https://github.com/PoriyaVali/irboard-rust.git /root/irboard-install
cd /root/irboard-install
bash scripts/setup_aapanel.sh --install panel.example.com
```

نصاب بسته‌های ساخت را نصب می‌کند، کاربر اختصاصی `irboard` را می‌سازد، ابزارهای Rust را با rustup آماده می‌کند و ساخت را در مسیر موقت خانهٔ کاربر (`~irboard/build.*`) انجام می‌دهد. سپس فقط فایل‌های اجرایی مورد نیاز (`public`، `storage`، `resources/rules`، `resources/views`، `database/schema` و باینری `target/release/irboard-rust`) همراه با شناسهٔ نسخه در فایل `.irboard-revision` (دسترسی `0644`) به پوشهٔ سایت منتقل می‌شوند تا اسکریپت [به‌روزرسانی aaPanel](update-aapanel.md) بدون نیاز به پوشهٔ `.git` در ریشهٔ وب بتواند برنامه را به‌صورت مستقیم آپدیت کند.

نصاب فایل تولیدی `.env` و کلید برنامه را می‌سازد، مهاجرت‌های SQLite را با `migrate --force` اجرا می‌کند و سه سرویس `irboard-web`، `irboard-queue` و `irboard-schedule` را فعال می‌کند. پیکربندی Nginx (`deploy/nginx/aapanel.conf`) شامل مسدودسازی فایل‌های مخفی (به‌جز `/.well-known`)، کش بلندمدت `immutable` برای `/build/`، سرو مستقیم فایل‌های Umi در `/assets/`، `/theme/`، `/fonts/` و `/store/` (همراه با alias برای `/assets/admin/umi-fa.js`)، غیرفعال‌سازی بافرینگ برای `/api/v1/client/subscribe` و `/music/t/`، هدر `X-Request-Id`، زنجیرهٔ `X-Forwarded-For` و محدودیت آپلود `128M` است.

## بررسی و مدیریت

```bash
cd /root/irboard-install
bash scripts/setup_aapanel.sh --check panel.example.com
```

در `https://panel.example.com/register` حساب خود را بسازید و سپس دسترسی مدیر را صریحاً اعطا کنید:

```bash
cd /www/wwwroot/panel.example.com
runuser -u irboard -- ./target/release/irboard-rust admin:access operator@example.com
```

## به‌روزرسانی

پس از نصب موفق، برای آپدیت‌های بعدی از راهنمای [update-aapanel.md](update-aapanel.md) استفاده کنید.

## اگر نصب متوقف شد

```bash
journalctl -u irboard-web -u irboard-queue -u irboard-schedule -n 60 --no-pager
/www/server/nginx/sbin/nginx -t
```

در صورت شکست آزمون Nginx یا سلامت پس از انتشار، نصاب فقط افزونهٔ تازه را حذف می‌کند. فایل‌ها، دیتابیس و سرویس‌های ایجادشده باقی می‌مانند. کلید برنامه را دوباره تولید نکنید و دیتابیس را پاک نکنید.
