/** CSV as the tables of EXACT store it (RFC 4180): fields with commas, quotes or line breaks are quoted, quotes are doubled. */

/** Rows of fields; blank lines are skipped. `delim` is one character. */
export function parseCSV(text: string, delim = ","): string[][] {
  const rows: string[][] = [];
  let row: string[] = [];
  let field = "";
  let quoted = false;
  let wasQuoted = false;
  const t = text.replace(/^﻿/, "").replace(/\r\n/g, "\n").replace(/\r/g, "\n");
  const endRow = () => {
    row.push(field);
    field = "";
    if (row.length > 1 || row[0] !== "" || wasQuoted) rows.push(row);
    row = [];
    wasQuoted = false;
  };
  for (let i = 0; i < t.length; i++) {
    const c = t[i];
    if (quoted) {
      if (c === '"') {
        if (t[i + 1] === '"') {
          field += '"';
          i++;
        } else quoted = false;
      } else field += c;
    } else if (c === '"') {
      quoted = true;
      wasQuoted = true;
    } else if (c === delim) {
      row.push(field);
      field = "";
    } else if (c === "\n") endRow();
    else field += c;
  }
  if (field !== "" || row.length > 0 || wasQuoted) endRow();
  return rows;
}

function escapeField(v: string): string {
  return /[",\n\r]/.test(v) ? `"${v.replace(/"/g, '""')}"` : v;
}

/** The header and the rows as CSV text (every row as wide as the header). */
export function serializeCSV(headers: string[], rows: string[][]): string {
  const width = headers.length;
  const line = (r: string[]) => Array.from({ length: width }, (_, i) => escapeField(r[i] ?? "")).join(",");
  return [line(headers), ...rows.map(line)].join("\n") + "\n";
}

/** Tab-separated text of a block of cells (what spreadsheets put on the clipboard). */
export function toTSV(block: string[][]): string {
  return block.map((r) => r.map((v) => v.replace(/[\t\r\n]+/g, " ")).join("\t")).join("\n");
}

export function fromTSV(text: string): string[][] {
  const lines = text.replace(/\r\n/g, "\n").replace(/\r/g, "\n").split("\n");
  if (lines.length && lines[lines.length - 1] === "") lines.pop();
  return lines.map((l) => l.split("\t"));
}

/** The references of EXACT inside a table: an image set or an image (as the old EXACT wrote them). */
export function exactRef(v: string): { kind: "imageset" | "image"; id: number; path: string; href: string } | null {
  let path = v.trim();
  try {
    const u = new URL(path);
    if (u.origin !== window.location.origin) return null;
    path = u.pathname;
  } catch {
    if (!path.startsWith("/")) return null;
  }
  const set = /^\/images\/imageset\/(\d+)\/$/.exec(path);
  if (set) return { kind: "imageset", id: Number(set[1]), path, href: `/sets/${set[1]}` };
  const img = /^\/annotations\/(\d+)\/$/.exec(path);
  if (img) return { kind: "image", id: Number(img[1]), path, href: `/images/${img[1]}` };
  return null;
}

export const refPath = (kind: "imageset" | "image", id: number) => (kind === "imageset" ? `/images/imageset/${id}/` : `/annotations/${id}/`);
