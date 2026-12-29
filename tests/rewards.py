"""Gift card, invite and local-only gateway configuration tests."""
import unittest
from concurrent.futures import ThreadPoolExecutor
import admin


class Rewards(unittest.TestCase):
    start = admin.Admin.start
    cli = admin.Admin.cli
    api = admin.Admin.api
    rotate = admin.Admin.rotate
    register = admin.Admin.register
    setUp = admin.Admin.setUp

    def card(self,kind,value,**extra):
        result=self.api("admin/giftcard/generate",self.admin,dict(type=kind,value=value,**extra))
        return dict(giftcard=result["code"])

    def test_gift_races(self):
        keys=[self.register("one"),self.register("two")]
        gift=self.card(1,500)
        with ThreadPoolExecutor(2) as pool:
            statuses=list(pool.map(lambda k:self.api("user/redeemgiftcard",k,gift,None),keys))
        self.assertEqual(sorted(statuses),[200,404])
        self.assertEqual(sum(self.api("user/info",k)["balance"] for k in keys),500)
        repeated=self.card(1,100,limit_use=2)
        self.api("user/redeemgiftcard",keys[0],repeated)
        self.api("user/redeemgiftcard",keys[0],repeated,409)
        self.api("user/redeemgiftcard",keys[1],repeated)
        self.assertEqual(sum(self.api("user/info",k)["balance"] for k in keys),700)

    def test_subscription_cards(self):
        key=self.register("one")
        self.cli("plan","test","10","0")
        extension=self.card(2,5)
        self.api("user/redeemgiftcard",key,extension,409)
        self.api("user/redeemgiftcard",key,self.card(5,20,plan_id=1))
        first=self.api("user/getSubscribe",key)
        self.api("user/redeemgiftcard",key,extension)
        self.api("user/redeemgiftcard",key,self.card(3,2))
        self.cli("usage","one@example.org","234","567")
        self.api("user/redeemgiftcard",key,self.card(4,0))
        current=self.api("user/getSubscribe",key)
        self.assertEqual(current["expired_at"]-first["expired_at"],5*86400)
        self.assertEqual(current["transfer_enable"],12*1024**3)
        self.assertEqual(current["u"]+current["d"],0)

    def test_invite_required(self):
        first=self.register("first")
        self.api("user/invite/save",first)
        invite=self.api("user/invite/fetch",first)["codes"][0]["code"]
        self.server.terminate()
        self.server.wait()
        settings=self.path/"guest.json"
        settings.write_text('{"invite_force":1}')
        self.env["IRBOARD_GUEST"]=str(settings)
        self.start()
        credentials=dict(email="next@example.org",password="test-password")
        self.api("passport/auth/register",post=credentials,status=422)
        self.api("passport/auth/register",post=dict(credentials,invite_code="invalid"),status=422)
        key=self.api("passport/auth/register",post=dict(credentials,invite_code=invite))["auth_data"]
        self.api("admin/invite/rate",self.admin,dict(rate=10))
        self.cli("credit","next@example.org","1000","abc")
        self.cli("plan","sample","1","500")
        trade=self.api("user/order/save",key,dict(plan_id=1,period="month_price"))
        self.api("user/order/checkout",key,dict(trade_no=trade))
        self.api("user/order/checkout",key,dict(trade_no=trade),409)
        self.assertEqual(self.api("user/info",first)["balance"],50)
        self.assertEqual(self.api("user/getStat",first)[2],1)
        self.assertEqual(self.api("user/invite/details",first)[0]["get_amount"],50)

    def test_gateway_off(self):
        key=self.register("one")
        self.assertEqual(len(self.api("user/order/getPaymentMethod",key)),1)
        self.api("user/order/checkout",key,dict(method=2,trade_no="none"),422)
        self.api("guest/payment/zibal?trackId=1",status=404)


if __name__=="__main__":
    unittest.main()
