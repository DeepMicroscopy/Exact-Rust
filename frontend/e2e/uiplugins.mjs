// Team viewer plugins: the three examples run in the viewer, the settings dialog is made from the manifest, and a hostile plugin
// cannot get out of its box. Needs EXACT_UI_PLUGINS=1 on the server and a movie: node e2e/uiplugins.mjs [baseUrl] [folder with direct.mp4]
import { chromium } from "playwright-core";
import { readFileSync } from "node:fs";
const base = process.argv[2] ?? "http://127.0.0.1:8002";
const dir = process.argv[3] ?? process.env.VIDEOS;
const root = new URL("../../examples/ui-plugins/", import.meta.url).pathname;
const SET = 1;
const TEAM = 1;
const chrome = process.env.CHROME ?? "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome";
const browser = await chromium.launch({ executablePath: chrome, headless: true });
const check = (ok, m) => { console.log(`${ok ? "ok  " : "FAIL"} - ${m}`); if (!ok) process.exitCode = 1; };
const page = await (await browser.newContext({ viewport: { width: 1300, height: 850 } })).newPage();
const errors = [];
page.on("pageerror", (e) => errors.push(String(e)));
await page.goto(base);
await page.waitForSelector("form.login");
await page.fill('input[autocomplete="username"]', "aubreville");
await page.fill('input[type="password"]', "rust-test-pw");
await page.click("button.primary");
await page.waitForSelector(".topbar");
const api = (method, url, json) => page.evaluate(async ([method, url, json]) => {
  const csrf = (await (await fetch("/api/v2/auth/me")).json()).csrf_token;
  const r = await fetch(url, { method, headers: { "x-csrf-token": csrf, ...(json ? { "content-type": "application/json" } : {}) }, body: json ? JSON.stringify(json) : undefined });
  return { status: r.status, body: await r.json().catch(() => null) };
}, [method, url, json]);
const openMenu = async () => { if (!(await page.locator('[data-testid="plugins-menu"]').count())) await page.click('[data-testid="plugins-button"]'); };
const tag = Date.now().toString(36);
const movie = `e2e-${tag}-cle.mp4`;
for (const p of (await api("GET", `/api/v2/teams/${TEAM}/ui-plugins`)).body?.items ?? []) if (p.key.startsWith("e2e-")) await api("DELETE", `/api/v2/ui-plugins/${p.id}`); // left over from a run that broke off
const made = { image: null, tables: [], plugins: [] };
try {
  // a movie, a motion table, a table with data per slide
  await page.goto(`${base}/sets/${SET}`);
  await page.waitForSelector('input[type="file"]', { state: "attached" });
  await page.setInputFiles('input[type="file"]', [{ name: movie, mimeType: "video/mp4", buffer: readFileSync(`${dir}/direct.mp4`) }]);
  for (let k = 0; k < 120; k++) {
    const l = (await api("GET", `/api/v2/images?image_set=${SET}&fields=id,name&limit=500`)).body?.items ?? [];
    if (l.some((i) => i.name === movie)) break;
    await page.waitForTimeout(500);
  }
  const img = (await api("GET", `/api/v2/images?image_set=${SET}&fields=id,name&limit=500`)).body.items.find((i) => i.name === movie);
  if (!img) console.log("movie not found", movie);
  made.image = img.id;
  const frames = (await api("GET", `/api/v2/images/${img.id}?fields=frames`)).body.frames;
  const mk = async (name, csv) => {
    const t = (await api("POST", `/api/v2/image-sets/${SET}/tables`, { name })).body;
    made.tables.push(t.id);
    await api("PUT", `/api/v2/tables/${t.id}/data`, { csv });
  };
  const rows = ["frame;dx;dy;dz"];
  for (let i = 0; i < frames; i++) { const t = (i / Math.max(frames - 1, 1)) * 6.28; rows.push(`${i + 1};${(Math.cos(t) * 3).toFixed(3).replace(".", ",")};${(Math.sin(t) * 2).toFixed(3).replace(".", ",")};${Math.sin(2 * t).toFixed(3).replace(".", ",")}`); }
  await mk(`motion-${tag}`, rows.join("\n"));
  await mk(`clinical-${tag}`, `slide,patient,diagnosis\n${movie},P-017,Barrett\nother.svs,P-002,Normal`);
  const push = async (dirName, tweak) => {
    const manifest = JSON.parse(readFileSync(`${root}${dirName}/plugin.json`, "utf8"));
    manifest.key = `e2e-${tag}-${manifest.key}`.slice(0, 40);
    const r = await api("PUT", `/api/v2/teams/${TEAM}/ui-plugins`, { manifest: tweak ? tweak(manifest) : manifest, code: readFileSync(`${root}${dirName}/main.js`, "utf8") });
    check(r.status === 200, `plugin ${dirName} uploaded`);
    made.plugins.push(r.body.id);
    return r.body;
  };
  const arrow = await push("cle-motion-arrow");
  const clinical = await push("image-table");
  const evil = await (async () => {
    const r = await api("PUT", `/api/v2/teams/${TEAM}/ui-plugins`, {
      manifest: { key: `e2e-${tag}-evil`, name: "Evil", version: "1", permissions: [], surfaces: [{ id: "p", width: 400, height: 300 }] },
      code: `
        const out = [];
        const t = async (n, f) => { try { await f(); out.push(n + ": ALLOWED"); } catch (e) { out.push(n + ": blocked"); } };
        (async () => {
          await t("fetch", async () => { const r = await fetch("/api/v2/auth/me"); if (!r.ok) throw 0; });
          await t("xhr-origin", () => new Promise((res, rej) => { const x = new XMLHttpRequest(); x.open("GET", location.origin + "/api/v2/auth/me"); x.onload = () => (x.status === 200 ? res() : rej()); x.onerror = rej; x.send(); }));
          await t("parent-dom", async () => { void window.parent.document.body; });
          await t("top-location", async () => { window.top.location.href = "https://example.org/"; await new Promise((r) => setTimeout(r, 200)); throw 0; });
          await t("storage", async () => { localStorage.setItem("a", "b"); });
          await t("cookie", async () => { if (document.cookie) return; throw 0; });
          await t("image-beacon", () => new Promise((res, rej) => { const i = new Image(); i.onload = res; i.onerror = rej; i.src = "https://example.org/x.png"; }));
          await t("tables-without-permission", async () => { await exact.tables.list(); });
          await t("popup", async () => { if (!window.open("https://example.org")) throw 0; });
          await t("form", async () => { const f = document.createElement("form"); f.action = "https://example.org"; document.body.append(f); f.submit(); throw 0; });
          document.body.setAttribute("data-done", "1");
          document.body.innerHTML = "<pre id=r>" + out.join("\\n") + "</pre>";
        })();`,
    });
    check(r.status === 200, "hostile plugin uploaded");
    made.plugins.push(r.body.id);
    return r.body;
  })();

  // a manifest with an unknown permission is refused
  const bad = await api("PUT", `/api/v2/teams/${TEAM}/ui-plugins`, { manifest: { key: "x", name: "x", version: "1", permissions: ["network"], surfaces: [{ id: "a" }] }, code: "" });
  check(bad.status === 400, "an unknown permission is refused");
  // someone outside the team cannot upload
  const frameUrl = `/plugin-frame/${arrow.id}?image=${img.id}&surface=arrow`;
  const head = await page.evaluate(async (u) => { const r = await fetch(u); return { csp: r.headers.get("content-security-policy"), status: r.status }; }, frameUrl);
  check(head.status === 200 && /connect-src 'none'/.test(head.csp) && /^sandbox allow-scripts;/.test(head.csp), "the frame page has a CSP with sandbox and no connect-src");

  // the administration: the code of an uploaded plugin can be read and downloaded
  await page.goto(`${base}/admin`);
  await page.waitForSelector(`[data-testid="plugin-code-${arrow.key}"]`);
  await page.click(`[data-testid="plugin-code-${arrow.key}"]`);
  await page.waitForFunction(() => /Scene3D/.test(document.querySelector('[data-testid="plugin-code"]')?.textContent ?? ""));
  check(true, "the admin can read the code of an uploaded plugin");
  const [dl] = await Promise.all([page.waitForEvent("download"), page.click('[data-testid="plugin-download"]')]);
  check(dl.suggestedFilename() === "main.js" && readFileSync(await dl.path(), "utf8") === readFileSync(`${root}cle-motion-arrow/main.js`, "utf8"), "and download it, byte for byte");
  await page.keyboard.press("Escape");

  // open the viewer; plugins are listed but not on
  await page.goto(`${base}/images/${img.id}`);
  await page.waitForSelector('[data-testid="plugins-button"]', { timeout: 30000 });
  check(true, "the Plugins button is there");
  await page.click('[data-testid="plugins-button"]');
  check((await page.locator(".plugin-row").count()) >= 3, "the menu lists the plugins of the team");
  check((await page.locator(".float-panel.plugin-panel").count()) === 0, "nothing runs before the user switches it on");

  // switching on asks first, then the panel appears
  await page.click(`[data-testid="plugin-toggle-${arrow.key}"]`);
  await page.waitForSelector('[data-testid="plugin-allow"]');
  check(true, "the consent dialog is shown");
  check(/cannot use the network/.test(await page.locator(".modal").innerText()), "it says what the box can and cannot do");
  await page.click('[data-testid="plugin-allow"]');
  await page.waitForSelector(".float-panel.plugin-panel iframe");
  const fl = page.frameLocator(".float-panel.plugin-panel iframe");
  await fl.locator(".msg").first().waitFor();
  check(/Choose the motion table/.test(await fl.locator("body").innerText()), "without settings the plugin asks for them");

  // the settings dialog is made from the manifest
  await fl.locator("button", { hasText: "Settings…" }).click();
  await page.waitForSelector('[data-testid="plugin-settings-save"]');
  const labels = await page.locator(".modal .field").allInnerTexts();
  check(labels.length >= 10, `the dialog has a field per setting (${labels.length})`);
  const selects = page.locator(".modal select");
  await selects.nth(0).selectOption(`motion-${tag}`);
  await page.waitForFunction(() => document.querySelectorAll(".modal select")[1]?.querySelectorAll("option").length > 1);
  for (const [i, col] of [[1, "frame"], [2, "dx"], [3, "dy"], [4, "dz"]]) await selects.nth(i).selectOption(col);
  await page.click('[data-testid="plugin-settings-save"]');
  await fl.locator("canvas").first().waitFor({ timeout: 15000 });
  check(true, "with the settings the arrow is drawn");
  const sig = () => fl.locator("canvas").first().evaluate((c) => { const d = c.getContext("2d").getImageData(0, 0, c.width, c.height).data; let h = 0; for (let i = 0; i < d.length; i += 4) h = (h * 31 + d[i] + d[i + 1] * 3 + d[i + 2] * 7 + d[i + 3]) | 0; return h; });
  const s1 = await sig();
  check((await fl.locator("body").innerText()).includes("speed"), "speed and direction are shown");

  // another frame: the arrow changes
  await page.goto(`${base}/images/${img.id}?frame=${Math.floor(frames / 3)}`);
  await page.waitForSelector(".float-panel.plugin-panel iframe");
  const fl2 = page.frameLocator(".float-panel.plugin-panel iframe");
  await fl2.locator("canvas").first().waitFor({ timeout: 15000 });
  const s2 = await fl2.locator("canvas").first().evaluate((c) => { const d = c.getContext("2d").getImageData(0, 0, c.width, c.height).data; let h = 0; for (let i = 0; i < d.length; i += 4) h = (h * 31 + d[i] + d[i + 1] * 3 + d[i + 2] * 7 + d[i + 3]) | 0; return h; });
  check(s1 !== s2, "the arrow is different on another frame");
  await page.screenshot({ path: process.env.SHOT ?? "/tmp/uiplugins.png" });

  // the table plugin: switch on, choose table and column in the dialog, see the row of this image
  await openMenu();
  await page.click(`[data-testid="plugin-toggle-${clinical.key}"]`);
  await page.click('[data-testid="plugin-allow"]');
  await page.waitForFunction(() => document.querySelectorAll(".float-panel.plugin-panel iframe").length === 2);
  await openMenu();
  await page.locator(`.plugin-row:has([data-testid="plugin-toggle-${clinical.key}"]) button`).click();
  const sel2 = page.locator(".modal select");
  await sel2.nth(0).selectOption(`clinical-${tag}`);
  await page.waitForFunction(() => document.querySelectorAll(".modal select")[1]?.querySelectorAll("option").length > 1);
  await sel2.nth(1).selectOption("slide");
  await page.click('[data-testid="plugin-settings-save"]');
  const card = page.frameLocator('iframe[title^="Image data"]');
  await card.locator(".kv").waitFor({ timeout: 15000 });
  const kv = await card.locator("body").innerText();
  check(/P-017/.test(kv) && /Barrett/.test(kv) && !/P-002/.test(kv), "the row of the open image is shown, not the others");

  // the hostile plugin: everything is blocked
  await openMenu();
  await page.click(`[data-testid="plugin-toggle-${evil.key}"]`);
  await page.click('[data-testid="plugin-allow"]');
  await page.waitForFunction(() => document.querySelectorAll(".float-panel.plugin-panel iframe").length === 3);
  const ev = page.frameLocator('iframe[title^="Evil"]');
  await ev.locator("#r").waitFor({ timeout: 15000 });
  const result = await ev.locator("#r").innerText();
  console.log(result.split("\n").map((l) => "      " + l).join("\n"));
  check(!/ALLOWED/.test(result) && result.split("\n").length >= 10, "every attempt of the hostile plugin was blocked");
  check(!page.url().includes("example.org"), "the page was not navigated away");
  check(errors.length === 0, `no page errors ${errors.join(" | ")}`);
} finally {
  for (const id of made.plugins) await api("DELETE", `/api/v2/ui-plugins/${id}`);
  for (const id of made.tables) await api("DELETE", `/api/v2/tables/${id}`);
  if (made.image) await api("DELETE", `/api/v2/images/${made.image}`);
  await browser.close();
}
