use super::*;
use axum::response::Html;

pub(super) fn router() -> Router<Store> {
    let mut r = Router::new()
        .route("/store",get(|| async {
            let policy="default-src 'self'; frame-ancestors 'none'; base-uri 'none'; form-action 'self'";
            ([(header::CONTENT_SECURITY_POLICY,policy),(header::CACHE_CONTROL,"no-store")],
             Html(include_str!("../../web/store.html")))
        }))
        .route("/store/app.js",get(|| async {
            ([(header::CONTENT_TYPE,"text/javascript; charset=utf-8")],include_str!("../../web/store.js"))
        }))
        .route("/admin",get(|| async {
            let policy="default-src 'self'; frame-ancestors 'none'; base-uri 'none'; form-action 'self'";
            ([(header::CONTENT_SECURITY_POLICY,policy),(header::CACHE_CONTROL,"no-store")],
             Html(include_str!("../../web/admin.html")))
        }))
        .route("/admin/app.js",get(|| async {
            ([(header::CONTENT_TYPE,"text/javascript; charset=utf-8")],
             include_str!("../../web/admin.js"))
        }))
        .route("/admin/app.css",get(|| async {
            ([(header::CONTENT_TYPE,"text/css; charset=utf-8")],
             include_str!("../../web/admin.css"))
        }));
    for name in [
        "server/v2node/plans",
        "server/v2node/fetch",
        "product/fetch",
        "product/items",
        "product/deliveries",
        "appstore/list",
        "invite/fetch",
        "giftcard/fetch",
        "stat/getStat",
        "user/fetch",
        "user/getUserInfoById",
        "plan/fetch",
        "order/fetch",
        "ledger/fetch",
        "ticket/fetch",
        "notice/fetch",
        "knowledge/fetch",
        "knowledge/getCategory",
        "coupon/fetch",
        "audit/fetch",
    ] {
        r = r.route(&format!("/api/v1/admin/{name}"), get(api));
    }
    for name in [
        "server/v2node/bind",
        "server/v2node/unbind",
        "server/v2node/update",
        "product/save",
        "product/drop",
        "product/import",
        "product/item/update",
        "product/item/drop",
        "product/deliver",
        "appstore/save-app",
        "appstore/save-banner",
        "appstore/delete-app",
        "appstore/delete-banner",
        "invite/rate",
        "giftcard/generate",
        "giftcard/drop",
        "user/generate",
        "user/feed",
        "user/ban",
        "user/credit",
        "user/resetSecret",
        "plan/save",
        "plan/update",
        "plan/drop",
        "order/cancel",
        "ticket/reply",
        "ticket/close",
        "notice/save",
        "notice/drop",
        "knowledge/save",
        "knowledge/show",
        "knowledge/drop",
        "coupon/generate",
        "coupon/show",
    ] {
        r = r.route(&format!("/api/v1/admin/{name}"), post(api));
    }
    r
}
fn changed(n: usize) -> Result<V> {
    if n == 1 {
        Ok(json!(true))
    } else {
        Err(MISSING)
    }
}
fn flag(p: &V, key: &str) -> Result<i64> {
    match number(p, key)? {
        v @ 0..=1 => Ok(v),
        _ => Err(INVALID),
    }
}
pub(super) fn knowledge(db: &Db, route: &str, p: &V, admin: bool) -> Result<V> {
    if route == "knowledge/getCategory" {
        let mut stmt = db.prepare(
            "SELECT DISTINCT category FROM knowledge WHERE visible=1 OR ? ORDER BY category",
        )?;
        let categories = stmt
            .query_map([admin], |r| r.get::<_, String>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        return Ok(data(json!(categories)));
    }
    if p.get("id").is_some() {
        return Ok(data(one(
            db,
            "SELECT * FROM knowledge WHERE id=? AND (visible=1 OR ?)",
            params![number(p, "id")?, admin],
        )?));
    }
    let keyword = p["keyword"].as_str().unwrap_or_default();
    let list = rows(
        db,
        "SELECT * FROM knowledge WHERE (visible=1 OR ?1) AND (instr(title,?2)>0 OR instr(body,?2)>0) ORDER BY id DESC",
        params![admin, keyword],
    )?;
    if admin {
        return Ok(data(list));
    }
    let mut groups = std::collections::BTreeMap::<String, Vec<V>>::new();
    for mut item in list.as_array().unwrap().iter().cloned() {
        item.as_object_mut().unwrap().remove("body");
        groups
            .entry(field(&item, "category")?.into())
            .or_default()
            .push(item);
    }
    Ok(data(json!(groups)))
}
const STATS:&str="SELECT
 (SELECT count(*) FROM users) users,
 (SELECT count(*) FROM users WHERE banned=0 AND expired_at>unixepoch() AND u+d<transfer_enable) active,
 (SELECT count(*) FROM tickets WHERE status=0) tickets,
 (SELECT coalesce(sum(total_amount),0) FROM orders WHERE status=3) sales";
const USERS: &str = "SELECT u.id,email,banned,balance,plan_id,p.name AS plan,expired_at,u.u+u.d AS used,u.transfer_enable FROM users u LEFT JOIN plans p ON p.id=u.plan_id WHERE (?1 IS NULL OR u.id=?1) ORDER BY u.id DESC";
pub(super) fn handle(db: &Db, route: &str, p: &V) -> Result<V> {
    if route.starts_with("product/") {
        return products::admin(db, route, p);
    }
    if route.starts_with("appstore/") {
        return catalog::handle(db, route, p);
    }
    if route.starts_with("invite/") || route.starts_with("giftcard/") {
        return rewards::admin(db, route, p);
    }
    let id = || number(p, "id");
    let v = match route {
        "server/v2node/bind" => subscriptions::bind(db, p)?,
        "server/v2node/unbind" => changed(db.execute(
            "DELETE FROM node_plans WHERE node_id=? AND plan_id=?",
            [id()?, number(p, "plan_id")?],
        )?)?,
        "server/v2node/plans" => rows(
            db,
            "SELECT m.node_id AS id,m.plan_id,m.host,p.name FROM node_plans m JOIN plans p ON m.plan_id=p.id WHERE node_id=?",
            [id()?],
        )?,
        "server/v2node/fetch" => rows(
            db,
            "SELECT n.id,n.name,n.enabled,n.last_seen,(SELECT count(*) FROM node_plans m WHERE m.node_id=n.id) AS plans, coalesce(t.u,0)+coalesce(t.d,0) AS traffic FROM nodes n LEFT JOIN node_usage t ON n.id=t.node_id AND t.record_at=unixepoch('now','start of day') ORDER BY n.id",
            [],
        )?,
        "server/v2node/update" => changed(db.execute(
            "UPDATE nodes SET enabled=? WHERE id=?",
            [flag(p, "enabled")?, id()?],
        )?)?,
        "user/generate" => return account::authenticate(db, "admin/user/generate", p, true),
        "user/feed" => changed(db.execute(
            "UPDATE users SET feed=? WHERE id=?",
            params![field(p, "feed")?, id()?],
        )?)?,
        "stat/getStat" => one(db, STATS, [])?,
        "audit/fetch" => rows(
            db,
            "SELECT * FROM admin_events ORDER BY id DESC LIMIT 500",
            [],
        )?,
        "user/fetch" => rows(db, USERS, [None::<i64>])?,
        "user/getUserInfoById" => one(db, USERS, [id()?])?,
        "user/ban" => {
            let uid = id()?;
            db.execute("DELETE FROM sessions WHERE user_id=?", [uid])?;
            changed(db.execute(
                "UPDATE users SET banned=? WHERE id=?",
                [flag(p, "banned")?, uid],
            )?)?
        }
        "user/resetSecret" => changed(db.execute(
            "UPDATE users SET token=?,uuid=?,feed=NULL WHERE id=?",
            params![token(), Uuid::new_v4().to_string(), id()?],
        )?)?,
        "user/credit" => {
            let amount = number(p, "amount")?;
            let reference = field(p, "reference")?.trim();
            if amount <= 0 || reference.len() > 128 {
                return Err(INVALID);
            }
            changed(db.execute(
                "UPDATE users SET balance=balance+? WHERE id=?",
                [amount, id()?],
            )?)?;
            db.execute(
                "INSERT INTO ledger(user_id,amount,reference) VALUES(?,?,?)",
                params![id()?, amount, format!("credit:{reference}")],
            )?;
            json!(true)
        }
        "plan/fetch" => rows(db, "SELECT * FROM plans WHERE id>0 ORDER BY id DESC", [])?,
        "plan/save" => changed(db.execute(
            "INSERT INTO plans(name,transfer_enable,month_price) VALUES(?,?,?)",
            params![
                field(p, "name")?,
                number(p, "transfer_enable")?,
                number(p, "month_price")?
            ],
        )?)?,
        "plan/update" => changed(db.execute(
            "UPDATE plans SET enabled=? WHERE id=? AND id>0",
            [flag(p, "enabled")?, id()?],
        )?)?,
        "plan/drop" => changed(db.execute("DELETE FROM plans WHERE id=? AND id>0", [id()?])?)?,
        "order/fetch" => rows(
            db,
            "SELECT o.*,u.email,coalesce(g.name,p.name) AS name FROM orders o JOIN users u ON u.id=o.user_id JOIN plans p ON p.id=o.plan_id LEFT JOIN purchases x ON x.trade_no=o.trade_no LEFT JOIN products g ON g.id=x.product_id ORDER BY o.id DESC",
            [],
        )?,
        "order/cancel" => changed(db.execute(
            "UPDATE orders SET status=2 WHERE id=? AND status=0",
            [id()?],
        )?)?,
        "ledger/fetch" => rows(
            db,
            "SELECT l.*,u.email FROM ledger l JOIN users u ON u.id=l.user_id ORDER BY l.id DESC",
            [],
        )?,
        "ticket/fetch" if p.get("id").is_none() => rows(
            db,
            "SELECT t.*,u.email FROM tickets t JOIN users u ON u.id=t.user_id ORDER BY t.updated_at DESC",
            [],
        )?,
        "ticket/fetch" => {
            let mut ticket = one(db, "SELECT * FROM tickets WHERE id=?", [id()?])?;
            ticket["message"] = rows(
                db,
                "SELECT * FROM messages WHERE ticket_id=? ORDER BY id",
                [id()?],
            )?;
            ticket
        }
        "ticket/reply" => {
            changed(db.execute(
                "UPDATE tickets SET reply_status=1,updated_at=unixepoch() WHERE id=? AND status=0",
                [id()?],
            )?)?;
            db.execute(
                "INSERT INTO messages(ticket_id,message) VALUES(?,?)",
                params![id()?, field(p, "message")?],
            )?;
            json!(true)
        }
        "ticket/close" => changed(db.execute(
            "UPDATE tickets SET status=1,updated_at=unixepoch() WHERE id=? AND status=0",
            [id()?],
        )?)?,
        "notice/fetch" => rows(db, "SELECT * FROM notices ORDER BY id DESC", [])?,
        "notice/save" => changed(db.execute(
            "INSERT INTO notices(title,content) VALUES(?,?)",
            params![field(p, "title")?, field(p, "content")?],
        )?)?,
        "notice/drop" => changed(db.execute("DELETE FROM notices WHERE id=?", [id()?])?)?,
        "knowledge/fetch" | "knowledge/getCategory" => return knowledge(db, route, p, true),
        "knowledge/save" => changed(db.execute(
            "INSERT INTO knowledge(category,title,body) VALUES(?,?,?)",
            params![field(p, "category")?, field(p, "title")?, field(p, "body")?],
        )?)?,
        "knowledge/show" => changed(db.execute(
            "UPDATE knowledge SET visible=? WHERE id=?",
            [flag(p, "visible")?, id()?],
        )?)?,
        "knowledge/drop" => changed(db.execute("DELETE FROM knowledge WHERE id=?", [id()?])?)?,
        "coupon/fetch" => rows(
            db,
            "SELECT c.*,count(d.trade_no) AS uses FROM coupons c LEFT JOIN discounts d ON d.coupon_id=c.id GROUP BY c.id ORDER BY c.id DESC",
            [],
        )?,
        "coupon/generate" => changed(db.execute(
            "INSERT INTO coupons(code,percent) VALUES(?,?)",
            params![field(p, "code")?.trim(), number(p, "percent")?],
        )?)?,
        "coupon/show" => changed(db.execute(
            "UPDATE coupons SET enabled=? WHERE id=?",
            [flag(p, "enabled")?, id()?],
        )?)?,
        _ => return Err(MISSING),
    };
    Ok(data(v))
}
