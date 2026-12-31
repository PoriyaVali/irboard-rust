//! Codes that are worth something: the gift cards an admin makes, and the codes of purchased gifts.
//!
//! PHP Irboard's `UserController::redeemgiftcard` and the bot's `processGiftCard`.

use crate::models::{Coupon, Giftcard, GiftcardUsage, Plan, PlanExtra, Posting, Subscription};
use crate::services::{
    billing, calendar,
    delivery::{self, Lasts, Terms},
    gifts,
    payments::money,
    protocols::BYTES_PER_GB,
};
use laravel::{
    db,
    model::{create, update},
};
use serde_json::{Value, json};

/// What a code gave.
pub struct Redeemed {
    kind: i32,
    value: i64,
    /// The order a purchased gift was delivered with.
    trade_no: Option<String>,
    redemption: Option<Value>,
    /// The same for a person to read.
    pub text: String,
}

impl Redeemed {
    /// The answer the app and the user page know.
    pub fn answer(&self) -> Value {
        let mut answer = json!({
            "data": true,
            "type": self.kind,
            "value": self.value,
            "redemption": self.redemption,
        });
        if let Some(trade_no) = &self.trade_no {
            answer["trade_no"] = json!(trade_no);
        }
        answer
    }

    /// The code was of a gift somebody paid for, not of a card the admin made.
    pub fn was_bought(&self) -> bool {
        self.trade_no.is_some()
    }
}

fn refuse(why: &'static str) -> laravel::Error {
    laravel::abort_with(422, why)
}

pub async fn redeem(user_id: u64, code: &str) -> laravel::Result<Redeemed> {
    let code = code.trim();
    Box::pin(db::transaction(async |_| {
        let gift = Coupon::query()
            .filter(Coupon::code.eq(code) & Coupon::is_gift.eq(true))
            .first()
            .await?;
        if let Some(mut gift) = gift {
            let extra = gifts::redeem(user_id, &mut gift).await?;
            return Ok(Redeemed {
                kind: 5,
                value: 0,
                redemption: Some(gifts::redemption(&extra).await?),
                trade_no: Some(extra.trade_no),
                text: "هدیه شما اعمال شد. وضعیت بسته را در اشتراک و سفارش‌ها مشاهده کنید.".into(),
            });
        }
        let card = Giftcard::first_where(Giftcard::code.eq(code))
            .await?
            .ok_or_else(|| refuse("کد هدیه معتبر نیست."))?;
        use_card(user_id, card).await
    }))
    .await
}

async fn use_card(user_id: u64, mut card: Giftcard) -> laravel::Result<Redeemed> {
    let now = laravel::now().timestamp().as_second();
    if card.started_at > now {
        return Err(refuse("این کد هدیه هنوز فعال نشده است."));
    }
    if card.ended_at < now {
        return Err(refuse("کد هدیه منقضی شده است."));
    }
    if card.used_count >= card.limit_use {
        return Err(refuse("ظرفیت استفاده از این کد هدیه پر شده است."));
    }
    let used = GiftcardUsage::query()
        .filter(GiftcardUsage::giftcard_id.eq(card.id) & GiftcardUsage::user_id.eq(user_id))
        .exists()
        .await?;
    if used {
        return Err(refuse("شما قبلاً از این کد هدیه استفاده کرده‌اید."));
    }
    let sub = Subscription::first_where(Subscription::user_id.eq(user_id)).await?;
    let no_plan = || refuse("ابتدا باید اشتراک داشته باشید.");
    let mut redemption = None;
    let text = match card.card_type {
        1 => {
            create!(Posting {
                user_id,
                amount: card.value,
                reference: &format!("giftcard:{}:{user_id}", card.id),
            })
            .await?;
            format!(
                "مبلغ {} تومان به کیف پول شما اضافه شد.\nموجودی جدید: {} تومان",
                money(card.value),
                money(billing::balance(user_id).await?)
            )
        }
        2 => {
            // Days cannot be added to a plan that never ends.
            let mut sub = sub
                .filter(|sub| sub.expires != 0)
                .ok_or_else(|| refuse("شما اشتراک زمان‌داری ندارید که بتوان مدت آن را افزایش داد."))?;
            let expires = sub.expires.max(now) + card.value * 86_400;
            delivery::set_expiry(&mut sub, expires).await?;
            format!(
                "{} روز به اشتراک شما اضافه شد.\nتاریخ انقضا: {}",
                card.value,
                calendar::jalali(expires)
            )
        }
        3 => {
            let mut sub = sub.ok_or_else(no_plan)?;
            let quota_bytes = sub.quota_bytes.saturating_add(card.value * BYTES_PER_GB);
            update!(sub { quota_bytes }).await?;
            format!(
                "{} گیگابایت به ترافیک شما اضافه شد.\nترافیک کل: {} GB",
                card.value,
                (quota_bytes as f64 / BYTES_PER_GB as f64 * 100.0).round() / 100.0
            )
        }
        4 => {
            let mut sub = sub.ok_or_else(no_plan)?;
            update!(sub {
                used_bytes: 0_i64,
                uploaded: 0_i64,
            })
            .await?;
            "ترافیک مصرفی شما بازنشانی شد.".into()
        }
        5 => {
            if sub.is_some_and(|sub| delivery::unexpired(&sub, now)) {
                return Err(refuse("این کد هدیه فقط بدون اشتراک فعال قابل استفاده است."));
            }
            let plan = match card.plan_id {
                Some(id) => Plan::find(id as u64).await?,
                None => None,
            }
            .ok_or_else(|| refuse("پلن مربوط به این کد هدیه یافت نشد."))?;
            let extra = PlanExtra::first_where(PlanExtra::plan_id.eq(plan.id)).await?;
            let lasts = if card.value == 0 {
                Lasts::Forever
            } else {
                Lasts::Days(card.value)
            };
            let terms = Terms::of_plan(&plan, extra.as_ref(), lasts);
            let sub = delivery::apply(user_id, &terms, true, now).await?;
            redemption = Some(json!({
                "status": "active",
                "plan_name": plan.name,
                "period": null,
                "is_custom": false,
                "volume_gb": plan.quota_gib,
                "duration_days": card.value,
            }));
            let end = if sub.expires == 0 {
                "بدون محدودیت زمانی".into()
            } else {
                format!("تا {}", calendar::jalali(sub.expires))
            };
            format!("پلن {} برای شما فعال شد ({end}).", plan.name)
        }
        _ => return Err(refuse("نوع کارت هدیه نامعتبر است.")),
    };
    let used_count = card.used_count + 1;
    update!(card { used_count }).await?;
    create!(GiftcardUsage {
        giftcard_id: card.id,
        user_id,
    })
    .await?;
    Ok(Redeemed {
        kind: card.card_type,
        value: card.value,
        trade_no: None,
        redemption,
        text,
    })
}
