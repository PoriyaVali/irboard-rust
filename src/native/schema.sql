PRAGMA foreign_keys=ON;
PRAGMA journal_mode=WAL;
CREATE TABLE IF NOT EXISTS plans(
 id INTEGER PRIMARY KEY, name TEXT NOT NULL UNIQUE, transfer_enable INTEGER NOT NULL CHECK(transfer_enable BETWEEN 1 AND 1000000),
 month_price INTEGER NOT NULL CHECK(month_price BETWEEN 0 AND 1000000000000), enabled INTEGER NOT NULL DEFAULT 1
);
CREATE TABLE IF NOT EXISTS users(
 id INTEGER PRIMARY KEY, email TEXT NOT NULL UNIQUE COLLATE NOCASE, password TEXT NOT NULL,
 uuid TEXT UNIQUE NOT NULL, token TEXT UNIQUE NOT NULL, created_at INTEGER DEFAULT(unixepoch()), last_login_at INTEGER,
 balance INTEGER DEFAULT 0 CHECK(balance BETWEEN 0 AND 1000000000000), banned INTEGER DEFAULT 0,
 plan_id INTEGER REFERENCES plans, expired_at INTEGER, transfer_enable INTEGER DEFAULT 0,
 u INTEGER DEFAULT 0, d INTEGER DEFAULT 0, remind_expire INTEGER DEFAULT 1, remind_traffic INTEGER DEFAULT 1,
 feed TEXT
);
CREATE TABLE IF NOT EXISTS sessions(
 id TEXT PRIMARY KEY,user_id INTEGER NOT NULL REFERENCES users, digest TEXT NOT NULL UNIQUE,
 created_at INTEGER DEFAULT(unixepoch()), expires INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS sessions_owner ON sessions(user_id);
CREATE TABLE IF NOT EXISTS orders(
 id INTEGER PRIMARY KEY, trade_no TEXT NOT NULL UNIQUE, user_id INTEGER NOT NULL REFERENCES users,
 plan_id INTEGER NOT NULL REFERENCES plans, period TEXT DEFAULT 'month_price', total_amount INTEGER NOT NULL,
 status INTEGER DEFAULT 0, created_at INTEGER DEFAULT(unixepoch()), paid_at INTEGER
);
CREATE UNIQUE INDEX IF NOT EXISTS pending ON orders(user_id) WHERE status=0;
CREATE TABLE IF NOT EXISTS tickets(
 id INTEGER PRIMARY KEY,user_id INTEGER NOT NULL REFERENCES users,subject TEXT NOT NULL,level INTEGER NOT NULL,
 status INTEGER DEFAULT 0,reply_status INTEGER DEFAULT 0,created_at INTEGER DEFAULT(unixepoch()),updated_at INTEGER DEFAULT(unixepoch())
);
CREATE TABLE IF NOT EXISTS messages(
 id INTEGER PRIMARY KEY,ticket_id INTEGER NOT NULL REFERENCES tickets,user_id INTEGER REFERENCES users,
 message TEXT NOT NULL,created_at INTEGER DEFAULT(unixepoch())
);
CREATE TABLE IF NOT EXISTS notices(id INTEGER PRIMARY KEY,title TEXT NOT NULL,content TEXT NOT NULL,created_at INTEGER DEFAULT(unixepoch()));
CREATE TABLE IF NOT EXISTS ledger(id INTEGER PRIMARY KEY,user_id INTEGER NOT NULL REFERENCES users,amount INTEGER NOT NULL,reference TEXT UNIQUE NOT NULL,created_at INTEGER DEFAULT(unixepoch()));
CREATE TABLE IF NOT EXISTS traffic(
 user_id INTEGER NOT NULL REFERENCES users,record_at INTEGER NOT NULL,u INTEGER NOT NULL,d INTEGER NOT NULL,
 PRIMARY KEY(user_id,record_at)
);
CREATE TABLE IF NOT EXISTS admin_access(
 slot INTEGER PRIMARY KEY CHECK(slot=1), digest TEXT NOT NULL UNIQUE, expires INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS admin_events(
 id INTEGER PRIMARY KEY, action TEXT NOT NULL, target TEXT, created_at INTEGER DEFAULT(unixepoch())
);
CREATE TABLE IF NOT EXISTS knowledge(
 id INTEGER PRIMARY KEY, category TEXT NOT NULL, title TEXT NOT NULL, body TEXT NOT NULL,
 visible INTEGER NOT NULL DEFAULT 1, updated_at INTEGER DEFAULT(unixepoch())
);
CREATE TABLE IF NOT EXISTS coupons(
 id INTEGER PRIMARY KEY, code TEXT NOT NULL COLLATE NOCASE UNIQUE, percent INTEGER NOT NULL CHECK(percent BETWEEN 1 AND 100),
 enabled INTEGER NOT NULL DEFAULT 1
);
CREATE TABLE IF NOT EXISTS discounts(
 trade_no TEXT PRIMARY KEY REFERENCES orders(trade_no), coupon_id INTEGER NOT NULL REFERENCES coupons,
 user_id INTEGER NOT NULL REFERENCES users, amount INTEGER NOT NULL, UNIQUE(coupon_id,user_id)
);
CREATE TRIGGER IF NOT EXISTS release_discount AFTER UPDATE OF status ON orders
WHEN NEW.status=2 BEGIN DELETE FROM discounts WHERE trade_no=NEW.trade_no; END;
CREATE TABLE IF NOT EXISTS nodes(
 id INTEGER PRIMARY KEY, name TEXT UNIQUE NOT NULL, digest TEXT NOT NULL UNIQUE, config TEXT NOT NULL,
 enabled INTEGER NOT NULL DEFAULT 1,last_seen INTEGER
);
CREATE TABLE IF NOT EXISTS node_plans (
 node_id INTEGER NOT NULL REFERENCES nodes ON DELETE CASCADE,
 plan_id INTEGER NOT NULL REFERENCES plans ON DELETE CASCADE,
 host TEXT NOT NULL, PRIMARY KEY(node_id,plan_id)
);
CREATE TABLE IF NOT EXISTS reports (
 node_id INTEGER NOT NULL REFERENCES nodes ON DELETE CASCADE, report_id TEXT NOT NULL,
 fingerprint TEXT NOT NULL, accepted INTEGER NOT NULL DEFAULT(unixepoch()), PRIMARY KEY(node_id,report_id)
);
CREATE INDEX IF NOT EXISTS report_expiry ON reports(accepted);
CREATE TABLE IF NOT EXISTS online (
 node_id INTEGER NOT NULL REFERENCES nodes ON DELETE CASCADE,
 user_id INTEGER NOT NULL REFERENCES users ON DELETE CASCADE,
 address TEXT NOT NULL, expires INTEGER NOT NULL, PRIMARY KEY(node_id,user_id,address)
);
CREATE INDEX IF NOT EXISTS online_user ON online(user_id,expires);
CREATE TABLE IF NOT EXISTS device_stats (
 user_id INTEGER NOT NULL REFERENCES users ON DELETE CASCADE,record_at INTEGER NOT NULL,
 peak INTEGER NOT NULL, total INTEGER NOT NULL, samples INTEGER NOT NULL,PRIMARY KEY(user_id,record_at)
);
CREATE TABLE IF NOT EXISTS node_usage (
 node_id INTEGER NOT NULL REFERENCES nodes ON DELETE CASCADE, record_at INTEGER NOT NULL,
 u INTEGER NOT NULL,d INTEGER NOT NULL,PRIMARY KEY(node_id,record_at)
);
CREATE TABLE IF NOT EXISTS gateway_payments(
 track_id INTEGER PRIMARY KEY CHECK(track_id>0),trade_no TEXT NOT NULL REFERENCES orders(trade_no),
 amount INTEGER NOT NULL CHECK(amount>0),created_at INTEGER NOT NULL DEFAULT(unixepoch()),
 verified_at INTEGER, outcome TEXT CHECK(outcome IN('subscription','balance'))
);
CREATE INDEX IF NOT EXISTS payment_trade ON gateway_payments(trade_no);
CREATE TABLE IF NOT EXISTS gift_cards(
 id INTEGER PRIMARY KEY, code TEXT UNIQUE NOT NULL, type INTEGER NOT NULL CHECK(type BETWEEN 1 AND 5),
 value INTEGER NOT NULL, plan_id INTEGER REFERENCES plans, remaining INTEGER NOT NULL CHECK(remaining>=0),
 starts INTEGER,ends INTEGER,created_at INTEGER DEFAULT(unixepoch())
);
CREATE TABLE IF NOT EXISTS gift_uses(
 card_id INTEGER NOT NULL REFERENCES gift_cards, user_id INTEGER NOT NULL REFERENCES users,
 used_at INTEGER DEFAULT(unixepoch()),PRIMARY KEY(card_id,user_id)
);
CREATE TABLE IF NOT EXISTS invites(
 id INTEGER PRIMARY KEY,user_id INTEGER NOT NULL REFERENCES users,code TEXT UNIQUE NOT NULL,created_at INTEGER DEFAULT(unixepoch())
);
CREATE TABLE IF NOT EXISTS referrals(
 user_id INTEGER PRIMARY KEY REFERENCES users,referrer INTEGER NOT NULL REFERENCES users,
 invite_id INTEGER NOT NULL REFERENCES invites,CHECK(user_id<>referrer)
);
CREATE TABLE IF NOT EXISTS commissions(
 id INTEGER PRIMARY KEY,trade_no TEXT UNIQUE NOT NULL REFERENCES orders(trade_no),
 user_id INTEGER NOT NULL REFERENCES users,order_amount INTEGER NOT NULL,get_amount INTEGER NOT NULL,
 created_at INTEGER DEFAULT(unixepoch())
);
CREATE TABLE IF NOT EXISTS referral_settings(
 id INTEGER PRIMARY KEY CHECK(id=1),rate INTEGER NOT NULL CHECK(rate BETWEEN 0 AND 50)
);
INSERT OR IGNORE INTO referral_settings(id,rate) VALUES(1,0);
CREATE TABLE IF NOT EXISTS catalog (
 id INTEGER PRIMARY KEY AUTOINCREMENT, kind TEXT NOT NULL CHECK(kind IN('app','banner')),
 content TEXT NOT NULL, sort INTEGER NOT NULL DEFAULT 99, enabled INTEGER NOT NULL DEFAULT 1
);
CREATE TABLE IF NOT EXISTS catalog_settings(
 id INTEGER PRIMARY KEY CHECK(id=1),customized INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS products(
 id INTEGER PRIMARY KEY AUTOINCREMENT,name TEXT NOT NULL, category TEXT NOT NULL, description TEXT,
 price INTEGER NOT NULL CHECK(price BETWEEN 0 AND 1000000000000),
 delivery TEXT NOT NULL CHECK(delivery IN('auto','manual')), enabled INTEGER DEFAULT 1
);
CREATE TABLE IF NOT EXISTS purchases(
 trade_no TEXT PRIMARY KEY REFERENCES orders(trade_no),product_id INTEGER NOT NULL REFERENCES products,
 delivered_at INTEGER
);
CREATE TABLE IF NOT EXISTS inventory(
 id INTEGER PRIMARY KEY AUTOINCREMENT, product_id INTEGER NOT NULL REFERENCES products,
 payload BLOB NOT NULL,trade_no TEXT UNIQUE REFERENCES purchases(trade_no)
);
CREATE INDEX IF NOT EXISTS stock_available ON inventory(product_id,trade_no);
CREATE TRIGGER IF NOT EXISTS release_product AFTER UPDATE OF status ON orders
WHEN NEW.status=2 BEGIN UPDATE inventory SET trade_no=NULL WHERE trade_no=NEW.trade_no; END;
CREATE TABLE IF NOT EXISTS telegram_links(
 user_id INTEGER PRIMARY KEY REFERENCES users ON DELETE CASCADE,
 chat_id INTEGER NOT NULL UNIQUE, linked_at INTEGER NOT NULL DEFAULT(unixepoch())
);
CREATE TABLE IF NOT EXISTS telegram_challenges(
 user_id INTEGER PRIMARY KEY REFERENCES users ON DELETE CASCADE,
 digest TEXT UNIQUE NOT NULL, expires INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS telegram_updates(
 update_id INTEGER PRIMARY KEY, received INTEGER NOT NULL DEFAULT(unixepoch())
);
CREATE TABLE IF NOT EXISTS card_claims(
 id INTEGER PRIMARY KEY, trade_no TEXT NOT NULL REFERENCES orders(trade_no),
 expected_amount INTEGER NOT NULL CHECK(expected_amount>0),actual_amount INTEGER,
 status TEXT NOT NULL DEFAULT 'pending',tracking_number TEXT, receipt TEXT, bank_reference TEXT UNIQUE,
 created_at INTEGER DEFAULT(unixepoch()),expires_at INTEGER DEFAULT(unixepoch()+1800),
 claimed_at INTEGER,verified_at INTEGER,reject_reason TEXT
);
CREATE UNIQUE INDEX IF NOT EXISTS card_open ON card_claims(trade_no) WHERE status IN('pending','claimed');
CREATE TRIGGER IF NOT EXISTS close_pending_card AFTER UPDATE OF status ON orders WHEN NEW.status<>0 BEGIN
 UPDATE card_claims SET status='cancelled' WHERE trade_no=NEW.trade_no AND status='pending';
END;
