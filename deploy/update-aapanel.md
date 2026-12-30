# به‌روزرسانی آیاربرد روی aaPanel

اسکریپت `scripts/update_aapanel.sh` به‌صورت خودکار **هر دو روش نصب** را تشخیص می‌دهد و پشتیبانی می‌کند:

- **نصب آرتیفکتی (پیش‌فرض `setup_aapanel.sh`)**: سایت فاقد `.git` است و شناسهٔ کامیت نصب‌شده در `.irboard-revision` ذخیره می‌شود. آپدیتر یک مخزن mirror خصوصی از نوع bare در `/home/irboard/repo.git` نگه می‌دارد تا ریشهٔ وب تمیز بماند.
- **نصب Git-checkout دستی**: سایت حاوی پوشهٔ `.git` روی شاخهٔ تمیز `main` با مبدأ رسمی HTTPS است.

همه‌جا `panel.example.com` را با دامنهٔ خود جایگزین کنید.

## پیش‌نیازها

- کاربر `irboard` با خانهٔ `/home/irboard`، Rust در همان حساب، Node.js سازگار در aaPanel و دسترسی به GitHub، npm و crates.io
- سه سرویس فعال `irboard-web`، `irboard-queue` و `irboard-schedule` با مسیر کاری سایت، باینری `target/release/irboard-rust` و دیتابیس پیش‌فرض `database/irboard.sqlite`
- پاسخ ۲۰۰ از `/up` روی پورت محلی ۸۰۰۰ و HTTPS معتبر از Nginx محلی، صفحهٔ اصلی و `/build/manifest.json`
- فضای آزاد کافی برای ساخت و بکاپ در `/root/irboard-backups/`

## راه‌اندازی و اجرای دستی

```bash
git clone https://github.com/PoriyaVali/irboard-rust.git /root/irboard-tools
cd /root/irboard-tools
install -o root -g root -m 0755 scripts/update_aapanel.sh /usr/local/sbin/irboard-update
irboard-update --check panel.example.com
```

برای اعمال آخرین کامیت شاخهٔ `main`:

```bash
irboard-update --apply panel.example.com
```

### مراحل اجرا

۱. قفل سراسری `/run/irboard-update.lock` جلوی اجرای هم‌زمان دو آپدیت را می‌گیرد. وقتی نسخهٔ نصب‌شده و `origin/main` یکسان باشند، سرویس‌ها روشن می‌مانند.

۲. اسکریپت نسخهٔ هدف را با کاربر `irboard` در پوشهٔ موقت `~irboard/update.*` و کش مجزای `CARGO_TARGET_DIR=~irboard/update-target` می‌سازد (`npm ci && npm run build && cargo build --release --locked -j 1`). در حالت آرتیفکتی، فایل‌ها از mirror خصوصی `/home/irboard/repo.git` استخراج می‌شوند.

۳. پس از ساخت موفق و توقف کوتاه سرویس‌ها، بکاپ کامل در `/root/irboard-backups/update-*/runtime.tar` شامل باینری، `public/build`، فایل محرمانهٔ `.env`، SQLite و فایل‌های `-wal`/`-shm`/`-journal` (و در حالت آرتیفکتی همچنین `.irboard-revision`، `resources`، `database/schema`، `public/assets`، `public/theme` و `public/fonts`) ذخیره می‌شود.

۴. فایل‌های جدید جایگزین شده، `migrate --force` و `irboard:status` اجرا می‌شوند و مقدار `APP_KEY`، تنظیمات Nginx و systemd دست‌نخورده باقی می‌مانند.

۵. پس از شروع مجدد، سلامت هر سه سرویس، HTTP داخلی و HTTPS محلی بررسی می‌شود.

## اجرای خودکار اختیاری (systemd timer)

```bash
cd /root/irboard-tools
install -m 0644 deploy/systemd/irboard-update@.{service,timer} /etc/systemd/system/
systemctl daemon-reload
systemctl enable --now irboard-update@panel.example.com.timer
systemctl list-timers 'irboard-update*'
journalctl -u irboard-update@panel.example.com.service -n 60 --no-pager
```

برای غیرفعال‌سازی زمان‌بند:

```bash
systemctl disable --now irboard-update@panel.example.com.timer
```

## بازیابی در صورت خطا

- خطای ساخت پیش از توقف سرویس‌ها رخ می‌دهد و سایت بدون قطعی باقی می‌ماند.
- اگر بکاپ شکست بخورد، سرویس‌های قبلی دوباره راه‌اندازی می‌شوند.
- هنگام شکست انتشار یا Migration پیش از شروع سرویس‌ها، اسکریپت به‌طور خودکار کد/منابع، `.irboard-revision`، باینری، `public/build` و SQLite را از آرشیو بکاپ بازگردانی و سرویس‌ها را شروع می‌کند.
- پس از درخواست شروع سرویس‌ها، به‌دلیل امکان ثبت دادهٔ جدید، بازگردانی خودکار دیتابیس انجام نمی‌شود و باید گزارش‌های systemd بررسی شوند.
