"""Admin API and per-node credentials. All tests run on loopback."""
import http.client
import json
import subprocess
import unittest
import native


class Admin(unittest.TestCase):
    start = native.Native.start
    api = native.Native.api
    register = native.Native.register
    cli = native.Native.cli

    def rotate(self):
        return "Bearer " + subprocess.check_output(
            [native.BIN, "admin-key"], env=self.env, text=True
        ).strip()

    def setUp(self):
        native.Native.setUp(self)
        self.admin = self.rotate()

    def test_permissions(self):
        user = self.register("alice")
        for auth in ["", user, "Bearer "+user]:
            self.api("admin/user/fetch",auth,status=403)
            self.api("admin/user/credit",auth,dict(id=1,amount=40,reference="x"),403)
        self.api("admin/user/fetch?auth_data="+self.admin.split()[1], status=403)
        account = self.api("admin/user/fetch",self.admin)[0]
        self.assertFalse({"token","password","uuid","feed"} & account.keys())
        new = self.rotate()
        self.api("admin/user/fetch",self.admin,status=403)
        credit = dict(id=1,amount=40,reference="x")
        self.api("admin/user/credit",new,credit)
        self.api("admin/user/credit",new,credit,409)
        self.assertEqual(self.api("user/info",user)["balance"],40)
        self.api("admin/user/ban",new,dict(id=1,banned=1))
        self.api("user/info",user,status=403)
        self.assertEqual(len(self.api("admin/audit/fetch",new)),2)
        self.cli("admin-revoke")
        self.api("admin/user/fetch",new,status=403)

    def test_coupon(self):
        key = self.register("buyer")
        self.api("admin/plan/save",self.admin,dict(name="main",transfer_enable=2,month_price=100))
        self.api("admin/coupon/generate",self.admin,dict(code="TEST",percent=25))
        self.api("admin/user/credit",self.admin,dict(id=1,amount=75,reference="credit"))
        order = dict(plan_id=1,period="month_price",coupon_code="test")
        trade = self.api("user/order/save",key,order)
        self.api("user/coupon/check",key,dict(code="TEST"),404)
        self.api("admin/order/cancel",self.admin,dict(id=1))
        self.assertEqual(self.api("user/coupon/check",key,dict(code="TEST"))["value"],25)
        new = self.api("user/order/save",key,order)
        self.assertNotEqual(new,trade)
        self.api("user/order/checkout",key,dict(trade_no=new))
        self.assertEqual(self.api("admin/stat/getStat",self.admin)["sales"],75)
        self.api("user/order/save",key,order,404)

    def test_creation_and_content(self):
        credentials = dict(email="new@example.org",password="test-password")
        self.api("admin/user/generate",self.admin,credentials)
        key = self.api("passport/auth/login",post=credentials)["auth_data"]
        self.assertEqual(len(self.api("user/getActiveSession",key)),1)
        self.api("admin/knowledge/save",self.admin,dict(category="help",title="title",body="text"))
        self.assertEqual(self.api("user/knowledge/fetch?keyword=text",key)["help"][0]["id"],1)
        self.api("admin/knowledge/show",self.admin,dict(id=1,visible=0))
        self.api("user/knowledge/fetch?id=1",key,status=404)
        self.api("admin/notice/save",self.admin,dict(title="hello",content="world"))
        self.assertEqual(self.api("user/notice/fetch",key)[0]["content"],"world")
        self.api("admin/notice/drop",self.admin,dict(id=1))
        self.assertFalse(self.api("user/notice/fetch",key))

    def test_node(self):
        config = self.path/"node.json"
        config.write_text(json.dumps(dict(protocol="vless",server_port=443,base_config=dict(push_interval=1))))
        node = self.cli("node","one",str(config))
        other = self.cli("node","two",str(config))

        def fetch(token,etag=""):
            c = http.client.HTTPConnection("127.0.0.1",self.port,timeout=5)
            try:
                c.request("GET","/api/v2/server/config?node_id=1",headers={
                    "Authorization":"Bearer "+token,"If-None-Match":etag})
                r = c.getresponse()
                return r.status,r.read(),r.getheader("etag")
            finally:
                c.close()
        self.assertEqual(fetch(other["token"])[0],403)
        status,body,tag = fetch(node["token"])
        self.assertEqual(status,200)
        self.assertEqual(json.loads(body)["base_config"]["push_interval"],10)
        self.assertEqual(fetch(node["token"],tag)[0],304)
        self.api("admin/server/v2node/update",self.admin,dict(id=1,enabled=0))
        self.assertEqual(fetch(node["token"])[0],403)


if __name__ == "__main__":
    unittest.main()
