import { useState } from "react";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { api, ApiError } from "../api/client";
import { Modal } from "./Modal";
import { PERMISSION_TEXT, type Manifest } from "../plugins/types";
import { SettingsDialog } from "../plugins/PluginHost";

interface Row {
  id: number;
  key: string;
  name: string;
  version: string;
  description: string;
  manifest: Manifest;
  sha256: string;
  enabled: boolean;
  team_settings: Record<string, unknown>;
}

const text = (f: File) => f.text();

/** Download a text as a file. */
function save(name: string, text: string, type: string) {
  const url = URL.createObjectURL(new Blob([text], { type }));
  const a = document.createElement("a");
  a.href = url;
  a.download = name;
  a.click();
  setTimeout(() => URL.revokeObjectURL(url), 1000);
}

/** The code and the manifest of an uploaded plugin: to read, copy and download (the team admin uploaded it, and has no other copy). */
function CodeDialog({ plugin, onClose }: { plugin: Row; onClose(): void }) {
  const [tab, setTab] = useState<"main.js" | "plugin.json">("main.js");
  const [copied, setCopied] = useState(false);
  const code = useQuery({
    queryKey: ["ui-plugin-code", plugin.id, plugin.sha256],
    queryFn: async () => {
      const r = await fetch(`/api/v2/ui-plugins/${plugin.id}/code`, { credentials: "same-origin" });
      if (!r.ok) throw new Error(`The code could not be loaded (${r.status}).`);
      return r.text();
    },
  });
  const manifest = JSON.stringify(plugin.manifest, null, 2);
  const shown = tab === "main.js" ? (code.data ?? "") : manifest;
  return (
    <Modal title={`${plugin.name} ${plugin.version}`} onClose={onClose} wide className="code-modal">
      <div className="row-inline" style={{ justifyContent: "space-between" }}>
        <div className="seg" role="tablist">
          {(["main.js", "plugin.json"] as const).map((t) => (
            <button key={t} role="tab" aria-selected={tab === t} className={tab === t ? "active" : ""} onClick={() => setTab(t)}>
              {t}
            </button>
          ))}
        </div>
        <span className="row-inline" style={{ margin: 0 }}>
          <button
            className="btn"
            disabled={code.isLoading}
            onClick={() => {
              void navigator.clipboard?.writeText(shown).then(() => {
                setCopied(true);
                setTimeout(() => setCopied(false), 1500);
              });
            }}
          >
            {copied ? "Copied" : "Copy"}
          </button>
          <button className="btn" disabled={code.isLoading} onClick={() => save(tab, shown, tab === "main.js" ? "text/javascript" : "application/json")} data-testid="plugin-download">
            Download {tab}
          </button>
        </span>
      </div>
      {code.isError ? <p className="error">{String(code.error)}</p> : <pre className="code-view" data-testid="plugin-code" tabIndex={0}>{code.isLoading ? "Loading…" : shown}</pre>}
      <p className="muted small">
        Fingerprint {plugin.sha256.slice(0, 12)}. The manifest is shown as the server stores it (checked and normalised); upload the files again to change the plugin.
      </p>
    </Modal>
  );
}

/** Team admins: the viewer plugins of a team (upload, read and download the code, switch off, team defaults for the settings, remove). */
export function UiPluginsAdmin({ teamId }: { teamId: number }) {
  const qc = useQueryClient();
  const key = ["ui-plugins-admin", teamId];
  const q = useQuery({ queryKey: key, queryFn: () => api<{ enabled: boolean; items: Row[] }>(`/api/v2/teams/${teamId}/ui-plugins`), staleTime: 0 });
  const [error, setError] = useState<string | null>(null);
  const [defaults, setDefaults] = useState<Row | null>(null);
  const [viewing, setViewing] = useState<Row | null>(null);
  const run = async (f: () => Promise<unknown>) => {
    setError(null);
    try {
      await f();
      await qc.invalidateQueries({ queryKey: key });
      await qc.invalidateQueries({ queryKey: ["ui-plugins"] });
    } catch (e) {
      setError(e instanceof ApiError ? e.detail : String(e));
    }
  };
  const upload = (files: FileList | null) =>
    run(async () => {
      const list = [...(files ?? [])];
      const manifestFile = list.find((f) => f.name.endsWith(".json"));
      const codeFile = list.find((f) => f.name.endsWith(".js"));
      if (!manifestFile || !codeFile) throw new ApiError(400, "Choose the two files of the plugin together: plugin.json and its .js file.");
      let manifest: unknown;
      try {
        manifest = JSON.parse(await text(manifestFile));
      } catch {
        throw new ApiError(400, `${manifestFile.name} is not valid JSON.`);
      }
      await api(`/api/v2/teams/${teamId}/ui-plugins`, { method: "PUT", json: { manifest, code: await text(codeFile) } });
    });
  if (!q.data) return null;
  return (
    <section className="team-section glass" data-testid="ui-plugins-admin">
      <div className="team-section-head">
        <div>
          <h4>Viewer plugins</h4>
          <p className="muted small">Code that runs in a closed box next to the image in the annotation view (no network, only the data it asks for). Every member switches a plugin on for themselves and sees what it may do first.</p>
        </div>
        {q.data.enabled && (
          <label className="btn" style={{ whiteSpace: "nowrap" }}>
            Add or update a plugin…
            <input type="file" multiple accept=".json,.js" hidden onChange={(e) => { void upload(e.target.files); e.target.value = ""; }} data-testid="plugin-upload" />
          </label>
        )}
      </div>
      {!q.data.enabled && <p className="muted small team-empty">Plugins are not switched on on this server: ask the site administrator to set EXACT_UI_PLUGINS=1.</p>}
      {error && <p className="error team-empty">{error}</p>}
      {q.data.enabled && q.data.items.length === 0 && <p className="muted small team-empty">No plugins yet. Choose <em>plugin.json</em> and its <em>.js</em> file together.</p>}
      {q.data.items.map((p) => (
        <div className="plugin-admin-row" key={p.id} data-testid={`plugin-row-${p.key}`}>
          <div className="plugin-admin-main">
            <div className="plugin-admin-name">
              <strong>{p.name}</strong>
              <span className="muted small">{p.version}</span>
            </div>
            <div className="muted small">{p.description}</div>
            <div className="plugin-admin-chips">
              {p.manifest.permissions.length === 0 && <span className="chip">asks for no data</span>}
              {p.manifest.permissions.map((x) => (
                <span className="chip" key={x} title={PERMISSION_TEXT[x] ?? x}>
                  {x}
                </span>
              ))}
              <span className="chip">{p.manifest.surfaces.length} panel{p.manifest.surfaces.length === 1 ? "" : "s"}</span>
              {p.manifest.settings.length > 0 && <span className="chip">{p.manifest.settings.length} settings</span>}
            </div>
          </div>
          <div className="plugin-admin-actions">
            <label className="check">
              <input type="checkbox" checked={p.enabled} onChange={(e) => run(() => api(`/api/v2/ui-plugins/${p.id}`, { method: "PATCH", json: { enabled: e.target.checked } }))} aria-label={`${p.name} available`} /> available
            </label>
            <div className="plugin-admin-buttons">
              <button className="btn ghost small" onClick={() => setViewing(p)} data-testid={`plugin-code-${p.key}`}>
                Code
              </button>
              {p.manifest.settings.length > 0 && (
                <button className="btn ghost small" onClick={() => setDefaults(p)}>
                  Team defaults
                </button>
              )}
              <button className="btn ghost small" onClick={() => window.confirm(`Remove the plugin “${p.name}”? Its settings of the members go too.`) && run(() => api(`/api/v2/ui-plugins/${p.id}`, { method: "DELETE" }))}>
                Remove
              </button>
            </div>
          </div>
        </div>
      ))}
      {viewing && <CodeDialog plugin={viewing} onClose={() => setViewing(null)} />}
      {defaults && (
        <SettingsDialog
          plugin={{ name: `${defaults.name} (team defaults)`, manifest: defaults.manifest, settings: { ...Object.fromEntries(defaults.manifest.settings.filter((f) => f.default !== undefined).map((f) => [f.key, f.default])), ...defaults.team_settings } }}
          image={null}
          onClose={() => setDefaults(null)}
          onSave={(s) => {
            void run(() => api(`/api/v2/ui-plugins/${defaults.id}`, { method: "PATCH", json: { team_settings: s } }));
            setDefaults(null);
          }}
        />
      )}
    </section>
  );
}
