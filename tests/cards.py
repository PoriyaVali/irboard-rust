"""Manual transfers, with simulated bank references and no remote calls."""
import unittest
import os
import base64
from playwright.sync_api import sync_playwright
import admin


class Cards(unittest.TestCase):
    start = admin.Admin.start
    api = admin.Admin.api
    register = admin.Admin.register
    rotate = admin.Admin.rotate

    def setUp(self):
        admin.Admin.setUp(self)
        self.server.terminate()
        self.server.wait()
        self.env.update(IRBOARD_CARD_NUMBER="1234567812345678", IRBOARD_CARD_HOLDER="Test")
        self.start()
        self.user = self.register("payer")

    def deposit(self):
        trade = self.api("user/order/save", self.user, dict(plan_id=0, deposit_amount=500))
        claim = self.api("user/order/checkout", self.user, dict(method=3, trade_no=trade))
        self.assertEqual(claim["amount"], 500)
        return trade, claim["id"]

    def test_review(self):
        trade, cid = self.deposit()
        proof = dict(trade_no=trade, tracking_number="12345")
        self.api("user/card-payment/claim", self.register("other"), proof, 404)
        self.api("user/card-payment/claim", self.user, dict(proof, receipt="bad"), 422)
        self.api("user/card-payment/claim", self.user, proof)
        self.assertEqual(self.api("user/info", self.user)["balance"], 0)
        verify = dict(id=cid, bank_reference="234567")
        path = "admin/card-payment/verify-full"
        self.api(path, self.user, verify, 403)
        self.api(path, self.admin, verify)
        self.api(path, self.admin, verify, 409)
        self.assertEqual(self.api("user/info", self.user)["balance"], 500)
        trade, cid = self.deposit()
        self.api("user/card-payment/claim", self.user, dict(proof, trade_no=trade))
        self.api(path, self.admin, dict(verify, id=cid), 409)
        self.api("admin/card-payment/verify-different", self.admin,
                 dict(id=cid, bank_reference="234568", actual_amount=250))
        self.assertEqual(self.api("user/info", self.user)["balance"], 750)

    def test_receipt(self):
        trade, cid = self.deposit()
        png = b"\x89PNG\r\n\x1a\n" + bytes(1700000)
        receipt = "data:image/png;base64," + base64.b64encode(png).decode()
        self.api("user/card-payment/claim", self.user, dict(trade_no=trade, receipt=receipt))
        detail = self.api(f"admin/card-payment/detail?id={cid}", self.admin)
        self.assertEqual(detail["receipt"], receipt)
        self.api("admin/card-payment/verify-different", self.admin,
                 dict(id=cid, bank_reference="345678", actual_amount=750))
        self.assertEqual(self.api("user/info", self.user)["balance"], 750)

    def test_wallet_ui(self):
        url = f"http://127.0.0.1:{self.port}"
        with sync_playwright() as pw:
            browser = pw.chromium.launch(executable_path=os.environ.get("CHROMIUM","/usr/bin/chromium"), args=["--no-sandbox"])
            page = browser.new_page(locale="fa-IR")
            page.set_default_timeout(10000)
            page.goto(url+"/store")
            page.fill("[name=email]", "payer@example.org")
            page.fill("[name=password]", "test-password")
            page.click("#auth button")
            page.click("#wallet")
            page.click("#items button")
            page.fill("[name=deposit_amount]", "1250")
            page.click("#save")
            page.get_by_text("اطلاعات واریز").click()
            page.fill("[name=tracking_number]", "838384")
            with page.expect_response("**/card-payment/claim") as response:
                page.click("#save")
            self.assertTrue(response.value.ok)
            page.goto(url+"/admin")
            page.fill("#auth input", self.admin.split()[1])
            page.click("#auth button")
            page.click('[data-page="card-payment"]')
            page.get_by_text("تأیید کامل", exact=True).click()
            page.fill("[name=bank_reference]", "202695")
            page.click("#save")
            page.get_by_text("تأیید شده", exact=True).wait_for()
            self.assertEqual(self.api("user/info", self.user)["balance"], 1250)
            browser.close()

    def test_cancel_reject(self):
        trade, _ = self.deposit()
        self.api("user/card-payment/cancel", self.user, dict(trade_no=trade))
        proof = dict(trade_no=trade, tracking_number="9876")
        self.api("user/card-payment/claim", self.user, proof, 409)
        claim = self.api("user/order/checkout", self.user, dict(method=3, trade_no=trade))
        self.api("user/card-payment/claim", self.user, proof)
        self.api("admin/card-payment/reject", self.admin, dict(id=claim["id"], reason="Missing"))
        self.assertEqual(self.api("user/info", self.user)["balance"], 0)
        order = self.api("user/order/fetch?status=0", self.user)[0]
        self.assertEqual(order["card_payment"]["reject_reason"], "Missing")


if __name__ == "__main__":
    unittest.main()
