import { useCallback, useMemo, useState } from "react";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { api } from "../api/client";
import { FloatingPanel } from "../components/FloatingPanel";
import { Modal } from "../components/Modal";
import { PluginFrame, type FrameState, type ImageInfo } from "./PluginFrame";
import { PERMISSION_TEXT, type PluginList, type SettingField, type UiPlugin } from "./types";

interface Props {
  image: Omit<ImageInfo, "set_name">;
  /** the frame in view (fractional while it moves) and the number of frames */
  position: number;
  frames: number;
  onSeek(frame: number): void;
  onNotify(text: string): void;
}

/**
 * The viewer's side of the team plugins: a "Plugins" button (what is available for this image's team, switched on and off per user),
 * the consent a user gives once for the exact code and permissions, the settings dialog built from the manifest, and one floating
 * panel per surface of every active plugin.
 */
export function PluginHost({ image: img, position, frames, onSeek, onNotify }: Props) {
  const qc = useQueryClient();
  const setName = useQuery({ queryKey: ["set-name", img.set], queryFn: () => api<{ name: string }>(`/api/v2/image-sets/${img.set}?fields=name`), staleTime: 300_000 });
  const image: ImageInfo = useMemo(() => ({ ...img, set_name: setName.data?.name ?? "" }), [img, setName.data?.name]);
  const key = ["ui-plugins", image.id];
  const list = useQuery({ queryKey: key, queryFn: () => api<PluginList>(`/api/v2/images/${image.id}/ui-plugins`), staleTime: 60_000, retry: false });
  const [menu, setMenu] = useState(false);
  const [consent, setConsent] = useState<UiPlugin | null>(null);
  const [settingsFor, setSettingsFor] = useState<UiPlugin | null>(null);
  const [errors, setErrors] = useState<Record<number, string>>({});
  const [heights, setHeights] = useState<Record<string, number>>({});
  const frame: FrameState = useMemo(() => ({ index: Math.round(position), frames, position }), [Math.round(position), frames]); // eslint-disable-line react-hooks/exhaustive-deps

  const plugins = (list.data?.plugins ?? []).filter((p) => !p.manifest.when?.min_frames || frames >= p.manifest.when.min_frames);
  const refresh = () => qc.invalidateQueries({ queryKey: key });
  const save = useCallback(
    async (p: UiPlugin, body: { enabled?: boolean; settings?: Record<string, unknown>; consent?: string }) => {
      await api(`/api/v2/ui-plugins/${p.id}/me`, { method: "PUT", json: body });
      await qc.invalidateQueries({ queryKey: ["ui-plugins", image.id] });
    },
    [qc, image.id],
  );

  if (!list.data?.enabled || plugins.length === 0) return null;
  const active = plugins.filter((p) => p.user_enabled && p.consented);
  const toggle = (p: UiPlugin) => {
    if (!p.user_enabled || !p.consented) {
      if (!p.consented) setConsent(p);
      else void save(p, { enabled: true });
    } else void save(p, { enabled: false });
  };

  return (
    <>
      <span style={{ position: "relative" }}>
        <button className={`btn icon-btn ${active.length ? "on" : ""}`} aria-label="Plugins" aria-expanded={menu} onClick={() => setMenu((m) => !m)} title="Plugins of your team for this image" data-testid="plugins-button">
          <svg viewBox="0 0 24 24" width="18" height="18" fill="none" stroke="currentColor" strokeWidth="1.8" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true">
            <path d="M10 3v3a1 1 0 0 1-1 1H6a2 2 0 0 0-2 2v2h3a2 2 0 0 1 0 4H4v3a2 2 0 0 0 2 2h3v-1a2 2 0 0 1 4 0v1h3a2 2 0 0 0 2-2v-3h-1a2 2 0 0 1 0-4h1V9a2 2 0 0 0-2-2h-3V3z" />
          </svg>
        </button>
        {menu && (
          <div className="plugin-menu glass" role="menu" data-testid="plugins-menu">
            <div className="plugin-menu-title muted small">Plugins of your team</div>
            {plugins.map((p) => (
              <div key={p.id} className="plugin-row" role="menuitemcheckbox" aria-checked={p.user_enabled && p.consented}>
                <label>
                  <input type="checkbox" checked={p.user_enabled && p.consented} onChange={() => toggle(p)} data-testid={`plugin-toggle-${p.key}`} />
                  <span>
                    <strong>{p.name}</strong> <span className="muted small">{p.version}</span>
                    {p.description && <span className="muted small plugin-desc">{p.description}</span>}
                    {errors[p.id] && <span className="plugin-err small">{errors[p.id]}</span>}
                  </span>
                </label>
                {p.manifest.settings.length > 0 && (
                  <button className="btn ghost" onClick={() => setSettingsFor(p)} title="Settings of this plugin" aria-label={`Settings of ${p.name}`}>
                    ⚙
                  </button>
                )}
              </div>
            ))}
          </div>
        )}
      </span>
      {active.flatMap((p) =>
        p.manifest.surfaces.map((sf, i) => {
          const hk = `${p.id}:${sf.id}`;
          return (
            <FloatingPanel key={`${hk}:${image.id}`} title={`${sf.title} · plugin`} onClose={() => void save(p, { enabled: false })} storageKey={`exact.plugin.${p.key}.${sf.id}`} initial={{ right: 16 + i * 24, top: 64 + i * 24 }} className="plugin-panel">
              <div style={{ width: sf.width }}>
                <PluginFrame
                  plugin={p}
                  surface={sf}
                  image={image}
                  frame={frame}
                  settings={p.settings}
                  height={heights[hk] ?? sf.height}
                  onResize={(h) => setHeights((s) => ({ ...s, [hk]: h }))}
                  onSeek={onSeek}
                  onNotify={onNotify}
                  onOpenSettings={() => setSettingsFor(p)}
                  onError={(m) => setErrors((e) => ({ ...e, [p.id]: m }))}
                  onSetting={(k, v) => void save(p, { settings: { ...p.user_settings, [k]: v } })}
                />
              </div>
            </FloatingPanel>
          );
        }),
      )}
      {consent && (
        <ConsentDialog
          plugin={consent}
          onClose={() => setConsent(null)}
          onAllow={async () => {
            await save(consent, { enabled: true, consent: consent.sha256 });
            setConsent(null);
          }}
        />
      )}
      {settingsFor && (
        <SettingsDialog
          plugin={settingsFor}
          image={image}
          onClose={() => setSettingsFor(null)}
          onSave={async (s) => {
            await save(settingsFor, { settings: s });
            setSettingsFor(null);
            void refresh();
          }}
        />
      )}
    </>
  );
}

function ConsentDialog({ plugin, onClose, onAllow }: { plugin: UiPlugin; onClose(): void; onAllow(): void }) {
  const perms = plugin.manifest.permissions;
  return (
    <Modal title={`Switch on “${plugin.name}”?`} onClose={onClose}>
      <p>
        This plugin is code that an administrator of your team provides. It runs in a closed box next to the image: it cannot use the network, cannot read anything else of
        your account, and gets only the data below, which you may see anyway.
      </p>
      <ul className="plugin-perms">
        <li>look at the image you have open (name, size, frame) and the viewer’s look</li>
        {perms.map((p) => (
          <li key={p}>{PERMISSION_TEXT[p] ?? p}</li>
        ))}
      </ul>
      <p className="muted small">
        Version {plugin.version} · fingerprint {plugin.sha256.slice(0, 12)}. You are asked again when the code changes.
      </p>
      <div className="modal-actions">
        <button className="btn" onClick={onClose}>
          Cancel
        </button>
        <button className="btn primary" onClick={onAllow} data-testid="plugin-allow">
          Switch on
        </button>
      </div>
    </Modal>
  );
}

interface TableRow {
  id: number;
  name: string;
}

/** The dialog of a plugin's settings, made from the manifest: the plugin brings no markup of its own. */
export function SettingsDialog({ plugin, image, onClose, onSave }: { plugin: Pick<UiPlugin, "name" | "manifest" | "settings">; image: ImageInfo | null; onClose(): void; onSave(s: Record<string, unknown>): void }) {
  const fields = plugin.manifest.settings;
  const [vals, setVals] = useState<Record<string, unknown>>({ ...plugin.settings });
  const needsTables = !!image && fields.some((f) => f.type === "table" || f.type === "column");
  const tables = useQuery({ queryKey: ["set-tables", image?.set], enabled: needsTables, queryFn: () => api<{ items: TableRow[] }>(`/api/v2/image-sets/${image?.set}/tables`) });
  const set = (k: string, v: unknown) => setVals((s) => ({ ...s, [k]: v }));
  return (
    <Modal title={`${plugin.name}: settings`} onClose={onClose}>
      {fields.map((f) => (
        <FieldInput key={f.key} free={!image} f={f} value={vals[f.key]} onChange={(v) => set(f.key, v)} tables={tables.data?.items ?? []} chosenTable={f.table ? String(vals[f.table] ?? "") : ""} />
      ))}
      <div className="modal-actions">
        <button className="btn" onClick={() => setVals(Object.fromEntries(fields.filter((f) => f.default !== undefined).map((f) => [f.key, f.default])))} title="Back to the values of the plugin">
          Defaults
        </button>
        <button className="btn" onClick={onClose}>
          Cancel
        </button>
        <button className="btn primary" onClick={() => onSave(vals)} data-testid="plugin-settings-save">
          Save
        </button>
      </div>
    </Modal>
  );
}

function FieldInput({ f, value, onChange, tables, chosenTable, free }: { free: boolean; f: SettingField; value: unknown; onChange(v: unknown): void; tables: TableRow[]; chosenTable: string }) {
  const header = useQuery({
    queryKey: ["table-header", chosenTable, tables.length],
    enabled: f.type === "column" && !!chosenTable && tables.length > 0,
    queryFn: async () => {
      const t = tables.find((x) => x.name === chosenTable);
      if (!t) return [] as string[];
      const d = await api<{ csv: string }>(`/api/v2/tables/${t.id}`);
      const first = d.csv.split(/\r?\n/, 1)[0] ?? "";
      const delim = [",", ";", "\t", "|"].map((c) => [c, first.split(c).length] as const).sort((a, b) => b[1] - a[1])[0][0];
      return first.split(delim).map((c) => c.replace(/^"|"$/g, "").trim());
    },
  });
  const label = (
    <span>
      {f.label}
      {f.help && <span className="muted small plugin-help"> {f.help}</span>}
    </span>
  );
  if (f.type === "boolean")
    return (
      <label className="field plugin-check">
        <input type="checkbox" checked={!!value} onChange={(e) => onChange(e.target.checked)} />
        {label}
      </label>
    );
  const select = (options: { value: string; label: string }[], empty: boolean) => (
    <label className="field">
      {label}
      <select value={String(value ?? "")} onChange={(e) => onChange(e.target.value)}>
        {empty && <option value="">–</option>}
        {options.map((o) => (
          <option key={o.value} value={o.value}>
            {o.label}
          </option>
        ))}
      </select>
    </label>
  );
  if (f.type === "select") return select(f.options ?? [], false);
  if (free && (f.type === "table" || f.type === "column"))
    return (
      <label className="field">
        {label}
        <input value={String(value ?? "")} onChange={(e) => onChange(e.target.value)} placeholder={f.type === "table" ? "name of the table" : "name of the column"} />
      </label>
    );
  if (f.type === "table") return select(tables.map((t) => ({ value: t.name, label: t.name })), true);
  if (f.type === "column") return select((header.data ?? []).map((c) => ({ value: c, label: c })), true);
  return (
    <label className="field">
      {label}
      <input
        type={f.type === "number" ? "number" : f.type === "color" ? "color" : "text"}
        value={f.type === "number" ? String(value ?? "") : String(value ?? (f.type === "color" ? "#aa0fea" : ""))}
        min={f.min}
        max={f.max}
        step={f.step ?? (f.type === "number" ? "any" : undefined)}
        onChange={(e) => onChange(f.type === "number" ? (e.target.value === "" ? undefined : Number(e.target.value)) : e.target.value)}
      />
    </label>
  );
}
