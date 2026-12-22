// End-to-end test of "Paint on: Empty areas | Anywhere" and the + / − of the brush size in the 3D segmentation tools.
// Usage: node e2e/seg3d-empty.mjs [baseUrl]
import { chromium } from "playwright-core";

const base = process.argv[2] ?? "http://127.0.0.1:8002";
const chrome = process.env.CHROME ?? "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome";
const IMAGE = 80, SET = 1, PRODUCT = 2;
const browser = await chromium.launch({ executablePath: chrome, headless: true });
const check = (cond, msg) => {
  if (!cond) throw new Error("FAILED: " + msg);
  console.log("ok  -", msg);
};
const waitFor = async (fn, msg, ms = 15000) => {
  const t0 = Date.now();
  for (;;) {
    const v = await fn();
    if (v) return v;
    if (Date.now() - t0 > ms) throw new Error("FAILED (timeout): " + msg);
    await new Promise((r) => setTimeout(r, 120));
  }
};
const login = async (context, user) => {
  const page = await context.newPage();
  await page.goto(base);
  await page.waitForSelector("form.login");
  await page.fill('input[autocomplete="username"]', user);
  await page.fill('input[type="password"]', "rust-test-pw");
  await page.click("button.primary");
  await page.waitForSelector(".cards .card");
  return page;
};
const apiCall = (page, method, url, body) =>
  page.evaluate(
    async ([method, url, body]) => {
      const csrf = (await (await fetch("/api/v2/auth/me")).json()).csrf_token;
      const r = await fetch(url, { method, headers: { "x-csrf-token": csrf, ...(body ? { "content-type": "application/json" } : {}) }, body: body ? JSON.stringify(body) : undefined });
      return { status: r.status, body: r.status === 204 ? null : await r.json().catch(() => null) };
    },
    [method, url, body ?? null],
  );

const root = await login(await browser.newContext(), "aubreville");
const types = [];
try {
  await apiCall(root, "PUT", `/api/v2/image-sets/${SET}/products/${PRODUCT}`);
  const have = Object.fromEntries(((await apiCall(root, "GET", `/api/v2/products/${PRODUCT}/annotation-types`)).body.items).map((t) => [t.name, t.id]));
  for (const [name, color] of [["e2e-liver", "#cc3333"], ["e2e-spleen", "#3366cc"]]) {
    const r = have[name] ? { status: 200, body: { id: have[name] } } : await apiCall(root, "POST", "/api/v2/annotation-types", { name, vector_type: 8, product: PRODUCT, color_code: color, seg_group: "organs" });
    check(r.status === 200 || r.status === 201, `type ${name} exists`);
    types.push(r.body.id);
  }
  const [tA, tB] = types;
  // the masks of earlier runs are gone
  for (const t of types) for (const a of (await apiCall(root, "GET", `/api/v2/annotations?image=${IMAGE}&deleted=false&annotation_type=${t}&limit=5`)).body?.items ?? []) await apiCall(root, "DELETE", `/api/v2/annotations/${a.id}`);
  const ctx = await browser.newContext({ viewport: { width: 1500, height: 900 } });
  await ctx.addInitScript(() => localStorage.setItem("exact.seg3d.view", "full"));
  const page = await login(ctx, "rt_teamadmin");
  await page.goto(`${base}/images/${IMAGE}/planes`);
  for (const n of ["axial", "coronal", "sagittal"]) await page.waitForSelector(`[data-testid="mpr-${n}"] canvas`);
  await page.waitForSelector('.dropdown[data-name="segment"] .trigger');
  const trigger = page.locator('.dropdown[data-name="segment"] .trigger');
  const pickType = async (t) => {
    if ((await page.locator(".dd-pop").count()) === 0) await trigger.click();
    await page.waitForSelector(".dd-pop");
    await page.locator(`.dd-row[data-id="${t}"] .dd-item`).click();
  };
  const maskId = async (t) => ((await apiCall(root, "GET", `/api/v2/annotations?image=${IMAGE}&deleted=false&annotation_type=${t}&limit=5`)).body.items[0] ?? {}).id;
  const count = async (t) => {
    const id = await maskId(t);
    return id ? (await apiCall(root, "GET", `/api/v2/segmentation/${id}/volume`)).body.count : 0;
  };
  await pickType(tA);
  await page.waitForSelector(".seg3d-panel");
  await waitFor(async () => (await page.locator('[data-testid="mask-overlay"]').count()) === 3, "the mask of A is on all three planes");
  const box = await page.locator('[data-testid="mpr-axial"]').boundingBox();
  const at = (fx, fy) => [box.x + box.width * fx, box.y + box.height * fy];
  const stroke = async (from, to) => {
    await page.mouse.move(...from);
    await page.mouse.down();
    await page.mouse.move(...to, { steps: 8 });
    await page.mouse.up();
  };
  check((await page.locator('[data-testid="seg3d-anywhere"]').getAttribute("aria-pressed")) === "true", "the default is: paint anywhere");
  await stroke(at(0.4, 0.5), at(0.5, 0.5));
  await waitFor(async () => (await count(tA)) > 50, "painting A makes a mask");
  const nA = await count(tA);

  // brush size: + and − change it
  const sizeText = () => page.locator('[data-testid="seg3d-size"]').locator("xpath=following-sibling::output[1]").innerText();
  const s0 = parseFloat(await sizeText());
  await page.locator('[data-testid="seg3d-size-plus"]').click();
  await page.locator('[data-testid="seg3d-size-plus"]').click();
  const s1 = parseFloat(await sizeText());
  check(s1 > s0, `+ makes the brush larger (${s0} -> ${s1})`);
  await page.locator('[data-testid="seg3d-size-minus"]').click();
  check(parseFloat(await sizeText()) < s1, "− makes it smaller");
  for (let i = 0; i < 4; i++) await page.locator('[data-testid="seg3d-size-minus"]').click(); // thinner than A, so a stroke along A stays inside it
  check(parseFloat(await sizeText()) < s0, "...and further down");

  // B in "Empty areas": over A nothing is painted, beside A it is
  await pickType(tB);
  await page.waitForSelector('[data-testid="seg3d-only-empty"]');
  await page.locator('[data-testid="seg3d-only-empty"]').click();
  check((await page.locator('[data-testid="seg3d-only-empty"]').getAttribute("aria-pressed")) === "true", "Empty areas is switched on");
  await stroke(at(0.4, 0.5), at(0.5, 0.5));
  await page.waitForTimeout(1500);
  check((await count(tB)) === 0, `painting B right over A paints nothing (B ${await count(tB)})`);
  check((await count(tA)) === nA, "...and A is untouched");
  await stroke(at(0.45, 0.5), at(0.62, 0.5)); // half over A, half beside it
  await waitFor(async () => (await count(tB)) > 20, "the part beside A is painted");
  check((await count(tA)) === nA, "A lost nothing although B and A are in one group");
  const nB = await count(tB);
  // subtracting works as ever, in B only
  await page.locator('[data-testid="seg3d-mode"]').click();
  await stroke(at(0.4, 0.5), at(0.65, 0.5));
  await waitFor(async () => (await count(tB)) < nB, "subtracting removes voxels of B");
  check((await count(tA)) === nA, "...and never those of A");
  await page.locator('[data-testid="seg3d-mode"]').click();
  // Anywhere: B takes voxels of A (same group)
  await page.locator('[data-testid="seg3d-anywhere"]').click();
  await stroke(at(0.4, 0.5), at(0.5, 0.5));
  await waitFor(async () => (await count(tA)) < nA, "with Anywhere, B paints over A (and takes its voxels, as the group says)");
  // the choice is remembered
  await page.locator('[data-testid="seg3d-only-empty"]').click();
  await page.reload();
  for (const n of ["axial"]) await page.waitForSelector(`[data-testid="mpr-${n}"] canvas`);
  await pickType(tB);
  await page.waitForSelector('[data-testid="seg3d-only-empty"]');
  check((await page.locator('[data-testid="seg3d-only-empty"]').getAttribute("aria-pressed")) === "true", "Empty areas is remembered");
  await page.locator('[data-testid="seg3d-anywhere"]').click();
} finally {
  for (const t of types) {
    const items = (await apiCall(root, "GET", `/api/v2/annotations?image=${IMAGE}&deleted=false&annotation_type=${t}&limit=5`)).body?.items ?? [];
    for (const a of items) await apiCall(root, "DELETE", `/api/v2/annotations/${a.id}`);
  }
  await browser.close();
}
console.log("done");
