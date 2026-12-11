// Tables and Files are tabs of the image set page, each item with a preview icon.
import { chromium } from "playwright-core";
const base = process.argv[2] ?? "http://127.0.0.1:8002";
const check = (ok, m) => { console.log(`${ok ? "ok  " : "FAIL"} - ${m}`); if (!ok) process.exitCode = 1; };
const drop = (id) =>
  page.evaluate(async (id) => {
    const csrf = (await (await fetch("/api/v2/auth/me")).json()).csrf_token;
    await fetch(`/api/v2/tables/${id}`, { method: "DELETE", headers: { "x-csrf-token": csrf } });
  }, id);
const browser = await chromium.launch({ executablePath: process.env.CHROME ?? "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome", headless: true });
const page = await (await browser.newContext()).newPage();
await page.goto(base);
await page.waitForSelector("form.login");
await page.fill('input[autocomplete="username"]', "rt_teamadmin");
await page.fill('input[type="password"]', "rust-test-pw");
await page.click("button.primary");
await page.waitForSelector(".topbar");
await page.goto(base + "/sets/1");
await page.click('[data-testid="tab-tables"]');
await page.waitForSelector('[data-testid="tables-panel"]');
check(page.url().includes("tab=tables"), "the Tables tab is in the URL");
check((await page.locator('[data-testid="table-open"]').count()) === (await page.locator('[data-testid="table-preview"]').count()), "every table has a preview icon");
// drop a CSV file on the tables tab
const before = (await (await page.request.get(base + "/api/v2/image-sets/1/tables")).json()).items.length;
await page.evaluate(() => {
  const dt = new DataTransfer();
  dt.items.add(new File(["a;b\n1;2\n3;4\n"], "dropped.csv", { type: "text/csv" }));
  const el = document.querySelector('[data-testid="tables-panel"]');
  el.dispatchEvent(new DragEvent("dragover", { dataTransfer: dt, bubbles: true, cancelable: true }));
  el.dispatchEvent(new DragEvent("drop", { dataTransfer: dt, bubbles: true, cancelable: true }));
});
await page.waitForSelector('[data-testid="te-table"]');
check(true, "a dropped CSV opens as a new table");
check((await page.locator('[data-testid="te-table"] thead th').allTextContents()).join("").includes("b"), "its header came from the file (; delimiter)");
const tid = page.url().split("/").pop();
await page.goto(base + "/sets/1?tab=tables");
await page.waitForSelector('[data-testid="table-open"]');
await page.waitForFunction((n) => document.querySelectorAll('[data-testid="table-open"]').length === n, before + 1, { timeout: 5000 }).catch(() => {});
check((await page.locator('[data-testid="table-open"]').count()) === before + 1 && (await page.locator('[data-testid="table-preview"]').count()) === before + 1, "it shows in the list with a preview");
await drop(tid);
await page.click('[data-testid="tab-files"]');
await page.waitForSelector('[data-testid="files-panel"]');
check((await page.locator('[data-testid="file-open"]').count()) === (await page.locator('[data-testid="file-preview"]').count()), "every file has a preview icon");
const mk = page.locator('[data-testid="file-make-table"]');
if ((await mk.count()) > 0) {
  await mk.first().click();
  await page.waitForSelector('[data-testid="te-table"]');
  check(true, "a CSV file of the Files tab becomes a table");
  const id = page.url().split("/").pop();
  await drop(id);
} else console.log("(no CSV file in the set: make-table not exercised)");
// the upload selector: a dropped CSV becomes a table when the choice is "become a table"
await page.goto(base + "/sets/1");
await page.waitForSelector('[data-testid="csv-mode"]');
await page.selectOption('[data-testid="csv-mode"]', "table");
const before2 = (await (await page.request.get(base + "/api/v2/image-sets/1/tables")).json()).items.length;
await page.setInputFiles('input[type="file"]', { name: "uploaded.csv", mimeType: "text/csv", buffer: Buffer.from("x,y\n1,2\n") });
await page.waitForSelector('[data-testid="csv-note"]');
const after = (await (await page.request.get(base + "/api/v2/image-sets/1/tables")).json()).items;
check(after.length === before2 + 1, "an uploaded CSV becomes a table (selector: become a table)");
for (const t of after.filter((t) => t.name === "uploaded")) await drop(t.id);
console.log("tables:", await page.locator('[data-testid="table-open"]').count(), "files:", await page.locator('[data-testid="file-open"]').count());
await browser.close();
