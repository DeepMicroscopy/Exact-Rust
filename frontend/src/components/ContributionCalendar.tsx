import { useQuery } from "@tanstack/react-query";
import { useMemo } from "react";
import { api } from "../api/client";

interface Day {
  day: string;
  annotations: number;
  images: number;
  verifications: number;
}
interface Contributions {
  today: string;
  days: Day[];
}

const WEEKS = 53;
const MONTHS = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];

const iso = (d: Date) => `${d.getFullYear()}-${String(d.getMonth() + 1).padStart(2, "0")}-${String(d.getDate()).padStart(2, "0")}`;
const total = (d: Day) => d.annotations + d.images + d.verifications;

/** The shape of the calendar: columns are weeks (Monday on top), the last column holds today. Pure, for the tests. */
export function calendarCells(today: string, days: Day[]) {
  const [y, m, d] = today.split("-").map(Number);
  const end = new Date(y, m - 1, d);
  const weekday = (end.getDay() + 6) % 7; // Monday = 0
  const start = new Date(end);
  start.setDate(end.getDate() - weekday - (WEEKS - 1) * 7);
  const by = new Map(days.map((x) => [x.day, x]));
  const counts = days.map(total).filter((n) => n > 0).sort((a, b) => a - b);
  // four steps by quartiles of the busy days, so one very busy day does not flatten the rest
  const cut = [0.25, 0.5, 0.75].map((q) => counts[Math.max(0, Math.ceil(q * counts.length) - 1)] ?? 1);
  const level = (n: number) => (n === 0 ? 0 : n <= cut[0] ? 1 : n <= cut[1] ? 2 : n <= cut[2] ? 3 : 4);
  const cells: { day: string; level: number; data?: Day; future: boolean; week: number; row: number; month: number }[] = [];
  for (let w = 0; w < WEEKS; w++)
    for (let r = 0; r < 7; r++) {
      const date = new Date(start);
      date.setDate(start.getDate() + w * 7 + r);
      const key = iso(date);
      const data = by.get(key);
      cells.push({ day: key, level: data ? level(total(data)) : 0, data, future: key > today, week: w, row: r, month: date.getMonth() });
    }
  return cells;
}

/** A calendar of squares, one per day of the last year, darker the more the user did (annotations, uploaded images, verifications). */
export function ContributionCalendar({ path, queryKey }: { path: string; queryKey: unknown[] }) {
  const q = useQuery({ queryKey, queryFn: () => api<Contributions>(path), staleTime: 0 });
  const cells = useMemo(() => (q.data ? calendarCells(q.data.today, q.data.days) : []), [q.data]);
  if (q.isLoading) return <p className="muted">Counting…</p>;
  if (q.error || !q.data) return <p className="error">Could not load the contributions.</p>;
  const sum = q.data.days.reduce((n, d) => n + total(d), 0);
  const active = q.data.days.length;
  // a month label above the first week that starts in that month
  const labels: { week: number; text: string }[] = [];
  for (const c of cells) if (c.row === 0 && (c.week === 0 || cells[(c.week - 1) * 7].month !== c.month)) labels.push({ week: c.week, text: MONTHS[c.month] });
  return (
    <div data-testid="contribution-calendar">
      <p className="stat-summary">
        <b>{sum}</b> contributions on <b>{active}</b> days in the last year
      </p>
      <div className="contrib-scroll">
        <div className="contrib" role="img" aria-label={`${sum} contributions in the last year`}>
          {labels.map((l) => (
            <span key={l.week} className="contrib-month" style={{ gridColumn: l.week + 1, gridRow: 1 }}>
              {l.text}
            </span>
          ))}
          {cells.map((c) =>
            c.future ? null : (
              <span
                key={c.day}
                className={`contrib-cell l${c.level}`}
                style={{ gridColumn: c.week + 1, gridRow: c.row + 2 }}
                title={`${c.day}: ${c.data ? `${c.data.annotations} annotations, ${c.data.images} images uploaded, ${c.data.verifications} verifications` : "nothing"}`}
              />
            ),
          )}
        </div>
      </div>
      <div className="contrib-legend muted small">
        less
        {[0, 1, 2, 3, 4].map((l) => (
          <span key={l} className={`contrib-cell l${l}`} />
        ))}
        more
      </div>
    </div>
  );
}
