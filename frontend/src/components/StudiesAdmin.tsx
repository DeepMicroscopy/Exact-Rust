import { useEffect, useMemo, useState } from "react";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { api, listAll } from "../api/client";
import { Modal } from "./Modal";

interface AdminMeLike {
  is_site_admin: boolean;
  admin_team_ids: number[];
}
interface StudyRow {
  id: number;
  name: string;
  team: number;
  team_name: string;
  status: string;
  items: number;
  participants: number;
  finished: number;
}
interface StudyClassDef {
  key?: string;
  name: string;
  color: string;
  type_id?: number | null;
}
interface StudyDetailData {
  id: number;
  team: number;
  team_name: string;
  name: string;
  description: string;
  classes: StudyClassDef[];
  context_factor: number;
  min_view_px: number;
  status: "draft" | "open" | "closed";
  items: number;
  merged_items?: number;
  selection?: { merge_experts?: boolean; iou_threshold?: number; annotations?: number; experts?: number };
  by_type: { id: number | null; name: string; count: number }[];
  participants: { user: number; username: string; finished_at: string | null; answered: number }[];
}
interface Preview {
  count: number;
  skipped: number;
  annotations: number;
  experts: number;
  matched: number;
  items: number;
  by_type: { id: number; name: string; color: string; count: number }[];
}

const CONTEXTS = [
  { factor: 2, label: "Close: twice the size of the annotation" },
  { factor: 4, label: "Normal: 4 times the size" },
  { factor: 8, label: "Wide: 8 times the size" },
  { factor: 16, label: "Very wide: 16 times the size" },
];

const msg = (e: unknown) => (e instanceof Error ? e.message : String(e));

/** Administration of studies: annotations of a team are bundled, participants review them blind. */
export function StudiesTab({ me }: { me: AdminMeLike }) {
  const qc = useQueryClient();
  const list = useQuery({ queryKey: ["admin-studies"], queryFn: () => api<StudyRow[]>("/api/v2/studies"), staleTime: 0 });
  const [creating, setCreating] = useState(false);
  const [openId, setOpenId] = useState<number | null>(null);
  const refresh = () => void qc.invalidateQueries({ queryKey: ["admin-studies"] });
  return (
    <div data-testid="studies-admin">
      <div className="toolbar">
        <h3>Studies</h3>
        <button className="btn primary" onClick={() => setCreating(true)} data-testid="study-new">
          New study…
        </button>
      </div>
      <p className="muted small">
        A study bundles annotations of a team. The participants see one annotation after the other, framed, without its class or author, and give each one a class. Consensus is evaluated afterwards from the answers.
      </p>
      {list.data?.length === 0 && <p className="muted">No study yet.</p>}
      {(list.data?.length ?? 0) > 0 && (
        <table className="admin-table" data-testid="study-table">
          <thead>
            <tr>
              <th>Name</th>
              <th>Team</th>
              <th>Status</th>
              <th>Annotations</th>
              <th>Participants</th>
              <th />
            </tr>
          </thead>
          <tbody>
            {list.data?.map((s) => (
              <tr key={s.id}>
                <td>{s.name}</td>
                <td>{s.team_name}</td>
                <td>{s.status}</td>
                <td>{s.items}</td>
                <td>
                  {s.finished} of {s.participants} finished
                </td>
                <td className="row-actions">
                  <button className="btn small" onClick={() => setOpenId(s.id)} data-testid="study-manage">
                    Manage
                  </button>
                </td>
              </tr>
            ))}
          </tbody>
        </table>
      )}
      {creating && (
        <NewStudy
          me={me}
          onClose={() => setCreating(false)}
          onCreated={(id) => {
            setCreating(false);
            refresh();
            setOpenId(id);
          }}
        />
      )}
      {openId != null && <StudyDetail id={openId} onClose={() => { setOpenId(null); refresh(); }} />}
    </div>
  );
}

function NewStudy({ me, onClose, onCreated }: { me: AdminMeLike; onClose(): void; onCreated(id: number): void }) {
  const teams = useQuery({ queryKey: ["admin-teams"], queryFn: () => listAll<{ id: number; name: string }>("/api/v2/teams", { fields: "id,name" }), staleTime: 0 });
  const sets = useQuery({ queryKey: ["image-set-names"], queryFn: () => listAll<{ id: number; name: string; team: number }>("/api/v2/image-sets", { fields: "id,name,team" }) });
  const mine = (teams.data ?? []).filter((t) => me.is_site_admin || me.admin_team_ids.includes(t.id));
  const [team, setTeam] = useState<number | null>(null);
  const teamId = team ?? mine[0]?.id ?? null;
  const [name, setName] = useState("");
  const [description, setDescription] = useState("");
  const [picked, setPicked] = useState<Set<number>>(new Set());
  const [types, setTypes] = useState<Set<number> | null>(null); // null: all
  const [sample, setSample] = useState("");
  const [merge, setMerge] = useState(true);
  const [iou, setIou] = useState(0.5);
  const [factor, setFactor] = useState(4);
  const [minPx, setMinPx] = useState(200);
  const [classes, setClasses] = useState<StudyClassDef[]>([]);
  const [preview, setPreview] = useState<Preview | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const teamSets = (sets.data ?? []).filter((s) => s.team === teamId);
  const pickedKey = [...picked].sort((a, b) => a - b).join(",");
  const typesKey = types ? [...types].sort((a, b) => a - b).join(",") : "all";
  const sampleN = sample.trim() && Number(sample) > 0 ? Number(sample) : null;
  const iouOk = iou > 0 && iou <= 1;
  useEffect(() => {
    setPicked(new Set());
    setTypes(null);
  }, [teamId]);
  // how many annotations the chosen image sets hold, by type
  useEffect(() => {
    if (teamId == null || picked.size === 0) {
      setPreview(null);
      return;
    }
    if (!iouOk) return;
    let gone = false;
    const timer = setTimeout(() => {
      api<Preview>("/api/v2/studies/preview", {
        method: "POST",
        json: { team: teamId, image_sets: [...picked], annotation_types: types ? [...types] : [], sample: sampleN, merge_experts: merge, iou_threshold: iou },
      })
        .then((p) => !gone && (setPreview(p), setError(null)))
        .catch((e) => !gone && setError(msg(e)));
    }, 250);
    return () => {
      gone = true;
      clearTimeout(timer);
    };
  }, [teamId, pickedKey, typesKey, sampleN, merge, iou, iouOk]);
  const chosenTypes = preview?.by_type.filter((t) => types == null || types.has(t.id)) ?? [];
  const wanted = preview?.count ?? 0; // items, after the types, the joining of experts and the sample
  const fromTypes = () => setClasses(chosenTypes.map((t) => ({ name: t.name, color: t.color, type_id: t.id })));
  const toggle = <T,>(s: Set<T>, v: T) => {
    const c = new Set(s);
    if (c.has(v)) c.delete(v);
    else c.add(v);
    return c;
  };
  const create = async () => {
    if (teamId == null) return;
    setBusy(true);
    setError(null);
    try {
      const made = await api<{ id: number }>("/api/v2/studies", {
        method: "POST",
        json: {
          team: teamId,
          name,
          description,
          image_sets: [...picked],
          annotation_types: types ? [...types] : [],
          sample: sampleN,
          merge_experts: merge,
          iou_threshold: iou,
          classes,
          context_factor: factor,
          min_view_px: minPx,
        },
      });
      onCreated(made.id);
    } catch (e) {
      setError(msg(e));
      setBusy(false);
    }
  };
  const ready = name.trim() && teamId != null && wanted > 0 && classes.length >= 2 && classes.every((c) => c.name.trim());
  return (
    <Modal title="New study" onClose={onClose} wide>
      <form
        className="col study-form"
        onSubmit={(e) => {
          e.preventDefault();
          if (ready && !busy) void create();
        }}
      >
        <div className="row">
          <label htmlFor="study-team">Team</label>
          <select id="study-team" value={teamId ?? ""} onChange={(e) => setTeam(Number(e.target.value))} data-testid="study-team">
            {mine.map((t) => (
              <option key={t.id} value={t.id}>
                {t.name}
              </option>
            ))}
          </select>
        </div>
        <div className="row">
          <label htmlFor="study-name">Name</label>
          <input id="study-name" value={name} onChange={(e) => setName(e.target.value)} maxLength={120} size={40} data-testid="study-name" />
        </div>
        <div className="row">
          <label htmlFor="study-desc">Instructions</label>
          <textarea id="study-desc" value={description} onChange={(e) => setDescription(e.target.value)} rows={2} cols={50} placeholder="Shown to the participants, e.g. what the classes mean" />
        </div>

        <h4>1 · Annotations</h4>
        <p className="muted small">Image sets of the team to take the annotations from (segmentations are not part of a study).</p>
        <div className="study-sets" data-testid="study-sets">
          {teamSets.length === 0 && <span className="muted">The team has no image sets.</span>}
          {teamSets.map((s) => (
            <label key={s.id} className="check">
              <input type="checkbox" checked={picked.has(s.id)} onChange={() => setPicked((p) => toggle(p, s.id))} /> {s.name}
            </label>
          ))}
        </div>
        {preview && (
          <>
            <p className="muted small">Annotation types to include:</p>
            <div className="study-sets" data-testid="study-types">
              {preview.by_type.map((t) => (
                <label key={t.id} className="check">
                  <input type="checkbox" checked={types == null || types.has(t.id)} onChange={() => setTypes((cur) => toggle(cur ?? new Set(preview.by_type.map((x) => x.id)), t.id))} />
                  <span className="swatch-dot" style={{ background: t.color }} /> {t.name} ({t.count})
                </label>
              ))}
            </div>
            <div className="row">
              <label htmlFor="study-sample">Random sample</label>
              <input id="study-sample" type="number" min={1} value={sample} onChange={(e) => setSample(e.target.value)} placeholder="all" style={{ width: "7em" }} data-testid="study-sample" />
              <span className="muted small" data-testid="study-count">
                {wanted} item{wanted === 1 ? "" : "s"} in the study{preview.skipped ? ` (${preview.skipped} annotations without a box are left out)` : ""}
              </span>
            </div>
            <div className="row" data-testid="study-merge">
              <label className="check">
                <input type="checkbox" checked={merge} onChange={(e) => setMerge(e.target.checked)} data-testid="study-merge-experts" /> Join the annotations of several experts
              </label>
              <label htmlFor="study-iou">when they overlap by (IoU)</label>
              <input id="study-iou" type="number" min={0.05} max={1} step={0.05} value={iou} disabled={!merge} onChange={(e) => setIou(Number(e.target.value))} style={{ width: "5em" }} data-testid="study-iou" />
            </div>
            <p className="muted small" data-testid="study-merge-info">
              {preview.experts > 1
                ? merge
                  ? `${preview.annotations} annotations by ${preview.experts} experts become ${preview.items} items; ${preview.matched} of these combine the annotations of several experts, so each finding is reviewed once. Boxes are compared; annotations of one expert are never joined with each other.`
                  : `${preview.annotations} annotations by ${preview.experts} experts: every annotation is its own item, so the same finding can be reviewed more than once.`
                : "All annotations are by one expert (or none has an author): there is nothing to join."}
            </p>
            {!iouOk && <p className="error">The overlap has to be above 0 and at most 1.</p>}
          </>
        )}

        <h4>2 · Classes to choose from</h4>
        <div className="col" data-testid="study-classes">
          {classes.map((c, i) => (
            <div key={i} className="row">
              <span className="muted">{i + 1}</span>
              <input value={c.name} onChange={(e) => setClasses((l) => l.map((x, j) => (j === i ? { ...x, name: e.target.value } : x)))} maxLength={60} aria-label={`Class ${i + 1}`} />
              <input type="color" value={c.color} onChange={(e) => setClasses((l) => l.map((x, j) => (j === i ? { ...x, color: e.target.value } : x)))} aria-label={`Colour of class ${i + 1}`} />
              <button type="button" className="btn ghost small" onClick={() => setClasses((l) => l.filter((_, j) => j !== i))} aria-label={`Remove class ${i + 1}`}>
                ✕
              </button>
            </div>
          ))}
          <div className="row">
            <button type="button" className="btn small" onClick={fromTypes} disabled={chosenTypes.length === 0} data-testid="study-classes-from-types">
              Take the classes from the annotation types
            </button>
            <button type="button" className="btn small" onClick={() => setClasses((l) => [...l, { name: "", color: "#888888" }])}>
              Add a class
            </button>
            <button type="button" className="btn small" onClick={() => setClasses((l) => [...l, { name: "Not assessable", color: "#888888" }])}>
              Add “Not assessable”
            </button>
          </div>
        </div>

        <h4>3 · What the participants see</h4>
        <div className="row">
          <label htmlFor="study-context">Context</label>
          <select id="study-context" value={factor} onChange={(e) => setFactor(Number(e.target.value))} data-testid="study-context">
            {CONTEXTS.map((c) => (
              <option key={c.factor} value={c.factor}>
                {c.label}
              </option>
            ))}
          </select>
          <label htmlFor="study-min">at least</label>
          <input id="study-min" type="number" min={16} value={minPx} onChange={(e) => setMinPx(Math.max(16, Number(e.target.value) || 16))} style={{ width: "6em" }} />
          <span>slide pixels</span>
        </div>
        <p className="muted small">The view is always centred on the annotation and fitted to it; participants can still zoom and move, and a key brings them back.</p>

        {error && <p className="error" role="alert">{error}</p>}
        <div className="row">
          <button className="btn primary" disabled={!ready || busy} data-testid="study-create">
            Create the study
          </button>
          <button type="button" className="btn ghost" onClick={onClose}>
            Cancel
          </button>
        </div>
      </form>
    </Modal>
  );
}

function StudyDetail({ id, onClose }: { id: number; onClose(): void }) {
  const qc = useQueryClient();
  const q = useQuery({ queryKey: ["admin-study", id], queryFn: () => api<StudyDetailData>(`/api/v2/studies/${id}`), staleTime: 0 });
  const s = q.data;
  const members = useQuery({
    queryKey: ["admin-study-members", s?.team],
    enabled: !!s,
    staleTime: 0,
    queryFn: async () => (await api<{ members: { id: number; username: string; is_active: boolean }[] }>(`/api/v2/teams/${s?.team}?fields=id,members&expand=members`)).members,
  });
  const [error, setError] = useState<string | null>(null);
  const [adding, setAdding] = useState("");
  const refresh = () => {
    void qc.invalidateQueries({ queryKey: ["admin-study", id] });
    void qc.invalidateQueries({ queryKey: ["admin-studies"] });
  };
  const run = (fn: () => Promise<unknown>) =>
    void fn().then(
      () => {
        setError(null);
        refresh();
      },
      (e) => setError(msg(e)),
    );
  const inStudy = new Set((s?.participants ?? []).map((p) => p.user));
  const candidates = useMemo(() => (members.data ?? []).filter((m) => m.is_active && !inStudy.has(m.id)).sort((a, b) => a.username.localeCompare(b.username)), [members.data, s?.participants]);
  const exportCsv = async () => {
    const v = await api<{ classes: StudyClassDef[]; items: { item: number; annotation: number | null; image: number; original_type_name: string; votes: Record<string, string>; annotations?: { annotation: number; username: string | null; type_name: string | null }[] }[] }>(`/api/v2/studies/${id}/votes`);
    const names = new Map(v.classes.map((c) => [c.key, c.name]));
    const users = [...new Set(v.items.flatMap((i) => Object.keys(i.votes)))].sort();
    const q = (t: string) => `"${t.replace(/"/g, '""')}"`;
    const rows = [["item", "annotation", "image", "original_type", "experts", ...users].map(q).join(",")];
    for (const i of v.items) rows.push([i.item, i.annotation ?? "", i.image, q(i.original_type_name), q((i.annotations ?? []).map((a) => `${a.username ?? "?"}: ${a.type_name ?? "?"}`).join("; ")), ...users.map((u) => (i.votes[u] ? q(names.get(i.votes[u]) ?? i.votes[u]) : ""))].join(","));
    const a = document.createElement("a");
    a.href = URL.createObjectURL(new Blob([rows.join("\n")], { type: "text/csv" }));
    a.download = `study-${id}-answers.csv`;
    a.click();
    URL.revokeObjectURL(a.href);
  };
  if (!s) return <Modal title="Study" onClose={onClose} wide>{q.isError ? <p className="error">The study could not be loaded.</p> : <p className="muted">Loading…</p>}</Modal>;
  const next = s.status === "draft" ? "open" : s.status === "open" ? "closed" : "open";
  const nextLabel = s.status === "draft" ? "Open the study for the participants" : s.status === "open" ? "Close the study" : "Reopen";
  return (
    <Modal title={s.name} onClose={onClose} wide>
      <div className="col study-detail" data-testid="study-detail">
        <p className="muted small">
          Team {s.team_name} · {s.items} items ({s.by_type.map((t) => `${t.count} × ${t.name}`).join(", ")}) · classes: {s.classes.map((c) => c.name).join(", ")}
          {s.selection?.merge_experts && (s.merged_items ?? 0) > 0 && (
            <span data-testid="study-merged">
              {" "}
              · {s.merged_items} items join the annotations of several experts (IoU ≥ {s.selection.iou_threshold})
            </span>
          )}
        </p>
        <div className="row">
          <strong data-testid="study-status">Status: {s.status}</strong>
          <button className="btn primary" onClick={() => run(() => api(`/api/v2/studies/${id}`, { method: "PATCH", json: { status: next } }))} data-testid="study-status-button">
            {nextLabel}
          </button>
          {s.status === "open" && <span className="muted small">Participants see the study under “Studies”.</span>}
        </div>
        <div className="row">
          <label htmlFor="ctx">Context</label>
          <select id="ctx" value={CONTEXTS.some((c) => c.factor === s.context_factor) ? s.context_factor : ""} onChange={(e) => run(() => api(`/api/v2/studies/${id}`, { method: "PATCH", json: { context_factor: Number(e.target.value) } }))}>
            {!CONTEXTS.some((c) => c.factor === s.context_factor) && <option value="">{s.context_factor}×</option>}
            {CONTEXTS.map((c) => (
              <option key={c.factor} value={c.factor}>
                {c.label}
              </option>
            ))}
          </select>
        </div>
        <h4>Participants</h4>
        <table className="admin-table" data-testid="study-participants">
          <tbody>
            {s.participants.map((p) => (
              <tr key={p.user}>
                <td>{p.username}</td>
                <td>
                  {p.answered} of {s.items} answered{p.finished_at ? " · finished" : ""}
                </td>
                <td className="row-actions">
                  <button className="btn ghost small" onClick={() => window.confirm(`Remove ${p.username}? Their answers are deleted.`) && run(() => api(`/api/v2/studies/${id}/participants/${p.user}`, { method: "DELETE" }))}>
                    Remove
                  </button>
                </td>
              </tr>
            ))}
            {s.participants.length === 0 && (
              <tr>
                <td className="muted">Nobody yet. Participants have to be members of the team.</td>
              </tr>
            )}
          </tbody>
        </table>
        {s.status !== "closed" && candidates.length > 0 && (
          <div className="row">
            <select value={adding} onChange={(e) => setAdding(e.target.value)} aria-label="Add a participant" data-testid="study-add-select">
              <option value="">Add a team member…</option>
              {candidates.map((m) => (
                <option key={m.id} value={m.id}>
                  {m.username}
                </option>
              ))}
            </select>
            <button className="btn" disabled={!adding} onClick={() => run(async () => { await api(`/api/v2/studies/${id}/participants/${adding}`, { method: "PUT", json: {} }); setAdding(""); })} data-testid="study-add">
              Add
            </button>
            <button className="btn ghost" onClick={() => run(async () => { for (const m of candidates) await api(`/api/v2/studies/${id}/participants/${m.id}`, { method: "PUT", json: {} }); })}>
              Add all members
            </button>
          </div>
        )}
        <h4>Answers</h4>
        <div className="row">
          <button className="btn" onClick={() => void exportCsv()} data-testid="study-export">
            Download the answers (CSV)
          </button>
          <span className="muted small">One row per annotation, one column per participant.</span>
        </div>
        {error && <p className="error" role="alert">{error}</p>}
        <div className="row">
          <button className="btn ghost" onClick={() => window.confirm(`Delete the study “${s.name}” with all its answers?`) && run(async () => { await api(`/api/v2/studies/${id}`, { method: "DELETE" }); onClose(); })} data-testid="study-delete">
            Delete the study
          </button>
        </div>
      </div>
    </Modal>
  );
}
