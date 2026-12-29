"""Read-only export against a disposable local MariaDB initialized by this test."""
import json
import os
from pathlib import Path
import sqlite3
import subprocess
import tempfile
import time
import unittest
import uuid
import bcrypt
import native


class Migration(unittest.TestCase):
    start = native.Native.start
    api = native.Native.api
    cli = native.Native.cli

    def test_export(self):
        tmp=tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        path=Path(tmp.name)
        db=path/"fresh.db"
        self.env={k:v for k,v in os.environ.items() if not k.startswith("IRBOARD_")}
        self.env.update(IRBOARD_DB=str(db),IRBOARD_LISTEN="127.0.0.1:0")
        cid=subprocess.check_output(["docker","run","--rm","-d","--network","none",
            "-e","MARIADB_ALLOW_EMPTY_ROOT_PASSWORD=1","-e","MARIADB_DATABASE=panel","mariadb:11.4"],text=True).strip()
        self.addCleanup(subprocess.run,["docker","stop",cid],stdout=subprocess.DEVNULL)
        command=["docker","exec","-i",cid,"mariadb","--raw","-BN","panel"]
        for _ in range(60):
            if subprocess.run(command,input=b"select 1",capture_output=True).returncode==0:
                break
            time.sleep(1)
        else:
            self.fail("MariaDB did not start")
        subprocess.run(command,input=Path("legacy/database/install.sql").read_bytes(),check=True)
        password=bcrypt.hashpw(b"test-password",bcrypt.gensalt(5)).decode().replace("$2b$","$2y$")
        sql=f"""
        SET NAMES utf8mb4;
        INSERT INTO v2_plan (id,name,group_id,transfer_enable,month_price,`show`,created_at,updated_at)
        VALUES(10,'نمونه',1,3,50,1,1,1);
        INSERT INTO v2_user(id,email,password,uuid,token,plan_id,balance,created_at,updated_at)
        VALUES(21,'migration@example.org','{password}','{uuid.uuid4()}','{uuid.uuid4().hex}',10,5,1,1);
        INSERT INTO v2_ticket VALUES(8,21,'support',1,0,1,1,2);
        INSERT INTO v2_ticket_message VALUES(9,0,8,'answer',1,1);
        INSERT INTO v2_notice (id,title,content,`show`,target_email,created_at,updated_at)
        VALUES(1,'private','private',1,'other@example.org',1,1),(2,'public','a\\nb',1,null,1,1);
        INSERT INTO v2_order (id,user_id,plan_id,type,period,trade_no,total_amount,status,created_at,updated_at)
        VALUES(42,21,10,1,'month_price','test-order',100,3,1,1);
        """
        subprocess.run(command,input=sql.encode(),check=True)
        export=path/"export.jsonl"
        rows=subprocess.check_output(command,input=Path("scripts/export.sql").read_bytes())
        export.write_bytes(rows[:-10])
        self.cli("import",str(export),"toman",success=False)
        export.write_bytes(rows)
        self.assertFalse(self.cli("check-import",str(export),"toman")["committed"])
        self.assertEqual(self.cli("users"),[])
        result=self.cli("import",str(export),"toman")
        self.assertEqual(result["counts"]["users"],1)
        self.cli("import",str(export),"toman",success=False)
        with sqlite3.connect(db) as conn:
            self.assertFalse(conn.execute("pragma foreign_key_check").fetchall())
        self.start()
        auth=self.api("passport/auth/login",post=dict(email="migration@example.org",password="test-password"))
        key=auth["auth_data"]
        self.assertEqual(self.api("user/info",key)["balance"],50)
        self.assertEqual(self.api("user/plan/fetch",key)[0]["month_price"],500)
        self.assertEqual(self.api("user/order/fetch",key)[0]["total_amount"],1000)
        self.assertFalse(self.api("user/ticket/fetch?id=8",key)["message"][0]["is_me"])
        self.assertEqual([n["title"] for n in self.api("user/notice/fetch",key)],["public"])


if __name__=="__main__":
    unittest.main()
