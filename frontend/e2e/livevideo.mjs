// A gray time series (Cellvizio MKT) is encoded to H.264 by the server in groups and played with WebCodecs onto a canvas over the image.
// The test file (scripts/make-test-mkt.py) carries its frame number as the length of a white bar (rows 40-51) in every frame, so the
// test can read which frame a picture really is. node e2e/livevideo.mjs [baseUrl]
import { chromium } from "playwright-core";
import { execFileSync } from "node:child_process";
import { mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
const base = process.argv[2] ?? "http://127.0.0.1:8002";
const SET = 1;
const N = 168; // 7 groups of 24
const FPS = 12;
const chrome = process.env.CHROME ?? "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome";
const tmp = mkdtempSync(join(tmpdir(), "exact-live-"));
const name = `e2e-${Date.now().toString(36)}-live.mkt`;
execFileSync("python3", [new URL("../../scripts/make-test-mkt.py", import.meta.url).pathname, join(tmp, name), String(N), "570", String(FPS)], { stdio: "ignore" });
const browser = await chromium.launch({ executablePath: chrome, headless: true });
const check = (ok, m) => { console.log(`${ok ? "ok  " : "FAIL"} - ${m}`); if (!ok) process.exitCode = 1; };
const errors = [];
const page = await (await browser.newContext({ viewport: { width: 1300, height: 850 } })).newPage();
page.on("pageerror", (e) => errors.push(String(e)));
await page.goto(base);
await page.waitForSelector("form.login");
await page.fill('input[autocomplete="username"]', "rt_teamadmin");
await page.fill('input[type="password"]', "rust-test-pw");
await page.click("button.primary");
await page.waitForSelector(".topbar");
const api = (method, url) => page.evaluate(async ([method, url]) => {
  const csrf = (await (await fetch("/api/v2/auth/me")).json()).csrf_token;
  const r = await fetch(url, { method, headers: { "x-csrf-token": csrf } });
  return { status: r.status, body: await r.json().catch(() => null) };
}, [method, url]);
let id = null;
try {
  await page.goto(`${base}/sets/${SET}`);
  await page.waitForSelector('input[type="file"]', { state: "attached" });
  await page.setInputFiles('input[type="file"]', join(tmp, name));
  for (let t = 0; t < 240 && !id; t++) {
    await page.waitForTimeout(500);
    id = ((await api("GET", `/api/v2/images?image_set=${SET}&fields=id,name&limit=500`)).body?.items ?? []).find((i) => i.name === name)?.id ?? null;
  }
  check(id !== null, "the test MKT is uploaded");
  const meta = (await api("GET", `/api/v2/images/${id}/metadata`)).body;
  check(meta.video_live === true && meta.video_live_gop === 24 && meta.video_direct === false && meta.frames === N, `it is offered as live video (${meta.frames} frames, groups of ${meta.video_live_gop})`);

  // the endpoint
  const g = await page.evaluate(async (id) => {
    const r = await fetch(`/api/v2/images/${id}/video-chunk/0`);
    const b = new DataView(await r.arrayBuffer());
    const bad = await fetch(`/api/v2/images/${id}/video-chunk/99`);
    return { status: r.status, codec: r.headers.get("x-video-codec"), n: b.getUint32(0, true), key: b.getUint8(4), bad: bad.status, outside: (await fetch(`/api/v2/images/999999/video-chunk/0`)).status };
  }, id);
  check(g.status === 200 && g.n === 24 && g.key === 1 && /^avc1\./.test(g.codec), `a group has 24 frames, starts with a key frame (${g.codec})`);
  check(g.bad === 404 && g.outside === 404, "a group past the end and an unknown image give 404");

  // reading the frame number from a picture: the white bar of the file's picture
  const barOf = (canvasSel) => page.evaluate((sel) => {
    const c = document.querySelector(sel);
    const d = c.getContext("2d").getImageData(0, 45, c.width, 1).data;
    let n = 0;
    for (let x = 0; x < c.width; x++) if (d[x * 4] > 128) n++;
    return Math.round((n / c.width) * 168) - 1;
  }, canvasSel);
  const tileFrame = () => page.evaluate(() => {
    const v = window.__viewer, O = window.__osd, c = v.drawer.canvas, r = c.width / c.clientWidth;
    const a = v.viewport.imageToViewerElementCoordinates(new O.Point(0, 45)), b = v.viewport.imageToViewerElementCoordinates(new O.Point(570, 45));
    const d = c.getContext("2d").getImageData(Math.round(a.x * r), Math.round(a.y * r), Math.round((b.x - a.x) * r), 1).data;
    let n = 0;
    for (let x = 0; x < d.length / 4; x++) if (d[x * 4] > 128) n++;
    return Math.round((n / (d.length / 4)) * 168) - 1;
  });
  const label = () => page.evaluate(() => { const r = document.querySelector('input[type="range"][max="167"]'); return r ? Number(r.value) : null; });

  await page.goto(`${base}/images/${id}`);
  await page.waitForSelector(".openseadragon-container canvas");
  await page.waitForTimeout(2000);
  const f0 = await label();
  const t0 = await tileFrame();
  check(Math.abs(t0 - f0) <= 1, `at rest the tiles show the frame the slider says (${t0} / ${f0})`);
  const playBtn = page.locator('button[title^="Play"], button[title^="Pause"]').first();
  await playBtn.click();
  await page.waitForFunction(() => { const c = document.querySelector('canvas[data-testid="live-video"]'); return c && c.style.visibility === "visible"; }, null, { timeout: 8000 });
  check(true, "playing shows the decoded pictures over the image");
  // the picture on display is the frame the slider says, all the time (sampled; the slider is updated a moment after the picture)
  let worst = 0, last = -1, samples = 0;
  const started = Date.now();
  while (Date.now() - started < 5000) {
    const { pic, sl } = await page.evaluate(() => {
      const c = document.querySelector('canvas[data-testid="live-video"]');
      const d = c.getContext("2d").getImageData(0, 45, c.width, 1).data;
      let n = 0;
      for (let x = 0; x < c.width; x++) if (d[x * 4] > 128) n++;
      return { pic: Math.round((n / c.width) * 168) - 1, sl: Number(document.querySelector('input[type="range"][max="167"]').value) };
    });
    worst = Math.max(worst, Math.abs(pic - sl));
    last = sl;
    samples++;
    await page.waitForTimeout(120);
  }
  check(worst <= 2, `the picture and the slider agree while playing (largest difference ${worst} frames in ${samples} samples)`);
  const rateMeasured = (last - f0) / ((Date.now() - started) / 1000);
  check(last > f0 + 20 && last < N - 1, `it advanced (${f0} -> ${last}, about ${rateMeasured.toFixed(1)} frames/s, native ${FPS})`);
  check(Math.abs(rateMeasured - FPS) < 3, "at the recorded speed");
  await playBtn.click(); // pause
  await page.waitForFunction(() => document.querySelector('canvas[data-testid="live-video"]').style.visibility === "hidden", null, { timeout: 8000 });
  const stopped = await label();
  await page.waitForTimeout(800);
  const t1 = await tileFrame();
  check(Math.abs(t1 - stopped) <= 1 && (await label()) === stopped, `after pausing the tiles show the frame it stopped on (${t1} / ${stopped}), and the slider stays`);

  // starting from the middle and from frame 75 (a group border is 72 / 96)
  for (const start of [75, 100]) {
    await page.goto(`${base}/images/${id}?frame=${start}`);
    await page.waitForSelector(".openseadragon-container canvas");
    await page.waitForTimeout(1500);
    await page.locator('button[title^="Play"], button[title^="Pause"]').first().click();
    await page.waitForFunction(() => { const c = document.querySelector('canvas[data-testid="live-video"]'); return c && c.style.visibility === "visible"; }, null, { timeout: 8000 });
    await page.waitForTimeout(700);
    const [pic, sl] = [await barOf('canvas[data-testid="live-video"]'), await label()];
    check(pic >= start && pic <= start + 12 && Math.abs(pic - sl) <= 2, `playing from frame ${start} starts there (picture ${pic}, slider ${sl})`);
    await page.locator('button[title^="Play"], button[title^="Pause"]').first().click();
    await page.waitForTimeout(600);
  }

  // keyboard steps while it plays seek the running video: it jumps and plays on
  await page.goto(`${base}/images/${id}?frame=10`);
  await page.waitForSelector(".openseadragon-container canvas");
  await page.waitForTimeout(1500);
  await page.locator('button[title^="Play"], button[title^="Pause"]').first().click();
  await page.waitForFunction(() => document.querySelector('canvas[data-testid="live-video"]')?.style.visibility === "visible", null, { timeout: 8000 });
  await page.waitForTimeout(500);
  const before = await label();
  for (let i = 0; i < 40; i++) {
    await page.keyboard.press("ArrowRight");
    await page.waitForTimeout(30);
  }
  await page.waitForTimeout(700);
  const sample = () => page.evaluate(() => {
    const c = document.querySelector('canvas[data-testid="live-video"]');
    const d = c.getContext("2d").getImageData(0, 45, c.width, 1).data;
    let n = 0;
    for (let x = 0; x < c.width; x++) if (d[x * 4] > 128) n++;
    return { pic: Math.round((n / c.width) * 168) - 1, sl: Number(document.querySelector('input[type="range"][max="167"]').value), on: c.style.visibility === "visible" };
  });
  const m1 = await sample();
  await page.waitForTimeout(800);
  const m2 = await sample();
  check(m1.on && m1.sl > before + 10 && Math.abs(m1.pic - m1.sl) <= 1, `keyboard steps while it plays move the picture (${before} -> ${m1.sl}, picture ${m1.pic})`);
  check(m2.pic > m1.pic + 5 && Math.abs(m2.pic - m2.sl) <= 1, `and it plays on from there (${m1.pic} -> ${m2.pic})`);
  await page.locator('button[title^="Play"], button[title^="Pause"]').first().click();
  await page.waitForTimeout(600);

  // to the end: it stops by itself on the last frame
  await page.goto(`${base}/images/${id}?frame=${N - 30}`);
  await page.waitForSelector(".openseadragon-container canvas");
  await page.waitForTimeout(1500);
  await page.locator('button[title^="Play"], button[title^="Pause"]').first().click();
  await page.waitForFunction(() => document.querySelector('canvas[data-testid="live-video"]')?.style.visibility === "hidden" && document.querySelector('button[title^="Play"]'), null, { timeout: 20000 });
  check((await label()) === N - 1, `at the end it hands over to the last frame (${await label()} / ${N - 1})`);
  check(errors.length === 0, "no page errors: " + errors.join("; "));
} finally {
  if (id) await api("DELETE", `/api/v2/images/${id}`);
  await browser.close();
  rmSync(tmp, { recursive: true, force: true });
}
