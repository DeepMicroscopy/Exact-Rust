import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import { Link, useParams } from "react-router-dom";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { api, ApiError, listAll } from "../api/client";
import { Modal } from "../components/Modal";
import { exactRef, fromTSV, parseCSV, refPath, serializeCSV, toTSV } from "../viewer-core/csv";

const PAGE_SIZE = 150;
const msg = (e: unknown) => (e instanceof ApiError || e instanceof Error ? e.message : String(e));

interface Detail {
  id: number;
  image_set: number;
  image_set_name: string | null;
  name: string;
  description: string;
  version: number;
  csv: string;
  can_write: boolean;
}
interface VersionRow {
  version: number;
  created_at: string;
  created_by: string | null;
  comment: string;
  row_count: number;
  col_count: number;
  is_current: boolean;
}
interface Settings {
  col_widths?: Record<string, number>;
  hidden_cols?: Record<string, boolean>;
  hidden_rows?: Record<string, boolean>;
}
interface Grid {
  headers: string[];
  rows: string[][];
}
interface Cell {
  r: number;
  c: number;
}

function gridOf(csv: string): Grid {
  const all = parseCSV(csv);
  if (all.length === 0) return { headers: [], rows: [] };
  const w = Math.max(...all.map((r) => r.length));
  const pad = (r: string[]) => Array.from({ length: w }, (_, i) => r[i] ?? "");
  return { headers: pad(all[0]), rows: all.slice(1).map(pad) };
}

/** The name behind a reference cell (an image set or an image of EXACT). */
function RefChip({ value }: { value: string }) {
  const ref = exactRef(value);
  const q = useQuery({
    queryKey: ["table-ref", ref?.path],
    enabled: !!ref,
    retry: false,
    staleTime: Infinity,
    queryFn: () => api<{ name: string; detail: string }>(`/api/v2/table-refs/resolve?path=${encodeURIComponent(ref?.path ?? "")}`),
  });
  if (!ref) return <>{value}</>;
  return (
    <a className="te-ref-chip" href={ref.href} target="_blank" rel="noopener noreferrer" title={q.data ? `${q.data.detail} / ${q.data.name}` : value} onPointerDown={(e) => e.stopPropagation()}>
      <span className="te-ref-type">{ref.kind === "imageset" ? "Set" : "Image"}:</span> {q.isError ? `#${ref.id}` : (q.data?.name ?? "…")}
    </a>
  );
}

/** The spreadsheet of a table: edit cells, rows and columns, versions, import and export. */
export function TableEditorPage() {
  const { tableId } = useParams();
  const id = Number(tableId);
  const qc = useQueryClient();
  const detail = useQuery({ queryKey: ["table", id], queryFn: () => api<Detail>(`/api/v2/tables/${id}`), staleTime: 0, gcTime: 0 });
  const [grid, setGrid] = useState<Grid | null>(null);
  const [version, setVersion] = useState(0);
  const [dirty, setDirty] = useState(false);
  const [preview, setPreview] = useState<number | null>(null);
  const live = useRef<Grid | null>(null);
  const [settings, setSettings] = useState<Settings>({});
  const [filters, setFilters] = useState<Record<number, string>>({});
  const [page, setPage] = useState(0);
  const [sel, setSel] = useState<{ a: Cell; f: Cell } | null>(null);
  // the focused cell stays in view when it is moved with the keys (the sticky header and row numbers are kept clear by scroll-padding)
  const focusR = sel?.f.r;
  const focusC = sel?.f.c;
  useEffect(() => {
    if (focusR == null || focusC == null) return;
    wrap.current?.querySelector(`td[data-r="${focusR}"][data-c="${focusC}"]`)?.scrollIntoView({ block: "nearest", inline: "nearest" });
  }, [focusR, focusC]);
  const dragging = useRef(false);
  const cancelled = useRef(false); // Escape: the blur that follows must not keep the text
  const [editing, setEditing] = useState<(Cell & { draft: string }) | null>(null);
  const [editHeader, setEditHeader] = useState<{ c: number; draft: string } | null>(null);
  const [menu, setMenu] = useState<{ x: number; y: number; items: { label: string; run(): void; disabled?: boolean }[] } | null>(null);
  useLayoutEffect(() => {
    const el = menuBox.current;
    if (!menu || !el) return;
    const r = el.getBoundingClientRect();
    el.style.left = `${Math.max(4, Math.min(menu.x, window.innerWidth - r.width - 4))}px`;
    el.style.top = `${Math.max(4, Math.min(menu.y, window.innerHeight - r.height - 4))}px`;
  }, [menu]);
  const [panel, setPanel] = useState<"history" | "display" | null>(null);
  const [modal, setModal] = useState<"save" | "import" | "ref" | null>(null);
  const [refTarget, setRefTarget] = useState<Cell | null>(null);
  const [comment, setComment] = useState("");
  const [note, setNote] = useState<{ text: string; error: boolean } | null>(null);
  const wrap = useRef<HTMLDivElement>(null);
  // the context menu opens at the pointer, but is moved up/left when it would run out of the window
  const menuBox = useRef<HTMLDivElement>(null);

  const canWrite = !!detail.data?.can_write && preview == null;
  const notify = (text: string, error = false) => {
    setNote({ text, error });
    window.setTimeout(() => setNote((n) => (n?.text === text ? null : n)), error ? 6000 : 2500);
  };

  // the table and the display settings of this user
  useEffect(() => {
    if (!detail.data) return;
    setGrid(gridOf(detail.data.csv));
    setVersion(detail.data.version);
    setDirty(false);
    setPreview(null);
    live.current = null;
  }, [detail.data]);
  useEffect(() => {
    api<Settings>(`/api/v2/tables/${id}/settings`).then(setSettings, () => undefined);
  }, [id]);
  const saveTimer = useRef<number | null>(null);
  const changeSettings = (fn: (s: Settings) => Settings) =>
    setSettings((cur) => {
      const next = fn(cur);
      if (saveTimer.current) window.clearTimeout(saveTimer.current);
      saveTimer.current = window.setTimeout(() => void api(`/api/v2/tables/${id}/settings`, { method: "PUT", json: next }).catch(() => undefined), 600);
      return next;
    });
  useEffect(() => {
    if (!dirty) return;
    const warn = (e: BeforeUnloadEvent) => e.preventDefault();
    window.addEventListener("beforeunload", warn);
    return () => window.removeEventListener("beforeunload", warn);
  }, [dirty]);
  useEffect(() => {
    if (!menu) return;
    const close = () => setMenu(null);
    window.addEventListener("pointerdown", close);
    window.addEventListener("keydown", close);
    return () => {
      window.removeEventListener("pointerdown", close);
      window.removeEventListener("keydown", close);
    };
  }, [menu]);
  useEffect(() => {
    const up = () => (dragging.current = false);
    window.addEventListener("pointerup", up);
    return () => window.removeEventListener("pointerup", up);
  }, []);

  /** A change of the table (never while an old version is shown). */
  const edit = useCallback(
    (fn: (g: Grid) => Grid) => {
      if (!canWrite) return;
      setGrid((g) => (g ? fn(g) : g));
      setDirty(true);
    },
    [canWrite],
  );

  // which rows are shown: not hidden, matching the filters
  const hiddenRows = settings.hidden_rows ?? {};
  const hiddenCols = settings.hidden_cols ?? {};
  const widths = settings.col_widths ?? {};
  const shown = useMemo(() => {
    if (!grid) return [];
    const active = Object.entries(filters).filter(([, v]) => v);
    const out: number[] = [];
    grid.rows.forEach((row, r) => {
      if (hiddenRows[r]) return;
      for (const [c, v] of active) if (!(row[Number(c)] ?? "").toLowerCase().includes(v.toLowerCase())) return;
      out.push(r);
    });
    return out;
  }, [grid, filters, hiddenRows]);
  const pages = Math.max(1, Math.ceil(shown.length / PAGE_SIZE));
  const pageNo = Math.min(page, pages - 1);
  const visible = shown.slice(pageNo * PAGE_SIZE, (pageNo + 1) * PAGE_SIZE);

  const range = sel && { r0: Math.min(sel.a.r, sel.f.r), r1: Math.max(sel.a.r, sel.f.r), c0: Math.min(sel.a.c, sel.f.c), c1: Math.max(sel.a.c, sel.f.c) };
  const inSel = (r: number, c: number) => !!range && r >= range.r0 && r <= range.r1 && c >= range.c0 && c <= range.c1;

  // ---- editing -----------------------------------------------------------------------------------------------------------
  const setCell = (r: number, c: number, v: string) =>
    edit((g) => (g.rows[r]?.[c] === v ? g : { ...g, rows: g.rows.map((row, i) => (i === r ? row.map((x, j) => (j === c ? v : x)) : row)) }));
  const commit = (move?: "down" | "right" | "none") => {
    if (!editing) return;
    setCell(editing.r, editing.c, editing.draft);
    const { r, c } = editing;
    setEditing(null);
    wrap.current?.focus();
    if (move === "down" && grid && r + 1 < grid.rows.length) setSel({ a: { r: r + 1, c }, f: { r: r + 1, c } });
    if (move === "right" && grid && c + 1 < grid.headers.length) setSel({ a: { r, c: c + 1 }, f: { r, c: c + 1 } });
  };
  const startEdit = (r: number, c: number, draft?: string) => {
    if (!canWrite || !grid) return;
    setEditing({ r, c, draft: draft ?? grid.rows[r]?.[c] ?? "" });
  };
  const shiftIndexes = (map: Record<string, boolean | number> | undefined, at: number, delta: 1 | -1): Record<string, never> => {
    const out: Record<string, unknown> = {};
    for (const [k, v] of Object.entries(map ?? {})) {
      const i = Number(k);
      if (delta === 1 && i >= at) out[String(i + 1)] = v;
      else if (delta === -1 && i === at) continue;
      else if (delta === -1 && i > at) out[String(i - 1)] = v;
      else out[k] = v;
    }
    return out as Record<string, never>;
  };
  const insertRow = (r: number) => edit((g) => ({ ...g, rows: [...g.rows.slice(0, r), g.headers.map(() => ""), ...g.rows.slice(r)] }));
  const insertRowAndShift = (r: number) => {
    insertRow(r);
    changeSettings((s) => ({ ...s, hidden_rows: shiftIndexes(s.hidden_rows, r, 1) }));
  };
  const deleteRow = (r: number) => {
    edit((g) => ({ ...g, rows: g.rows.filter((_, i) => i !== r) }));
    changeSettings((s) => ({ ...s, hidden_rows: shiftIndexes(s.hidden_rows, r, -1) }));
    setSel(null);
  };
  const insertCol = (c: number) => {
    edit((g) => ({ headers: [...g.headers.slice(0, c), `Col ${g.headers.length + 1}`, ...g.headers.slice(c)], rows: g.rows.map((row) => [...row.slice(0, c), "", ...row.slice(c)]) }));
    changeSettings((s) => ({ ...s, hidden_cols: shiftIndexes(s.hidden_cols, c, 1), col_widths: shiftIndexes(s.col_widths, c, 1) }));
  };
  const deleteCol = (c: number) => {
    edit((g) => ({ headers: g.headers.filter((_, i) => i !== c), rows: g.rows.map((row) => row.filter((_, i) => i !== c)) }));
    changeSettings((s) => ({ ...s, hidden_cols: shiftIndexes(s.hidden_cols, c, -1), col_widths: shiftIndexes(s.col_widths, c, -1) }));
    setSel(null);
  };
  const toggleRow = (r: number) => changeSettings((s) => ({ ...s, hidden_rows: { ...(s.hidden_rows ?? {}), [r]: !s.hidden_rows?.[r] } }));
  const toggleCol = (c: number) => changeSettings((s) => ({ ...s, hidden_cols: { ...(s.hidden_cols ?? {}), [c]: !s.hidden_cols?.[c] } }));
  const clearSelection = () => {
    if (!range) return;
    edit((g) => ({ ...g, rows: g.rows.map((row, r) => (r < range.r0 || r > range.r1 ? row : row.map((v, c) => (c >= range.c0 && c <= range.c1 ? "" : v)))) }));
  };
  const block = (): string[][] => (grid && range ? grid.rows.slice(range.r0, range.r1 + 1).map((row) => row.slice(range.c0, range.c1 + 1)) : []);

  const paste = (text: string) => {
    const cells = fromTSV(text);
    if (!cells.length) return;
    if (!grid || grid.headers.length === 0) {
      const w = Math.max(...cells.map((r) => r.length));
      edit(() => ({ headers: Array.from({ length: w }, (_, i) => `Col ${i + 1}`), rows: cells.map((r) => Array.from({ length: w }, (_, i) => r[i] ?? "")) }));
      notify(`Pasted ${cells.length} × ${w} cells`);
      return;
    }
    if (!range) return;
    const w = Math.max(...cells.map((r) => r.length));
    edit((g) => {
      const headers = [...g.headers];
      while (headers.length < range.c0 + w) headers.push(`Col ${headers.length + 1}`);
      const rows = g.rows.map((r) => [...r, ...Array(headers.length - r.length).fill("")]);
      while (rows.length < range.r0 + cells.length) rows.push(headers.map(() => ""));
      cells.forEach((line, dr) => line.forEach((v, dc) => (rows[range.r0 + dr][range.c0 + dc] = v)));
      return { headers, rows };
    });
    setSel({ a: { r: range.r0, c: range.c0 }, f: { r: range.r0 + cells.length - 1, c: range.c0 + w - 1 } });
    notify(`Pasted ${cells.length} × ${w} cells`);
  };

  const onKey = (e: React.KeyboardEvent) => {
    if (editing || editHeader || !grid) return;
    const mod = e.ctrlKey || e.metaKey;
    const f = sel?.f;
    const move = (dr: number, dc: number) => {
      if (!sel || !f) return;
      e.preventDefault();
      const nf = { r: Math.min(Math.max(f.r + dr, 0), grid.rows.length - 1), c: Math.min(Math.max(f.c + dc, 0), grid.headers.length - 1) };
      setSel(e.shiftKey ? { a: sel.a, f: nf } : { a: nf, f: nf });
    };
    if (e.key === "ArrowDown") move(1, 0);
    else if (e.key === "ArrowUp") move(-1, 0);
    else if (e.key === "ArrowLeft") move(0, -1);
    else if (e.key === "ArrowRight") move(0, 1);
    else if (e.key === "Enter" || e.key === "F2") {
      if (sel) {
        e.preventDefault();
        startEdit(sel.a.r, sel.a.c);
      }
    } else if (e.key === "Delete" || e.key === "Backspace") {
      if (sel && canWrite) {
        e.preventDefault();
        clearSelection();
      }
    } else if (e.key === "Escape") setSel(null);
    else if (!mod && e.key.length === 1 && sel && canWrite) {
      e.preventDefault();
      startEdit(sel.a.r, sel.a.c, e.key);
    }
  };

  // ---- saving, versions ---------------------------------------------------------------------------------------------------
  const save = async () => {
    if (!grid) return;
    try {
      const r = await api<{ version: number }>(`/api/v2/tables/${id}/data`, { method: "PUT", json: { csv: serializeCSV(grid.headers, grid.rows), comment } });
      setVersion(r.version);
      setDirty(false);
      setModal(null);
      setComment("");
      notify(`Saved as version ${r.version}`);
      void qc.invalidateQueries({ queryKey: ["tables"] });
      void history.refetch();
    } catch (e) {
      notify(msg(e), true);
    }
  };
  const history = useQuery({ queryKey: ["table-versions", id], enabled: panel === "history", staleTime: 0, queryFn: () => api<{ versions: VersionRow[] }>(`/api/v2/tables/${id}/versions`) });
  const showVersion = async (v: VersionRow) => {
    if (v.is_current) {
      if (live.current) setGrid(live.current);
      live.current = null;
      setPreview(null);
      return;
    }
    try {
      const r = await api<{ csv: string }>(`/api/v2/tables/${id}/versions/${v.version}`);
      if (!live.current) live.current = grid;
      setGrid(gridOf(r.csv));
      setPreview(v.version);
      setSel(null);
    } catch (e) {
      notify(msg(e), true);
    }
  };
  const restore = () => {
    live.current = null;
    setPreview(null);
    setDirty(true);
    notify("Restored in the editor: save to make it the newest version");
  };

  // ---- column width ------------------------------------------------------------------------------------------------------
  const resize = (c: number, e: React.PointerEvent) => {
    e.preventDefault();
    e.stopPropagation();
    const x0 = e.clientX;
    const w0 = widths[c] ?? 120;
    const move = (ev: PointerEvent) => changeSettings((s) => ({ ...s, col_widths: { ...(s.col_widths ?? {}), [c]: Math.max(40, Math.round(w0 + ev.clientX - x0)) } }));
    const up = () => {
      window.removeEventListener("pointermove", move);
      window.removeEventListener("pointerup", up);
    };
    window.addEventListener("pointermove", move);
    window.addEventListener("pointerup", up);
  };

  const cellMenu = (e: React.MouseEvent, r: number, c: number) => {
    e.preventDefault();
    if (!inSel(r, c)) setSel({ a: { r, c }, f: { r, c } });
    const w = canWrite;
    setMenu({
      x: e.clientX,
      y: e.clientY,
      items: [
        { label: "Copy", run: () => void navigator.clipboard?.writeText(toTSV(block())) },
        { label: "Cut", disabled: !w, run: () => void navigator.clipboard?.writeText(toTSV(block())).then(clearSelection) },
        { label: "Paste", disabled: !w, run: () => void navigator.clipboard?.readText().then(paste, () => notify("Paste failed: the browser did not allow reading the clipboard (use Ctrl+V)", true)) },
        { label: "Clear", disabled: !w, run: clearSelection },
        { label: "Insert a reference to an image set or image…", disabled: !w, run: () => { setRefTarget({ r, c }); setModal("ref"); } },
        { label: "Insert row above", disabled: !w, run: () => insertRowAndShift(r) },
        { label: "Insert row below", disabled: !w, run: () => insertRowAndShift(r + 1) },
        { label: "Delete row", disabled: !w, run: () => deleteRow(r) },
        { label: hiddenRows[r] ? "Show row" : "Hide row", run: () => toggleRow(r) },
      ],
    });
  };
  const colMenu = (e: React.MouseEvent, c: number) => {
    e.preventDefault();
    const w = canWrite;
    setMenu({
      x: e.clientX,
      y: e.clientY,
      items: [
        { label: "Insert column left", disabled: !w, run: () => insertCol(c) },
        { label: "Insert column right", disabled: !w, run: () => insertCol(c + 1) },
        { label: "Delete column", disabled: !w, run: () => deleteCol(c) },
        { label: "Hide column", run: () => toggleCol(c) },
      ],
    });
  };

  if (detail.isError) return <p className="muted">This table does not exist or you may not see it.</p>;
  if (!grid || !detail.data) return <p className="muted">Loading…</p>;
  const nCols = grid.headers.length;
  const anyFilter = Object.values(filters).some(Boolean);
  const hiddenRowList = Object.keys(hiddenRows).filter((k) => hiddenRows[k]).map(Number).sort((a, b) => a - b);
  return (
    <div className="te-shell" data-testid="table-editor">
      <div className="crumbs">
        <Link to="/">Image sets</Link> / <Link to={`/sets/${detail.data.image_set}`}>{detail.data.image_set_name ?? "…"}</Link> / <Link to={`/sets/${detail.data.image_set}?tab=tables`}>Tables</Link> / <span>{detail.data.name}</span>
      </div>
      <div className="te-toolbar">
        <h2>{detail.data.name}</h2>
        <span className="badge" data-testid="te-version">{preview != null ? `viewing version ${preview}` : version ? `version ${version}` : "new"}</span>
        {dirty && <span className="te-dirty" title="Unsaved changes" data-testid="te-dirty">● unsaved</span>}
        <span className="spacer" />
        {canWrite && (
          <>
            <button className="btn primary" disabled={!dirty} onClick={() => setModal("save")} data-testid="te-save">
              Save
            </button>
            <button className="btn" onClick={() => setModal("import")} data-testid="te-import">
              Import CSV
            </button>
          </>
        )}
        <a className="btn" href={`/api/v2/tables/${id}/export.csv`} download data-testid="te-csv" title={dirty ? "The saved version is exported" : undefined}>
          CSV
        </a>
        <a className="btn" href={`/api/v2/tables/${id}/export.xlsx`} download data-testid="te-xlsx" title={dirty ? "The saved version is exported" : undefined}>
          XLSX
        </a>
        <button className={`btn ${panel === "history" ? "on" : ""}`} onClick={() => setPanel((p) => (p === "history" ? null : "history"))} data-testid="te-history">
          History
        </button>
        <button className={`btn ${panel === "display" ? "on" : ""}`} onClick={() => setPanel((p) => (p === "display" ? null : "display"))}>
          Display
        </button>
        {canWrite && (
          <>
            <button className="btn" onClick={() => insertRowAndShift(grid.rows.length)} disabled={nCols === 0} data-testid="te-add-row">
              + Row
            </button>
            <button className="btn" onClick={() => (nCols === 0 ? edit(() => ({ headers: ["Col 1"], rows: [] })) : insertCol(nCols))} data-testid="te-add-col">
              + Column
            </button>
          </>
        )}
      </div>
      {note && <div className={`te-note ${note.error ? "error" : ""}`} role="status">{note.text}</div>}
      <div className="te-main">
        <div className="te-table-wrap" ref={wrap} tabIndex={0} onKeyDown={onKey}
          onCopy={(e) => {
            if (editing || !range) return;
            e.preventDefault();
            e.clipboardData.setData("text/plain", toTSV(block()));
          }}
          onCut={(e) => {
            if (editing || !range || !canWrite) return;
            e.preventDefault();
            e.clipboardData.setData("text/plain", toTSV(block()));
            clearSelection();
          }}
          onPaste={(e) => {
            if (editing || editHeader || !canWrite) return;
            e.preventDefault();
            paste(e.clipboardData.getData("text/plain"));
          }}
        >
          {nCols === 0 ? (
            <div className="te-empty" data-testid="te-empty">
              <p>This table is empty.</p>
              {canWrite ? (
                <p>
                  <button className="btn primary" onClick={() => edit(() => ({ headers: ["Col 1", "Col 2", "Col 3"], rows: Array.from({ length: 5 }, () => ["", "", ""]) }))} data-testid="te-start">
                    Start with 3 columns and 5 rows
                  </button>{" "}
                  <button className="btn" onClick={() => setModal("import")}>
                    Import a CSV file
                  </button>
                  <span className="muted small"> or paste cells from a spreadsheet (Ctrl+V).</span>
                </p>
              ) : (
                <p className="muted">Nothing has been saved in it yet.</p>
              )}
            </div>
          ) : (
            <table className="te-table" data-testid="te-table">
              <thead>
                <tr>
                  <th className="te-row-num">#</th>
                  {grid.headers.map((h, c) =>
                    hiddenCols[c] ? null : (
                      <th key={c} style={{ width: widths[c] ?? 120, minWidth: widths[c] ?? 120 }} onContextMenu={(e) => colMenu(e, c)}>
                        {editHeader?.c === c ? (
                          <input
                            autoFocus
                            className="te-cell-input"
                            value={editHeader.draft}
                            onFocus={(e) => e.target.select()}
                            onChange={(e) => setEditHeader({ c, draft: e.target.value })}
                            onBlur={() => {
                              edit((g) => ({ ...g, headers: g.headers.map((x, i) => (i === c ? editHeader.draft.trim() : x)) }));
                              setEditHeader(null);
                            }}
                            onKeyDown={(e) => {
                              if (e.key === "Enter") (e.target as HTMLInputElement).blur();
                              if (e.key === "Escape") setEditHeader(null);
                              e.stopPropagation();
                            }}
                          />
                        ) : (
                          <span className="te-hd-text" onDoubleClick={() => canWrite && setEditHeader({ c, draft: h })} title={canWrite ? "Double-click to rename, right-click for column options" : undefined}>
                            {h || " "}
                          </span>
                        )}
                        <span className="te-resize" onPointerDown={(e) => resize(c, e)} />
                      </th>
                    ),
                  )}
                </tr>
                <tr className="te-filter-row">
                  <th className="te-row-num">
                    {anyFilter && (
                      <button className="btn ghost small" onClick={() => setFilters({})} title="Clear all filters" aria-label="Clear all filters">
                        ×
                      </button>
                    )}
                  </th>
                  {grid.headers.map((_, c) =>
                    hiddenCols[c] ? null : (
                      <th key={c}>
                        <input className={`te-filter ${filters[c] ? "active" : ""}`} placeholder="Filter…" value={filters[c] ?? ""} onChange={(e) => { setFilters((f) => ({ ...f, [c]: e.target.value })); setPage(0); }} aria-label={`Filter ${grid.headers[c]}`} />
                      </th>
                    ),
                  )}
                </tr>
              </thead>
              <tbody>
                {visible.map((r) => (
                  <tr key={r}>
                    <td className="te-row-num" onContextMenu={(e) => cellMenu(e, r, sel?.a.c ?? 0)} title="Right-click for row options">
                      {r + 1}
                    </td>
                    {grid.rows[r].map((v, c) =>
                      hiddenCols[c] ? null : (
                        <td
                          key={c}
                          className={inSel(r, c) ? "sel" : ""}
                          data-r={r}
                          data-c={c}
                          title={exactRef(v) ? undefined : v}
                          onPointerDown={(e) => {
                            if (e.button !== 0 || editing) return;
                            wrap.current?.focus();
                            dragging.current = true;
                            setSel(e.shiftKey && sel ? { a: sel.a, f: { r, c } } : { a: { r, c }, f: { r, c } });
                          }}
                          onPointerEnter={() => dragging.current && setSel((s) => (s ? { a: s.a, f: { r, c } } : s))}
                          onDoubleClick={() => startEdit(r, c)}
                          onContextMenu={(e) => cellMenu(e, r, c)}
                        >
                          {editing?.r === r && editing.c === c ? (
                            <input
                              autoFocus
                              className="te-cell-input"
                              value={editing.draft}
                              onChange={(e) => setEditing({ ...editing, draft: e.target.value })}
                              onBlur={() => {
                                if (cancelled.current) cancelled.current = false;
                                else commit("none");
                              }}
                              onKeyDown={(e) => {
                                e.stopPropagation();
                                if (e.key === "Enter") commit("down");
                                else if (e.key === "Tab") {
                                  e.preventDefault();
                                  commit("right");
                                } else if (e.key === "Escape") {
                                  cancelled.current = true;
                                  setEditing(null);
                                  wrap.current?.focus();
                                }
                              }}
                              data-testid="te-input"
                            />
                          ) : exactRef(v) ? (
                            <RefChip value={v} />
                          ) : (
                            <div className="te-cell-inner">{v}</div>
                          )}
                        </td>
                      ),
                    )}
                  </tr>
                ))}
              </tbody>
            </table>
          )}
        </div>
        {nCols > 0 && (
          <div className="te-footer">
            <span data-testid="te-stats">
              {anyFilter ? `${shown.length} of ${grid.rows.length} rows` : `${grid.rows.length} rows`} × {nCols} columns
              {hiddenRowList.length + Object.values(hiddenCols).filter(Boolean).length > 0 ? " · some hidden" : ""}
            </span>
            <span className="spacer" />
            <button className="btn small" disabled={pageNo === 0} onClick={() => setPage(pageNo - 1)} aria-label="Previous page">
              ←
            </button>
            <span>
              Page {pageNo + 1} / {pages}
            </span>
            <button className="btn small" disabled={pageNo >= pages - 1} onClick={() => setPage(pageNo + 1)} aria-label="Next page">
              →
            </button>
          </div>
        )}
        {panel === "history" && (
          <aside className="te-panel glass" data-testid="te-history-panel">
            <header>
              <b>Version history</b>
              <button className="btn ghost small" onClick={() => setPanel(null)} aria-label="Close">
                ×
              </button>
            </header>
            <div className="te-panel-body">
              {history.isLoading && <p className="muted">Loading…</p>}
              {history.data?.versions.map((v) => (
                <button key={v.version} className={`te-version ${preview === v.version || (preview == null && v.is_current) ? "on" : ""}`} onClick={() => void showVersion(v)} data-testid="te-version-row">
                  <b>Version {v.version}</b> {v.is_current && <span className="badge">current</span>}
                  <div className="muted small">
                    {new Date(v.created_at).toLocaleString()} · {v.created_by ?? "–"} · {v.row_count} × {v.col_count}
                  </div>
                  {v.comment && <div className="small">{v.comment}</div>}
                </button>
              ))}
            </div>
            {preview != null && (
              <footer>
                <span className="small">Viewing version {preview}</span>
                {detail.data.can_write && (
                  <button className="btn primary" onClick={restore} data-testid="te-restore">
                    Restore this version
                  </button>
                )}
              </footer>
            )}
          </aside>
        )}
        {panel === "display" && (
          <aside className="te-panel glass">
            <header>
              <b>Display</b>
              <button className="btn ghost small" onClick={() => setPanel(null)} aria-label="Close">
                ×
              </button>
            </header>
            <div className="te-panel-body">
              <p className="muted small">Only you see these settings. Untick a column to hide it.</p>
              {grid.headers.map((h, c) => (
                <label key={c} className="check">
                  <input type="checkbox" checked={!hiddenCols[c]} onChange={() => toggleCol(c)} /> {h || `Column ${c + 1}`}
                </label>
              ))}
              {hiddenRowList.length > 0 && (
                <>
                  <p className="muted small">Hidden rows: {hiddenRowList.map((r) => r + 1).join(", ")}</p>
                  <button className="btn" onClick={() => changeSettings((s) => ({ ...s, hidden_rows: {} }))}>
                    Show all hidden rows
                  </button>
                </>
              )}
            </div>
          </aside>
        )}
      </div>
      {menu && (
        <div className="te-menu glass" ref={menuBox} style={{ left: menu.x, top: menu.y }} role="menu" onPointerDown={(e) => e.stopPropagation()}>
          {menu.items.map((it) => (
            <button key={it.label} role="menuitem" disabled={it.disabled} onClick={() => { setMenu(null); it.run(); }}>
              {it.label}
            </button>
          ))}
        </div>
      )}
      {modal === "save" && (
        <Modal title="Save a new version" onClose={() => setModal(null)}>
          <form className="col" onSubmit={(e) => { e.preventDefault(); void save(); }}>
            <label htmlFor="te-comment">Comment (optional)</label>
            <input id="te-comment" value={comment} onChange={(e) => setComment(e.target.value)} maxLength={500} data-testid="te-comment" />
            <div className="row">
              <button className="btn primary" data-testid="te-save-confirm">Save</button>
              <button type="button" className="btn ghost" onClick={() => setModal(null)}>Cancel</button>
            </div>
          </form>
        </Modal>
      )}
      {modal === "import" && (
        <ImportDialog
          hasData={version > 0 || nCols > 0}
          onClose={() => setModal(null)}
          onImport={async (csv) => {
            try {
              await api(`/api/v2/tables/${id}/data`, { method: "PUT", json: { csv, comment: "CSV import" } });
              setModal(null);
              void qc.invalidateQueries({ queryKey: ["tables"] });
              await detail.refetch();
              notify("Imported as a new version");
            } catch (e) {
              notify(msg(e), true);
            }
          }}
        />
      )}
      {modal === "ref" && refTarget && (
        <RefPicker
          initial={(() => {
            const v = (grid?.rows[refTarget.r]?.[refTarget.c] ?? "").trim();
            return v && !exactRef(v) ? v : "";
          })()}
          onClose={() => setModal(null)}
          onPick={(path) => {
            setCell(refTarget.r, refTarget.c, path);
            setModal(null);
          }}
        />
      )}
    </div>
  );
}

function ImportDialog({ hasData, onClose, onImport }: { hasData: boolean; onClose(): void; onImport(csv: string): Promise<void> }) {
  const [text, setText] = useState<string | null>(null);
  const [delim, setDelim] = useState(",");
  const [header, setHeader] = useState(true);
  const [busy, setBusy] = useState(false);
  const rows = useMemo(() => (text == null ? [] : parseCSV(text, delim)), [text, delim]);
  const read = async (f: File) => {
    const buf = await f.arrayBuffer();
    try {
      setText(new TextDecoder("utf-8", { fatal: true }).decode(buf));
    } catch {
      setText(new TextDecoder("windows-1252").decode(buf)); // not UTF-8: an older Windows file
    }
  };
  const go = async () => {
    const w = Math.max(...rows.map((r) => r.length));
    const all = header ? rows : [Array.from({ length: w }, (_, i) => `Col ${i + 1}`), ...rows];
    setBusy(true);
    await onImport(serializeCSV(all[0], all.slice(1)));
    setBusy(false);
  };
  return (
    <Modal title="Import CSV" onClose={onClose} wide>
      <div className="col" data-testid="te-import-dialog">
        <input type="file" accept=".csv,.tsv,.txt" onChange={(e) => e.target.files?.[0] && void read(e.target.files[0])} data-testid="te-import-file" />
        <label className="check">
          <input type="checkbox" checked={header} onChange={(e) => setHeader(e.target.checked)} /> First row is the header
        </label>
        <div className="row">
          <label htmlFor="te-delim">Delimiter</label>
          <select id="te-delim" value={delim} onChange={(e) => setDelim(e.target.value)}>
            <option value=",">Comma (,)</option>
            <option value=";">Semicolon (;)</option>
            <option value={"\t"}>Tab</option>
            <option value="|">Pipe (|)</option>
          </select>
        </div>
        {rows.length > 0 && (
          <div className="te-import-preview" data-testid="te-import-preview">
            <table className="te-table">
              <tbody>
                {rows.slice(0, 6).map((r, i) => (
                  <tr key={i}>
                    {r.map((v, c) => (
                      <td key={c}>{v}</td>
                    ))}
                  </tr>
                ))}
              </tbody>
            </table>
            <p className="muted small">{rows.length - (header ? 1 : 0)} rows, {Math.max(...rows.map((r) => r.length))} columns</p>
          </div>
        )}
        {hasData && <p className="warn small">The table already has data. Importing creates a new version; the earlier ones stay in the history.</p>}
        <div className="row">
          <button className="btn primary" disabled={rows.length === 0 || busy} onClick={() => void go()} data-testid="te-import-go">
            Import
          </button>
          <button className="btn ghost" onClick={onClose}>
            Cancel
          </button>
        </div>
      </div>
    </Modal>
  );
}

/** Pick an image set or an image to put a reference to it into a cell. */
function RefPicker({ initial, onClose, onPick }: { initial: string; onClose(): void; onPick(path: string): void }) {
  const sets = useQuery({ queryKey: ["ref-sets"], queryFn: () => listAll<{ id: number; name: string }>("/api/v2/image-sets", { fields: "id,name" }) });
  const [q, setQ] = useState(initial);
  const [open, setOpen] = useState<number | null>(null);
  const images = useQuery({ queryKey: ["ref-images", open], enabled: open != null, queryFn: () => listAll<{ id: number; name: string }>("/api/v2/images", { image_set: open ?? 0, fields: "id,name" }, 500) });
  const shown = (sets.data ?? []).filter((s) => s.name.toLowerCase().includes(q.trim().toLowerCase()));
  // images are found by name in all the sets (after a short pause in typing)
  const [term, setTerm] = useState(initial.trim());
  useEffect(() => {
    const t = setTimeout(() => setTerm(q.trim()), 250);
    return () => clearTimeout(t);
  }, [q]);
  const found = useQuery({
    queryKey: ["ref-image-search", term],
    enabled: term.length >= 2,
    queryFn: async () => (await api<{ items: { id: number; name: string; image_set: number }[] }>(`/api/v2/images?name__icontains=${encodeURIComponent(term)}&fields=id,name,image_set&limit=40`)).items,
  });
  // an image whose name is exactly the cell's text (with or without the file extension) comes first and is marked
  const bare = (n: string) => n.toLowerCase().replace(/\.[a-z0-9]{1,5}$/, "");
  const exact = (n: string) => !!initial && (n.toLowerCase() === initial.toLowerCase() || bare(n) === bare(initial));
  const hits = [...(found.data ?? [])].sort((a, b) => Number(exact(b.name)) - Number(exact(a.name)));
  const setName = (id: number) => sets.data?.find((s) => s.id === id)?.name ?? `set ${id}`;
  return (
    <Modal title="Insert a reference" onClose={onClose}>
      <div className="col" data-testid="te-ref-picker">
        <input className="search" placeholder="Find an image set or an image…" value={q} onChange={(e) => setQ(e.target.value)} aria-label="Find an image set or an image" data-testid="te-ref-search" />
        <div className="te-ref-list">
          {term.length >= 2 && (
            <div data-testid="te-ref-found">
              {found.isLoading && <span className="muted small">Searching images…</span>}
              {hits.map((i) => (
                <div key={i.id} className="row">
                  <button className="btn ghost small grow" style={{ textAlign: "left" }} onClick={() => onPick(refPath("image", i.id))} title={i.name} data-testid="te-ref-image">
                    {exact(i.name) ? "✓ " : ""}
                    {i.name}
                  </button>
                  <span className="muted small">{setName(i.image_set)}</span>
                </div>
              ))}
              {found.data?.length === 0 && shown.length === 0 && <p className="muted small">Nothing found.</p>}
              {found.data && found.data.length >= 40 && <p className="muted small">Only the first 40 images are shown; type more of the name.</p>}
            </div>
          )}
          {sets.isLoading && <p className="muted">Loading…</p>}
          {shown.map((s) => (
            <div key={s.id}>
              <div className="row">
                <button className="btn ghost small" onClick={() => setOpen(open === s.id ? null : s.id)} aria-label={open === s.id ? "Close the list of images" : "Show the images"}>
                  {open === s.id ? "▾" : "▸"}
                </button>
                <span className="grow">{s.name}</span>
                <button className="btn small" onClick={() => onPick(refPath("imageset", s.id))}>
                  This image set
                </button>
              </div>
              {open === s.id && (
                <div className="te-ref-images">
                  {images.isLoading && <span className="muted small">Loading…</span>}
                  {images.data?.map((i) => (
                    <button key={i.id} className="btn ghost small" onClick={() => onPick(refPath("image", i.id))} title={i.name}>
                      {i.name}
                    </button>
                  ))}
                  {images.data?.length === 0 && <span className="muted small">No images.</span>}
                </div>
              )}
            </div>
          ))}
        </div>
      </div>
    </Modal>
  );
}
