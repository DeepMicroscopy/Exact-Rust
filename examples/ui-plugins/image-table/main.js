// Shows the row of a table of the image set that belongs to the open image. About 40 lines: the SDK does the rest.
const strip = (s) => String(s).trim().replace(/\.[A-Za-z0-9]{1,5}$/, "").toLowerCase();

async function draw() {
  const cfg = exact.settings.all();
  if (!cfg.table || !cfg.match) {
    return exact.ui.mount(
      exact.ui.card(null, exact.ui.el("div", null, exact.ui.message("Choose a table and the column with the image names."), exact.ui.button("Settings…", () => exact.openSettings(), { primary: true }))),
    );
  }
  try {
    const table = await exact.tables.get(cfg.table);
    if (!table.has(cfg.match)) throw new Error(`The table has no column “${cfg.match}”.`);
    const name = exact.image.name;
    const same = (cell) => (cfg.ignore_extension ? strip(cell) === strip(name) : String(cell).trim() === name);
    const row = table.rows.find((r) => same(r[cfg.match]));
    if (!row) return exact.ui.mount(exact.ui.card(table.name, exact.ui.message(`No row for “${name}” in the column “${cfg.match}”.`)));
    const shown = Object.fromEntries(Object.entries(row).filter(([k, v]) => k !== cfg.match && (!cfg.hide_empty || String(v).trim() !== "")));
    exact.ui.mount(exact.ui.card(`${table.name} · ${name}`, exact.ui.keyValue(shown)));
  } catch (e) {
    exact.ui.mount(exact.ui.message(e.message, "error"));
  }
}

exact.connect().then(() => {
  draw();
  exact.on("image", draw); // another image of the set was opened
  exact.on("settings", draw); // the user changed the settings
});
