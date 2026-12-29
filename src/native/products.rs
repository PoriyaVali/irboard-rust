use super::*;
use aws_lc_rs::aead::{AES_256_GCM, Aad, Nonce, RandomizedNonceKey};

const NO_KEY: Error = Error(503, "کلید انبار تنظیم نشده یا معتبر نیست");
fn key() -> Result<RandomizedNonceKey> {
    let file = env::var_os("IRBOARD_INVENTORY_KEY").ok_or(NO_KEY)?;
    let bytes = std::fs::read(file).map_err(|_| NO_KEY)?;
    RandomizedNonceKey::new(&AES_256_GCM, &bytes).map_err(|_| NO_KEY)
}
fn seal(product: i64, item: &str) -> Result<Vec<u8>> {
    let mut bytes = item.as_bytes().to_vec();
    let nonce = key()?
        .seal_in_place_append_tag(Aad::from(product.to_be_bytes()), &mut bytes)
        .map_err(|_| INTERNAL)?;
    let mut record = nonce.as_ref().to_vec();
    record.extend(bytes);
    Ok(record)
}
fn read(db: &Db, trade: &str) -> Result<String> {
    let (pid, mut record): (i64, Vec<u8>) = db.query_row(
        "SELECT product_id,payload FROM inventory WHERE trade_no=?",
        [trade],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    let (nonce, data) = record.split_at_mut_checked(12).ok_or(INTERNAL)?;
    let nonce = Nonce::try_assume_unique_for_key(nonce).map_err(|_| INTERNAL)?;
    let bytes = key()?
        .open_in_place(nonce, Aad::from(pid.to_be_bytes()), data)
        .map_err(|_| NO_KEY)?;
    String::from_utf8(bytes.to_vec()).map_err(|_| INTERNAL)
}
const CATALOG: &str = "SELECT p.*, (SELECT count(*) FROM inventory i WHERE i.product_id=p.id AND i.trade_no IS NULL) AS stock FROM products p WHERE enabled=1 OR ? ORDER BY id DESC";
fn list(db: &Db, admin: bool) -> Result<V> {
    let mut items = rows(db, CATALOG, [admin])?;
    for item in items.as_array_mut().unwrap() {
        let available = item["delivery"] == "manual" || item["stock"] != 0;
        item["in_stock"] = json!(available);
        item["fields"] = json!([{"key":"value","type":"text","label":"محتوای خرید"}]);
        if !admin {
            item.as_object_mut().unwrap().remove("stock");
        }
    }
    Ok(data(items))
}
pub(super) fn admin(db: &Db, route: &str, p: &V) -> Result<V> {
    let id = || number(p, "id");
    let v = match route {
        "product/fetch" => return list(db, true),
        "product/save" => {
            key()?;
            db.execute(
                "INSERT INTO products(name,category,price,delivery,description) VALUES(?,?,?,?,?)",
                params![
                    field(p, "name")?,
                    field(p, "category")?,
                    number(p, "price")?,
                    field(p, "delivery")?,
                    p["description"].as_str()
                ],
            )?;
            json!({"id":db.last_insert_rowid()})
        }
        "product/drop" => {
            json!(db.execute("UPDATE products SET enabled=0 WHERE id=?", [id()?])? == 1)
        }
        "product/items" => rows(
            db,
            "SELECT id,product_id,trade_no IS NOT NULL AS reserved FROM inventory WHERE product_id=? ORDER BY id",
            [number(p, "product_id")?],
        )?,
        "product/import" => {
            let pid = number(p, "product_id")?;
            let valid:bool=db.query_row("SELECT EXISTS(SELECT 1 FROM products WHERE id=? AND delivery='auto' AND enabled=1)",[pid],|r|r.get(0))?;
            if !valid {
                return Err(MISSING);
            }
            let mut total = 0;
            for item in field(p, "text")?.lines().filter(|x| !x.trim().is_empty()) {
                db.execute(
                    "INSERT INTO inventory(product_id,payload) VALUES(?,?)",
                    params![pid, seal(pid, item)?],
                )?;
                total += 1;
            }
            json!({"count":total})
        }
        "product/item/drop" => json!(
            db.execute(
                "DELETE FROM inventory WHERE id=? AND trade_no IS NULL",
                [id()?]
            )? == 1
        ),
        "product/item/update" => {
            let pid = db.query_row(
                "SELECT product_id FROM inventory WHERE id=? AND trade_no IS NULL",
                [id()?],
                |r| r.get(0),
            )?;
            db.execute(
                "UPDATE inventory SET payload=? WHERE id=?",
                params![seal(pid, field(p, "value")?)?, id()?],
            )?;
            json!(true)
        }
        "product/deliveries" => rows(
            db,
            "SELECT o.id,o.trade_no,o.user_id,p.name,x.delivered_at FROM purchases x JOIN products p ON x.product_id=p.id JOIN orders o USING(trade_no) WHERE o.status=3 ORDER BY o.id DESC",
            [],
        )?,
        "product/deliver" => {
            let trade = field(p, "trade_no")?;
            let pid=db.query_row("SELECT p.id FROM purchases x JOIN products p ON x.product_id=p.id JOIN orders o USING(trade_no)
 WHERE x.trade_no=? AND o.status=3 AND x.delivered_at IS NULL AND p.delivery='manual'",[trade],|r|r.get(0))?;
            db.execute(
                "INSERT INTO inventory(product_id,payload,trade_no) VALUES(?,?,?)",
                params![pid, seal(pid, field(p, "value")?)?, trade],
            )?;
            db.execute(
                "UPDATE purchases SET delivered_at=unixepoch() WHERE trade_no=?",
                [trade],
            )?;
            json!(true)
        }
        _ => return Err(MISSING),
    };
    Ok(data(v))
}
pub(super) fn user(db: &Db, uid: i64, route: &str, p: &V) -> Result<V> {
    let v = match route {
        "product/fetch" => return list(db, false),
        "product/order" => {
            key()?;
            let pid = number(p, "product_id")?;
            let product = one(db, "SELECT * FROM products WHERE id=? AND enabled=1", [pid])?;
            let trade = token();
            // Older SQLite databases require a plan foreign key. ID zero is reserved
            // for non-subscription orders and is excluded from all plan operations.
            db.execute("INSERT OR IGNORE INTO plans(id,name,transfer_enable,month_price,enabled) VALUES(0,'__digital_goods__',1,0,0)",[])?;
            db.execute("INSERT INTO orders(user_id,trade_no,period,plan_id,total_amount) VALUES(?,?,'product',0,?)",params![uid,trade,number(&product,"price")?])?;
            db.execute(
                "INSERT INTO purchases(trade_no,product_id) VALUES(?,?)",
                params![trade, pid],
            )?;
            if product["delivery"]=="auto"&&db.execute("UPDATE inventory SET trade_no=? WHERE id=(SELECT id FROM inventory WHERE product_id=? AND trade_no IS NULL ORDER BY id LIMIT 1)",params![trade,pid])?!=1{return Err(Error(409,"موجودی تمام شده است"))}
            json!(trade)
        }
        "product/purchases" => rows(
            db,
            "SELECT x.trade_no,x.product_id,p.name,p.category,o.paid_at,CASE WHEN x.delivered_at IS NULL THEN 'waiting' ELSE 'delivered' END AS status FROM purchases x JOIN products p ON x.product_id=p.id JOIN orders o USING(trade_no) WHERE o.user_id=? AND o.status=3 ORDER BY o.id DESC",
            [uid],
        )?,
        "product/delivery" => {
            let trade = field(p, "trade_no")?;
            let mut order = one(
                db,
                "SELECT o.trade_no,o.status,o.paid_at FROM orders o JOIN purchases x USING(trade_no) WHERE o.user_id=? AND o.trade_no=? AND o.status=3",
                params![uid, trade],
            )?;
            present(db, &mut order)?;
            let done = order["delivery_status"] == "delivered";
            let fields = if done {
                json!([{"key":"value","type":"text","label":"محتوای خرید","secret":true,"value":read(db,trade)?}])
            } else {
                json!([])
            };
            order["delivery"] = json!({"status":order["delivery_status"],"fields":fields,"delivered_at":order["delivered_at"]});
            order
        }
        _ => return Err(MISSING),
    };
    Ok(data(v))
}
pub(super) fn present(db: &Db, order: &mut V) -> Result<()> {
    if order["period"] == "deposit" {
        let claims = rows(
            db,
            "SELECT CASE WHEN status='pending' AND expires_at<=unixepoch() THEN 'expired' ELSE status END AS status,reject_reason FROM card_claims WHERE trade_no=? ORDER BY id DESC LIMIT 1",
            [field(order, "trade_no")?],
        )?;
        order["card_payment"] = claims[0].clone();
        order["plan"] =
            json!({"id":0,"name":"شارژ کیف پول","transfer_enable":0,"is_wallet_recharge":true});
        return Ok(());
    }
    let mut product = one(
        db,
        "SELECT p.id,p.name,p.category,p.delivery,x.delivered_at FROM purchases x JOIN products p ON p.id=x.product_id WHERE trade_no=?",
        [field(order, "trade_no")?],
    )?;
    order["is_product"] = json!(true);
    order["plan"] = json!({"id":0,"name":product["name"],"is_product":true,"transfer_enable":0});
    order["delivery_status"] = json!(if product["delivered_at"].is_null() {
        "waiting"
    } else {
        "delivered"
    });
    order["delivered_at"] = product["delivered_at"].take();
    order["product"] = product;
    Ok(())
}
pub(super) fn pay(db: &Db, uid: i64, trade: &str, price: i64) -> Result<V> {
    let delivery:String=db.query_row("SELECT p.delivery FROM purchases x JOIN products p ON p.id=x.product_id WHERE x.trade_no=?",[trade],|r|r.get(0))?;
    if delivery == "auto" {
        read(db, trade)?;
        db.execute(
            "UPDATE purchases SET delivered_at=unixepoch() WHERE trade_no=?",
            [trade],
        )?;
    }
    if db.execute(
        "UPDATE users SET balance=balance-?1 WHERE id=?2 AND balance>=?1",
        [price, uid],
    )? != 1
    {
        return Err(Error(409, "اعتبار کافی نیست"));
    }
    db.execute(
        "UPDATE orders SET status=3,paid_at=unixepoch() WHERE trade_no=?",
        [trade],
    )?;
    db.execute(
        "INSERT INTO ledger(user_id,amount,reference) VALUES(?,?,?)",
        params![uid, -price, format!("order:{trade}")],
    )?;
    rewards::commission(db, uid, trade, price)?;
    Ok(json!({"type":-1,"data":true}))
}
