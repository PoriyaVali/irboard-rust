"""Integration tests against a fresh SQLite database and local HTTP server."""
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path
import http.client
import json
import os
import subprocess
import tempfile
import unittest
from urllib.parse import urlencode

BIN = os.getenv("BIN", "target/release/irboard-rust")


class Native(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.path = Path(tmp.name)
        self.env = {k:v for k,v in os.environ.items() if not k.startswith("IRBOARD_")}
        self.env.update(IRBOARD_DB=str(self.path/"test.db"), IRBOARD_LISTEN="127.0.0.1:0",
                        IRBOARD_REGISTER="1")
        self.start()

    def test_laravel(self):
        routes = self.cli("route:list")
        methods = {(r["uri"], method) for r in routes for method in r["methods"]}
        for pair in [("/api/v1/passport/auth/login", "POST"),
                     ("/api/v1/admin/user/fetch", "GET"),
                     ("/api/v2/server/config", "POST")]:
            self.assertIn(pair, methods)
        for path, host, status in [("/up", "localhost", 200),
                                   ("/api/v1/user/info", "untrusted.invalid", 400)]:
            c = http.client.HTTPConnection("127.0.0.1", self.port, timeout=5)
            try:
                c.request("GET", path, headers={"Host": host})
                response = c.getresponse()
                self.assertEqual(response.status, status)
                if path == "/up":
                    self.assertIn(b"Application up", response.read())
            finally:
                c.close()
        self.assertEqual(self.api("passport/auth/login", post={"email": "a"*32768}, status=None), 413)

    def start(self):
        self.server = subprocess.Popen([BIN], env=self.env, stderr=subprocess.PIPE, text=True)
        self.addCleanup(self.server.stderr.close)
        self.addCleanup(self.server.wait, 5)
        self.addCleanup(self.server.terminate)
        line = self.server.stderr.readline()
        self.assertTrue(line.startswith("Listening"), line)
        self.port = int(line.split()[2].split(":")[1])

    def cli(self, *args, success=True):
        p = subprocess.run([BIN,*args],env=self.env,capture_output=True,text=True,timeout=15)
        self.assertEqual(p.returncode==0,success,p.stderr)
        return json.loads(p.stdout) if p.stdout else None

    def api(self, route, key="", post=None, status=200, form=False):
        c = http.client.HTTPConnection("127.0.0.1",self.port,timeout=25)
        try:
            headers = {"Authorization":key}
            body = None
            if post is not None:
                body = urlencode(post) if form else json.dumps(post)
                headers["Content-Type"] = "application/x-www-form-urlencoded" if form else "application/json"
            c.request("GET" if post is None else "POST","/api/v1/"+route,body,headers)
            r = c.getresponse()
            raw = r.read()
            if status is None:
                return r.status
            self.assertEqual(r.status,status,(route,raw))
            if route.startswith("client/") and status==200:
                self.assertIn("total=",r.getheader("subscription-userinfo"))
                return raw
            return json.loads(raw).get("data")
        finally:
            c.close()

    def register(self,name):
        return self.api("passport/auth/register",post=dict(email=name+"@example.org",
                        password="test-password"),form=True)["auth_data"]

    def test_sessions(self):
        self.api("user/info",status=403)
        key = self.register("one")
        self.server.terminate()
        self.server.wait()
        self.start()
        self.assertEqual(self.api("user/info","Bearer "+key)["email"],"one@example.org")
        other = self.api("passport/auth/login",post=dict(email="one@example.org",
                         password="test-password"))["auth_data"]
        sessions = self.api("user/getActiveSession",key)
        self.assertEqual(len(sessions),2)
        self.api("user/changePassword",key,dict(old_password="test-password",new_password="new-test-password"))
        for session in [key,other]:
            self.api("user/info",session,status=403)

    def test_tickets(self):
        key,other=self.register("one"),self.register("two")
        self.api("user/ticket/save",key,dict(level=1,subject="Support",message="Hello"))
        self.api("user/ticket/fetch?id=1",other,status=404)
        self.api("user/ticket/reply",other,dict(id=1,message="no"),404)
        self.cli("reply","1","سلام")
        thread=self.api("user/ticket/fetch?id=1",key)
        self.assertEqual([m["is_me"] for m in thread["message"]],[True,False])
        self.api("user/ticket/close",key,dict(id=1))
        self.api("user/ticket/reply",key,dict(id=1,message="no"),409)

    def test_renewal_and_cancellation(self):
        self.cli("plan","free","1","0")
        key=self.register("one")
        def create():
            return dict(trade_no=self.api("user/order/save",key,dict(plan_id=1,period="month_price")))
        cancelled=create()
        self.api("user/order/cancel",key,cancelled)
        self.api("user/order/checkout",key,cancelled,409)
        self.api("user/order/checkout",key,create())
        before=self.api("user/getSubscribe",key)
        self.cli("usage","one@example.org","100","200")
        self.api("user/order/checkout",key,create())
        after=self.api("user/getSubscribe",key)
        self.assertEqual(after["expired_at"]-before["expired_at"],2592000)
        self.assertEqual(after["transfer_enable"],2*1024**3)
        self.assertEqual(after["d"],200)

    def test_checkout(self):
        self.cli("plan","basic","10","100")
        key,other=self.register("one"),self.register("two")
        email="one@example.org"
        order=self.api("user/order/save",key,dict(plan_id=1,period="month_price",total_amount=0))
        request=dict(trade_no=order)
        self.api("user/order/checkout",other,request,404)
        self.api("user/order/checkout",key,request,409)
        self.cli("credit",email,"125","receipt-1")
        self.cli("credit",email,"125","receipt-1",success=False)
        with ThreadPoolExecutor(2) as pool:
            results=list(pool.map(lambda _:self.api("user/order/checkout",key,request,None),range(2)))
        self.assertEqual(sorted(results),[200,409])
        self.assertEqual(self.api("user/info",key)["balance"],25)
        self.assertEqual(self.api("user/order/check?trade_no="+order,key),3)
        self.assertEqual(len(self.cli("ledger")),2)
        subscription=self.api("user/getSubscribe",key)
        route="client/subscribe?token="+subscription["token"]
        self.api(route,status=404)
        file=self.path/"feed.txt"
        file.write_text("sample")
        self.cli("feed",email,str(file))
        self.assertEqual(self.api(route),b"sample")
        self.cli("usage",email,"0",str(10*1024**3))
        self.api(route,status=404)
        log=self.api("user/stat/getTrafficLog?days=7",key)
        self.assertEqual(log[0]["d"],10*1024**3)
        self.cli("usage",email,"0","0")
        self.api("user/resetSecurity",key)
        self.api(route,status=404)
        self.cli("ban",email)
        self.api("user/info",key,status=403)


if __name__=="__main__":
    unittest.main()
