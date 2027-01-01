//! Digital goods, with the rules of PHP Irboard's `ProductOrderService`. A product delivers values
//! for a list of fields, and those are always stored encrypted. Of a product in stock an order keeps
//! one unit while it waits for its payment. What cannot be handed over at once waits for an
//! administrator.

use crate::models::{Order, OrderExtra, Product, ProductDelivery, ProductItem, User};
use crate::services::{
    commerce::{self, NewOrder, OrderOptions},
    exchange,
    protocols::val_to_bool,
    telegram,
};
use laravel::{
    crypt, db,
    model::{create, update},
    time::Timestamp,
};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, HashMap, HashSet};

/// How a product is delivered: a unit of the stock, the same content for everybody, or by hand.
pub const STOCK: &str = "stock";
pub const UNLIMITED: &str = "unlimited";
pub const MANUAL: &str = "manual";

// The states of a unit, as PHP Irboard numbers them.
const AVAILABLE: i32 = 0;
const RESERVED: i32 = 1;
const SOLD: i32 = 2;
const WITHDRAWN: i32 = 3;

// The states of a delivery.
pub const WAITING: i32 = 0;
const DELIVERED: i32 = 1;

/// The most units taken in at once.
const MOST_UNITS: usize = 2000;

fn refuse(why: &'static str) -> laravel::Error {
    laravel::abort_with(422, why)
}

fn no_product() -> laravel::Error {
    laravel::abort_with(404, "محصول یافت نشد")
}

// ── Fields and what is in them ─────────────────────────────────────────────

/// One thing a product delivers, such as a user name or a code.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Field {
    pub key: String,
    pub label: String,
    /// Which the app knows how to show.
    #[serde(rename = "type")]
    pub kind: String,
    /// Shown only when the buyer asks for it.
    pub secret: bool,
}

const KINDS: [&str; 5] = ["text", "secret", "date", "link", "note"];

/// A single value as text, the way PHP turns one into it.
fn as_text(value: &Value) -> String {
    match value {
        Value::String(text) => text.trim().to_owned(),
        Value::Number(number) => number.to_string(),
        Value::Bool(true) => "1".into(),
        _ => String::new(),
    }
}

fn first_chars(text: &str, most: usize) -> String {
    text.chars().take(most).collect()
}

/// JSON, or JSON in a text.
fn unpacked(value: &Value) -> Value {
    match value {
        Value::String(text) => serde_json::from_str(text).unwrap_or_default(),
        value => value.clone(),
    }
}

/// An administrator's list of fields, put in order: a key is a short word, a field without a label
/// is left out, and of two with the same key the first counts.
pub fn fields(raw: &Value) -> Vec<Field> {
    let raw = unpacked(raw);
    let listed: Vec<&Value> = match &raw {
        Value::Array(listed) => listed.iter().collect(),
        Value::Object(listed) => listed.values().collect(),
        _ => Vec::new(),
    };
    let mut fields: Vec<Field> = Vec::new();
    let mut seen = HashSet::new();
    for field in listed.into_iter().filter(|field| field.is_object()) {
        let label = as_text(&field["label"]);
        let mut key: String = as_text(&field["key"])
            .bytes()
            .map(|byte| match byte.to_ascii_lowercase() {
                byte @ (b'a'..=b'z' | b'0'..=b'9') => char::from(byte),
                _ => '_',
            })
            .collect();
        if key.is_empty() {
            key = format!("f{}", fields.len() + 1);
        }
        if label.is_empty() || !seen.insert(key.clone()) {
            continue;
        }
        let kind = as_text(&field["type"]);
        let kind = if KINDS.contains(&kind.as_str()) {
            kind
        } else {
            "text".into()
        };
        fields.push(Field {
            key: first_chars(&key, 32),
            label: first_chars(&label, 64),
            secret: kind == "secret" || val_to_bool(&field["secret"]).unwrap_or(false),
            kind,
        });
        if fields.len() == 20 {
            break;
        }
    }
    fields
}

fn fields_of(product: &Product) -> Vec<Field> {
    fields(&Value::String(product.fields_json.clone()))
}

/// Of `data` only what belongs to a field and is not empty.
fn cleaned(fields: &[Field], data: &Value) -> Map<String, Value> {
    let data = unpacked(data);
    fields
        .iter()
        .filter_map(|field| {
            let value = as_text(data.get(&field.key)?);
            (!value.is_empty()).then(|| (field.key.clone(), json!(first_chars(&value, 2000))))
        })
        .collect()
}

pub fn seal(data: Map<String, Value>) -> laravel::Result<String> {
    crypt::encrypt_string(&Value::Object(data).to_string()).map_err(|_| laravel::abort(500))
}

/// What is in an encrypted value; empty when it cannot be read.
pub fn open(sealed: Option<&str>) -> Map<String, Value> {
    sealed
        .filter(|sealed| !sealed.is_empty())
        .and_then(|sealed| crypt::decrypt_string(sealed).ok())
        .and_then(|plain| serde_json::from_str(&plain).ok())
        .unwrap_or_default()
}

/// Units typed or pasted by an administrator: one on each line, its values in the order of the
/// fields with `|` or a tab between them, or a JSON object by the fields' keys. Also answers which
/// lines had nothing in them.
fn units(fields: &[Field], text: &str) -> (Vec<Map<String, Value>>, Vec<usize>) {
    let mut units = Vec::new();
    let mut rejected = Vec::new();
    let text = text.replace("\r\n", "\n");
    for (at, line) in text.split(['\r', '\n']).enumerate() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let unit = if line.starts_with('{') {
            cleaned(fields, &json!(line))
        } else {
            let mut values: Vec<&str> = line.split(['\t', '|']).collect();
            let rest;
            // More values than fields: the rest belongs to the last one, a note with a `|` in it.
            // Nothing but separators is no value.
            if values.len() > fields.len() && !fields.is_empty() {
                let of_last = values.split_off(fields.len() - 1);
                rest = if of_last.iter().all(|value| value.trim().is_empty()) {
                    String::new()
                } else {
                    of_last.join("|")
                };
                values.push(&rest);
            }
            let by_key: Map<String, Value> = fields
                .iter()
                .zip(values)
                .map(|(field, value)| (field.key.clone(), json!(value)))
                .collect();
            cleaned(fields, &Value::Object(by_key))
        };
        if unit.is_empty() {
            rejected.push(at + 1);
        } else {
            units.push(unit);
        }
    }
    (units, rejected)
}

// ── The store ──────────────────────────────────────────────────────────────

/// How many units of each product are in each state.
async fn stock() -> laravel::Result<HashMap<(u64, i32), i64>> {
    let counted: Vec<(u64, i32, i64)> =
        db::query!("SELECT product_id, status, count(*) FROM product_items GROUP BY product_id, status")
            .select_as()
            .await?;
    Ok(counted
        .into_iter()
        .map(|(product, status, units)| ((product, status), units))
        .collect())
}

fn not_empty(text: &str) -> Option<&str> {
    Some(text).filter(|text| !text.is_empty())
}

/// What is on sale, as the store shows it: nothing of what a unit holds, and how many there are only
/// when they are nearly gone.
pub async fn on_sale() -> laravel::Result<Vec<Value>> {
    let stock = stock().await?;
    let products = Product::query()
        .filter(Product::show.eq(true))
        .order_by(Product::sort.asc())
        .order_by(Product::id.asc())
        .get()
        .await?;
    Ok(products
        .iter()
        .map(|product| {
            let left =
                (product.delivery_mode == STOCK).then(|| stock.get(&(product.id, AVAILABLE)).copied().unwrap_or(0));
            let fields: Vec<Value> = fields_of(product)
                .into_iter()
                .map(|field| json!({ "key": field.key, "label": field.label, "type": field.kind }))
                .collect();
            json!({
                "id": product.id,
                "name": product.name,
                "category": not_empty(&product.category),
                "description": not_empty(&product.description),
                "image": product.icon,
                "price": product.price,
                "delivery": product.delivery_mode,
                "fields": fields,
                "in_stock": left != Some(0),
                "remaining": left.filter(|left| *left <= i64::from(product.low_stock.max(1))),
            })
        })
        .collect())
}

/// Place an order for one unit of a product. The unit is kept for the customer until the order is
/// paid or cancelled.
pub async fn order(user_id: u64, product_id: u64, options: OrderOptions<'_>) -> laravel::Result<(Order, OrderExtra)> {
    // The rate may have to be fetched: not while the database is locked.
    let exchange_rate = exchange::current().await?;
    Box::pin(db::transaction(async |_| {
        let product = Product::find(product_id)
            .await?
            .filter(|product| product.show)
            .ok_or_else(|| laravel::abort_with(404, "این محصول در دسترس نیست"))?;
        if product.price < 0 {
            return Err(refuse("قیمت این محصول معتبر نیست"));
        }
        commerce::refuse_second_order(user_id).await?;
        if let Some(limit) = product.per_user_limit {
            let bought = OrderExtra::query()
                .join("orders", Order::id.eq(OrderExtra::order_id))
                .filter(Order::user_id.eq(user_id) & OrderExtra::product_id.eq(Some(product.id as i64)))
                .filter(Order::status.is_in(["pending", "processing", "paid", "completed"]))
                .count()
                .await?;
            if bought as i64 >= limit {
                return Err(refuse("به سقف خرید این محصول رسیده‌اید"));
            }
        }
        let unit = match product.delivery_mode.as_str() {
            STOCK => Some(
                free_unit(product.id)
                    .await?
                    .ok_or_else(|| refuse("موجودی این محصول تمام شده است"))?,
            ),
            _ => None,
        };
        let snapshot = json!({
            "name": product.name,
            "category": not_empty(&product.category),
            "price": product.price,
            "delivery": product.delivery_mode,
            "image": product.icon,
        });
        let (order, extra) = commerce::place(NewOrder {
            user_id,
            plan_id: commerce::ensure_system_zero_plan().await?.id,
            name: &product.name,
            period: "product",
            order_type: 10,
            due: product.price,
            product: Some((product.id, snapshot.to_string())),
            exchange_rate,
            source: options.source,
            use_wallet: options.use_wallet,
            ..NewOrder::default()
        })
        .await?;
        if let Some(mut unit) = unit {
            update!(unit {
                status: RESERVED,
                order_id: Some(order.id as i64),
                reserved_at: Some(laravel::now().timestamp().as_second()),
            })
            .await?;
        }
        Ok((order, extra))
    }))
    .await
}

async fn free_unit(product_id: u64) -> laravel::Result<Option<ProductItem>> {
    ProductItem::query()
        .filter(ProductItem::product_id.eq(product_id) & ProductItem::status.eq(AVAILABLE))
        .order_by(ProductItem::id.asc())
        .first()
        .await
}

/// A cancelled order gives back the unit it kept.
pub(super) async fn release(order_id: u64) -> laravel::Result<()> {
    update!(
        ProductItem::query()
            .filter(ProductItem::order_id.eq(Some(order_id as i64)) & ProductItem::status.eq(RESERVED)) {
            status: AVAILABLE,
            order_id: None::<i64>,
            reserved_at: None::<i64>,
        }
    )
    .await?;
    Ok(())
}

/// What was sold, as it was then. Orders of earlier versions name the delivery differently.
pub fn sold(extra: &OrderExtra, name: &str) -> Value {
    let sold: Value = extra
        .product_snapshot
        .as_deref()
        .and_then(|raw| serde_json::from_str(raw).ok())
        .unwrap_or_default();
    json!({
        "id": extra.product_id,
        "name": sold["name"].as_str().unwrap_or(name),
        "category": sold["category"],
        "image": sold["image"],
        "delivery": sold["delivery"].as_str().or(sold["delivery_mode"].as_str()),
    })
}

/// Hand over what was paid for, once. What cannot be delivered now waits for an administrator.
pub(super) async fn fulfil(order: &Order, extra: &OrderExtra, now: i64) -> laravel::Result<()> {
    let delivered = ProductDelivery::query()
        .filter(ProductDelivery::order_id.eq(order.id as i64))
        .exists()
        .await?;
    if delivered {
        return Ok(());
    }
    let product_id = extra.product_id.unwrap_or(0) as u64;
    let product = Product::find(product_id).await?;
    // The way it was sold: an administrator may have changed the product since.
    let sold_as = sold(extra, &order.name)["delivery"]
        .as_str()
        .map(ToOwned::to_owned)
        .or_else(|| product.as_ref().map(|product| product.delivery_mode.clone()))
        .unwrap_or_default();
    // The unit this order has kept is the customer's in any case. After a late payment of a
    // cancelled order it is any that is still there.
    let mut unit = ProductItem::query()
        .filter(ProductItem::order_id.eq(Some(order.id as i64)) & ProductItem::status.eq(RESERVED))
        .first()
        .await?;
    if unit.is_none() && sold_as == STOCK {
        unit = free_unit(product_id).await?;
    }
    let (item_id, sealed_data) = if let Some(mut unit) = unit {
        update!(unit {
            status: SOLD,
            order_id: Some(order.id as i64),
            sold_at: Some(now),
        })
        .await?;
        (Some(unit.id as i64), Some(unit.sealed_data))
    } else if sold_as == UNLIMITED {
        (None, product.and_then(|product| product.unlimited_sealed))
    } else {
        (None, None)
    };
    let done = sealed_data.is_some();
    create!(ProductDelivery {
        order_id: order.id as i64,
        user_id: order.user_id,
        product_id,
        item_id,
        sealed_data,
        status: if done { DELIVERED } else { WAITING },
        delivered_at: done.then_some(now),
    })
    .await?;
    if !done {
        let text = format!(
            "🛍 سفارش محصول منتظر تحویل\nمحصول: {}\nسفارش: {}",
            order.name, extra.trade_no
        );
        db::after_commit(move || async move {
            if let Err(error) = telegram::tell_admins(&text).await {
                tracing::warn!(%error, "The admins were not told about a waiting product order");
            }
            Ok(())
        })
        .await?;
    }
    Ok(())
}

/// What the buyer of an order has received, or that it is still being prepared. Nothing when the
/// order has not been paid.
pub async fn delivery(order_id: u64) -> laravel::Result<Option<Value>> {
    let Some(delivery) = ProductDelivery::first_where(ProductDelivery::order_id.eq(order_id as i64)).await? else {
        return Ok(None);
    };
    let fields = Product::find(delivery.product_id)
        .await?
        .map(|product| fields_of(&product))
        .unwrap_or_default();
    let delivered = delivery.status == DELIVERED;
    let mut values = if delivered {
        open(delivery.sealed_data.as_deref())
    } else {
        Map::new()
    };
    let mut shown: Vec<Value> = fields
        .iter()
        .filter_map(|field| {
            let value = values.shift_remove(&field.key)?;
            Some(json!({
                "key": field.key,
                "label": field.label,
                "type": field.kind,
                "secret": field.secret,
                "value": value,
            }))
        })
        .collect();
    // The values of fields that were removed later are still the buyer's.
    shown.extend(
        values
            .into_iter()
            .map(|(key, value)| json!({ "key": key, "label": key, "type": "text", "secret": false, "value": value })),
    );
    Ok(Some(json!({
        "status": if delivered { "delivered" } else { "waiting" },
        "fields": shown,
        "note": delivery.note,
        "delivered_at": delivery.delivered_at,
    })))
}

#[derive(db::FromRow)]
struct Bought {
    order_id: u64,
    name: String,
    delivery_status: Option<i32>,
}

/// What an account has bought, newest first, without what it holds.
pub async fn purchases(user_id: u64) -> laravel::Result<Vec<Value>> {
    let bought: Vec<Bought> = db::query!(
        "SELECT orders.id AS order_id, orders.name, product_deliveries.status AS delivery_status \
         FROM orders JOIN order_extras ON order_extras.order_id = orders.id \
         LEFT JOIN product_deliveries ON product_deliveries.order_id = orders.id \
         WHERE orders.user_id = {user_id} AND order_extras.product_id IS NOT NULL \
             AND orders.status IN ('paid', 'completed') \
         ORDER BY order_extras.paid_at DESC, orders.id DESC LIMIT 200"
    )
    .select_as()
    .await?;
    let mut extras: HashMap<u64, OrderExtra> = OrderExtra::query()
        .filter(OrderExtra::order_id.is_in(bought.iter().map(|bought| bought.order_id)))
        .get()
        .await?
        .into_iter()
        .map(|extra| (extra.order_id, extra))
        .collect();
    Ok(bought
        .into_iter()
        .filter_map(|bought| {
            let extra = extras.remove(&bought.order_id)?;
            let sold = sold(&extra, &bought.name);
            Some(json!({
                "trade_no": extra.trade_no,
                "product_id": extra.product_id,
                "name": sold["name"],
                "category": sold["category"],
                "image": sold["image"],
                "paid_at": extra.paid_at,
                "status": if bought.delivery_status == Some(DELIVERED) { "delivered" } else { "waiting" },
            }))
        })
        .collect())
}

// ── For administrators ─────────────────────────────────────────────────────

/// All products with their stock and how many buyers are waiting.
pub async fn all() -> laravel::Result<Vec<Value>> {
    let stock = stock().await?;
    let waiting: BTreeMap<u64, i64> =
        db::query!("SELECT product_id, count(*) FROM product_deliveries WHERE status = {WAITING} GROUP BY product_id")
            .select_as::<(u64, i64)>()
            .await?
            .into_iter()
            .collect();
    let products = Product::query()
        .order_by(Product::sort.asc())
        .order_by(Product::id.asc())
        .get()
        .await?;
    Ok(products
        .iter()
        .map(|product| {
            let units = |status| stock.get(&(product.id, status)).copied().unwrap_or(0);
            let unlimited = product.delivery_mode == UNLIMITED;
            json!({
                "id": product.id,
                "name": product.name,
                "category": not_empty(&product.category),
                "description": not_empty(&product.description),
                "image": product.icon,
                "price": product.price,
                "delivery": product.delivery_mode,
                "fields": fields_of(product),
                "content": unlimited.then(|| open(product.unlimited_sealed.as_deref())),
                "per_user_limit": product.per_user_limit,
                "low_stock": product.low_stock,
                "show": product.show,
                "sort": product.sort,
                "created_at": product.created_at.as_second(),
                "updated_at": product.updated_at.as_second(),
                "stock": {
                    "available": units(AVAILABLE),
                    "reserved": units(RESERVED),
                    "sold": units(SOLD),
                    "withdrawn": units(WITHDRAWN),
                },
                "waiting": waiting.get(&product.id).copied().unwrap_or(0),
                "low": product.delivery_mode == STOCK && units(AVAILABLE) <= i64::from(product.low_stock),
            })
        })
        .collect())
}

/// A product as an administrator filled it in.
pub struct Draft<'a> {
    pub name: &'a str,
    pub category: &'a str,
    pub description: &'a str,
    pub image: &'a str,
    pub price: Option<i64>,
    pub delivery: &'a str,
    pub fields: &'a Value,
    /// What everybody gets of a product without a stock.
    pub content: &'a Value,
    pub per_user_limit: Option<i64>,
    pub low_stock: i64,
    pub show: bool,
    pub sort: i64,
}

/// Write a product down, a new one without an `id`. Answers its number.
pub async fn save(id: Option<u64>, draft: Draft<'_>) -> laravel::Result<u64> {
    let name = first_chars(draft.name.trim(), 255);
    if name.is_empty() {
        return Err(refuse("نام محصول را وارد کنید"));
    }
    let price = draft
        .price
        .filter(|price| *price >= 0)
        .ok_or_else(|| refuse("قیمت معتبر نیست"))?;
    let delivery_mode = draft.delivery;
    if ![STOCK, MANUAL, UNLIMITED].contains(&delivery_mode) {
        return Err(refuse("نوع تحویل معتبر نیست"));
    }
    let fields = fields(draft.fields);
    if fields.is_empty() {
        return Err(refuse("حداقل یک فیلد تعریف کنید"));
    }
    let image = draft.image.trim();
    let is_address = image
        .get(..8)
        .is_some_and(|scheme| scheme.eq_ignore_ascii_case("https://"))
        && image.len() > 8
        && !image.contains(char::is_whitespace);
    if !image.is_empty() && !is_address {
        return Err(refuse("نشانی تصویر باید با https شروع شود"));
    }
    let unlimited_sealed = if delivery_mode == UNLIMITED {
        let content = cleaned(&fields, draft.content);
        if content.is_empty() {
            return Err(refuse("محتوای تحویل را پر کنید"));
        }
        Some(seal(content)?)
    } else {
        None
    };
    let (category, description) = (draft.category.trim(), draft.description.trim());
    let icon = not_empty(image).map(ToOwned::to_owned);
    let fields_json = json!(fields).to_string();
    let per_user_limit = draft.per_user_limit.filter(|limit| *limit > 0);
    let low_stock = draft.low_stock.clamp(0, i64::from(i32::MAX)) as i32;
    let (show, sort) = (draft.show, draft.sort as i32);
    let Some(id) = id else {
        let product = create!(Product {
            name,
            category,
            description,
            icon,
            price,
            delivery_mode,
            fields_json,
            unlimited_sealed,
            per_user_limit,
            low_stock,
            show,
            sort,
        })
        .await?;
        return Ok(product.id);
    };
    let mut product = Product::find(id).await?.ok_or_else(no_product)?;
    update!(product {
        name,
        category,
        description,
        icon,
        price,
        delivery_mode,
        fields_json,
        unlimited_sealed,
        per_user_limit,
        low_stock,
        show,
        sort,
    })
    .await?;
    Ok(id)
}

/// Delete a product. One that has been sold is hidden instead, so that what its buyers have stays
/// readable; answers whether it is really gone.
pub async fn remove(id: u64) -> laravel::Result<bool> {
    db::transaction(async |_| {
        let mut product = Product::find(id).await?.ok_or_else(no_product)?;
        let sold = OrderExtra::query()
            .filter(OrderExtra::product_id.eq(Some(id as i64)))
            .exists()
            .await?
            || ProductDelivery::query()
                .filter(ProductDelivery::product_id.eq(id))
                .exists()
                .await?;
        if sold {
            update!(product { show: false }).await?;
            return Ok(false);
        }
        ProductItem::query()
            .filter(ProductItem::product_id.eq(id))
            .delete()
            .await?;
        Product::query().filter(Product::id.eq(id)).delete().await?;
        Ok(true)
    })
    .await
}

/// A unit on its way into the stock.
struct Unit {
    product: u64,
    sealed: String,
    status: i32,
    at: Timestamp,
}

/// Put units into the stock; see `units` for how they are written. Answers how many, and which lines
/// had nothing in them.
pub async fn stock_up(product_id: u64, text: &str) -> laravel::Result<(usize, Vec<usize>)> {
    let product = Product::find(product_id).await?.ok_or_else(no_product)?;
    let (units, rejected) = units(&fields_of(&product), text);
    if units.is_empty() {
        return Err(refuse("هیچ واحد معتبری پیدا نشد"));
    }
    if units.len() > MOST_UNITS {
        return Err(refuse("در هر بار حداکثر ۲۰۰۰ واحد"));
    }
    let at = laravel::now().timestamp();
    let sealed = units
        .into_iter()
        .map(|unit| {
            Ok(Unit {
                product: product_id,
                sealed: seal(unit)?,
                status: AVAILABLE,
                at,
            })
        })
        .collect::<laravel::Result<Vec<_>>>()?;
    let added = sealed.len();
    db::transaction(async |_| {
        for some in sealed.chunks(200) {
            db::query!(
                "INSERT INTO product_items (product_id, sealed_data, status, created_at, updated_at) \
                 VALUES {...some(product, sealed, status, at, at)}"
            )
            .insert()
            .await?;
        }
        Ok(())
    })
    .await?;
    Ok((added, rejected))
}

/// One page of a product's units with what is in them, newest first, and how many there are.
pub async fn stocked(product_id: u64, status: Option<i32>, page: u64, size: u64) -> laravel::Result<(Vec<Value>, u64)> {
    Product::find(product_id).await?.ok_or_else(no_product)?;
    let mut units = ProductItem::query().filter(ProductItem::product_id.eq(product_id));
    if let Some(status) = status {
        units = units.filter(ProductItem::status.eq(status));
    }
    let units = units.order_by(ProductItem::id.desc()).paginate(size).page(page).await?;
    let buyers = Buyers::of(units.items().iter().filter_map(|unit| unit.order_id)).await?;
    let shown = units
        .items()
        .iter()
        .map(|unit| {
            let order = unit.order_id.and_then(|order| buyers.orders.get(&(order as u64)));
            json!({
                "id": unit.id,
                "status": unit.status,
                "data": open(Some(&unit.sealed_data)),
                "trade_no": order.map(|order| &order.trade_no),
                "email": order.and_then(|order| order.email.as_deref()),
                "created_at": unit.created_at.as_second(),
                "sold_at": unit.sold_at,
            })
        })
        .collect();
    Ok((shown, units.total()))
}

/// The orders behind units and deliveries.
struct Buyers {
    orders: HashMap<u64, Buyer>,
}

#[derive(db::FromRow)]
struct Buyer {
    order_id: u64,
    trade_no: String,
    email: Option<String>,
    name: String,
    /// What was paid, from the wallet and from outside.
    amount: i64,
    paid_at: Option<i64>,
}

impl Buyers {
    async fn of(orders: impl Iterator<Item = i64>) -> laravel::Result<Self> {
        let orders: Vec<i64> = orders.collect();
        if orders.is_empty() {
            return Ok(Self { orders: HashMap::new() });
        }
        let found: Vec<Buyer> = db::query!(
            "SELECT orders.id AS order_id, order_extras.trade_no, users.email, orders.name, \
                 orders.amount + order_extras.balance_amount AS amount, order_extras.paid_at \
             FROM orders JOIN order_extras ON order_extras.order_id = orders.id \
             LEFT JOIN users ON users.id = orders.user_id WHERE orders.id IN ({...orders})"
        )
        .select_as()
        .await?;
        Ok(Self {
            orders: found.into_iter().map(|order| (order.order_id, order)).collect(),
        })
    }
}

/// Correct a unit that nobody has bought, or take it off the shelf and put it back.
pub async fn change_unit(id: u64, data: Option<&Value>, withdrawn: Option<bool>) -> laravel::Result<()> {
    db::transaction(async |_| {
        let mut unit = ProductItem::find(id)
            .await?
            .ok_or_else(|| laravel::abort_with(404, "واحد یافت نشد"))?;
        if matches!(unit.status, RESERVED | SOLD) {
            return Err(refuse("این واحد فروخته یا رزرو شده است و تغییر نمی‌کند"));
        }
        let sealed_data = match data {
            Some(data) => {
                let product = Product::find(unit.product_id).await?.ok_or_else(no_product)?;
                let data = cleaned(&fields_of(&product), data);
                if data.is_empty() {
                    return Err(refuse("حداقل یکی از فیلدها را پر کنید"));
                }
                seal(data)?
            }
            None => unit.sealed_data.clone(),
        };
        let status = match withdrawn {
            Some(true) => WITHDRAWN,
            Some(false) => AVAILABLE,
            None => unit.status,
        };
        update!(unit { sealed_data, status }).await?;
        Ok(())
    })
    .await
}

/// Delete a unit that nobody has bought.
pub async fn remove_unit(id: u64) -> laravel::Result<()> {
    // One statement looks and deletes: a unit that an order takes meanwhile stays.
    let gone = ProductItem::query()
        .filter(ProductItem::id.eq(id) & ProductItem::status.is_in([AVAILABLE, WITHDRAWN]))
        .delete()
        .await?;
    if gone > 0 {
        return Ok(());
    }
    Err(if ProductItem::find(id).await?.is_some() {
        refuse("واحد فروخته یا رزروشده حذف نمی‌شود")
    } else {
        laravel::abort_with(404, "واحد یافت نشد")
    })
}

/// One page of what paid orders have received or wait for, newest first, and how many there are.
pub async fn deliveries(
    status: Option<i32>,
    product_id: Option<u64>,
    page: u64,
    size: u64,
) -> laravel::Result<(Vec<Value>, u64)> {
    let mut deliveries = ProductDelivery::query();
    if let Some(status) = status {
        deliveries = deliveries.filter(ProductDelivery::status.eq(status));
    }
    if let Some(product_id) = product_id {
        deliveries = deliveries.filter(ProductDelivery::product_id.eq(product_id));
    }
    let deliveries = deliveries
        .order_by(ProductDelivery::id.desc())
        .paginate(size)
        .page(page)
        .await?;
    let rows = deliveries.items();
    let buyers = Buyers::of(rows.iter().map(|delivery| delivery.order_id)).await?;
    let products: HashMap<u64, Product> = Product::query()
        .filter(Product::id.is_in(rows.iter().map(|delivery| delivery.product_id)))
        .get()
        .await?
        .into_iter()
        .map(|product| (product.id, product))
        .collect();
    let mut shown = Vec::new();
    for delivery in rows {
        let order = buyers.orders.get(&(delivery.order_id as u64));
        let product = products.get(&delivery.product_id);
        let email = match order {
            Some(order) => order.email.clone(),
            None => User::find(delivery.user_id).await?.map(|user| user.email),
        };
        shown.push(json!({
            "id": delivery.id,
            "order_id": delivery.order_id,
            "trade_no": order.map(|order| &order.trade_no),
            "email": email,
            "user_id": delivery.user_id,
            "product_id": delivery.product_id,
            "product": product.map(|product| &product.name).or(order.map(|order| &order.name)),
            "fields": product.map(fields_of).unwrap_or_default(),
            "status": delivery.status,
            "data": open(delivery.sealed_data.as_deref()),
            "note": delivery.note,
            "amount": order.map(|order| order.amount),
            "paid_at": order.and_then(|order| order.paid_at),
            "delivered_at": delivery.delivered_at,
        }));
    }
    Ok((shown, deliveries.total()))
}

/// An administrator fills in a waiting order, or corrects what was delivered.
pub async fn deliver(id: u64, data: &Value, note: &str) -> laravel::Result<()> {
    let mut delivery = ProductDelivery::find(id)
        .await?
        .ok_or_else(|| laravel::abort_with(404, "سفارش یافت نشد"))?;
    let fields = Product::find(delivery.product_id)
        .await?
        .map(|product| fields_of(&product))
        .unwrap_or_default();
    let data = cleaned(&fields, data);
    if data.is_empty() {
        return Err(refuse("حداقل یکی از فیلدها را پر کنید"));
    }
    let sealed = seal(data)?;
    update!(delivery {
        sealed_data: Some(sealed),
        note: not_empty(note.trim()).map(|note| first_chars(note, 2000)),
        status: DELIVERED,
        delivered_at: Some(laravel::now().timestamp().as_second()),
    })
    .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fields_are_put_in_order_as_in_php() {
        let raw = json!([
            { "key": "User Name", "label": " نام کاربری " },
            { "key": "user_name", "label": "دوباره" },
            { "label": "رمز", "type": "secret" },
            { "key": "x" },
            { "key": "pin", "label": "پین", "type": "number", "secret": 1 },
            "no field",
        ]);
        let fields = fields(&raw);
        let shown: Vec<_> = fields
            .iter()
            .map(|field| {
                (
                    field.key.as_str(),
                    field.label.as_str(),
                    field.kind.as_str(),
                    field.secret,
                )
            })
            .collect();
        assert_eq!(
            shown,
            [
                ("user_name", "نام کاربری", "text", false),
                ("f2", "رمز", "secret", true),
                ("pin", "پین", "text", true),
            ]
        );
        // A list may arrive as text, from a form.
        assert_eq!(super::fields(&json!(raw.to_string())), fields);
        assert_eq!(super::fields(&json!("nonsense")), []);
    }

    #[test]
    fn units_are_read_line_by_line() {
        let fields = fields(&json!([
            { "key": "user", "label": "نام" },
            { "key": "pass", "label": "رمز" },
            { "key": "note", "label": "یادداشت" },
        ]));
        let text = "a|b\r\n\r\n|||\n c\td\te|f \n{\"user\": 7, \"other\": \"x\"}\r{\"other\": 1}\n{broken\n\tx";
        let (units, rejected) = units(&fields, text);
        assert_eq!(
            json!(units),
            json!([
                { "user": "a", "pass": "b" },
                { "user": "c", "pass": "d", "note": "e|f" },
                { "user": "7" },
                { "user": "x" },
            ])
        );
        assert_eq!(rejected, [3, 6, 7]);
    }
}
