// Movies a browser can play as they are are streamed through a <video> over the image; others are read frame by frame.
// Needs test movies: node e2e/videodirect.mjs [baseUrl] [folder with direct.mp4 (H.264, index first), slow.mp4 (the same with the index last), mjpeg.avi]
import { chromium } from "playwright-core";
import { existsSync } from "node:fs";
const base = process.argv[2] ?? "http://127.0.0.1:8002";
const dir = process.argv[3] ?? process.env.VIDEOS;
if (!dir || !existsSync(`${dir}/direct.mp4`)) throw new Error("give the folder with direct.mp4, slow.mp4 and mjpeg.avi");
const SET = 1;
const chrome = process.env.CHROME ?? "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome";
// the browser of the test needs H.264: the system Chrome has it, the bundled Chromium does not
const browser = await chromium.launch({ executablePath: chrome, headless: true });
const check = (ok, m) => { console.log(`${ok ? "ok  " : "FAIL"} - ${m}`); if (!ok) process.exitCode = 1; };
const errors = [];
const page = await (await browser.newContext({ viewport: { width: 1300, height: 800 } })).newPage();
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
// a name of its own per run: the server keeps opened files by name, a deleted and uploaded file of the same name would look like the old one
const tag = Date.now().toString(36);
const names = [`e2e-${tag}-direct.mp4`, `e2e-${tag}-slow.mp4`, `e2e-${tag}-mjpeg.avi`];
const clean = async () => {
  for (const i of (await api("GET", `/api/v2/images?image_set=${SET}&fields=id,name&limit=500`)).body?.items ?? []) if (i.name.startsWith("e2e-") && /-(direct|slow|mjpeg)\./.test(i.name)) await api("DELETE", `/api/v2/images/${i.id}`);
};
await clean();
try {
  await page.goto(`${base}/sets/${SET}`);
  await page.waitForSelector('input[type="file"]', { state: "attached" });
  await page.selectOption('[data-testid="csv-mode"]', "file").catch(() => {});
  const fs = await import("node:fs");
  const files = [["direct.mp4", names[0]], ["slow.mp4", names[1]], ["mjpeg.avi", names[2]]].map(([f, n]) => ({ name: n, mimeType: n.endsWith("avi") ? "video/x-msvideo" : "video/mp4", buffer: fs.readFileSync(`${dir}/${f}`) }));
  await page.setInputFiles('input[type="file"]', files);
  let ids = {};
  for (let t = 0; t < 120 && Object.keys(ids).length < 3; t++) {
    await page.waitForTimeout(500);
    for (const i of (await api("GET", `/api/v2/images?image_set=${SET}&fields=id,name&limit=500`)).body?.items ?? []) if (names.includes(i.name)) ids[i.name] = i.id;
  }
  check(Object.keys(ids).length === 3, "the three test movies are uploaded");
  const meta = async (id) => (await api("GET", `/api/v2/images/${id}/metadata`)).body;
  const [md, ms, mj] = [await meta(ids[names[0]]), await meta(ids[names[1]]), await meta(ids[names[2]])];
  check(md.video_direct === true && md.frames === 600 && Math.abs(md.frame_rate - 25) < 0.01, `a faststart H.264 MP4 is offered for streaming (${md.frames} frames at ${md.frame_rate})`);
  check(ms.video_direct === true && ms.frames === md.frames, "the same file with the index at the end is offered too (the server sends it with the index moved to the front)");
  check(mj.video_direct === false, "an MJPEG AVI is not");
  // the endpoint: ranges for the playable one, 404 for the others
  const probe = await page.evaluate(async (id) => {
    const r = await fetch(`/api/v2/images/${id}/video`, { headers: { Range: "bytes=0-99" } });
    return { status: r.status, type: r.headers.get("content-type"), range: r.headers.get("content-range"), len: (await r.arrayBuffer()).byteLength, enc: r.headers.get("content-encoding") };
  }, ids[names[0]]);
  check(probe.status === 206 && probe.len === 100 && /^bytes 0-99\//.test(probe.range ?? "") && probe.type === "video/mp4", `the video endpoint answers a Range request with 206 (${probe.status}, ${probe.range})`);
  check((await page.evaluate(async (id) => (await fetch(`/api/v2/images/${id}/video`)).status, ids[names[2]])) === 404, "a file that is not directly playable gets 404");
  const slowFile = files[1].buffer;
  const sp = await page.evaluate(async (id) => {
    const full = new Uint8Array(await (await fetch(`/api/v2/images/${id}/video`)).arrayBuffer());
    const part = await fetch(`/api/v2/images/${id}/video`, { headers: { Range: "bytes=100-299" } });
    const tail = await fetch(`/api/v2/images/${id}/video`, { headers: { Range: "bytes=-50" } });
    const bad = await fetch(`/api/v2/images/${id}/video`, { headers: { Range: "bytes=999999999-" }, cache: "no-store" });
    const first = new Uint8Array(await part.arrayBuffer());
    return { len: full.length, head: Array.from(full.slice(4, 8)), moovAt: (() => { for (let i = 0; i + 4 < 400; i++) if (full[i] === 0x6d && full[i + 1] === 0x6f && full[i + 2] === 0x6f && full[i + 3] === 0x76) return i - 4; return -1; })(), same: Array.from(first).every((b, i) => b === full[100 + i]), ps: part.status, pr: part.headers.get("content-range"), ts: tail.status, tr: tail.headers.get("content-range"), bs: bad.status };
  }, ids[names[1]]);
  check(sp.len === slowFile.length, `the file with the index last is sent in its full length (${sp.len})`);
  check(sp.moovAt > 0 && sp.moovAt < 100, `... with the index right at the start (moov at ${sp.moovAt})`);
  check(sp.ps === 206 && sp.same && sp.pr === `bytes 100-299/${slowFile.length}` && sp.ts === 206 && sp.tr === `bytes ${slowFile.length - 50}-${slowFile.length - 1}/${slowFile.length}` && sp.bs === 416, "ranges of it are answered correctly (206, suffix range, 416)");

  // playing
  await page.goto(`${base}/images/${ids[names[0]]}`);
  await page.waitForSelector(".openseadragon-container canvas");
  await page.waitForTimeout(1500);
  const playBtn = page.locator('button[title^="Play"], button[title^="Pause"]').first();
  const pos = () => page.evaluate(() => { const r = document.querySelector('input[type="range"][max="599"]'); return r ? Number(r.value) + 1 : null; });
  const p0 = await pos();
  await playBtn.click();
  await page.waitForSelector('video[data-testid="direct-video"]', { state: "attached", timeout: 8000 });
  await page.waitForFunction(() => { const v = document.querySelector('video[data-testid="direct-video"]'); return v && v.style.visibility === "visible" && !v.paused; }, null, { timeout: 8000 });
  check(true, "playing shows the video over the image");
  await page.waitForTimeout(1500);
  const p1 = await pos();
  check(p1 !== null && p0 !== null && p1 > p0 + 10, `the frame counter follows the video (${p0} -> ${p1})`);
  const sz = await page.evaluate(() => { const v = document.querySelector('video[data-testid="direct-video"]').getBoundingClientRect(); const c = document.querySelector(".openseadragon-canvas, .openseadragon-container").getBoundingClientRect(); return { w: v.width, h: v.height, cw: c.width, ch: c.height, ratio: v.width / v.height }; });
  check(Math.abs(sz.ratio - 640 / 360) < 0.02, `the video has the aspect of the image (${sz.ratio.toFixed(3)})`);
  await playBtn.click(); // pause
  await page.waitForFunction(() => { const v = document.querySelector('video[data-testid="direct-video"]'); return v && v.style.visibility === "hidden"; }, null, { timeout: 8000 });
  const p2 = await pos();
  check(true, `pausing hands over to the exact frame (stopped at ${p2})`);
  // the frame the video stands on is the frame the viewer shows (the frame counts of server and browser agree)
  const stoodOn = await page.evaluate(() => Math.floor(document.querySelector('video[data-testid="direct-video"]').currentTime * 25 + 0.001) + 1);
  check(stoodOn === p2, `the video's frame (${stoodOn}) is the viewer's frame (${p2})`);
  const p3 = await (async () => { await page.waitForTimeout(600); return pos(); })();
  check(p3 === p2, "the position stays where it stopped");
  // playing to the end: the video hands over to the last frame by itself
  await page.goto(`${base}/images/${ids[names[0]]}?frame=595`);
  await page.waitForSelector(".openseadragon-container canvas");
  await page.waitForTimeout(1500);
  await page.locator('button[title^="Play"], button[title^="Pause"]').first().click();
  await page.waitForFunction(() => { const v = document.querySelector('video[data-testid="direct-video"]'); return v && v.style.visibility === "hidden" && v.ended; }, null, { timeout: 15000 });
  check((await pos()) === 600, `at the end the video hands over to the last frame (${await pos()} / 600)`);
  // the one with the index last plays as well
  await page.goto(`${base}/images/${ids[names[1]]}`);
  await page.waitForSelector(".openseadragon-container canvas");
  await page.waitForTimeout(1500);
  await page.locator('button[title^="Play"], button[title^="Pause"]').first().click();
  await page.waitForFunction(() => { const v = document.querySelector('video[data-testid="direct-video"]'); return v && v.style.visibility === "visible" && !v.paused && v.currentTime > 0.5; }, null, { timeout: 10000 });
  check(true, "a movie with the index last plays through the video element");
  // an AVI keeps the old way: no video element
  await page.goto(`${base}/images/${ids[names[2]]}`);
  await page.waitForSelector(".openseadragon-container canvas");
  await page.waitForTimeout(1500);
  await page.locator('button[title^="Play"], button[title^="Pause"]').first().click();
  await page.waitForTimeout(1200);
  check((await page.locator('video[data-testid="direct-video"]').count()) === 0, "a movie that is not directly playable is read frame by frame (no video element)");
  check(errors.length === 0, "no page errors: " + errors.join("; "));
} finally {
  await clean();
  await browser.close();
}
