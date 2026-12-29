# Irboard Rust

این مخزن نقطهٔ شروع بازسازی ایربورد با [قالب رسمی Laravel for Rust نسخهٔ ۰٫۷٫۰](https://github.com/laravel/rust/tree/v0.7.0) است. فریم‌ورک هنوز در مرحلهٔ بتاست. نسخهٔ فعلی فقط صفحهٔ آغازین فارسی، بررسی سلامت، API نسخه و زیرساخت دیتابیس را دارد. امکانات پنل قبلی از این شاخه حذف شده‌اند.

## اجرای محلی

به Rust نسخهٔ ۱٫۹۹ یا بالاتر، Node.js نسخهٔ ۲۴٫۱۱ یا بالاتر از سری ۲۴ و npm نیاز دارید. PHP و سرویس دیتابیس جداگانه لازم نیستند.

دستورهای زیر برای نصب تازه هستند. اگر قبلاً فایل `.env` ساخته‌اید، آن را حفظ کنید و کلید موجود را تغییر ندهید.

```bash
cp -n .env.example .env
npm ci
npm run build
cargo run --locked -- key:generate
cargo run --locked -- migrate
cargo run --locked
```

صفحهٔ اصلی در [آدرس محلی](http://localhost:8000) باز می‌شود. مسیر `/up` سلامت سرویس و `/api/version` نسخهٔ فریم‌ورک را نشان می‌دهد. برای توسعه با بازخوانی خودکار، به‌جای دستور آخر `npm run dev` را اجرا کنید.
اگر پورت ۸۰۰۰ مشغول است، از `cargo run --locked -- serve --port 18214` استفاده کنید و آدرس را با پورت جدید باز کنید.

دیتابیس جدید در `database/irboard.sqlite` ساخته می‌شود. دیتابیس نسخهٔ قبلی را به این برنامه متصل نکنید. فایل `.env` و دیتابیس محلی در Git ثبت نمی‌شوند. تنظیمات نمونه برای توسعهٔ محلی هستند.

## ساختار پروژه

| مسیر | کاربرد |
| --- | --- |
| `src/app.rs` | راه‌اندازی لاراول، احراز هویت، مسیریابی و میان‌افزارها |
| `src/config/` | تنظیمات برنامه و اتصال SQLite |
| `src/routes/` | مسیرهای وب، API و کانال‌ها |
| `src/http/handlers/` | پردازش درخواست‌ها |
| `src/http/middleware/` | میان‌افزارهای HTTP |
| `src/models/` | مدل‌های ORM |
| `database/migrations/` | تغییرات ساختار دیتابیس |
| `resources/` | صفحات React و Inertia، قالب و CSS |
| `tests/` | تست‌های لاراول با SQLite در حافظه |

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
