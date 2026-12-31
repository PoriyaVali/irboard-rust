//! The payment methods an admin sets up: what the form asks for, and what may be saved.

use super::{is_card, is_zibal, latin_digits};
use crate::models::Payment;
use laravel::{
    db,
    model::{create, update},
};
use serde_json::{Map, Value, json};
use uuid::Uuid;

pub const NAMES: [&str; 2] = ["ZibalPayment", "Card2Card"];

const ZIBAL_FORM: &[(&str, &str, &str)] = &[
    ("zibal_merchant", "کد مرچنت زیبال", ""),
    (
        "zibal_callback",
        "آدرس بازگشت",
        "بدون شماره سفارش؛ خالی = همین پنل. مثال: https://example.com/api/v1/guest/payment/notify/ZibalPayment",
    ),
];
const CARD_FORM: &[(&str, &str, &str)] = &[
    ("card_number", "شماره کارت", "شماره کارت 16 رقمی برای واریز"),
    ("card_holder", "نام صاحب کارت", "نام و نام خانوادگی صاحب کارت"),
    ("bank_name", "نام بانک", "مثال: ملت، سامان، پارسیان"),
    ("expire_minutes", "مهلت پرداخت (دقیقه)", "پیش‌فرض: 30 دقیقه"),
    ("min_amount", "حداقل مبلغ (تومان)", "پیش‌فرض: 50,000 تومان"),
    ("max_amount", "حداکثر مبلغ (تومان)", "پیش‌فرض: 50,000,000 تومان"),
    (
        "telegram_admin_id",
        "شناسه تلگرام ادمین",
        "برای دریافت اعلان تأیید پرداخت",
    ),
];

fn refuse(why: &'static str) -> laravel::Error {
    laravel::abort_with(422, why)
}

/// The fields of a method's settings, with what `payment` has in them.
pub fn form(method: &str, payment: Option<&Payment>) -> laravel::Result<Value> {
    let fields = if super::is_zibal_name(method) {
        ZIBAL_FORM
    } else if method.eq_ignore_ascii_case("card2card") {
        CARD_FORM
    } else {
        return Err(refuse("این درگاه پشتیبانی نمی‌شود"));
    };
    let config = payment.map(super::config).unwrap_or_default();
    let mut form = Map::new();
    for (name, label, description) in fields {
        let mut field = json!({ "label": label, "description": description, "type": "input" });
        if let Some(value) = config.get(*name) {
            field["value"] = value.clone();
        }
        form.insert((*name).to_owned(), field);
    }
    Ok(Value::Object(form))
}

/// What an admin sent for a method. A field that was not sent keeps its value.
#[derive(Default)]
pub struct Changes {
    pub name: Option<String>,
    pub icon: Option<Option<String>>,
    pub payment: Option<String>,
    pub config: Option<Value>,
    pub notify_domain: Option<Option<String>>,
    pub handling_fee_fixed: Option<Option<String>>,
    pub handling_fee_percent: Option<Option<String>>,
    pub enable: Option<bool>,
    pub sort: Option<i32>,
}

/// Create a method, or change the one with this id. A new one is switched on by the admin once its
/// settings are right.
pub async fn save(id: Option<u64>, changes: Changes) -> laravel::Result<Payment> {
    let name = changes
        .name
        .filter(|name| !name.trim().is_empty())
        .ok_or_else(|| refuse("نام نمایشی نمی‌تواند خالی باشد"))?;
    let method = changes
        .payment
        .filter(|method| !method.trim().is_empty())
        .ok_or_else(|| refuse("پارامتر درگاه نمی‌تواند خالی باشد"))?;
    let config = match changes.config {
        Some(Value::Object(config)) if !config.is_empty() => Value::Object(config),
        _ => return Err(refuse("پارامتر پیکربندی نمی‌تواند خالی باشد")),
    };
    let notify_domain = match changes.notify_domain {
        Some(Some(domain)) if !(domain.starts_with("https://") || domain.starts_with("http://")) => {
            return Err(refuse("فرمت دامنه‌ی اعلان سفارشی نامعتبر است"));
        }
        other => other,
    };
    let fixed = match changes.handling_fee_fixed {
        Some(Some(typed)) => match latin_digits(typed.trim()).parse::<i64>() {
            Ok(fee) if fee >= 0 => Some(Some(fee)),
            _ => return Err(refuse("فرمت کارمزد ثابت نامعتبر است")),
        },
        Some(None) => Some(None),
        None => None,
    };
    let percent = match changes.handling_fee_percent {
        Some(Some(typed)) => {
            let typed = latin_digits(typed.trim());
            match typed.parse::<f64>() {
                // The page sends 0 for an empty field.
                Ok(0.0) => Some(None),
                Ok(percent) if (0.1..=100.0).contains(&percent) => Some(Some(typed)),
                _ => return Err(refuse("بازه‌ی کارمزد درصدی باید بین ۰.۱ تا ۱۰۰ باشد")),
            }
        }
        Some(None) => Some(None),
        None => None,
    };

    let row = match id {
        Some(id) => {
            let mut row = Payment::find(id)
                .await?
                .ok_or_else(|| laravel::abort_with(404, "روش پرداخت یافت نشد"))?;
            // Settings the form does not show, such as an endpoint of one's own, stay.
            let mut merged = super::config(&row);
            if let (Some(merged), Some(sent)) = (merged.as_object_mut(), config.as_object()) {
                merged.extend(sent.clone());
            }
            update!(row {
                name,
                icon: changes.icon.unwrap_or_else(|| row.icon.clone()),
                payment: method,
                config_json: merged.to_string(),
                notify_domain: notify_domain.unwrap_or_else(|| row.notify_domain.clone()),
                handling_fee_fixed: fixed.unwrap_or(row.handling_fee_fixed),
                handling_fee_percent: percent.unwrap_or_else(|| row.handling_fee_percent.clone()),
                enable: changes.enable.unwrap_or(row.enable),
                sort: changes.sort.unwrap_or(row.sort),
            })
            .await?;
            row
        }
        None => {
            create!(Payment {
                uuid: &Uuid::new_v4().simple().to_string(),
                payment: method,
                name,
                icon: changes.icon.flatten(),
                config_json: config.to_string(),
                notify_domain: notify_domain.flatten(),
                handling_fee_fixed: fixed.flatten(),
                handling_fee_percent: percent.flatten(),
                enable: changes.enable.unwrap_or(false),
                sort: changes.sort.unwrap_or(0),
            })
            .await?
        }
    };
    if !is_zibal(&row) && !is_card(&row) {
        tracing::warn!(target: "irboard::payment", payment_id = row.id, method = row.payment, "a payment method nobody can pay with was saved");
    }
    Ok(row)
}

/// Put the methods in the order of these ids.
pub async fn sort(ids: &[u64]) -> laravel::Result<()> {
    db::transaction(async |_| {
        for (place, id) in (1..).zip(ids) {
            let mut row = Payment::find(*id)
                .await?
                .ok_or_else(|| laravel::abort_with(404, "روش پرداخت یافت نشد"))?;
            update!(row { sort: place }).await?;
        }
        Ok(())
    })
    .await
}
