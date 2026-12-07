"""Screenshots of the Angular UI, the look-and-feel baseline for the Leptos port (plan §4.1).

Runs in the Playwright image on the capture network after capture.py, against the same-origin backend.
The GitHub stand-in logs in as its default persona, dave, whom the contract never uses on that backend.
"""
from pathlib import Path

from playwright.sync_api import sync_playwright

BASE = "http://tabby"
OUT = Path("/baseline")
VIEWPORTS = {"desktop": {"width": 1280, "height": 800}, "mobile": {"width": 390, "height": 844}}


def shot(page, name, wait=1500, **kw):
    page.wait_for_timeout(wait)
    page.screenshot(path=str(OUT / f"{name}.png"), animations="disabled", **kw)
    print(f"  {name}.png")


def main():
    OUT.mkdir(parents=True, exist_ok=True)
    for f in OUT.glob("*.png"):
        f.unlink()
    with sync_playwright() as p:
        browser = p.chromium.launch()
        for label, viewport in VIEWPORTS.items():
            anon = browser.new_context(viewport=viewport, ignore_https_errors=True)
            page = anon.new_page()
            page.goto(f"{BASE}/login", wait_until="networkidle")
            shot(page, f"login-{label}")
            page.goto(f"{BASE}/", wait_until="networkidle")
            shot(page, f"app-anonymous-{label}")
            if label == "desktop":
                page.goto(f"{BASE}/about", wait_until="networkidle")
                shot(page, "about-desktop")
                page.goto(f"{BASE}/about/features", wait_until="networkidle")
                shot(page, "about-features-desktop")
            anon.close()

            ctx = browser.new_context(viewport=viewport, ignore_https_errors=True)
            page = ctx.new_page()
            page.goto(f"{BASE}/api/1/auth/social/login/github/")
            # Exactly the post-login redirect: a looser pattern matches the login URL itself
            page.wait_for_url(f"{BASE}/")
            # Not networkidle: the logged-in terminal frame can keep the network busy
            page.goto(f"{BASE}/", wait_until="load")
            # The terminal frame loads Tabby from app-dist and fades in
            shot(page, f"app-{label}", wait=5000)
            page.click("button[title='Manage configs']")
            shot(page, f"config-modal-{label}")
            page.keyboard.press("Escape")
            page.wait_for_timeout(500)
            page.click("button[title='Settings']")
            # The sync token differs on every run
            shot(page, f"settings-modal-{label}", mask=[page.locator("input.form-control")], full_page=True)
            ctx.close()
        browser.close()


if __name__ == "__main__":
    main()
