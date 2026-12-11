// A site admin looks at EXACT as another user (banner, back to the own account). Usage: node e2e/impersonate.mjs [baseUrl] (env: CHROME)
import { chromium } from "playwright-core";

const base = process.argv[2] ?? "http://127.0.0.1:8002";
const chrome = process.env.CHROME ?? "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome";
const browser = await chromium.launch({ executablePath: chrome, headless: true });
const check = (cond, msg) => {
  if (!cond) throw new Error("FAILED: " + msg);
  console.log("ok  -", msg);
};
try {
  const page = await (await browser.newContext({ viewport: { width: 1400, height: 900 } })).newPage();
  page.on("dialog", (d) => d.accept());
  await page.goto(base);
  await page.waitForSelector("form.login");
  await page.fill('input[autocomplete="username"]', "aubreville");
  await page.fill('input[type="password"]', "rust-test-pw");
  await page.click("button.primary");
  await page.waitForSelector(".topbar");
  const who = () => page.evaluate(async () => (await (await fetch("/api/v2/auth/me")).json()).username);
  check(!(await page.locator('[data-testid="impersonation-banner"]').count()), "no banner before");
  await page.goto(base + "/admin");
  await page.click('[role="tab"]:has-text("Users")');
  const row = page.locator("tr", { hasText: "rt_member" }).first();
  await row.locator('[data-testid="user-impersonate"]').click();
  await page.waitForSelector('[data-testid="impersonation-banner"]');
  check((await who()) === "rt_member", "after the switch the session is rt_member's");
  const banner = await page.locator('[data-testid="impersonation-banner"]').innerText();
  check(/rt_member/.test(banner) && /aubreville/.test(banner), "the banner names both accounts: " + banner.replace(/\s+/g, " "));
  await page.click('[data-testid="stop-impersonating"]');
  await page.waitForFunction(() => !document.querySelector('[data-testid="impersonation-banner"]'));
  check((await who()) === "aubreville", "back at the own account");
  console.log("impersonate: all ok");
} finally {
  await browser.close();
}
