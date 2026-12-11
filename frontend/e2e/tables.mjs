// Tables of an image set: create, edit, save versions, history and restore, import, references, filter, export links.
// Usage: node e2e/tables.mjs [baseUrl] (env: CHROME, SHOTS=dir)
import { chromium } from "playwright-core";
import { writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

const base = process.argv[2] ?? "http://127.0.0.1:8002";
const chrome = process.env.CHROME ?? "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome";
const browser = await chromium.launch({ executablePath: chrome, headless: true });
const errors = [];
const check = (cond, msg) => {
  if (!cond) throw new Error("FAILED: " + msg);
  console.log("ok  -", msg);
};
let tableId = null;
let page;
try {
  page = await (await browser.newContext({ viewport: { width: 1400, height: 900 }, acceptDownloads: true })).newPage();
  page.on("pageerror", (e) => errors.push(String(e)));
  page.on("console", (m) => m.type() === "error" && !/401|404/.test(m.text()) && errors.push(m.text()));
  await page.goto(base);
  await page.waitForSelector("form.login");
  await page.fill('input[autocomplete="username"]', "rt_teamadmin");
  await page.fill('input[type="password"]', "rust-test-pw");
  await page.click("button.primary");
  await page.waitForSelector(".topbar");
  await page.goto(base + "/sets/1");
  await page.click('[data-testid="tab-tables"]');
  await page.click('[data-testid="table-new"]');
  await page.fill('[data-testid="table-name"]', "E2E scores");
  await page.click('[data-testid="table-create"]');
  await page.waitForSelector('[data-testid="te-empty"]');
  tableId = Number(page.url().split("/").pop());
  check(true, "a new table is empty and opens in the editor");
  await page.click('[data-testid="te-start"]');
  await page.waitForSelector('[data-testid="te-table"]');
  check((await page.locator('[data-testid="te-table"] tbody tr').count()) === 5, "it starts with 5 rows");
  // type into cells: select the first cell, type, Tab, type, Enter
  const cell = (r, c) => page.locator(`td[data-r="${r}"][data-c="${c}"]`);
  await cell(0, 0).click();
  await page.keyboard.type("Alice");
  await page.keyboard.press("Tab");
  await page.keyboard.type("7");
  await page.keyboard.press("Enter");
  await cell(1, 0).click();
  await page.keyboard.type("Bob");
  await page.keyboard.press("Tab");
  await page.keyboard.type("9");
  await page.keyboard.press("Enter");
  check((await cell(0, 1).innerText()) === "7" && (await cell(1, 0).innerText()) === "Bob", "typing fills cells; Tab and Enter move on");
  // Escape cancels
  await cell(2, 0).dblclick();
  await page.keyboard.type("nope");
  await page.keyboard.press("Escape");
  check((await cell(2, 0).innerText()).trim() === "", "Escape drops the text typed into a cell");
  // rename a header
  await page.locator("th .te-hd-text", { hasText: "Col 1" }).dblclick();
  await page.keyboard.type("Name");
  await page.keyboard.press("Enter");
  check((await page.locator("th .te-hd-text").first().innerText()) === "Name", "a header is renamed by double-click");
  check(await page.locator('[data-testid="te-dirty"]').isVisible(), "the editor shows unsaved changes");
  await page.click('[data-testid="te-save"]');
  await page.fill('[data-testid="te-comment"]', "first scores");
  await page.click('[data-testid="te-save-confirm"]');
  await page.waitForFunction(() => /version 1/.test(document.querySelector('[data-testid="te-version"]').textContent));
  check(true, "Save makes version 1");
  // a second version
  await cell(0, 1).dblclick();
  await page.keyboard.press("Control+A");
  await page.keyboard.type("8");
  await page.keyboard.press("Enter");
  await page.click('[data-testid="te-save"]');
  await page.fill('[data-testid="te-comment"]', "corrected");
  await page.click('[data-testid="te-save-confirm"]');
  await page.waitForFunction(() => /version 2/.test(document.querySelector('[data-testid="te-version"]').textContent));
  // history
  await page.click('[data-testid="te-history"]');
  await page.waitForSelector('[data-testid="te-version-row"]');
  check((await page.locator('[data-testid="te-version-row"]').count()) === 2, "the history lists both versions");
  await page.locator('[data-testid="te-version-row"]', { hasText: "Version 1" }).click();
  await page.waitForFunction(() => /viewing version 1/.test(document.querySelector('[data-testid="te-version"]').textContent));
  check((await cell(0, 1).innerText()) === "7", "an old version shows its own values");
  check(!(await page.locator('[data-testid="te-save"]').count()), "an old version cannot be edited");
  await page.click('[data-testid="te-restore"]');
  check((await cell(0, 1).innerText()) === "7" && (await page.locator('[data-testid="te-save"]').count()) === 1, "restoring puts it back into the editor");
  await page.click('[data-testid="te-save"]');
  await page.fill('[data-testid="te-comment"]', "back to 7");
  await page.click('[data-testid="te-save-confirm"]');
  await page.waitForFunction(() => /version 3/.test(document.querySelector('[data-testid="te-version"]').textContent));
  const v2 = await page.evaluate(async (id) => (await (await fetch(`/api/v2/tables/${id}/versions/2`)).json()).csv, tableId);
  check(/Alice,8/.test(v2), "version 2 is still readable after later saves");
  await page.click('[data-testid="te-history"]');
  // filter
  await page.fill('input[aria-label="Filter Name"]', "bo");
  check((await page.locator('[data-testid="te-table"] tbody tr').count()) === 1, "a column filter narrows the rows");
  await page.fill('input[aria-label="Filter Name"]', "");
  // reference through the picker
  await cell(2, 0).click({ button: "right" });
  await page.getByRole("menuitem", { name: /Insert a reference/ }).click();
  await page.waitForSelector('[data-testid="te-ref-picker"]');
  await page.locator('[data-testid="te-ref-picker"] button', { hasText: "This image set" }).first().click();
  await page.waitForSelector(".te-ref-chip");
  // find an image by name (any part of it) in the picker
  const imgName = (await (await page.request.get(base + "/api/v2/images?limit=1&fields=id,name")).json()).items?.[0]?.name;
  if (imgName) {
    // a cell that already holds an image's name: the picker opens on it and proposes that image first
    await cell(3, 0).click();
    await page.keyboard.type(imgName);
    await page.keyboard.press("Enter");
    await cell(3, 0).click({ button: "right" });
    await page.getByRole("menuitem", { name: /Insert a reference/ }).click();
    check((await page.inputValue('[data-testid="te-ref-search"]')) === imgName, "the picker starts with the cell's text");
    await page.waitForSelector('[data-testid="te-ref-image"]');
    check(/^✓/.test((await page.locator('[data-testid="te-ref-image"]').first().innerText()).trim()), "the image with exactly that name is proposed first");
    await page.waitForSelector('[data-testid="te-ref-image"]');
    await page.locator('[data-testid="te-ref-image"]').first().click();
    check((await page.locator(".te-ref-chip").count()) >= 2, "an image found by name in the picker becomes a reference");
  }
  check(/Set:/.test(await page.locator(".te-ref-chip").first().innerText()), "a reference cell shows as a chip with the name behind it");
  // import
  const file = join(tmpdir(), "e2e-table.csv");
  writeFileSync(file, "sample;score\nx1;1\nx2;2\nx3;3\n");
  await page.click('[data-testid="te-import"]');
  await page.setInputFiles('[data-testid="te-import-file"]', file);
  await page.selectOption("#te-delim", ";");
  await page.waitForSelector('[data-testid="te-import-preview"]');
  await page.click('[data-testid="te-import-go"]');
  await page.waitForFunction(() => /version 4/.test(document.querySelector('[data-testid="te-version"]').textContent), null, { timeout: 15000 });
  check((await page.locator('[data-testid="te-table"] tbody tr').count()) === 3 && /sample/.test(await page.locator("th .te-hd-text").first().innerText()), "an imported CSV (with a semicolon) is a new version");
  // exports
  const dl = page.waitForEvent("download");
  await page.click('[data-testid="te-csv"]');
  check((await dl).suggestedFilename().endsWith(".csv"), "the CSV export downloads");
  const x = await page.evaluate(async (id) => { const r = await fetch(`/api/v2/tables/${id}/export.xlsx`); return [r.status, (await r.arrayBuffer()).byteLength]; }, tableId);
  check(x[0] === 200 && x[1] > 1000, "the XLSX export is served");
  if (process.env.SHOTS) await page.screenshot({ path: `${process.env.SHOTS}/table-editor.png` });
  check(!errors.length, "no page errors: " + errors.join(" / "));
  console.log("tables: all ok");
} finally {
  if (tableId && page) {
    await page.evaluate(async (id) => {
      const csrf = (await (await fetch("/api/v2/auth/me")).json()).csrf_token;
      await fetch(`/api/v2/tables/${id}`, { method: "DELETE", headers: { "x-csrf-token": csrf } });
    }, tableId).catch(() => undefined);
  }
  await browser.close();
}
