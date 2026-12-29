// Study mode: a team admin bundles annotations into a study, a participant reviews them blind (frame, popup of classes beside it,
// navigation back and forth, changing an answer, the summary). Usage: node e2e/study.mjs [baseUrl] (env: CHROME, SHOTS=dir)
import { chromium } from "playwright-core";

const base = process.argv[2] ?? "http://127.0.0.1:8002";
const chrome = process.env.CHROME ?? "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome";
const shots = process.env.SHOTS;
const browser = await chromium.launch({ executablePath: chrome, headless: true });
const errors = [];
const check = (cond, msg) => {
  if (!cond) throw new Error("FAILED: " + msg);
  console.log("ok  -", msg);
};
async function login(user) {
  const ctx = await browser.newContext({ viewport: { width: 1400, height: 900 } });
  const page = await ctx.newPage();
  page.on("pageerror", (e) => errors.push(String(e)));
  page.on("console", (m) => m.type() === "error" && !/401|409|404/.test(m.text()) && errors.push(m.text()));
  await page.goto(base);
  await page.waitForSelector("form.login");
  await page.fill('input[autocomplete="username"]', user);
  await page.fill('input[type="password"]', "rust-test-pw");
  await page.click("button.primary");
  await page.waitForSelector(".cards .card, .topbar");
  return page;
}
let studyId = null;
try {
  // ---- the administrator prepares the study
  const admin = await login("rt_teamadmin");
  await admin.goto(base + "/admin");
  await admin.click('[data-testid="tab-studies"]');
  await admin.click('[data-testid="study-new"]');
  await admin.waitForSelector('[data-testid="study-name"]');
  await admin.fill('[data-testid="study-name"]', "E2E consensus study");
  await admin.locator('[data-testid="study-sets"] label', { hasText: "Whole Slide Images" }).locator("input").check();
  await admin.waitForSelector('[data-testid="study-types"]');
  await admin.fill('[data-testid="study-sample"]', "6");
  await admin.waitForFunction(() => /6 items in the study/.test(document.querySelector('[data-testid="study-count"]')?.textContent ?? ""));
  check(true, "the preview counts the items of the chosen image sets and the sample");
  // experts are joined by default; the preview says how many annotations become how many items
  check(await admin.locator('[data-testid="study-merge-experts"]').isChecked(), "annotations of several experts are joined by default");
  check((await admin.locator('[data-testid="study-iou"]').inputValue()) === "0.5", "with an IoU threshold of 0.5");
  const info = await admin.locator('[data-testid="study-merge-info"]').innerText();
  check(/experts|nothing to join/.test(info), "the preview explains what joining does here: " + info.slice(0, 80));
  await admin.uncheck('[data-testid="study-merge-experts"]');
  check(await admin.locator('[data-testid="study-iou"]').isDisabled(), "the threshold is off when joining is off");
  await admin.check('[data-testid="study-merge-experts"]');
  check(await admin.locator('[data-testid="study-create"]').isDisabled(), "a study needs classes before it can be created");
  await admin.click('[data-testid="study-classes-from-types"]');
  check((await admin.locator('[data-testid="study-classes"] input[aria-label^="Class"]').count()) >= 2, "the classes can be taken from the annotation types");
  await admin.selectOption('[data-testid="study-context"]', "8");
  await admin.click('[data-testid="study-create"]');
  await admin.waitForSelector('[data-testid="study-detail"]');
  studyId = await admin.evaluate(async () => (await (await fetch("/api/v2/studies")).json())[0].id);
  check(/draft/.test(await admin.locator('[data-testid="study-status"]').innerText()), "the new study is a draft");
  await admin.selectOption('[data-testid="study-add-select"]', { label: "rt_member" });
  await admin.click('[data-testid="study-add"]');
  await admin.waitForSelector('[data-testid="study-participants"] td:has-text("rt_member")');
  await admin.click('[data-testid="study-status-button"]');
  await admin.waitForFunction(() => /open/.test(document.querySelector('[data-testid="study-status"]')?.textContent ?? ""));
  check(true, "the study is opened for its participant");

  // ---- the participant
  const user = await login("rt_member");
  await user.waitForSelector('[data-testid="studies-link"]');
  await user.click('[data-testid="studies-link"]');
  await user.waitForSelector('[data-testid="study-card"]');
  await user.click('[data-testid="study-card"]');
  await user.waitForSelector('[data-testid="study-popup"]');
  await user.waitForSelector('[data-testid="study-frame"]');
  const geometry = () =>
    user.evaluate(() => {
      const f = document.querySelector('[data-testid="study-frame"]')?.getBoundingClientRect();
      const p = document.querySelector('[data-testid="study-popup"]')?.getBoundingClientRect();
      const b = document.querySelector(".viewer-body")?.getBoundingClientRect();
      return f && p && b ? { f, p, b } : null;
    });
  await user.waitForFunction(() => document.querySelector('[data-testid="study-frame"]')?.getBoundingClientRect().width > 4, null, { timeout: 30000 });
  await user.waitForTimeout(800);
  let g = await geometry();
  check(g && g.p.left >= g.f.right - 1 || g.p.right <= g.f.left + 1 || g.p.top >= g.f.bottom - 1 || g.p.bottom <= g.f.top + 1, "the popup sits beside the frame, not over it");
  check(g.p.left >= g.b.left && g.p.right <= g.b.right && g.p.top >= g.b.top && g.p.bottom <= g.b.bottom, "and inside the viewer");
  check(Math.abs(g.f.top - g.p.top) < 40 || g.p.top >= g.f.bottom || g.p.bottom <= g.f.top, "aligned with the frame");
  if (shots) await user.screenshot({ path: `${shots}/study-1.png` });
  const text = async () => (await user.locator('[data-testid="study-count"]').innerText()).replace(/\s+/g, " ");
  check(/Item 1 \/ 6/.test(await text()), "it starts at the first item: " + (await text()));
  // blind: nothing of the annotation but the box
  const item = await user.evaluate(async (id) => (await (await fetch(`/api/v2/study-runs/${id}/items/0`)).json()), studyId);
  check(!("annotation_type" in item) && !("user" in item) && !("annotation" in item) && !("vector" in item), "the item sent to the participant has no class, author or annotation id: " + Object.keys(item).join(","));
  // answer with the keyboard: it moves on
  await user.keyboard.press("1");
  await user.waitForFunction(() => /Item 2 \/ 6/.test(document.querySelector('[data-testid="study-count"]').textContent));
  check(true, "a class key answers and moves to the next item");
  await user.locator('[data-testid="study-class-2"]').click();
  await user.waitForFunction(() => /Item 3 \/ 6/.test(document.querySelector('[data-testid="study-count"]').textContent));
  // back and change
  await user.click('[data-testid="study-prev"]');
  await user.waitForFunction(() => /Item 2 \/ 6/.test(document.querySelector('[data-testid="study-count"]').textContent));
  check(await user.locator('[data-testid="study-class-2"]').getAttribute("aria-pressed") === "true", "going back shows the answer given");
  await user.locator('[data-testid="study-class-1"]').click();
  await user.waitForFunction(() => document.querySelector('[data-testid="study-class-1"]').getAttribute("aria-pressed") === "true");
  await user.waitForTimeout(400);
  check(/Item 2 \/ 6/.test(await text()), "changing an answer stays on the item");
  const stored = await user.evaluate(async (id) => (await (await fetch(`/api/v2/study-runs/${id}`)).json()).answers, studyId);
  check(stored.filter(Boolean).length === 2 && stored[1] === stored[0], "the changed answer is saved: " + JSON.stringify(stored));
  // to the end
  await user.click('[data-testid="study-open"]');
  await user.waitForFunction(() => /Item 3 \/ 6/.test(document.querySelector('[data-testid="study-count"]').textContent));
  for (let i = 0; i < 4; i++) {
    await user.keyboard.press("2");
    await user.waitForTimeout(450);
  }
  await user.waitForSelector('[data-testid="study-summary"]');
  check(/6 of 6 answered/.test(await user.locator('[data-testid="study-summary"]').innerText()), "after the last answer a summary shows 6 of 6");
  if (shots) await user.screenshot({ path: `${shots}/study-summary.png` });
  await user.click('[data-testid="study-finish"]');
  await user.waitForFunction(() => /Thank you/.test(document.querySelector('[data-testid="study-summary"]')?.textContent ?? ""));
  check(true, "finishing thanks the participant");

  // ---- answers for the administrator
  const votes = await admin.evaluate(async (id) => (await (await fetch(`/api/v2/studies/${id}/votes`)).json()).items.filter((i) => i.votes.rt_member).length, studyId);
  check(votes === 6, "the administrator has the 6 answers of the participant");
  check(!errors.length, "no page errors: " + errors.join(" / "));
  console.log("study: all ok");
} finally {
  if (studyId) {
    try {
      const page = await login("rt_teamadmin");
      await page.evaluate(async (id) => {
        const csrf = (await (await fetch("/api/v2/auth/me")).json()).csrf_token;
        await fetch(`/api/v2/studies/${id}`, { method: "DELETE", headers: { "x-csrf-token": csrf } });
      }, studyId);
    } catch {}
  }
  await browser.close();
}
