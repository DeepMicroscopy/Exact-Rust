import { useMemo, useState } from "react";
import { useQuery } from "@tanstack/react-query";
import { api } from "../api/client";
import { Modal } from "./Modal";

interface InfoMeta {
  level_count: number;
  width: number;
  height: number;
  frames: number;
  mpp_x?: number;
  mpp_y?: number;
  mpp_z?: number;
  objective_power?: number;
  properties?: Record<string, string>;
  levels?: { width: number; height: number; downsample: number }[];
  file_size?: number | null;
  frame_kind?: string;
  issues?: string[];
  z_range?: { start: number; end: number; unit: string } | null;
  frame_rate?: number | null;
}

const fmt = (n: number, digits = 4) => String(Number(n.toPrecision(digits)));

function bytes(n: number): string {
  if (n >= 2 ** 30) return `${(n / 2 ** 30).toFixed(2)} GB`;
  if (n >= 2 ** 20) return `${(n / 2 ** 20).toFixed(1)} MB`;
  return `${Math.max(1, Math.round(n / 1024))} kB`;
}

/** The facts a person asks for first, from what the reader found; a row appears only if the file knows the value. */
export function summaryRows(m: InfoMeta, name: string, setName?: string): [string, string][] {
  const rows: [string, string][] = [["Name", name]];
  if (setName) rows.push(["Image set", setName]);
  rows.push(["Size", `${m.width.toLocaleString()} × ${m.height.toLocaleString()} px (${fmt((m.width * m.height) / 1e6, 4)} megapixels)`]);
  const { mpp_x: x, mpp_y: y, mpp_z: z } = m;
  if (x && y) {
    rows.push(["Resolution", `${fmt(x)} × ${fmt(y)} µm per pixel`]);
    rows.push(["Field of view", `${fmt((m.width * x) / 1000)} × ${fmt((m.height * y) / 1000)} mm`]);
  }
  if (z) rows.push(["Step between planes", `${fmt(z)} µm`]);
  if (m.objective_power) rows.push(["Objective", `${fmt(m.objective_power)}×`]);
  if (m.frames > 1) {
    const kind = m.frame_kind === "timeseries" ? "time points" : m.frame_kind === "zstack" ? "focus planes" : m.frame_kind === "volume" ? "slices" : "frames";
    rows.push(["Frames", `${m.frames} ${kind}${m.frame_rate ? ` at ${fmt(m.frame_rate)} per second` : ""}`]);
  }
  if (m.z_range) rows.push(["Depth range", `${fmt(m.z_range.start)} to ${fmt(m.z_range.end)} ${m.z_range.unit}`]);
  rows.push(["Pyramid levels", String(m.level_count)]);
  if (m.file_size) rows.push(["File size", bytes(m.file_size)]);
  return rows;
}

/** `openslide.vendor` -> vendor of the scanner, ...: the key without its prefix, in lower case words. */
function keyTitle(k: string): string {
  const [, rest] = /^[^.]+\.(.*)$/.exec(k) ?? [];
  return (rest ?? k).replace(/[-_.]+/g, " ");
}

/** What the file and the scanner say about the slide: the main facts, the levels, and every property the reader found. */
export function ImageInfo({ imageId, name, setName, onClose }: { imageId: number; name: string; setName?: string; onClose(): void }) {
  const q = useQuery({ queryKey: ["image-meta", imageId], queryFn: () => api<InfoMeta>(`/api/v2/images/${imageId}/metadata`) });
  const [filter, setFilter] = useState("");
  const m = q.data;
  const props = useMemo(() => {
    const f = filter.trim().toLowerCase();
    return Object.entries(m?.properties ?? {})
      .filter(([k, v]) => !f || k.toLowerCase().includes(f) || v.toLowerCase().includes(f))
      .sort(([a], [b]) => a.localeCompare(b));
  }, [m, filter]);
  const total = Object.keys(m?.properties ?? {}).length;
  return (
    <Modal title="Image information" onClose={onClose} wide className="image-info">
      {q.isLoading && <p className="muted">Reading the file…</p>}
      {q.isError && <p className="warn">The file cannot be read.</p>}
      {m && (
        <>
          <dl className="info-grid" data-testid="info-summary">
            {summaryRows(m, name, setName).map(([k, v]) => (
              <div key={k}>
                <dt>{k}</dt>
                <dd>{v}</dd>
              </div>
            ))}
          </dl>
          {(m.issues?.length ?? 0) > 0 && <p className="warn small">{m.issues!.join(" ")}</p>}
          {(m.levels?.length ?? 0) > 1 && (
            <details className="info-levels">
              <summary>Pyramid levels ({m.levels!.length})</summary>
              <table className="info-table">
                <tbody>
                  {m.levels!.map((l, i) => (
                    <tr key={i}>
                      <th>Level {i}</th>
                      <td>
                        {l.width.toLocaleString()} × {l.height.toLocaleString()} px
                      </td>
                      <td className="muted">{fmt(l.downsample)}× smaller</td>
                    </tr>
                  ))}
                </tbody>
              </table>
            </details>
          )}
          <h3 className="info-h">All properties from the file {total > 0 && <span className="muted small">({total})</span>}</h3>
          {total === 0 ? (
            <p className="muted small">This file format does not store any further properties.</p>
          ) : (
            <>
              {total > 12 && <input type="search" placeholder="Find a property or a value" aria-label="Find a property" value={filter} onChange={(e) => setFilter(e.target.value)} className="info-filter" />}
              <div className="info-scroll">
                <table className="info-table" data-testid="info-properties">
                  <tbody>
                    {props.map(([k, v]) => (
                      <tr key={k}>
                        <th title={k}>{keyTitle(k)}</th>
                        <td title={v.length > 120 ? v : undefined}>{v === "" ? "—" : v.length > 300 ? v.slice(0, 300) + "…" : v}</td>
                      </tr>
                    ))}
                    {props.length === 0 && (
                      <tr>
                        <td className="muted">Nothing matches.</td>
                      </tr>
                    )}
                  </tbody>
                </table>
              </div>
            </>
          )}
        </>
      )}
    </Modal>
  );
}
