import { useState } from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { api, ApiError, listAll } from "../api/client";
import { Modal } from "./Modal";
import { SecretDialog } from "./SecretDialog";

export interface AccessToken {
  id: number;
  name: string;
  prefix: string;
  created_at: string;
  last_used_at: string | null;
  expires_at: string | null;
  revoked_at: string | null;
  read_only: boolean;
  teams: number[];
  products: number[];
  scopes: string[] | null;
  active: boolean;
  username?: string;
}

const day = (s: string | null, never = "never") => (s ? new Date(s).toLocaleDateString() : never);
const why = (e: unknown) => {
  if (e instanceof ApiError) return e.detail;
  return e instanceof Error ? e.message : String(e);
};

const ABILITIES: { id: string; label: string; hint: string }[] = [
  { id: "jobs", label: "Queue jobs", hint: "Start, restart and cancel analyses, registrations and segmentations" },
  { id: "annotate", label: "Annotate", hint: "Create, change, verify and delete annotations" },
  { id: "images", label: "Manage images", hint: "Upload, rename, move and delete images; change image sets" },
  { id: "catalog", label: "Manage products and annotation types", hint: "Create, change and delete products and annotation types" },
];
type Access = "full" | "look" | "some";
interface Named {
  id: number;
  name: string;
}
interface ProductRef extends Named {
  team: number;
}

/** What a token may do, as chips of the list. */
function accessChips(t: AccessToken): { text: string; tone: "full" | "limited" | "look" }[] {
  if (t.read_only) return [{ text: "Only looks", tone: "look" }];
  if (!t.scopes) return [{ text: "Full access", tone: "full" }];
  return [{ text: "Looks", tone: "look" }, ...t.scopes.map((x) => ({ text: ABILITIES.find((a) => a.id === x)?.label ?? x, tone: "limited" as const }))];
}

/** The status of a token in words: active, expired or revoked. */
function status(t: AccessToken): { text: string; tone: "ok" | "off" } {
  if (t.revoked_at) return { text: `Revoked ${day(t.revoked_at)}`, tone: "off" };
  if (!t.active) return { text: `Expired ${day(t.expires_at)}`, tone: "off" };
  return { text: "Active", tone: "ok" };
}

/** A whitelist in words: its names, or "All …" when it is empty. */
function Whitelist({ label, ids, names, all, testid }: { label: string; ids: number[]; names: Map<number, string>; all: string; testid: string }) {
  return (
    <span className="tok-list" data-testid={testid}>
      <span className="muted small">{label}</span>
      {ids.length === 0 ? <span className="tok-chip all">{all}</span> : ids.map((id) => <span key={id} className="tok-chip">{names.get(id) ?? `#${id}`}</span>)}
    </span>
  );
}

/** The tokens of an account as cards. `onRevoke` revokes an active token and removes an inactive one. */
function Rows({ tokens, teamNames, productNames, onRevoke, testid }: { tokens: AccessToken[]; teamNames: Map<number, string>; productNames: Map<number, string>; onRevoke(t: AccessToken): void; testid: string }) {
  return (
    <ul className="tok-cards" data-testid={testid}>
      {tokens.map((t) => {
        const st = status(t);
        return (
          <li key={t.id} className={`tok-card ${t.active ? "" : "inactive"}`} data-testid="token-row" data-active={t.active}>
            <div className="tok-head">
              <b className="tok-name">{t.name}</b>
              {t.username && <span className="muted small">{t.username}</span>}
              <span className={`tok-status ${st.tone}`}>{st.text}</span>
              <span className="mono muted small">pat_{t.prefix}…</span>
              <span className="grow" />
              <button
                className="btn ghost small"
                data-testid="token-revoke"
                onClick={() => (!t.active || window.confirm(`Revoke the token “${t.name}”? Whatever uses it stops working at once.`)) && onRevoke(t)}
              >
                {t.active ? "Revoke" : "Remove"}
              </button>
            </div>
            <div className="tok-limits">
              <span className="tok-list" data-testid="token-access-chips">
                <span className="muted small">May</span>
                {accessChips(t).map((c) => (
                  <span key={c.text} className={`tok-chip ${c.tone}`}>
                    {c.text}
                  </span>
                ))}
              </span>
              <Whitelist label="Teams" ids={t.teams} names={teamNames} all="All teams" testid="token-team-chips" />
              <Whitelist label="Products" ids={t.products ?? []} names={productNames} all="All products" testid="token-product-chips" />
            </div>
            <div className="muted small">
              Created {day(t.created_at)} · last used {day(t.last_used_at)} · {t.expires_at ? (t.active ? `expires ${day(t.expires_at)}` : `expired ${day(t.expires_at)}`) : "no expiry"}
            </div>
          </li>
        );
      })}
      {tokens.length === 0 && <li className="muted">No tokens.</li>}
    </ul>
  );
}

function useCatalog() {
  const teams = useQuery({ queryKey: ["token-teams"], queryFn: () => listAll<Named>("/api/v2/teams", { fields: "id,name" }), staleTime: 30_000 });
  const products = useQuery({ queryKey: ["token-products"], queryFn: () => listAll<ProductRef>("/api/v2/products", { fields: "id,name,team" }), staleTime: 30_000 });
  return {
    teams: teams.data ?? [],
    products: products.data ?? [],
    teamNames: new Map((teams.data ?? []).map((t) => [t.id, t.name])),
    productNames: new Map((products.data ?? []).map((p) => [p.id, p.name])),
  };
}

function toggle<T>(set: Set<T>, v: T, on: boolean): Set<T> {
  const o = new Set(set);
  if (on) o.add(v);
  else o.delete(v);
  return o;
}

/** The sentence under the form: what the token will be able to do and to see. */
export function describeToken(access: Access, abilities: string[], teams: string[], products: string[]): string {
  const may = access === "full" ? "do everything you may" : access === "look" ? "only look" : `look and ${abilities.length ? abilities.map((a) => ABILITIES.find((x) => x.id === a)?.label.toLowerCase() ?? a).join(", ") : "…"}`;
  const scope = [teams.length ? `the teams ${teams.join(", ")}` : "all your teams", products.length ? `image sets of the products ${products.join(", ")}` : "all products"];
  return `This token can ${may}, within ${scope[0]} and ${scope[1]}.`;
}

/** The form that makes a token: name, expiry, what it may do, and the teams and products it is limited to. */
function NewTokenDialog({ onClose, onMade }: { onClose(): void; onMade(secret: string): void }) {
  const qc = useQueryClient();
  const { teams, products, teamNames, productNames } = useCatalog();
  const [name, setName] = useState("");
  const [days, setDays] = useState("90");
  const [access, setAccess] = useState<Access>("full");
  const [abilities, setAbilities] = useState<Set<string>>(new Set(["jobs"]));
  const [onlyTeams, setOnlyTeams] = useState<Set<number>>(new Set());
  const [onlyProducts, setOnlyProducts] = useState<Set<number>>(new Set());
  const [error, setError] = useState<string | null>(null);
  // products of the ticked teams (all teams when none is ticked), grouped by team
  const offered = products.filter((p) => onlyTeams.size === 0 || onlyTeams.has(p.team));
  const groups = [...new Set(offered.map((p) => p.team))].sort((a, b) => (teamNames.get(a) ?? "").localeCompare(teamNames.get(b) ?? ""));
  const products_ = [...onlyProducts].filter((id) => offered.some((p) => p.id === id)); // a product of a team that was unticked is dropped
  const create = useMutation({
    mutationFn: () =>
      api<AccessToken & { token: string }>("/api/v2/me/tokens", {
        method: "POST",
        json: { name: name.trim(), expires_in_days: days === "never" ? null : Number(days), read_only: access === "look", ...(access === "some" ? { scopes: [...abilities] } : {}), teams: [...onlyTeams], products: products_ },
      }),
    onSuccess: (t) => {
      void qc.invalidateQueries({ queryKey: ["tokens"] });
      onMade(t.token);
    },
    onError: (e) => setError(why(e)),
  });
  const radio = (id: Access, title: string, hint: string) => (
    <label className={`tok-choice ${access === id ? "on" : ""}`} key={id}>
      <input type="radio" name="token-access" checked={access === id} onChange={() => setAccess(id)} data-testid={`token-access-${id}`} />
      <span>
        <b>{title}</b>
        <span className="muted small">{hint}</span>
      </span>
    </label>
  );
  return (
    <Modal title="New access token" onClose={onClose} wide>
      <div className="tok-form" data-testid="token-form">
        <section>
          <h4>Name</h4>
          <div className="row">
            <input placeholder="What uses it, e.g. “analysis script”" aria-label="Name of the new token" value={name} maxLength={100} onChange={(e) => setName(e.target.value)} data-testid="token-name" />
            <select value={days} onChange={(e) => setDays(e.target.value)} aria-label="Expires" data-testid="token-expiry">
              <option value="30">expires in 30 days</option>
              <option value="90">expires in 90 days</option>
              <option value="365">expires in a year</option>
              <option value="never">never expires</option>
            </select>
          </div>
        </section>
        <section>
          <h4>What it may do</h4>
          <div className="tok-choices">
            {radio("full", "Everything I may", "The same rights as my account (but it cannot make tokens).")}
            {radio("look", "Only look", "Reads, never writes: every change is refused.")}
            {radio("some", "Look and …", "Reads, and only the chosen kinds of changes.")}
          </div>
          {access === "some" && (
            <div className="tok-abilities" data-testid="token-abilities">
              {ABILITIES.map((a) => (
                <label className="check" key={a.id}>
                  <input type="checkbox" checked={abilities.has(a.id)} data-testid={`token-ability-${a.id}`} onChange={(e) => setAbilities((o) => toggle(o, a.id, e.target.checked))} />
                  <span>
                    {a.label}
                    <span className="muted small"> {a.hint}</span>
                  </span>
                </label>
              ))}
            </div>
          )}
        </section>
        {teams.length > 1 && (
          <section data-testid="token-teams">
            <h4>
              Teams <span className="muted small">none ticked: all of them</span>
            </h4>
            <div className="tok-picks">
              {teams.map((t) => (
                <label className="check" key={t.id}>
                  <input type="checkbox" checked={onlyTeams.has(t.id)} data-testid={`token-team-${t.id}`} onChange={(e) => setOnlyTeams((o) => toggle(o, t.id, e.target.checked))} /> {t.name}
                </label>
              ))}
            </div>
          </section>
        )}
        {products.length > 0 && (
          <section data-testid="token-products">
            <h4>
              Products <span className="muted small">none ticked: all of them; otherwise the token sees only image sets that belong to a ticked product</span>
            </h4>
            {groups.map((g) => (
              <div className="tok-picks" key={g}>
                {teams.length > 1 && <span className="muted small tok-group">{teamNames.get(g) ?? `#${g}`}</span>}
                {offered
                  .filter((p) => p.team === g)
                  .map((p) => (
                    <label className="check" key={p.id}>
                      <input type="checkbox" checked={onlyProducts.has(p.id)} data-testid={`token-product-${p.id}`} onChange={(e) => setOnlyProducts((o) => toggle(o, p.id, e.target.checked))} /> {p.name}
                    </label>
                  ))}
              </div>
            ))}
          </section>
        )}
        <p className="tok-summary" data-testid="token-summary">
          {describeToken(access, [...abilities], [...onlyTeams].map((id) => teamNames.get(id) ?? `#${id}`), products_.map((id) => productNames.get(id) ?? `#${id}`))}
        </p>
        {error && (
          <p className="error" role="alert">
            {error}
          </p>
        )}
      </div>
      <div className="modal-actions">
        <button className="btn" onClick={onClose}>
          Cancel
        </button>
        <button className="btn primary" disabled={!name.trim() || create.isPending || (access === "some" && abilities.size === 0)} onClick={() => create.mutate()} data-testid="token-create">
          Create token
        </button>
      </div>
    </Modal>
  );
}

/** Preferences: list, make and revoke the personal access tokens of the signed-in account. */
export function AccessTokens() {
  const qc = useQueryClient();
  const tokens = useQuery({ queryKey: ["tokens"], queryFn: () => api<AccessToken[]>("/api/v2/me/tokens"), staleTime: 0 });
  const { teamNames, productNames } = useCatalog();
  const [error, setError] = useState<string | null>(null);
  const [making, setMaking] = useState(false);
  const [made, setMade] = useState<string | null>(null);
  const revoke = useMutation({ mutationFn: (t: AccessToken) => api(`/api/v2/me/tokens/${t.id}`, { method: "DELETE" }), onSuccess: () => qc.invalidateQueries({ queryKey: ["tokens"] }), onError: (e) => setError(why(e)) });
  return (
    <div>
      <p className="muted small">
        A token lets a script or a program such as exact-sync use the API as you, without your password (<span className="mono">Authorization: Bearer pat_…</span>). Give each use its own token, so that you can revoke one without breaking the others. A token cannot make tokens.
        It can be limited to looking, or to some kinds of changes, and to a whitelist of teams and of products: it then sees only their data.
      </p>
      <div className="row">
        <button className="btn primary" onClick={() => setMaking(true)} data-testid="token-new">
          New token…
        </button>
      </div>
      <Rows tokens={tokens.data ?? []} teamNames={teamNames} productNames={productNames} onRevoke={(t) => revoke.mutate(t)} testid="token-list" />
      {error && (
        <p className="error" role="alert">
          {error}
        </p>
      )}
      {making && (
        <NewTokenDialog
          onClose={() => setMaking(false)}
          onMade={(secret) => {
            setMaking(false);
            setMade(secret);
          }}
        />
      )}
      {made && <SecretDialog title="Your new token" intro="Copy it now and keep it safe: it is shown only this once, and anybody who has it can act as you within its limits." value={made} onClose={() => setMade(null)} />}
    </div>
  );
}

/** Administration: the tokens of one account, to be revoked (a site administrator never sees the secrets). */
export function UserTokensDialog({ user, onClose }: { user: { id: number; username: string }; onClose(): void }) {
  const qc = useQueryClient();
  const [error, setError] = useState<string | null>(null);
  const tokens = useQuery({ queryKey: ["admin-tokens", user.id], queryFn: () => api<AccessToken[]>(`/api/v2/admin/tokens?user=${user.id}`), staleTime: 0 });
  const teams = useQuery({ queryKey: ["admin-teams"], queryFn: () => listAll<Named>("/api/v2/teams", { fields: "id,name" }), staleTime: 30_000 });
  const products = useQuery({ queryKey: ["admin-token-products"], queryFn: () => listAll<ProductRef>("/api/v2/products", { fields: "id,name,team" }), staleTime: 30_000 });
  const revoke = useMutation({
    mutationFn: (t: AccessToken) => api(`/api/v2/admin/tokens/${t.id}`, { method: "DELETE" }),
    onSuccess: () => qc.invalidateQueries({ queryKey: ["admin-tokens", user.id] }),
    onError: (e) => setError(why(e)),
  });
  return (
    <Modal title={`Access tokens of ${user.username}`} onClose={onClose} wide>
      <Rows
        tokens={(tokens.data ?? []).map((t) => ({ ...t, username: undefined }))}
        teamNames={new Map((teams.data ?? []).map((t) => [t.id, t.name]))}
        productNames={new Map((products.data ?? []).map((p) => [p.id, p.name]))}
        onRevoke={(t) => revoke.mutate(t)}
        testid="user-token-list"
      />
      {error && (
        <p className="error" role="alert">
          {error}
        </p>
      )}
      <div className="modal-actions">
        <button className="btn primary" onClick={onClose}>
          Close
        </button>
      </div>
    </Modal>
  );
}
