// The "i" button in the viewer's top bar shows what the file says about the image. Usage: node e2e/imageinfo.mjs [baseUrl] (env: CHROME, SHOTS=dir, IMAGE=<id>)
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
  await page.goto(base);
  await page.waitForSelector("form.login");
  await page.fill('input[autocomplete="username"]', "aubreville");
  await page.fill('input[type="password"]', "rust-test-pw");
  await page.click("button.primary");
  await page.waitForSelector(".cards .card");
  const id = process.env.IMAGE ?? (await page.evaluate(async () => (await (await fetch("/api/v2/images?fields=id&limit=1")).json()).items[0].id));
  await page.goto(`${base}/images/${id}`);
  await page.waitForSelector('[data-testid="image-info"]');
  check(true, "the viewer has an information button");
  await page.click('[data-testid="image-info"]');
  await page.waitForSelector('[data-testid="info-summary"]');
  const text = await page.locator('[data-testid="info-summary"]').innerText();
  check(/Size/.test(text) && /Pyramid levels/.test(text), "the summary names size and levels: " + text.replace(/\n+/g, " | ").slice(0, 160));
  if (process.env.SHOTS) await page.screenshot({ path: `${process.env.SHOTS}/image-info.png` });
  await page.keyboard.press("Escape");
  await page.waitForSelector('[data-testid="info-summary"]', { state: "detached" });
  check(true, "Escape closes it");
} finally {
  await browser.close();
}
