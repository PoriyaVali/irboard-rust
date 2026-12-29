"""Isolated synthetic UniProxy API calls. No real nodes or remote connections."""
import base64
import http.client
import json
import unittest

import admin


class Nodes(unittest.TestCase):
    start = admin.Admin.start
    cli = admin.Admin.cli
    api = admin.Admin.api
    rotate = admin.Admin.rotate
    register = admin.Admin.register

    def setUp(self):
        admin.Admin.setUp(self)
        self.user = self.register("reader")
        self.cli("plan","monthly","1","0")
        trade=self.api("user/order/save",self.user,dict(plan_id=1,period="month_price"))
        self.api("user/order/checkout",self.user,dict(trade_no=trade))
        config=self.path/"config.json"
        config.write_text(json.dumps(dict(protocol="vless",server_port=443,tls=1,
            network="ws",network_settings=dict(path="/a?b"),server_key="not-for-clients")))
        self.node=self.cli("node","one",str(config))
        self.other=self.cli("node","two",str(config))
        self.bind(1)

    def bind(self,node):
        self.api("admin/server/v2node/bind",self.admin,
                 dict(id=node,plan_id=1,host="node.example.org"))

    def node_call(self,action,post=None,status=200,node=None,report=None):
        node=node or self.node
        headers={"Authorization":"Bearer "+node["token"],"Content-Type":"application/json"}
        if report:
            headers["X-Report-Id"]=report
        c=http.client.HTTPConnection("127.0.0.1",self.port,timeout=5)
        try:
            path="/api/v1/server/UniProxy/"+action+"?node_id="+str(node["node_id"])
            c.request("GET" if post is None else "POST",path,
                json.dumps(post) if post is not None else None,headers)
            r=c.getresponse()
            raw=r.read()
            self.assertEqual(r.status,status,raw)
            return json.loads(raw)
        finally:
            c.close()

    def test_scope_and_subscription(self):
        self.assertEqual(self.node_call("user",node=self.other)["users"],[])
        self.assertEqual(list(self.node_call("user")["users"][0]),["id","uuid"])
        self.node_call("push",{"1":[3,5]},403,node=self.other)
        servers=self.api("user/server/fetch",self.user)
        self.assertNotIn("not-for-clients",str(servers))
        self.assertEqual(len(servers),1)
        s=self.api("user/getSubscribe",self.user)
        path="client/subscribe?token="+s["token"]
        raw=self.api(path+"&flag=raw")
        self.assertTrue(raw.startswith(b"vless://"))
        self.assertIn(b"path=%2Fa%3Fb",raw)
        self.assertEqual(raw,base64.b64decode(self.api(path)))
        self.api("admin/server/v2node/unbind",self.admin,dict(id=1,plan_id=1))
        self.api(path,status=404)
        self.assertEqual(self.node_call("user")["users"],[])

    def test_atomic_reports(self):
        rid="batch-0001"
        self.node_call("push",{"1":[50,30],"2":[-1,0]},422,report=rid)
        self.assertEqual(self.api("user/getSubscribe",self.user)["u"],0)
        for _ in range(2):
            self.node_call("push",{"1":[10,20]},report=rid)
        self.node_call("push",{"1":[1,2]},409,report=rid)
        self.assertEqual(self.api("user/getSubscribe",self.user)["u"],10)
        self.assertEqual(self.api("user/stat/getTrafficLog",self.user)[0]["d"],20)
        self.node_call("push",{"1":[0,2**63-1]},403)
        self.node_call("push",{"1":[0,2**30]})
        self.assertEqual(self.node_call("user")["users"],[])

    def test_devices(self):
        self.bind(2)
        self.node_call("alive",{"1":["192.0.2.1","192.0.2.2"]})
        self.node_call("alive",{"1":["192.0.2.1"]},node=self.other)
        self.assertEqual(self.node_call("alivelist")["alive"],{"1":2})
        self.node_call("alive",{"1":[]})
        self.assertEqual(self.api("user/getSubscribe",self.user)["alive_ip"],1)
        self.assertEqual(self.api("user/stat/getDeviceLog",self.user)[0]["peak"],2)
        self.node_call("alive",{"1":["invalid"]},422)


if __name__=="__main__":
    unittest.main()
