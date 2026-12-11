import { useCallback, useEffect, useRef, useState } from "react";
import { Link, useNavigate, useParams, useSearchParams } from "react-router-dom";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import OpenSeadragon from "openseadragon";
import { api } from "../api/client";
import { POINTER_GESTURES } from "../viewer-core/gestures";
import { loadTileSource } from "../viewer-core/tileSource";
import { isTypingTarget } from "../viewer-core/shortcuts";
import { nextOpen, popupPosition, viewWindow, type Box } from "../viewer-core/study";

export interface StudyClass {
  key: string;
  name: string;
  color: string;
}
interface Run {
  id: number;
  name: string;
  description: string;
  classes: StudyClass[];
  context_factor: number;
  min_view_px: number;
  status: string;
  finished: boolean;
  total: number;
  answers: (string | null)[];
}
interface Item {
  n: number;
  image: number;
  frame: number | null;
  point: boolean;
  box: Box;
  width: number;
  height: number;
  mpp: number;
  class: string | null;
}

/**
 * A study, as a participant sees it: one annotation after the other, shown by a frame around it, and a popup of classes beside the frame.
 * Nothing about the annotation (its class, who made it, the others around it) is shown. Back and forth through the list is free, and an
 * answer can be changed until the study is closed.
 */
export function StudyPage() {
  const { studyId } = useParams();
  const id = Number(studyId);
  const navigate = useNavigate();
  const [search, setSearch] = useSearchParams();
  const qc = useQueryClient();
  const run = useQuery({ queryKey: ["study-run", id], queryFn: () => api<Run>(`/api/v2/study-runs/${id}`), staleTime: Infinity, gcTime: 0 });
  const [answers, setAnswers] = useState<(string | null)[]>([]);
  const [n, setN] = useState<number | null>(null);
  const [summary, setSummary] = useState(false);
  const [finished, setFinished] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(true);
  const host = useRef<HTMLDivElement>(null);
  const body = useRef<HTMLDivElement>(null);
  const popup = useRef<HTMLDivElement>(null);
  const viewerRef = useRef<OpenSeadragon.Viewer | null>(null);
  const frameEl = useRef<HTMLDivElement | null>(null);
  const frameRect = useRef<OpenSeadragon.Rect | null>(null);
  const openKey = useRef("");

  // the answers so far, and where to start: the first item without an answer (or the one in the address)
  useEffect(() => {
    if (!run.data || n != null) return;
    setAnswers(run.data.answers);
    setFinished(run.data.finished);
    const asked = Number(search.get("n"));
    const first = run.data.answers.findIndex((a) => a == null);
    setN(Number.isFinite(asked) && search.get("n") != null ? Math.min(Math.max(asked, 0), run.data.total - 1) : first < 0 ? 0 : first);
  }, [run.data, n, search]);

  const total = run.data?.total ?? 0;
  const item = useQuery({
    queryKey: ["study-item", id, n],
    queryFn: () => api<Item>(`/api/v2/study-runs/${id}/items/${n}`),
    enabled: n != null && total > 0 && !summary,
    staleTime: 60_000,
    gcTime: 5 * 60_000,
  });
  // the next and the previous one are fetched ahead
  useEffect(() => {
    if (n == null) return;
    for (const m of [n + 1, n - 1]) if (m >= 0 && m < total) void qc.prefetchQuery({ queryKey: ["study-item", id, m], queryFn: () => api<Item>(`/api/v2/study-runs/${id}/items/${m}`), staleTime: 60_000 });
  }, [n, total, id, qc]);
  useEffect(() => {
    if (n != null && !summary) setSearch({ n: String(n) }, { replace: true });
  }, [n, summary, setSearch]);

  // the popup follows the frame
  const place = useCallback(() => {
    const v = viewerRef.current;
    const el = popup.current;
    const r = frameRect.current;
    if (!v || !el || !r || !host.current) return;
    const f = v.viewport.viewportToViewerElementRectangle(r);
    const p = popupPosition({ left: f.x, top: f.y, width: f.width, height: f.height }, { width: el.offsetWidth, height: el.offsetHeight }, { width: host.current.clientWidth, height: host.current.clientHeight });
    el.style.left = `${Math.round(p.left)}px`;
    el.style.top = `${Math.round(p.top)}px`;
    el.dataset.side = p.side;
  }, []);

  // the viewer
  useEffect(() => {
    if (!host.current) return;
    const v = OpenSeadragon({ element: host.current, prefixUrl: "", showNavigationControl: false, showNavigator: false, gestureSettingsMouse: POINTER_GESTURES, gestureSettingsPen: POINTER_GESTURES, maxZoomPixelRatio: 6, animationTime: 0.2, blendTime: 0.1, immediateRender: false });
    v.addHandler("canvas-key", (e) => {
      e.preventDefaultAction = true;
    });
    const el = document.createElement("div");
    el.className = "study-frame";
    el.setAttribute("data-testid", "study-frame");
    frameEl.current = el;
    viewerRef.current = v;
    for (const ev of ["animation", "animation-finish", "resize", "open"] as const) v.addHandler(ev, place);
    return () => {
      v.destroy();
      viewerRef.current = null;
      frameEl.current = null;
      openKey.current = "";
    };
  }, [place]);

  /** Fit the field of view around the annotation and put the frame on it. */
  const fit = useCallback(
    (it: Item, immediately: boolean) => {
      const v = viewerRef.current;
      const first = v?.world.getItemAt(0);
      const r = run.data;
      if (!v || !first || !r || !host.current || !frameEl.current) return;
      const aspect = Math.max(0.2, host.current.clientWidth / Math.max(1, host.current.clientHeight));
      const win = viewWindow(it.box, r.context_factor, r.min_view_px, aspect);
      // the frame: the box with a little air; a point gets a small square
      const bw = it.box.x_max - it.box.x_min;
      const bh = it.box.y_max - it.box.y_min;
      const air = 0.06 * Math.max(bw, bh, win.h * 0.05);
      const fb = { x: it.box.x_min - air, y: it.box.y_min - air, w: bw + 2 * air, h: bh + 2 * air };
      const rect = first.imageToViewportRectangle(fb.x, fb.y, fb.w, fb.h);
      frameRect.current = rect;
      v.removeOverlay(frameEl.current);
      v.addOverlay(frameEl.current, rect);
      v.viewport.fitBounds(first.imageToViewportRectangle(win.x, win.y, win.w, win.h), immediately);
      place();
    },
    [run.data, place],
  );

  // show the item: open its slide if it is another one, then fit
  const current = item.data;
  const currentRef = useRef<Item | null>(null);
  currentRef.current = current ?? null;
  useEffect(() => {
    const v = viewerRef.current;
    if (!v || !current || !run.data) return;
    let gone = false;
    const key = `${current.image}:${current.frame ?? 0}`;
    const show = () => {
      if (gone) return;
      setBusy(false);
      fit(current, true);
    };
    if (openKey.current === key && v.world.getItemCount() > 0) {
      show();
      return;
    }
    setBusy(true);
    openKey.current = key;
    loadTileSource(current.image, 1, current.frame ?? 0)
      .then((src) => {
        if (gone) return;
        v.addOnceHandler("open", show);
        if (src) v.open(src);
      })
      .catch((e: Error) => {
        if (!gone) {
          setError(e.message);
          setBusy(false);
        }
      });
    return () => {
      gone = true;
    };
  }, [current, run.data, fit]);
  useEffect(() => {
    const t = window.requestAnimationFrame(place);
    return () => window.cancelAnimationFrame(t);
  }, [current, place, answers, summary]);
  useEffect(() => {
    const onResize = () => currentRef.current && fit(currentRef.current, true);
    window.addEventListener("resize", onResize);
    return () => window.removeEventListener("resize", onResize);
  }, [fit]);

  const open = run.data?.status === "open";
  const classes = run.data?.classes ?? [];
  const answered = answers.filter((a) => a != null).length;
  const goto = useCallback(
    (i: number) => {
      if (total === 0) return;
      setSummary(false);
      setN(Math.min(Math.max(i, 0), total - 1));
    },
    [total],
  );
  const next = useCallback(() => {
    if (n == null) return;
    if (n >= total - 1) setSummary(true);
    else goto(n + 1);
  }, [n, total, goto]);
  const jumpOpen = useCallback(() => {
    const i = nextOpen(answers, n ?? 0);
    if (i != null) goto(i);
  }, [answers, n, goto]);

  const choose = useCallback(
    async (key: string | null) => {
      if (n == null || !open) return;
      const before = answers[n];
      if (before === key) {
        if (key != null) next(); // the same answer again: go on
        return;
      }
      setAnswers((a) => a.map((x, i) => (i === n ? key : x)));
      setError(null);
      try {
        await api(`/api/v2/study-runs/${id}/items/${n}/vote`, { method: "PUT", json: { class: key } });
        qc.setQueryData<Item>(["study-item", id, n], (it) => (it ? { ...it, class: key } : it));
        // a first answer moves on; changing an answer stays, so that the change can be seen
        if (key != null && before == null) window.setTimeout(() => (n >= total - 1 ? setSummary(true) : setN((m) => (m === n ? n + 1 : m))), 160);
      } catch (e) {
        setAnswers((a) => a.map((x, i) => (i === n ? before : x)));
        setError(e instanceof Error ? e.message : "The answer could not be saved.");
      }
    },
    [n, open, answers, id, qc, next, total],
  );

  useEffect(() => {
    const key = (e: KeyboardEvent) => {
      if (e.ctrlKey || e.metaKey || e.altKey || isTypingTarget(e.target)) return;
      if (/^[1-9]$/.test(e.key) && !summary) {
        const c = classes[Number(e.key) - 1];
        if (c) {
          e.preventDefault();
          void choose(c.key);
        }
      } else if (e.key === "ArrowRight") {
        e.preventDefault();
        next();
      } else if (e.key === "ArrowLeft") {
        e.preventDefault();
        if (summary) goto(total - 1);
        else if (n != null) goto(n - 1);
      } else if (e.key.toLowerCase() === "n") jumpOpen();
      else if ((e.key === "Backspace" || e.key === "Delete") && !summary) {
        e.preventDefault();
        void choose(null);
      } else if (e.key === "0" || e.key === "Home") {
        if (currentRef.current) fit(currentRef.current, false);
      }
    };
    window.addEventListener("keydown", key);
    return () => window.removeEventListener("keydown", key);
  }, [classes, choose, next, goto, jumpOpen, fit, n, summary, total]);

  const finish = async () => {
    try {
      await api(`/api/v2/study-runs/${id}/finish`, { method: "POST", json: {} });
      setFinished(true);
      void qc.invalidateQueries({ queryKey: ["study-runs"] });
    } catch (e) {
      setError(e instanceof Error ? e.message : "Could not finish.");
    }
  };

  if (run.isError) return <p className="muted" style={{ padding: 24 }}>This study is not open for you. <Link to="/studies">Your studies</Link></p>;
  const sel = current && n != null ? answers[n] : null;
  return (
    <div className="viewer-shell study" data-testid="study-page">
      <header className="viewer-bar glass">
        <button className="btn" onClick={() => navigate("/studies")}>
          ← Studies
        </button>
        <strong className="grow">{run.data?.name ?? "Study"}</strong>
        <span className="muted" data-testid="study-count">
          {summary ? "Summary" : n != null ? `Item ${n + 1} / ${total}` : ""} · {answered} answered
        </span>
      </header>
      <div className="viewer-body" ref={body}>
        <div ref={host} className="osd" />
        {busy && !error && <div className="study-busy muted">Loading…</div>}
        {!open && run.data && <div className="study-closed glass" role="status">This study is {run.data.status}: the answers can no longer be changed.</div>}
        {!summary && current && (
          <div ref={popup} className="study-popup glass" data-testid="study-popup" role="group" aria-label="Choose a class">
            {classes.map((c, i) => (
              <button key={c.key} className={`study-class ${sel === c.key ? "on" : ""}`} style={{ ["--cls" as string]: c.color }} onClick={() => void choose(c.key)} disabled={!open} data-testid={`study-class-${i + 1}`} aria-pressed={sel === c.key}>
                <kbd>{i + 1}</kbd>
                <span className="swatch" />
                {c.name}
              </button>
            ))}
            {sel != null && open && (
              <button className="btn ghost small study-clear" onClick={() => void choose(null)} title="Remove my answer (Backspace)">
                Clear answer
              </button>
            )}
          </div>
        )}
        {summary && run.data && (
          <div className="study-summary glass" data-testid="study-summary">
            <h3>{finished ? "Thank you!" : "End of the list"}</h3>
            <p>
              {answered} of {total} answered{total - answered > 0 ? `, ${total - answered} still open` : ""}.
            </p>
            <div className="row">
              {total - answered > 0 && (
                <button className="btn primary" onClick={jumpOpen}>
                  Go to the next open one
                </button>
              )}
              <button className="btn" onClick={() => goto(0)}>
                Review from the start
              </button>
              {open && !finished && (
                <button className={`btn ${total - answered === 0 ? "primary" : ""}`} onClick={() => void finish()} data-testid="study-finish">
                  {total - answered > 0 ? "Finish anyway" : "Finish"}
                </button>
              )}
            </div>
            {finished && <p className="muted small">Your answers are saved. You can still go back and change them while the study is open.</p>}
          </div>
        )}
        {error && <div className="study-error glass error" role="alert">{error}</div>}
      </div>
      <footer className="study-nav glass" data-testid="study-nav">
        <button className="btn" onClick={() => (summary ? goto(total - 1) : n != null && goto(n - 1))} disabled={n == null || (!summary && n === 0)} aria-label="Previous" data-testid="study-prev">
          ◀ Back
        </button>
        <Strip answers={answers} current={summary ? -1 : n ?? -1} onPick={goto} />
        <button className="btn" onClick={next} disabled={n == null || summary} aria-label="Next" data-testid="study-next">
          {n != null && n >= total - 1 ? "End ▶" : "Next ▶"}
        </button>
        <button className="btn ghost" onClick={jumpOpen} disabled={answered >= total} title="The next item without an answer (N)" data-testid="study-open">
          Next open
        </button>
      </footer>
    </div>
  );
}

/** One thin cell for every item: answered, open, the one on the screen; click to go there. */
function Strip({ answers, current, onPick }: { answers: (string | null)[]; current: number; onPick(i: number): void }) {
  const canvas = useRef<HTMLCanvasElement>(null);
  const wrap = useRef<HTMLDivElement>(null);
  const [w, setW] = useState(400);
  useEffect(() => {
    const el = wrap.current;
    if (!el) return;
    const ro = new ResizeObserver(() => setW(Math.max(100, Math.floor(el.clientWidth))));
    ro.observe(el);
    setW(Math.max(100, Math.floor(el.clientWidth)));
    return () => ro.disconnect();
  }, []);
  const total = answers.length;
  useEffect(() => {
    const c = canvas.current;
    if (!c) return;
    const dpr = window.devicePixelRatio || 1;
    c.width = w * dpr;
    c.height = 22 * dpr;
    const g = c.getContext("2d");
    if (!g) return;
    g.scale(dpr, dpr);
    g.clearRect(0, 0, w, 22);
    const cell = Math.max(1, w / Math.max(total, 1));
    const gap = cell >= 5 ? 1 : 0;
    // several items to a pixel column: the column is open when one of them is
    const cols = Math.min(w, Math.max(total, 1));
    for (let x = 0; x < cols; x++) {
      const a = Math.floor((x * total) / cols);
      const b = Math.max(a + 1, Math.floor(((x + 1) * total) / cols));
      let open = false;
      for (let i = a; i < b && !open; i++) open = answers[i] == null;
      g.fillStyle = open ? "rgba(255,255,255,0.18)" : "#8b2fd6";
      const left = (x * w) / cols;
      g.fillRect(left, 4, Math.max(1, w / cols - gap), 14);
    }
    if (current >= 0 && total > 0) {
      const x = ((current + 0.5) * w) / total;
      g.fillStyle = "#fff";
      g.fillRect(Math.round(x) - 1, 0, 3, 22);
    }
  }, [answers, current, w, total]);
  return (
    <div ref={wrap} className="study-strip" data-testid="study-strip">
      <canvas
        ref={canvas}
        style={{ width: "100%", height: 22 }}
        onPointerDown={(e) => {
          const r = e.currentTarget.getBoundingClientRect();
          onPick(Math.min(total - 1, Math.max(0, Math.floor(((e.clientX - r.left) / r.width) * total))));
        }}
        aria-label="All items: click to go to one"
      />
    </div>
  );
}
