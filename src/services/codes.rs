//! The codes people type: discounts, gift cards and invitations.
//!
//! PHP Irboard's admin `CouponController` and `GiftcardController`. PHP counts `limit_use` down with
//! every use; here the limit stays and the uses are counted, and the API speaks of what is left, as
//! PHP's does.

use crate::{
    models::{Coupon, Giftcard, GiftcardUsage, InviteCode},
    services::{
        calendar,
        filters::{self, Column, Kind},
        node_crypto::random_bytes,
        spreadsheet::{Sheet, cell},
    },
};
use laravel::{
    db::{self, col},
    model::{create, update},
};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

/// The limit of a gift card that any number of accounts may use.
pub const UNLIMITED: i32 = i32::MAX;
/// PHP Irboard makes at most this many at once.
pub const MOST_MADE: u64 = 500;

/// Without the letters and digits that look alike.
const ALPHABET: &[u8] = b"ABCDEFGHJKMNPQRSTUVWXYZ23456789";

/// A code nobody can guess.
pub fn random(length: usize) -> String {
    random_bytes(length)
        .into_iter()
        .map(|byte| char::from(ALPHABET[usize::from(byte) % ALPHABET.len()]))
        .collect()
}

fn refuse(why: &'static str) -> laravel::Error {
    laravel::abort_with(422, why)
}

// ── Looking up ─────────────────────────────────────────────────────────────

// The database of PHP Irboard does not tell `welcome10` from `WELCOME10`, and people type a code the
// way they like. Where both exist, the one that was typed counts.

pub async fn coupon(code: &str) -> laravel::Result<Option<Coupon>> {
    let code = code.trim();
    Coupon::query()
        .filter(db::raw!("coupons.code = {code} COLLATE NOCASE"))
        .order_by(db::expr(db::raw!("coupons.code = {code}")).desc())
        .order_by(Coupon::id.asc())
        .first()
        .await
}

pub async fn gift_card(code: &str) -> laravel::Result<Option<Giftcard>> {
    let code = code.trim();
    Giftcard::query()
        .filter(db::raw!("giftcards.code = {code} COLLATE NOCASE"))
        .order_by(db::expr(db::raw!("giftcards.code = {code}")).desc())
        .order_by(Giftcard::id.asc())
        .first()
        .await
}

pub async fn invitation(code: &str) -> laravel::Result<Option<InviteCode>> {
    let code = code.trim();
    InviteCode::query()
        .filter(db::raw!("invite_codes.code = {code} COLLATE NOCASE"))
        .order_by(db::expr(db::raw!("invite_codes.code = {code}")).desc())
        .order_by(InviteCode::id.asc())
        .first()
        .await
}

// ── Discounts ──────────────────────────────────────────────────────────────

const COUPON_COLUMNS: [Column; 11] = [
    Column::new("id", Kind::Number, "coupons.id"),
    Column::new("code", Kind::Text, "coupons.code"),
    Column::new("name", Kind::Text, "coupons.name"),
    Column::new("type", Kind::Number, "coupons.coupon_type"),
    Column::new("value", Kind::Number, "coupons.value"),
    Column::new("show", Kind::Number, "coupons.show"),
    Column::new("limit_use", Kind::Number, "coupons.limit_use - coupons.used_count"),
    Column::new("limit_use_with_user", Kind::Number, "coupons.limit_use_with_user"),
    Column::new("started_at", Kind::Number, "coupons.started_at"),
    Column::new("ended_at", Kind::Number, "coupons.ended_at"),
    Column::new("created_at", Kind::Number, "coupons.created_at"),
];

/// A list in the order somebody has asked for, and its page.
pub struct Order<'a> {
    pub by: &'a str,
    pub ascending: bool,
    pub page: u64,
    pub size: u64,
}

impl Order<'_> {
    fn skipped(&self) -> u64 {
        self.page.max(1).saturating_sub(1).saturating_mul(self.size)
    }
}

/// One page of the discounts, and how many there are.
pub async fn coupons(order: &Order<'_>) -> laravel::Result<(Vec<Value>, u64)> {
    let by = filters::find(&COUPON_COLUMNS, order.by).map_or_else(|| col("coupons.id"), Column::expr);
    let by = if order.ascending { by.asc() } else { by.desc() };
    let rows = Coupon::query()
        .order_by(by)
        .order_by(Coupon::id.desc())
        .offset(order.skipped())
        .limit(order.size)
        .get()
        .await?;
    Ok((rows.iter().map(coupon_row).collect(), Coupon::query().count().await?))
}

/// A discount as PHP Irboard shows it, to an administrator and to the customer who checks a code.
pub fn coupon_row(coupon: &Coupon) -> Value {
    // No choice is no limit.
    let chosen = |list: &str| {
        serde_json::from_str::<Vec<Value>>(list)
            .ok()
            .filter(|list| !list.is_empty())
    };
    json!({
        "id": coupon.id,
        "code": coupon.code,
        "name": coupon.name,
        "type": coupon.coupon_type,
        "value": coupon.value,
        "show": i32::from(coupon.show),
        "limit_use": coupon.limit_use.map(|limit| (limit - coupon.used_count).max(0)),
        "limit_use_with_user": coupon.limit_use_with_user,
        "limit_plan_ids": chosen(&coupon.limit_plan_ids),
        "limit_period": chosen(&coupon.limit_period),
        "owner_user_id": coupon.owner_user_id,
        "used_count": coupon.used_count,
        "is_gift": coupon.is_gift,
        "started_at": coupon.started_at,
        "ended_at": coupon.ended_at,
        "created_at": coupon.created_at.as_second(),
        "updated_at": coupon.updated_at.as_second(),
    })
}

/// A discount as an administrator has filled it in.
pub struct CouponDraft {
    /// Empty: a new discount gets a random one, a discount there is keeps its own.
    pub code: String,
    pub name: String,
    /// 1 takes an amount off, 2 a percentage.
    pub kind: i32,
    pub value: i64,
    /// How many uses are left.
    pub limit_use: Option<i32>,
    pub limit_use_with_user: Option<i32>,
    pub plans: Vec<u64>,
    pub periods: Vec<String>,
    pub started_at: i64,
    pub ended_at: i64,
}

impl CouponDraft {
    fn check(&self) -> laravel::Result<()> {
        if self.name.is_empty() {
            return Err(refuse("نام نمی‌تواند خالی باشد"));
        }
        if !matches!(self.kind, 1 | 2) {
            return Err(refuse("نوع دارای فرمت نامعتبر است"));
        }
        if self.value < 0 || (self.kind == 2 && self.value > 100) {
            return Err(refuse("مبلغ یا درصد دارای فرمت نامعتبر است"));
        }
        Ok(())
    }

    async fn insert(&self, code: &str, show: bool) -> laravel::Result<Coupon> {
        create!(Coupon {
            code,
            name: &self.name,
            coupon_type: self.kind,
            value: self.value,
            show,
            limit_use: self.limit_use,
            limit_use_with_user: self.limit_use_with_user,
            limit_plan_ids: json!(self.plans).to_string(),
            limit_period: json!(self.periods).to_string(),
            owner_user_id: None::<i64>,
            is_gift: false,
            gift_plan_id: None::<i64>,
            gift_period: None::<String>,
            gift_custom_snapshot: None::<String>,
            used_count: 0_i32,
            started_at: self.started_at,
            ended_at: self.ended_at,
        })
        .await
    }
}

fn taken() -> laravel::Error {
    refuse("این کد پیش‌تر ثبت شده است")
}

/// Make a discount. As in PHP Irboard, customers can use it once an administrator has switched it on.
pub async fn add_coupon(draft: &CouponDraft, show: bool) -> laravel::Result<Coupon> {
    draft.check()?;
    let code = if draft.code.is_empty() {
        random(8)
    } else {
        draft.code.clone()
    };
    if coupon(&code).await?.is_some() {
        return Err(taken());
    }
    draft.insert(&code, show).await
}

pub async fn change_coupon(mut row: Coupon, draft: &CouponDraft) -> laravel::Result<Coupon> {
    draft.check()?;
    let code = if draft.code.is_empty() {
        row.code.clone()
    } else {
        draft.code.clone()
    };
    if coupon(&code).await?.is_some_and(|other| other.id != row.id) {
        return Err(taken());
    }
    let limit_use = draft.limit_use.map(|left| left.saturating_add(row.used_count));
    update!(row {
        code: &code,
        name: &draft.name,
        coupon_type: draft.kind,
        value: draft.value,
        limit_use,
        limit_use_with_user: draft.limit_use_with_user,
        limit_plan_ids: json!(draft.plans).to_string(),
        limit_period: json!(draft.periods).to_string(),
        started_at: draft.started_at,
        ended_at: draft.ended_at,
    })
    .await?;
    Ok(row)
}

/// Make many discounts that differ in their code only, and the file with them.
pub async fn add_coupons(draft: &CouponDraft, count: u64) -> laravel::Result<String> {
    draft.check()?;
    let codes = new_codes(count, 8)?;
    let mut sheet = Sheet::with_columns(
        "نام,نوع,مبلغ یا درصد,زمان شروع,زمان پایان,تعداد مجاز,قابل‌استفاده برای اشتراک,کد کوپن,زمان تولید",
    );
    let plans: Vec<String> = draft.plans.iter().map(u64::to_string).collect();
    let (kind, value) = match draft.kind {
        // The page shows and asks for amounts in hundreds.
        1 => ("مبلغ", hundreds(draft.value)),
        _ => ("درصد", draft.value.to_string()),
    };
    let now = laravel::now().timestamp().as_second();
    for code in &codes {
        sheet.line(&[
            cell(&draft.name),
            kind.to_owned(),
            value.clone(),
            calendar::date_time(draft.started_at),
            calendar::date_time(draft.ended_at),
            times(draft.limit_use),
            if plans.is_empty() {
                "نامحدود".to_owned()
            } else {
                plans.join("/")
            },
            code.clone(),
            calendar::date_time(now),
        ]);
    }
    db::transaction(async |_| {
        for code in &codes {
            draft.insert(code, true).await?;
        }
        Ok(())
    })
    .await?;
    Ok(sheet.text())
}

fn times(limit: Option<i32>) -> String {
    limit.map_or_else(|| "نامحدود".to_owned(), |limit| limit.to_string())
}

fn hundreds(amount: i64) -> String {
    let text = format!("{}.{:02}", amount / 100, amount % 100);
    text.trim_end_matches('0').trim_end_matches('.').to_owned()
}

fn new_codes(count: u64, length: usize) -> laravel::Result<BTreeSet<String>> {
    if count > MOST_MADE {
        return Err(refuse("تعداد تولید باید بین ۱ و ۵۰۰ باشد"));
    }
    let mut codes = BTreeSet::new();
    while codes.len() < count as usize {
        codes.insert(random(length));
    }
    Ok(codes)
}

// ── Gift cards ─────────────────────────────────────────────────────────────

const CARD_COLUMNS: [Column; 9] = [
    Column::new("id", Kind::Number, "giftcards.id"),
    Column::new("code", Kind::Text, "giftcards.code"),
    Column::new("name", Kind::Text, "giftcards.name"),
    Column::new("type", Kind::Number, "giftcards.card_type"),
    Column::new("value", Kind::Number, "giftcards.value"),
    Column::new("limit_use", Kind::Number, "giftcards.limit_use - giftcards.used_count"),
    Column::new("started_at", Kind::Number, "giftcards.started_at"),
    Column::new("ended_at", Kind::Number, "giftcards.ended_at"),
    Column::new("created_at", Kind::Number, "giftcards.created_at"),
];

/// One page of the gift cards with who has used them, and how many cards there are.
pub async fn gift_cards(order: &Order<'_>) -> laravel::Result<(Vec<Value>, u64)> {
    let by = filters::find(&CARD_COLUMNS, order.by).map_or_else(|| col("giftcards.id"), Column::expr);
    let by = if order.ascending { by.asc() } else { by.desc() };
    let cards = Giftcard::query()
        .order_by(by)
        .order_by(Giftcard::id.desc())
        .offset(order.skipped())
        .limit(order.size)
        .get()
        .await?;
    let uses = GiftcardUsage::query()
        .filter(GiftcardUsage::giftcard_id.is_in(cards.iter().map(|card| card.id)))
        .order_by(GiftcardUsage::id.asc())
        .get()
        .await?;
    let mut users: BTreeMap<u64, Vec<u64>> = BTreeMap::new();
    for usage in uses {
        users.entry(usage.giftcard_id).or_default().push(usage.user_id);
    }
    let rows = cards
        .iter()
        .map(|card| {
            json!({
                "id": card.id,
                "code": card.code,
                "name": card.name,
                "type": card.card_type,
                "value": card.value,
                "plan_id": card.plan_id,
                "limit_use": left_of(card),
                "used_count": card.used_count,
                "used_user_ids": users.get(&card.id),
                "started_at": card.started_at,
                "ended_at": card.ended_at,
                "created_at": card.created_at.as_second(),
                "updated_at": card.updated_at.as_second(),
            })
        })
        .collect();
    Ok((rows, Giftcard::query().count().await?))
}

/// How many accounts may still use a card. Nothing is no limit.
pub fn left_of(card: &Giftcard) -> Option<i32> {
    (card.limit_use != UNLIMITED).then(|| (card.limit_use - card.used_count).max(0))
}

/// A gift card as an administrator has filled it in.
pub struct CardDraft {
    /// Empty: a new card gets a random one, a card there is keeps its own.
    pub code: String,
    pub name: String,
    /// 1 money, 2 days, 3 traffic, 4 the traffic used so far, 5 a plan.
    pub kind: i32,
    /// Tomans, days, gigabytes, nothing, or the days of the plan with 0 for ever.
    pub value: i64,
    pub plan_id: Option<u64>,
    /// How many accounts may still use it.
    pub limit_use: Option<i32>,
    pub started_at: i64,
    pub ended_at: i64,
}

impl CardDraft {
    fn check(&self) -> laravel::Result<()> {
        if self.name.is_empty() {
            return Err(refuse("نام نمی‌تواند خالی باشد"));
        }
        if !(1..=5).contains(&self.kind) {
            return Err(refuse("نوع دارای فرمت نامعتبر است"));
        }
        if self.value < 0 {
            return Err(refuse("مقدار دارای فرمت نامعتبر است"));
        }
        if self.kind == 5 && self.plan_id.is_none() {
            return Err(refuse("پلن کارت هدیه را انتخاب کنید"));
        }
        Ok(())
    }

    async fn insert(&self, code: &str) -> laravel::Result<Giftcard> {
        create!(Giftcard {
            code,
            name: &self.name,
            card_type: self.kind,
            value: self.value,
            plan_id: self.plan_id.map(|id| id as i64),
            limit_use: self.limit_use.unwrap_or(UNLIMITED),
            used_count: 0_i32,
            started_at: self.started_at,
            ended_at: self.ended_at,
        })
        .await
    }
}

pub async fn add_card(draft: &CardDraft) -> laravel::Result<Giftcard> {
    draft.check()?;
    let code = if draft.code.is_empty() {
        random(16)
    } else {
        draft.code.clone()
    };
    if gift_card(&code).await?.is_some() {
        return Err(taken());
    }
    draft.insert(&code).await
}

pub async fn change_card(mut card: Giftcard, draft: &CardDraft) -> laravel::Result<Giftcard> {
    draft.check()?;
    let code = if draft.code.is_empty() {
        card.code.clone()
    } else {
        draft.code.clone()
    };
    if gift_card(&code).await?.is_some_and(|other| other.id != card.id) {
        return Err(taken());
    }
    let limit_use = draft
        .limit_use
        .map_or(UNLIMITED, |left| left.saturating_add(card.used_count));
    update!(card {
        code: &code,
        name: &draft.name,
        card_type: draft.kind,
        value: draft.value,
        plan_id: draft.plan_id.map(|id| id as i64),
        limit_use,
        started_at: draft.started_at,
        ended_at: draft.ended_at,
    })
    .await?;
    Ok(card)
}

/// Make many cards that differ in their code only, and the file with them.
pub async fn add_cards(draft: &CardDraft, count: u64) -> laravel::Result<String> {
    draft.check()?;
    let codes = new_codes(count, 16)?;
    let mut sheet = Sheet::with_columns("نام,نوع,مقدار,زمان شروع,زمان پایان,تعداد مجاز,کد گیفت‌کارت,زمان تولید");
    let (kind, value) = match draft.kind {
        1 => ("مبلغ", hundreds(draft.value)),
        2 => ("مدت", format!("{} روز", draft.value)),
        3 => ("ترافیک", format!("{} GB", draft.value)),
        4 => ("بازنشانی", "-".to_owned()),
        _ if draft.value == 0 => ("پلن", "دائمی".to_owned()),
        _ => ("پلن", format!("{} روز", draft.value)),
    };
    let now = laravel::now().timestamp().as_second();
    for code in &codes {
        sheet.line(&[
            cell(&draft.name),
            kind.to_owned(),
            value.clone(),
            calendar::date_time(draft.started_at),
            calendar::date_time(draft.ended_at),
            times(draft.limit_use),
            code.clone(),
            calendar::date_time(now),
        ]);
    }
    db::transaction(async |_| {
        for code in &codes {
            draft.insert(code).await?;
        }
        Ok(())
    })
    .await?;
    Ok(sheet.text())
}

#[cfg(test)]
mod tests {
    use super::{hundreds, random};

    #[test]
    fn amounts_are_written_as_the_page_asks_for_them() {
        assert_eq!(hundreds(50_000), "500");
        assert_eq!(hundreds(1_050), "10.5");
        assert_eq!(hundreds(99), "0.99");
        assert_eq!(hundreds(0), "0");
    }

    #[test]
    fn codes_are_as_long_as_asked_for_and_not_the_same() {
        let (one, other) = (random(16), random(16));
        assert_eq!(one.len(), 16);
        assert_ne!(one, other);
        assert!(one.bytes().all(|letter| super::ALPHABET.contains(&letter)));
    }
}
