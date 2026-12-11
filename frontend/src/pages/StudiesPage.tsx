import { Link } from "react-router-dom";
import { useQuery } from "@tanstack/react-query";
import { api } from "../api/client";

export interface StudyRun {
  id: number;
  name: string;
  description: string;
  finished: boolean;
  total: number;
  answered: number;
}

/** The studies one takes part in. */
export function StudiesPage() {
  const runs = useQuery({ queryKey: ["study-runs"], queryFn: () => api<StudyRun[]>("/api/v2/study-runs"), staleTime: 0 });
  return (
    <section className="main">
      <div className="toolbar">
        <h2>Studies</h2>
      </div>
      {runs.isLoading && <p className="muted">Loading…</p>}
      {runs.data?.length === 0 && <p className="muted">No study is waiting for you.</p>}
      <div className="cards" data-testid="study-list">
        {(runs.data ?? []).map((r) => {
          const pct = r.total ? Math.round((r.answered / r.total) * 100) : 0;
          return (
            <Link key={r.id} to={`/studies/${r.id}`} className="card study-card" data-testid="study-card">
              <h3>{r.name}</h3>
              {r.description && <p className="muted small">{r.description}</p>}
              <div className="study-progress" aria-label={`${pct} % answered`}>
                <span style={{ width: `${pct}%` }} />
              </div>
              <p className="small">
                {r.answered} of {r.total} answered{r.finished ? " · finished" : ""}
              </p>
              <span className="btn primary">{r.answered === 0 ? "Start" : r.answered >= r.total ? "Review" : "Continue"}</span>
            </Link>
          );
        })}
      </div>
    </section>
  );
}
