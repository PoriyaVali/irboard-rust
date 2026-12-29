import os
import unittest
import admin


class Products(unittest.TestCase):
    start = admin.Admin.start
    cli = admin.Admin.cli
    api = admin.Admin.api
    rotate = admin.Admin.rotate
    register = admin.Admin.register

    def setUp(self):
        admin.Admin.setUp(self)
        self.server.terminate()
        self.server.wait()
        self.key = self.path/"inventory.key"
        self.key.write_bytes(os.urandom(32))
        self.env["IRBOARD_INVENTORY_KEY"]=str(self.key)
        self.start()
        self.buyer=self.register("buyer")
        self.other=self.register("another")

    def test_automatic_delivery(self):
        product=self.api("admin/product/save",self.admin,dict(name="Guide",price=50,category="books",delivery="auto"))
        request=dict(product_id=product["id"])
        self.api("admin/product/import",self.admin,dict(**request,text="private-content"))
        self.assertNotIn(b"private-content",(self.path/"test.db").read_bytes())
        self.assertNotIn("private-content",str(self.api("admin/product/items?product_id=1",self.admin)))
        trade=self.api("user/product/order",self.buyer,request)
        self.api("user/product/order",self.other,request,409)
        self.api("user/order/cancel",self.buyer,dict(trade_no=trade))
        trade=self.api("user/product/order",self.buyer,request)
        order=dict(trade_no=trade)
        self.api("user/order/checkout",self.buyer,order,409)
        self.cli("credit","buyer@example.org","100","wallet-1")
        self.api("user/order/checkout",self.buyer,order)
        self.api("user/order/checkout",self.buyer,order,409)
        self.assertEqual(self.api("user/info",self.buyer)["balance"],50)
        self.assertIsNone(self.api("user/info",self.buyer)["plan_id"])
        route="user/product/delivery?trade_no="+trade
        self.api(route,self.other,status=404)
        self.assertEqual(self.api(route,self.buyer)["delivery"]["fields"][0]["value"],"private-content")
        self.key.write_bytes(os.urandom(32))
        self.api(route,self.buyer,status=503)
        self.assertEqual(self.api("admin/plan/fetch",self.admin),[])
        self.cli("plan","plain","5","10")
        self.assertEqual(self.api("user/plan/fetch",self.buyer)[0]["id"],1)

    def test_manual_delivery(self):
        self.api("admin/product/save",self.admin,dict(name="Manual",price=0,category="books",delivery="manual"))
        trade=self.api("user/product/order",self.buyer,dict(product_id=1))
        delivery=dict(trade_no=trade,value="edition one")
        self.api("admin/product/deliver",self.admin,delivery,404)
        self.api("user/order/checkout",self.buyer,dict(trade_no=trade))
        self.assertEqual(self.api("user/product/purchases",self.buyer)[0]["status"],"waiting")
        self.api("admin/product/deliver",self.admin,delivery)
        self.api("admin/product/deliver",self.admin,delivery,404)
        self.assertEqual(self.api("user/product/purchases",self.buyer)[0]["status"],"delivered")


if __name__=="__main__":
    unittest.main()
