"""Run with Python Playwright and Chromium against a local Irboard server.

Usage: python scripts/test_umi_browser.py http://127.0.0.1:3000
API responses are fixtures. No account or database changes are needed.
"""
import shutil
import sys

from playwright.sync_api import expect, sync_playwright


def main(base_url):
    plans = []
    responses = {
        "user/info": {"email": "test@example.org"},
        "user/plan/fetch": plans,
        "user/order/fetch": [],
    }

    def api(route):
        key = route.request.url.split("/api/v1/")[-1].split("?")[0]
        data = responses.get(key, {})
        if key == "user/plan/fetch" and "id=" in route.request.url:
            data = plans[0]
        route.fulfill(json={"data": data})

    with sync_playwright() as playwright:
        browser = playwright.chromium.launch(executable_path=shutil.which("chromium"))
        page = browser.new_page(locale="en-US")
        page.route("**/api/v1/**", api)
        page.goto(base_url + "/#/login")
        expect(page.get_by_placeholder("ایمیل")).to_be_visible()
        page.evaluate("localStorage.setItem('authorization', 'browser-fixture')")
        page.goto(base_url + "/#/plan")
        empty = page.get_by_text("در این بخش طرحی برای خرید وجود ندارد.")
        expect(empty).to_be_visible()
        plans.append({
            "id": 1, "name": "Free monthly", "month_price": 0,
            "reset_price": 1500, "capacity_limit": None, "content": "",
        })
        page.reload()
        card = page.get_by_text("Free monthly")
        expect(card).to_be_visible()
        tabs = page.locator(".v2board-plan-tabs > span")
        tabs.nth(2).click()
        expect(empty).to_be_visible()
        tabs.nth(1).click()
        expect(card).to_be_visible()
        page.evaluate("localStorage.setItem('umi_locale', 'en-US')")
        page.reload()
        expect(card).to_be_visible()
        tabs.nth(2).click()
        expect(page.get_by_text("No plans available in this category.")).to_be_visible()
        tabs.first.click()
        card.click()
        expect(page.locator("#cashier .v2board-select")).to_have_count(1)
        expect(page.locator("#cashier h1")).to_contain_text("0.00")
        del plans[0]["month_price"]
        page.reload()
        expect(page.get_by_text("No plans available in this category.")).to_be_visible()
        expect(page.locator("#cashier")).to_have_count(0)
        browser.close()


if __name__ == "__main__":
    main(sys.argv[1].rstrip("/"))
