import { useState } from "react";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { api, ApiError } from "../api/client";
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

/** Team admins: the viewer plugins of a team (upload, switch off, team defaults for the settings, remove). */
export function UiPluginsAdmin({ teamId }: { teamId: number }) {
  const qc = useQueryClient();
  const key = ["ui-plugins-admin", teamId];
  const q = useQuery({ queryKey: key, queryFn: () => api<{ enabled: boolean; items: Row[] }>(`/api/v2/teams/${teamId}/ui-plugins`), staleTime: 0 });
  const [error, setError] = useState<string | null>(null);
  const [defaults, setDefaults] = useState<Row | null>(null);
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
    <section data-testid="ui-plugins-admin">
      <h4>Viewer plugins</h4>
      {!q.data.enabled && <p className="muted small">Plugins are not switched on on this server: ask the site administrator to set EXACT_UI_PLUGINS=1.</p>}
      <p className="muted small">
        Code that runs in a closed box next to the image in the annotation view (no network, only the data it asks for). Every member switches a plugin on for themselves and sees what it may do first.
      </p>
      {error && <p className="error">{error}</p>}
      <table className="admin-table">
        <tbody>
          {q.data.items.map((p) => (
            <tr key={p.id}>
              <td>
                <strong>{p.name}</strong> <span className="muted small">{p.version}</span>
                <div className="muted small">{p.description}</div>
                <div className="muted small">{p.manifest.permissions.length ? `May: ${p.manifest.permissions.map((x) => PERMISSION_TEXT[x] ?? x).join("; ")}` : "Asks for no data"}</div>
              </td>
              <td>
                <label className="check">
                  <input type="checkbox" checked={p.enabled} onChange={(e) => run(() => api(`/api/v2/ui-plugins/${p.id}`, { method: "PATCH", json: { enabled: e.target.checked } }))} aria-label={`${p.name} available`} /> available
                </label>
              </td>
              <td>
                {p.manifest.settings.length > 0 && (
                  <button className="btn ghost small" onClick={() => setDefaults(p)}>
                    Team defaults
                  </button>
                )}
                <button className="btn ghost small" onClick={() => window.confirm(`Remove the plugin “${p.name}”? Its settings of the members go too.`) && run(() => api(`/api/v2/ui-plugins/${p.id}`, { method: "DELETE" }))}>
                  Remove
                </button>
              </td>
            </tr>
          ))}
          {q.data.items.length === 0 && (
            <tr>
              <td className="muted">No plugins yet.</td>
            </tr>
          )}
        </tbody>
      </table>
      {q.data.enabled && (
        <label className="btn" style={{ display: "inline-block", marginTop: 8 }}>
          Add or update a plugin…
          <input type="file" multiple accept=".json,.js" hidden onChange={(e) => { void upload(e.target.files); e.target.value = ""; }} data-testid="plugin-upload" />
        </label>
      )}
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
