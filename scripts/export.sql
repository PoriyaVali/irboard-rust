-- Use a read-only login and mysql --batch --raw --skip-column-names.
-- The JSON lines contain password hashes and subscription secrets.
SET NAMES utf8mb4;
START TRANSACTION WITH CONSISTENT SNAPSHOT, READ ONLY;
SELECT JSON_ARRAY('irboard',1);
SELECT JSON_ARRAY('plans',id,name,transfer_enable,COALESCE(month_price,0),
 IF(month_price IS NULL OR custom_key IS NOT NULL,0,`show`))
 FROM v2_plan ORDER BY id;
SELECT JSON_ARRAY('users',id,email,password,uuid,token,created_at,last_login_at,balance,banned,
 NULLIF(plan_id,0),IF(expired_at IS NULL AND transfer_enable>0,253402300799,expired_at),
 transfer_enable,u,d,COALESCE(remind_expire,1),COALESCE(remind_traffic,1))
 FROM v2_user ORDER BY id;
SELECT JSON_ARRAY('orders',o.id,o.trade_no,o.user_id,o.plan_id,o.period,o.total_amount,
 o.status,o.created_at,o.paid_at) FROM v2_order o JOIN v2_plan p ON p.id=o.plan_id
 WHERE o.status IN(2,3) AND o.product_id IS NULL AND o.is_gift=0 AND o.custom_snapshot IS NULL ORDER BY o.id;
SELECT JSON_ARRAY('tickets',id,user_id,subject,level,status,reply_status,created_at,updated_at)
 FROM v2_ticket ORDER BY id;
SELECT JSON_ARRAY('messages',m.id,m.ticket_id,IF(m.user_id=t.user_id,m.user_id,NULL),m.message,m.created_at)
 FROM v2_ticket_message m JOIN v2_ticket t ON t.id=m.ticket_id ORDER BY m.id;
SELECT JSON_ARRAY('notices',id,title,content,created_at) FROM v2_notice
 WHERE `show`=1 AND (target_email IS NULL OR target_email='') ORDER BY id;
SELECT JSON_ARRAY('traffic',user_id,record_at,CAST(SUM(u) AS SIGNED),CAST(SUM(d) AS SIGNED))
 FROM v2_stat_user GROUP BY user_id,record_at;
SELECT JSON_ARRAY('device_stats',user_id,record_at,peak,total,samples)
 FROM v2_stat_user_device WHERE samples>0;
SELECT JSON_ARRAY('end',(SELECT count(*) FROM v2_plan),(SELECT count(*) FROM v2_user),
 (SELECT count(*) FROM v2_order),(SELECT count(*) FROM v2_notice));
COMMIT;
