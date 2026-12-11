import { useState } from "react";
import { Link, useNavigate, useParams } from "react-router-dom";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { api, ApiError } from "../api/client";
import { Modal } from "../components/Modal";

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
}

const msg = (e: unknown) => (e instanceof ApiError || e instanceof Error ? e.message : String(e));

/** The tables (spreadsheets) of an image set. */
export function TablesPage() {
  const { setId } = useParams();
  const id = Number(setId);
  const navigate = useNavigate();
  const qc = useQueryClient();
  const set = useQuery({ queryKey: ["set-name", id], queryFn: () => api<{ name: string }>(`/api/v2/image-sets/${id}?fields=id,name`) });
  const list = useQuery({ queryKey: ["tables", id], queryFn: () => api<{ items: TableMeta[]; can_write: boolean }>(`/api/v2/image-sets/${id}/tables`), staleTime: 0 });
  const [creating, setCreating] = useState(false);
  const [name, setName] = useState("");
  const [description, setDescription] = useState("");
  const [error, setError] = useState<string | null>(null);
  const create = async () => {
    try {
      const t = await api<TableMeta>(`/api/v2/image-sets/${id}/tables`, { method: "POST", json: { name, description } });
      void qc.invalidateQueries({ queryKey: ["tables", id] });
      navigate(`/tables/${t.id}`);
    } catch (e) {
      setError(msg(e));
    }
  };
  const remove = async (t: TableMeta) => {
    if (!window.confirm(`Delete the table “${t.name}” with all its versions?`)) return;
    try {
      await api(`/api/v2/tables/${t.id}`, { method: "DELETE" });
      void qc.invalidateQueries({ queryKey: ["tables", id] });
    } catch (e) {
      setError(msg(e));
    }
  };
  const canWrite = !!list.data?.can_write;
  return (
    <section className="main" data-testid="tables-page">
      <div className="crumbs">
        <Link to="/">Image sets</Link> / <Link to={`/sets/${id}`}>{set.data?.name ?? "…"}</Link> / <span>Tables</span>
      </div>
      <div className="toolbar">
        <h2>Tables</h2>
        <span className="spacer" />
        {canWrite && (
          <button className="btn primary" onClick={() => setCreating(true)} data-testid="table-new">
            New table…
          </button>
        )}
      </div>
      {error && <p className="error" role="alert">{error}</p>}
      {list.data?.items.length === 0 && <p className="muted">This image set has no tables yet. A table holds data that belongs to the images, such as scores or clinical values.</p>}
      {(list.data?.items.length ?? 0) > 0 && (
        <table className="admin-table" data-testid="table-list">
          <thead>
            <tr>
              <th>Name</th>
              <th>Rows × columns</th>
              <th>Version</th>
              <th>Changed</th>
              <th>Created by</th>
              <th />
            </tr>
          </thead>
          <tbody>
            {list.data?.items.map((t) => (
              <tr key={t.id}>
                <td>
                  <Link to={`/tables/${t.id}`} data-testid="table-open">
                    {t.name}
                  </Link>
                  {t.description && <div className="muted small">{t.description}</div>}
                </td>
                <td>{t.version ? `${t.rows} × ${t.cols}` : "empty"}</td>
                <td>{t.version || "–"}</td>
                <td className="muted small">{new Date(t.updated_at).toLocaleString()}</td>
                <td>{t.creator_name ?? "–"}</td>
                <td className="row-actions">
                  {canWrite && (
                    <button className="btn ghost small" onClick={() => void remove(t)}>
                      Delete
                    </button>
                  )}
                </td>
              </tr>
            ))}
          </tbody>
        </table>
      )}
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
    </section>
  );
}
