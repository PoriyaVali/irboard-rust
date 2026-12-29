"""Run with Playwright and system Chromium against a disposable database."""
import native
from playwright.sync_api import sync_playwright
import os
import subprocess
import unittest


class AdminUI(unittest.TestCase):
    setUp = native.Native.setUp
    api = native.Native.api
    start = native.Native.start
    register = native.Native.register

    def test_persian_login(self):
        self.register("reader")
        with sync_playwright() as pw:
            browser = pw.chromium.launch(executable_path=os.environ.get("CHROMIUM","/usr/bin/chromium"),args=["--no-sandbox"])
            page = browser.new_page(locale="fa-IR")
            page.set_default_timeout(8000)
            page.goto(f"http://127.0.0.1:{self.port}/")
            page.get_by_placeholder("ایمیل").fill("reader@example.org")
            page.get_by_placeholder("رمز عبور").fill("test-password")
            page.get_by_role("button",name="ورود").click()
            page.wait_for_url("**/#/dashboard")
            page.get_by_text("reader@example.org",exact=True).first.wait_for()
            browser.close()

    def test_panel(self):
        user = self.register("demo")
        self.api("user/ticket/save",user,dict(subject="تست پنل",level=1,message="سلام"))
        key = subprocess.check_output([os.environ.get("BIN","target/release/irboard-rust"),"admin-key"], env=self.env,text=True).strip()
        with sync_playwright() as pw:
            browser = pw.chromium.launch(executable_path=os.environ.get("CHROMIUM","/usr/bin/chromium"),args=["--no-sandbox"])
            page = browser.new_page(viewport={"width":1300,"height":820})
            page.set_default_timeout(5000)
            errors = []
            page.on("pageerror",lambda error:errors.append(str(error)))
            page.goto(f"http://127.0.0.1:{self.port}/admin")
            page.fill("#auth input",key)
            page.click("#auth button")
            page.wait_for_selector("tbody td")
            page.get_by_text("افزایش اعتبار",exact=True).click()
            page.fill("[name=amount]","300")
            page.fill("[name=reference]","ui-test")
            page.click("#save")
            page.wait_for_selector("dialog",state="hidden")
            self.assertEqual(self.api("user/info",user)["balance"],300)
            page.click("nav [data-page=plan]")
            page.click("#add")
            page.fill("[name=name]","آزمایشی")
            page.fill("[name=transfer_enable]","20")
            page.fill("[name=month_price]","100")
            page.click("#save")
            page.get_by_text("آزمایشی",exact=True).wait_for()
            page.click("nav [data-page=ticket]")
            page.get_by_text("گفت‌وگو",exact=True).click()
            page.fill("[name=message]","پاسخ")
            page.click("#save")
            page.wait_for_selector("dialog",state="hidden")
            self.assertEqual(self.api("user/ticket/fetch?id=1",user)["message"][-1]["message"],"پاسخ")
            for tab in ["server/v2node","ledger","notice","knowledge","audit","coupon","order","user"]:
                with page.expect_response(lambda r: r.url.endswith("/"+tab+"/fetch") and r.ok):
                    page.click(f'nav [data-page="{tab}"]')
            page.wait_for_selector("tbody td")
            page.evaluate("document.fonts.ready")
            if os.getenv("SHOT"):
                page.screenshot(path=os.environ["SHOT"]+".png")
            page.set_viewport_size({"width":390,"height":820})
            self.assertTrue(page.evaluate("document.documentElement.scrollWidth<=innerWidth"))
            if os.getenv("SHOT"):
                page.screenshot(path=os.environ["SHOT"]+"-mobile.png")
            page.click("#exit")
            page.wait_for_selector("#auth")
            self.assertFalse(errors,errors)
            browser.close()


if __name__ == "__main__":
    unittest.main()
