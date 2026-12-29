import os
import unittest
from playwright.sync_api import sync_playwright
import products


class StoreUI(unittest.TestCase):
    start = products.Products.start
    cli = products.Products.cli
    api = products.Products.api
    rotate = products.Products.rotate
    register = products.Products.register
    setUp = products.Products.setUp

    def test_purchase(self):
        self.cli("credit","buyer@example.org","100","checkout")
        self.api("admin/product/save",self.admin,dict(name="راهنمای سفر",price=60,category="کتاب",delivery="auto"))
        self.api("admin/product/import",self.admin,dict(product_id=1,text="نسخهٔ آزمایشی"))
        with sync_playwright() as pw:
            browser = pw.chromium.launch(executable_path=os.environ.get("CHROMIUM","/usr/bin/chromium"),args=["--no-sandbox"])
            page = browser.new_page(locale="fa-IR",viewport={"width":390,"height":850})
            page.set_default_timeout(8000)
            errors=[]
            page.on("pageerror",lambda e:errors.append(str(e)))
            page.goto(f"http://127.0.0.1:{self.port}/store")
            page.fill("[name=email]","buyer@example.org")
            page.fill("[name=password]","test-password")
            page.click("#auth button")
            page.get_by_role("button",name="خرید",exact=True).click()
            page.click("#save")
            page.get_by_role("button",name="مشاهده خرید").click()
            page.get_by_text("نسخهٔ آزمایشی",exact=True).wait_for()
            self.assertEqual(self.api("user/info",self.buyer)["balance"],40)
            page.click("#close")
            page.click("#exit")
            page.wait_for_selector("#auth")
            self.assertFalse(errors,errors)
            browser.close()


if __name__=="__main__":
    unittest.main()
