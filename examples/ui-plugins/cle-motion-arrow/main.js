// A 3D arrow per frame of a CLE sequence, from a table of motion data (one row per frame: x, y, z).
// Drag to turn the arrow, wheel to zoom. All of the 3D drawing is exact.gfx.Scene3D.
let motion = null; // [{x, y, z}] by frame index, null for frames without a row
let maxLen = 1;
let scene, canvas, info;

const hex = (n) => Math.max(0, Math.min(255, Math.round(n))).toString(16).padStart(2, "0");
// slow = cool blue, fast = the chosen colour
function speedColor(f, base) {
  const m = /^#([0-9a-f]{6})$/i.exec(base) || [null, "aa0fea"];
  const c = [0, 2, 4].map((k) => parseInt(m[1].substr(k, 2), 16));
  const cool = [90, 167, 255];
  return "#" + c.map((v, i) => hex(cool[i] + (v - cool[i]) * f)).join("");
}

async function load() {
  const cfg = exact.settings.all();
  if (!cfg.table || !cfg.frame_col || !cfg.x_col || !cfg.y_col || !cfg.z_col) {
    return exact.ui.mount(exact.ui.el("div", null, exact.ui.message("Choose the motion table and its columns."), exact.ui.button("Settings…", () => exact.openSettings(), { primary: true })));
  }
  try {
    const t = await exact.tables.get(cfg.table);
    const first = Number(cfg.first);
    const [fr, xs, ys, zs] = [cfg.frame_col, cfg.x_col, cfg.y_col, cfg.z_col].map((c) => {
      if (!t.has(c)) throw new Error(`The table has no column “${c}”.`);
      return t.numbers(c);
    });
    motion = new Array(exact.image.frames).fill(null);
    fr.forEach((f, r) => {
      const i = f - first;
      if (i >= 0 && i < motion.length && [xs[r], ys[r], zs[r]].every(Number.isFinite)) motion[i] = { x: xs[r], y: (cfg.flip_y ? -1 : 1) * ys[r], z: zs[r] };
    });
    maxLen = Math.max(1e-9, ...motion.filter(Boolean).map((m) => Math.hypot(m.x, m.y, m.z)));
    canvas = exact.ui.el("canvas", { width: 296, height: 260 });
    scene = new exact.gfx.Scene3D(canvas, { yaw: 0.6, pitch: 0.4 });
    info = exact.ui.el("div", { class: "row" });
    exact.ui.mount(exact.ui.el("div", null, exact.ui.card(null, canvas), info));
    draw();
  } catch (e) {
    exact.ui.mount(exact.ui.message(e.message, "error"));
  }
}

function draw() {
  if (!motion) return;
  const cfg = exact.settings.all();
  const i = exact.frame.index;
  const m = motion[i];
  scene.clear();
  if (cfg.axes) scene.axes(1.1);
  // the tips of the arrows of earlier frames: where the motion was before
  for (let k = Math.min(i, Number(cfg.trail) || 0); k >= 1; k--) {
    const p = motion[i - k];
    if (p) scene.line([0, 0, 0], [p.x, p.y, p.z].map((v) => (v / maxLen) * cfg.scale), { color: "#555566", width: 1 });
  }
  info.replaceChildren();
  if (m) {
    const len = Math.hypot(m.x, m.y, m.z);
    const to = [m.x, m.y, m.z].map((v) => (v / maxLen) * cfg.scale);
    scene.arrow([0, 0, 0], to, { color: cfg.color_by_speed ? speedColor(len / maxLen, cfg.color) : cfg.color });
    info.append(
      exact.ui.stat(`${+len.toFixed(2)} ${cfg.unit}`, "speed"),
      exact.ui.stat(`${Math.round((Math.atan2(m.y, m.x) * 180) / Math.PI)}°`, "direction in the image"),
      exact.ui.stat(`${m.z >= 0 ? "+" : ""}${+m.z.toFixed(2)}`, "depth"),
    );
  } else info.append(exact.ui.message(`No motion data for frame ${i + 1}.`));
  scene.render();
}

exact.connect().then(() => {
  load();
  exact.on("frame", draw);
  exact.on("settings", load);
  exact.on("image", load);
});
