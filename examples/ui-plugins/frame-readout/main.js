// A column of a table as a curve over the frames; the frame in view is marked; a click on the curve goes to that frame.
let values = [];
let chart;
let readout;

async function load() {
  const cfg = exact.settings.all();
  if (!cfg.table || !cfg.frame_col || !cfg.value_col) {
    return exact.ui.mount(exact.ui.el("div", null, exact.ui.message("Choose the table and its columns."), exact.ui.button("Settings…", () => exact.openSettings(), { primary: true })));
  }
  try {
    const t = await exact.tables.get(cfg.table);
    const first = Number(cfg.first);
    const byFrame = new Map(t.rows.map((r) => [exact.num(r[cfg.frame_col]) - first, exact.num(r[cfg.value_col])]));
    values = Array.from({ length: exact.image.frames }, (_, i) => (byFrame.has(i) ? byFrame.get(i) : NaN));
    chart = exact.ui.sparkline(values, exact.frame.index, { width: 316, height: 110 });
    chart.style.cursor = "pointer";
    chart.addEventListener("click", (e) => {
      const r = chart.getBoundingClientRect();
      const f = Math.round(((e.clientX - r.left) / r.width) * (values.length - 1));
      exact.seek(Math.max(0, Math.min(values.length - 1, f)));
    });
    readout = exact.ui.el("div");
    exact.ui.mount(exact.ui.card(`${t.name}: ${cfg.value_col}`, exact.ui.el("div", null, chart, readout)));
    show();
  } catch (e) {
    exact.ui.mount(exact.ui.message(e.message, "error"));
  }
}

function show() {
  if (!chart) return;
  const i = exact.frame.index;
  chart.update(values, i);
  const v = values[i];
  readout.replaceChildren(exact.ui.stat(Number.isFinite(v) ? `${+v.toFixed(3)} ${exact.settings.get("unit") || ""}` : "–", `frame ${i + 1} of ${values.length}`));
}

exact.connect().then(() => {
  load();
  exact.on("frame", show);
  exact.on("settings", load);
});
