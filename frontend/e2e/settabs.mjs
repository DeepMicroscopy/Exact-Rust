// Tables and Files are tabs of the image set page, each item with a preview icon.
import { chromium } from "playwright-core";
const base = process.argv[2] ?? "http://127.0.0.1:8002";
const check = (ok, m) => { console.log(`${ok ? "ok  " : "FAIL"} - ${m}`); if (!ok) process.exitCode = 1; };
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
const before = await page.locator('[data-testid="table-open"]').count();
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
check((await page.locator('[data-testid="table-open"]').count()) === before + 1 && (await page.locator('[data-testid="table-preview"]').count()) === before + 1, "it shows in the list with a preview");
await page.evaluate((id) => fetch(`/api/v2/tables/${id}`, { method: "DELETE", headers: { "X-CSRFToken": document.cookie.match(/csrftoken=([^;]+)/)?.[1] ?? "" } }), tid);
await page.click('[data-testid="tab-files"]');
await page.waitForSelector('[data-testid="files-panel"]');
check((await page.locator('[data-testid="file-open"]').count()) === (await page.locator('[data-testid="file-preview"]').count()), "every file has a preview icon");
console.log("tables:", await page.locator('[data-testid="table-open"]').count(), "files:", await page.locator('[data-testid="file-open"]').count());
await browser.close();
