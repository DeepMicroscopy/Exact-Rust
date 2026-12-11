import { useState } from "react";
import { Link, useNavigate } from "react-router-dom";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { api, ApiError } from "../api/client";
import { Modal } from "./Modal";
import { parseCSV, serializeCSV } from "../viewer-core/csv";

const msg = (e: unknown) => (e instanceof ApiError || e instanceof Error ? e.message : String(e));

// ------------------------------------------------------------------------------------------------ tables

export interface TableMeta {
  id: number;
  image_set: number;
  name: string;
  description: string;
  creator_name: string | null;
  updated_at: string;
  version: number;
  rows: number;
  cols: number;
  /** the first cells, for the icon */
  preview: string[][];
}

/** Makes a table of CSV text (delimiter guessed from the first line: , ; or tab), named `name`. */
export async function createTableFromCsv(setId: number, name: string, raw: string): Promise<TableMeta> {
  const text = raw.replace(/^\uFEFF/, "");
  const first = text.split(/\r?\n/, 1)[0] ?? "";
  const count = (c: string) => first.split(c).length - 1;
  const delim = [",", ";", "\t"].reduce((a, b) => (count(b) > count(a) ? b : a));
  const all = parseCSV(text, delim);
  if (all.length === 0) throw new Error(`${name} is empty`);
  const t = await api<TableMeta>(`/api/v2/image-sets/${setId}/tables`, { method: "POST", json: { name: name.replace(/\.[^.]+$/, "").slice(0, 255) || name, description: "" } });
  await api(`/api/v2/tables/${t.id}/data`, { method: "PUT", json: { csv: serializeCSV(all[0], all.slice(1)), comment: "CSV import" } });
  return t;
}

export const isCsv = (name: string) => /\.(csv|tsv)$/i.test(name);

export function useSetTables(setId: number) {
  return useQuery({ queryKey: ["tables", setId], queryFn: () => api<{ items: TableMeta[]; can_write: boolean }>(`/api/v2/image-sets/${setId}/tables`), staleTime: 0 });
}

/** The icon of a table: its first cells drawn small, the header on purple. */
export function TablePreview({ cells }: { cells: string[][] }) {
  const rows = cells.slice(0, 6);
  const cols = Math.min(4, Math.max(0, ...rows.map((r) => r.length)));
  return (
    <div className="preview-icon table-preview" aria-hidden="true" data-testid="table-preview">
      {rows.length === 0 ? (
        <span className="preview-empty">▦</span>
      ) : (
        <table>
          <tbody>
            {rows.map((r, i) => (
              <tr key={i} className={i === 0 ? "head" : ""}>
                {Array.from({ length: cols }, (_, c) => (
                  <td key={c}>{r[c] ?? ""}</td>
                ))}
              </tr>
            ))}
          </tbody>
        </table>
      )}
    </div>
  );
}

/** The tables of an image set as tiles with a preview icon each. */
export function TablesPanel({ setId }: { setId: number }) {
  const navigate = useNavigate();
  const qc = useQueryClient();
  const list = useSetTables(setId);
  const [creating, setCreating] = useState(false);
  const [name, setName] = useState("");
  const [description, setDescription] = useState("");
  const [error, setError] = useState<string | null>(null);
  const canWrite = !!list.data?.can_write;
  const create = async () => {
    try {
      const t = await api<TableMeta>(`/api/v2/image-sets/${setId}/tables`, { method: "POST", json: { name, description } });
      void qc.invalidateQueries({ queryKey: ["tables", setId] });
      navigate(`/tables/${t.id}`);
    } catch (e) {
      setError(msg(e));
    }
  };
  const [over, setOver] = useState(false);
  const [busy, setBusy] = useState<string | null>(null);
  /** Dropped CSV/TSV files become a table each, named after the file. */
  const importFiles = async (files: File[]) => {
    const csvs = files.filter((f) => /\.(csv|tsv|txt)$/i.test(f.name));
    if (csvs.length === 0) return setError("Drop CSV files (.csv, .tsv or .txt) here to make tables of them.");
    let last: TableMeta | null = null;
    for (const f of csvs) {
      setBusy(f.name);
      try {
        const t = await createTableFromCsv(setId, f.name, await f.text());
        last = t;
      } catch (e) {
        setError(`${f.name}: ${msg(e)}`);
      }
    }
    setBusy(null);
    void qc.invalidateQueries({ queryKey: ["tables", setId] });
    if (last && csvs.length === 1) navigate(`/tables/${last.id}`);
  };
  const remove = async (t: TableMeta) => {
    if (!window.confirm(`Delete the table “${t.name}” with all its versions?`)) return;
    try {
      await api(`/api/v2/tables/${t.id}`, { method: "DELETE" });
      void qc.invalidateQueries({ queryKey: ["tables", setId] });
    } catch (e) {
      setError(msg(e));
    }
  };
  return (
    <div
      data-testid="tables-panel"
      className={over ? "dropzone over" : "dropzone"}
      onDragOver={(e) => {
        if (!canWrite || !e.dataTransfer.types.includes("Files")) return;
        e.preventDefault();
        setOver(true);
      }}
      onDragLeave={(e) => {
        if (!e.currentTarget.contains(e.relatedTarget as Node | null)) setOver(false);
      }}
      onDrop={(e) => {
        if (!canWrite || e.dataTransfer.files.length === 0) return;
        e.preventDefault();
        setOver(false);
        void importFiles([...e.dataTransfer.files]);
      }}
    >
      <div className="toolbar">
        <span className="muted">Data that belongs to the images: scores, clinical values, sample lists.{canWrite && " Drop CSV files here to import them as tables."}</span>
        <span className="spacer" />
        {canWrite && (
          <button className="btn primary" onClick={() => setCreating(true)} data-testid="table-new">
            New table…
          </button>
        )}
      </div>
      {error && <p className="error" role="alert" onClick={() => setError(null)}>{error}</p>}
      {busy && <p className="muted" data-testid="table-importing">Importing {busy}…</p>}
      {list.data?.items.length === 0 && <p className="muted">This image set has no tables yet.</p>}
      <div className="grid" data-testid="table-list">
        {list.data?.items.map((t) => (
          <div key={t.id} className="tile glass">
            <Link to={`/tables/${t.id}`} className="tile-link" draggable={false} data-testid="table-open">
              <TablePreview cells={t.preview} />
              <div className="tile-name" title={t.name}>
                {t.name}
              </div>
              <div className="muted small">
                {t.version ? `${t.rows} × ${t.cols} · version ${t.version}` : "empty"}
                {t.creator_name ? ` · ${t.creator_name}` : ""}
              </div>
            </Link>
            {canWrite && (
              <button className="tile-delete btn ghost small" onClick={() => void remove(t)} aria-label={`Delete ${t.name}`} title="Delete the table">
                ✕
              </button>
            )}
          </div>
        ))}
      </div>
      {creating && (
        <Modal title="New table" onClose={() => setCreating(false)}>
          <form
            className="col"
            onSubmit={(e) => {
              e.preventDefault();
              if (name.trim()) void create();
            }}
          >
            <label htmlFor="table-name">Name</label>
            <input id="table-name" value={name} onChange={(e) => setName(e.target.value)} maxLength={255} data-testid="table-name" />
            <label htmlFor="table-desc">Description</label>
            <textarea id="table-desc" value={description} onChange={(e) => setDescription(e.target.value)} rows={3} />
            {error && <p className="error">{error}</p>}
            <div className="row">
              <button className="btn primary" disabled={!name.trim()} data-testid="table-create">
                Create
              </button>
              <button type="button" className="btn ghost" onClick={() => setCreating(false)}>
                Cancel
              </button>
            </div>
          </form>
        </Modal>
      )}
    </div>
  );
}

// ------------------------------------------------------------------------------------------------ files

interface AuxFile {
  id: number;
  name: string;
  filesize: number;
  time: string;
  creator: string | null;
}

export function useSetFiles(setId: number) {
  return useQuery({ queryKey: ["aux-files", setId], queryFn: () => api<{ files: AuxFile[]; can_delete: boolean }>(`/api/v2/image-sets/${setId}/auxiliary-files`), staleTime: 0 });
}

const size = (n: number) => (n < 1024 ? `${n} B` : n < 1048576 ? `${(n / 1024).toFixed(1)} kB` : n < 1073741824 ? `${(n / 1048576).toFixed(1)} MB` : `${(n / 1073741824).toFixed(1)} GB`);

type Kind = "image" | "pdf" | "sheet" | "text" | "archive" | "data" | "file";
const KINDS: Record<Kind, string[]> = {
  image: ["png", "jpg", "jpeg", "gif", "webp", "bmp", "svg"],
  pdf: ["pdf"],
  sheet: ["csv", "tsv", "xls", "xlsx", "ods"],
  text: ["txt", "md", "doc", "docx", "odt", "rtf", "log"],
  archive: ["zip", "gz", "tgz", "tar", "7z", "rar", "bz2"],
  data: ["json", "xml", "yaml", "yml", "nrrd", "nii", "h5", "npy", "mat"],
  file: [],
};
const ICON_BADGE: Record<Kind, string> = { image: "IMG", pdf: "PDF", sheet: "TAB", text: "DOC", archive: "ZIP", data: "DATA", file: "FILE" };
export function kindOf(name: string): Kind {
  const ext = name.toLowerCase().split(".").pop() ?? "";
  return (Object.keys(KINDS) as Kind[]).find((k) => KINDS[k].includes(ext)) ?? "file";
}

/** The icon of a file: a small picture for images, else a page with the type and the extension. */
export function FilePreview({ file }: { file: AuxFile }) {
  const kind = kindOf(file.name);
  const ext = (file.name.includes(".") ? file.name.split(".").pop() : "")?.slice(0, 5).toUpperCase();
  if (kind === "image" && file.filesize < 8 * 1048576) {
    return (
      <div className="preview-icon file-preview image" data-testid="file-preview" data-kind={kind}>
        <img src={`/api/v2/auxiliary-files/${file.id}/download`} alt="" loading="lazy" draggable={false} />
      </div>
    );
  }
  return (
    <div className={`preview-icon file-preview ${kind}`} aria-hidden="true" data-testid="file-preview" data-kind={kind}>
      <span className="page">
        <b>{ICON_BADGE[kind]}</b>
        {ext && ext !== ICON_BADGE[kind] && <i>.{ext.toLowerCase()}</i>}
      </span>
    </div>
  );
}

/** The documents of an image set as tiles with a preview icon each: click to download. */
export function FilesPanel({ setId, onChanged }: { setId: number; onChanged(): void }) {
  const qc = useQueryClient();
  const files = useSetFiles(setId);
  const [error, setError] = useState<string | null>(null);
  const navigate = useNavigate();
  const canMakeTable = !!useSetTables(setId).data?.can_write;
  const makeTable = async (f: AuxFile) => {
    try {
      const res = await fetch(`/api/v2/auxiliary-files/${f.id}/download`, { credentials: "same-origin" });
      if (!res.ok) throw new Error(`the file could not be read (${res.status})`);
      const t = await createTableFromCsv(setId, f.name, await res.text());
      void qc.invalidateQueries({ queryKey: ["tables", setId] });
      navigate(`/tables/${t.id}`);
    } catch (e) {
      setError(msg(e));
    }
  };
  const remove = (f: AuxFile) => {
    if (!window.confirm(`Delete ${f.name}?`)) return;
    api(`/api/v2/auxiliary-files/${f.id}`, { method: "DELETE" }).then(
      () => {
        void qc.invalidateQueries({ queryKey: ["aux-files", setId] });
        onChanged();
      },
      (e) => setError(msg(e)),
    );
  };
  return (
    <div data-testid="files-panel">
      <div className="toolbar">
        <span className="muted">Documents uploaded with the images: reports, protocols, tables.</span>
      </div>
      {error && <p className="error" role="alert" onClick={() => setError(null)}>{error}</p>}
      {files.data?.files.length === 0 && <p className="muted">There are no files.</p>}
      <div className="grid" data-testid="aux-files">
        {files.data?.files.map((f) => (
          <div key={f.id} className="tile glass">
            <a href={`/api/v2/auxiliary-files/${f.id}/download`} download className="tile-link" draggable={false} data-testid="file-open" title="Download">
              <FilePreview file={f} />
              <div className="tile-name" title={f.name}>
                {f.name}
              </div>
              <div className="muted small">
                {size(f.filesize)} · {new Date(f.time).toLocaleDateString()}
                {f.creator ? ` · ${f.creator}` : ""}
              </div>
            </a>
            {canMakeTable && /\.(csv|tsv)$/i.test(f.name) && f.filesize < 20 * 1048576 && (
              <button className="btn small tile-make-table" onClick={() => void makeTable(f)} data-testid="file-make-table" title="Open this file as a table of the image set (the file stays)">
                Make table
              </button>
            )}
            {files.data.can_delete && (
              <button className="tile-delete btn ghost small" onClick={() => remove(f)} aria-label={`Delete ${f.name}`} title="Delete the file">
                ✕
              </button>
            )}
          </div>
        ))}
      </div>
    </div>
  );
}
