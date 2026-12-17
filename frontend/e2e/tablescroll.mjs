// Tables: moving the selection with the arrow keys scrolls the grid; the header row and the row numbers stay visible.
import { chromium } from "playwright-core";
const base = process.argv[2] ?? "http://127.0.0.1:8002";
const chrome = process.env.CHROME ?? "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome";
const browser = await chromium.launch({ executablePath: chrome, headless: true });
const page = await (await browser.newContext({ viewport: { width: 1100, height: 700 } })).newPage();
const check = (ok, m) => { console.log(`${ok ? "ok  " : "FAIL"} - ${m}`); if (!ok) process.exitCode = 1; };
await page.goto(base);
await page.waitForSelector("form.login");
await page.fill('input[autocomplete="username"]', "rt_teamadmin");
await page.fill('input[type="password"]', "rust-test-pw");
await page.click("button.primary");
await page.waitForSelector(".topbar");
const csv = Array.from({ length: 101 }, (_, r) => Array.from({ length: 30 }, (_, c) => (r === 0 ? `col${c}` : `r${r}c${c}`)).join(",")).join("\n") + "\n";
const id = await page.evaluate(async (csv) => {
  const csrf = (await (await fetch("/api/v2/auth/me")).json()).csrf_token;
  const h = { "content-type": "application/json", "x-csrf-token": csrf };
  const t = await (await fetch("/api/v2/image-sets/1/tables", { method: "POST", headers: h, body: JSON.stringify({ name: "scroll test", description: "" }) })).json();
  await fetch(`/api/v2/tables/${t.id}/data`, { method: "PUT", headers: h, body: JSON.stringify({ csv, comment: "" }) });
  return t.id;
}, csv);
await page.goto(`${base}/tables/${id}`);
await page.waitForSelector('[data-testid="te-table"]');
const wrap = page.locator(".te-table-wrap");
const cell = (r, c) => page.locator(`td[data-r="${r}"][data-c="${c}"]`);
await cell(0, 0).click();
for (let i = 0; i < 29; i++) await page.keyboard.press("ArrowRight");
const geo = async () =>
  page.evaluate(() => {
    const w = document.querySelector(".te-table-wrap").getBoundingClientRect();
    const sel = document.querySelector("td.sel")?.getBoundingClientRect();
    const th = document.querySelector(".te-table thead th:not(.te-row-num)").getBoundingClientRect();
    const rn = document.querySelector(".te-table tbody .te-row-num").getBoundingClientRect();
    return { w: { l: w.left, t: w.top, r: w.right, b: w.bottom }, sel: sel && { l: sel.left, t: sel.top, r: sel.right, b: sel.bottom }, thTop: th.top, rnLeft: rn.left, scrollLeft: document.querySelector(".te-table-wrap").scrollLeft, scrollTop: document.querySelector(".te-table-wrap").scrollTop };
  });
let g = await geo();
check(g.scrollLeft > 0, "moving right scrolls the grid sideways");
check(g.sel && g.sel.r <= g.w.r + 1 && g.sel.l >= g.w.l + 40, "the selected cell is fully visible, right of the row numbers");
check(Math.abs(g.rnLeft - g.w.l) < 2, "the row numbers stay at the left edge");
for (let i = 0; i < 90; i++) await page.keyboard.press("ArrowDown");
g = await geo();
check(g.scrollTop > 0, "moving down scrolls the grid");
check(g.sel && g.sel.b <= g.w.b + 1 && g.sel.t >= g.w.t + 28, "the selected cell is visible below the header");
check(Math.abs(g.thTop - g.w.t) < 3, "the header row stays at the top edge");
for (let i = 0; i < 29; i++) await page.keyboard.press("ArrowLeft");
for (let i = 0; i < 90; i++) await page.keyboard.press("ArrowUp");
g = await geo();
check(g.scrollLeft === 0 && g.scrollTop === 0, "moving back scrolls back");
check(g.sel && g.sel.t >= g.w.t + 28 && g.sel.l >= g.w.l + 40, "the first cell is not hidden behind the header or the row numbers");
// a context menu at the bottom edge opens upwards, fully inside the window
await cell(0, 0).click();
for (let i = 0; i < 15; i++) await page.keyboard.press("ArrowDown");
const box = await page.locator("td.sel").boundingBox();
await page.mouse.click(box.x + 20, Math.min(box.y + 10, 695), { button: "right" });
const mb = await page.locator(".te-menu").boundingBox();
check(mb && mb.y >= 0 && mb.y + mb.height <= 700 && mb.x + mb.width <= 1100, "the context menu stays inside the window");
await page.keyboard.press("Escape");
await page.screenshot({ path: process.env.SHOT ?? "/tmp/tablescroll.png" });
await page.evaluate(async (id) => {
  const csrf = (await (await fetch("/api/v2/auth/me")).json()).csrf_token;
  await fetch(`/api/v2/tables/${id}`, { method: "DELETE", headers: { "x-csrf-token": csrf } });
}, id);
await browser.close();
