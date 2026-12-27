import { useCallback, useEffect, useRef } from "react";
import { api } from "../api/client";
import type { Surface, UiPlugin } from "./types";

export interface ImageInfo {
  id: number;
  name: string;
  width: number;
  height: number;
  frames: number;
  frame_rate: number | null;
  mpp: number | null;
  set: number;
  set_name: string;
}

export interface FrameState {
  index: number;
  frames: number;
  position: number;
}

interface TableMeta {
  id: number;
  name: string;
  rows?: number;
  cols?: number;
}

const THEME_VARS = ["--bg", "--glass", "--glass-h", "--border", "--border-h", "--purple", "--purple-d", "--text", "--muted", "--danger", "--radius"];

/** The look of the viewer, handed to the plugin so that its elements match. */
export function themeTokens(): Record<string, string> {
  const cs = getComputedStyle(document.documentElement);
  const t: Record<string, string> = {};
  for (const v of THEME_VARS) t[v] = cs.getPropertyValue(v).trim();
  t["--font"] = getComputedStyle(document.body).fontFamily;
  return t;
}

interface Props {
  plugin: UiPlugin;
  surface: Surface;
  image: ImageInfo;
  frame: FrameState;
  settings: Record<string, unknown>;
  height: number;
  onResize?(h: number): void;
  onSeek(frame: number): void;
  onNotify(text: string): void;
  onOpenSettings(): void;
  onError(message: string): void;
  onSetting(key: string, value: unknown): void;
}

/**
 * One surface of a plugin: an iframe whose page the server serves with a CSP that gives it no network, sandboxed without
 * `allow-same-origin` (opaque origin: no cookies, no storage, no access to this page). It talks to the viewer only through the
 * messages handled here, and only for what the manifest asked for (and the user allowed when enabling it).
 */
export function PluginFrame({ plugin, surface, image, frame, settings, height, onResize, onSeek, onNotify, onOpenSettings, onError, onSetting }: Props) {
  const ref = useRef<HTMLIFrameElement>(null);
  const live = useRef({ image, frame, settings });
  live.current = { image, frame, settings };
  const tables = useRef<TableMeta[] | null>(null);
  const allowed = plugin.manifest.permissions;

  const post = useCallback((msg: Record<string, unknown>) => {
    ref.current?.contentWindow?.postMessage({ __exact: 1, ...msg }, "*");
  }, []);

  const tableList = useCallback(async (): Promise<TableMeta[]> => {
    if (!tables.current) {
      const r = await api<{ items: TableMeta[] }>(`/api/v2/image-sets/${live.current.image.set}/tables`);
      tables.current = r.items;
    }
    return tables.current;
  }, []);

  useEffect(() => {
    const handle = async (e: MessageEvent) => {
      if (e.source !== ref.current?.contentWindow) return; // only this iframe
      const m = e.data as { __exact?: number; t?: string; id?: number; method?: string; params?: Record<string, unknown>; height?: number; message?: string };
      if (!m || m.__exact !== 1) return;
      if (m.t === "hello") {
        const { image: im, frame: fr, settings: st } = live.current;
        post({ t: "init", ctx: { surface: surface.id, image: im, frame: fr, settings: st, permissions: allowed, plugin: { key: plugin.key, name: plugin.name, version: plugin.version }, theme: themeTokens() } });
      } else if (m.t === "resize") {
        if (typeof m.height === "number" && m.height > 0) onResize?.(Math.min(Math.max(m.height, 80), 1000));
      } else if (m.t === "error") {
        onError(String(m.message ?? "error").slice(0, 300));
      } else if (m.t === "call" && typeof m.id === "number") {
        const reply = (ok: boolean, v: unknown) => post({ t: "result", id: m.id, ok, ...(ok ? { value: v } : { error: v }) });
        try {
          const p = m.params ?? {};
          switch (m.method) {
            case "tables.list": {
              need(allowed, "tables.read");
              reply(true, await tableList());
              break;
            }
            case "tables.get": {
              need(allowed, "tables.read");
              const list = await tableList(); // only tables of the image's own set
              const want = p.table;
              const t = list.find((x) => x.id === want || x.name === want);
              if (!t) throw new Error(`There is no table '${String(want)}' in this image set.`);
              const d = await api<{ csv: string }>(`/api/v2/tables/${t.id}`);
              reply(true, { id: t.id, name: t.name, csv: d.csv });
              break;
            }
            case "viewer.seek": {
              need(allowed, "viewer.control");
              const f = Number(p.frame);
              if (!Number.isFinite(f)) throw new Error("frame must be a number");
              onSeek(Math.round(f));
              reply(true, null);
              break;
            }
            case "notify":
              onNotify(`${plugin.name}: ${String(p.text ?? "").slice(0, 200)}`);
              reply(true, null);
              break;
            case "settings.open":
              onOpenSettings();
              reply(true, null);
              break;
            case "settings.set": {
              const key = String(p.key ?? "");
              if (!plugin.manifest.settings.some((f) => f.key === key)) throw new Error(`'${key}' is not a declared setting.`);
              onSetting(key, p.value);
              reply(true, null);
              break;
            }
            default:
              throw new Error(`unknown call ${String(m.method)}`);
          }
        } catch (err) {
          reply(false, err instanceof Error ? err.message : String(err));
        }
      }
    };
    window.addEventListener("message", handle);
    return () => window.removeEventListener("message", handle);
  }, [plugin, surface.id, allowed, post, tableList, onResize, onSeek, onNotify, onOpenSettings, onError, onSetting]);

  // what changes while the plugin runs
  useEffect(() => post({ t: "event", name: "frame", data: frame }), [frame.index, frame.frames, post]); // eslint-disable-line react-hooks/exhaustive-deps
  useEffect(() => post({ t: "event", name: "settings", data: settings }), [settings, post]);
  useEffect(() => {
    tables.current = null;
    post({ t: "event", name: "image", data: image });
  }, [image.id, post]); // eslint-disable-line react-hooks/exhaustive-deps

  return (
    <iframe
      ref={ref}
      className="plugin-frame"
      title={`${plugin.name}: ${surface.title}`}
      sandbox="allow-scripts"
      referrerPolicy="no-referrer"
      src={`/plugin-frame/${plugin.id}?image=${image.id}&surface=${encodeURIComponent(surface.id)}&v=${plugin.sha256.slice(0, 12)}`}
      style={{ width: "100%", height, border: 0, colorScheme: "dark", background: "transparent" }}
    />
  );
}

function need(allowed: string[], permission: string) {
  if (!allowed.includes(permission)) throw new Error(`The plugin did not ask for the permission '${permission}'.`);
}
