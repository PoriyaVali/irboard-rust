# به‌روزرسانی آیاربرد روی aaPanel

این روش برای نصب دستی با مخزن Git در `/www/wwwroot/panel.example.com` و ریشهٔ عمومی `public` است. همه‌جا دامنهٔ خود را جایگزین کنید. اگر فقط فایل اجرایی و منابع را کپی کرده‌اید و در پوشهٔ سایت `.git` ندارید، این اسکریپت متوقف می‌شود.

## پیش‌نیازها

- شاخهٔ تمیز `main` با مبدأ HTTPS رسمی، کاربر `irboard` با خانهٔ `/home/irboard`، Rust در همان حساب، Node.js سازگار در aaPanel و دسترسی به GitHub، npm و crates.io
- سه سرویس فعال `irboard-web`، `irboard-queue` و `irboard-schedule` با مسیر کاری سایت، فایل اجرایی `target/release/irboard-rust` و دیتابیس پیش‌فرض `database/irboard.sqlite`. تمام نویسندگان SQLite باید با توقف این سه سرویس متوقف شوند.
- پاسخ ۲۰۰ از `/up` روی پورت محلی ۸۰۰۰ و HTTPS معتبر از Nginx محلی، به همراه صفحهٔ اصلی و `/build/manifest.json`
- فضای آزاد برای ساخت و بکاپ. اولین ساخت با کش مجزای Cargo ممکن است طولانی باشد. بکاپ‌ها خودکار پاک نمی‌شوند. ظرفیت دیسک و نگهداری نسخه‌های پشتیبان را مدیریت کنید.

## راه‌اندازی و اجرای دستی

از یک نسخهٔ بازبینی‌شده در پوشهٔ شخصی root، جدا از سایت، اسکریپت را نصب کنید. سرویس زمان‌بندی‌شده از همین کپی متعلق به root استفاده می‌کند. به‌روزرسانی برنامه خود اسکریپت نصب‌شده را عوض نمی‌کند.

```bash
git clone https://github.com/PoriyaVali/irboard-rust.git /root/irboard-tools
cd /root/irboard-tools
less scripts/update_aapanel.sh
install -o root -g root -m 0755 scripts/update_aapanel.sh /usr/local/sbin/irboard-update
irboard-update --check panel.example.com
```

گزینهٔ `--check` از GitHub دریافت می‌کند و وضعیت نسخه و سلامت فعلی را می‌سنجد. برای اعمال آخرین کامیت شاخهٔ اصلی در زمان کم‌ترافیک اجرا کنید.

```bash
irboard-update --apply panel.example.com
```

۱. قفل سراسری جلوی دو اجرای هم‌زمان را می‌گیرد. اگر تغییر محلی یا تاریخچهٔ متفاوت دارید، ابتدا آن را بررسی کنید. وقتی نسخه یکسان است، سرویس‌ها روشن می‌مانند.

۲. اسکریپت نسخهٔ مشخصی از `main` را در پوشهٔ موقت با کاربر برنامه می‌سازد. کش npm در `~irboard/.npm` است. ساخت Rust با `--release --locked -j 1` انجام می‌شود.

۳. پس از ساخت موفق، هنگام توقف کوتاه سرویس‌ها، نسخهٔ قبلی در `/root/irboard-backups/update-*/` ذخیره می‌شود. فایل `revision` شناسهٔ قبلی Git را دارد. آرشیو خصوصی `runtime.tar` حاوی فایل اجرایی، `public/build`، فایل محرمانهٔ `.env`، SQLite و فایل‌های جانبی موجود است. Redis و آپلودها را جداگانه پشتیبان‌گیری کنید.

۴. اسکریپت کد را با fast-forward به‌روز می‌کند، خروجی‌ها را جایگزین می‌کند و `migrate --force` و `irboard:status` را اجرا می‌کند. مقدار APP_KEY، تنظیمات لاگ و فایل‌های Nginx و systemd حفظ می‌شوند. تغییرات نمونهٔ محیط را جداگانه بازبینی کنید.

۵. پس از شروع مجدد، وضعیت هر سه سرویس، HTTP داخلی و HTTPS محلی بررسی می‌شود. دسترسی عمومی و ورود به پنل را از مرورگر نیز بررسی کنید.

## اجرای خودکار اختیاری

فقط پس از آزمایش دستی روی سرور آزمایشی فعال کنید. این تایمر هر روز حدود ۰۳:۳۰ UTC آخرین تغییرات شاخهٔ اصلی را دریافت و در صورت وجود نسخهٔ جدید منتشر می‌کند. تغییرات نیازمند تنظیمات دستی را پیش از انتشار بررسی کنید.

```bash
cd /root/irboard-tools
install -m 0644 deploy/systemd/irboard-update@.{service,timer} /etc/systemd/system/
systemctl daemon-reload
systemctl enable --now irboard-update@panel.example.com.timer
systemctl list-timers 'irboard-update*'
journalctl -u irboard-update@panel.example.com.service -n 60 --no-pager
```

برای توقف نوبت‌های بعدی از `systemctl disable --now irboard-update@panel.example.com.timer` استفاده کنید.

## در صورت خطا

- خطای ساخت پیش از توقف رخ می‌دهد. اگر بکاپ شکست بخورد، اسکریپت سرویس‌های قبلی را دوباره راه می‌اندازد.
- هنگام شکست انتشار یا Migration و پیش از شروع سرویس‌ها، اسکریپت تلاش می‌کند کد، فایل‌ها و دیتابیس را از نسخهٔ قبل برگرداند. پیام بازیابی و وضعیت سرویس‌ها را بررسی کنید.
- از لحظهٔ درخواست شروع سرویس‌ها ممکن است دادهٔ تازه ثبت شود. در این مرحله خطای سلامت باعث خروج ناموفق می‌شود و بازگردانی خودکار دیتابیس انجام نمی‌شود. ابتدا نوبت‌های بعدی را غیرفعال و گزارش‌ها را بررسی کنید. قبل از هر بازیابی دستی از وضعیت فعلی هم بکاپ بگیرید. قطع برق و توقف اجباری فرایند ممکن است نیاز به بازیابی دستی داشته باشد.

```bash
journalctl -u irboard-web -u irboard-queue -u irboard-schedule -n 60 --no-pager
```
