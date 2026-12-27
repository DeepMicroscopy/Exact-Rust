// Types of the Exact viewer plugin SDK, version 1 (the global `exact` of a plugin frame).
// In a plugin written in TypeScript: `/// <reference path="plugin-sdk.d.ts" />` (download: /plugin-sdk/v1.d.ts).

interface ExactImage {
  id: number;
  name: string;
  width: number;
  height: number;
  /** number of frames (1 for a single image) */
  frames: number;
  /** frames per second of a movie, when the file says */
  frame_rate: number | null;
  /** micrometres per pixel */
  mpp: number | null;
  set: number;
  set_name: string;
}

interface ExactContext {
  surface: string;
  image: ExactImage;
  /** the frame in view: 0-based `index` (rounded), `frames`, and `position` (fractional while it moves) */
  frame: ExactFrame;
  settings: Record<string, unknown>;
  permissions: string[];
  plugin: { key: string; name: string; version: string };
}

interface ExactFrame {
  index: number;
  frames: number;
  position: number;
}

declare class ExactTable {
  id: number;
  name: string;
  columns: string[];
  /** the rows below the header, by column name (all text) */
  rows: Record<string, string>[];
  has(column: string): boolean;
  values(column: string): string[];
  /** the column as numbers (NaN for what is no number; `1,5` is read as 1.5) */
  numbers(column: string): number[];
  find(column: string, value: string | number): Record<string, string> | null;
  findNumber(column: string, value: number): Record<string, string> | null;
}

interface ExactTableInfo {
  id: number;
  name: string;
  rows: number;
  cols: number;
}

type ExactShape3 = [number, number, number];

declare class ExactScene3D {
  constructor(canvas: HTMLCanvasElement, opts?: { yaw?: number; pitch?: number; zoom?: number });
  yaw: number;
  pitch: number;
  zoom: number;
  clear(): this;
  line(a: ExactShape3, b: ExactShape3, o?: { color?: string; width?: number; label?: string }): this;
  axes(size?: number): this;
  arrow(from: ExactShape3, to: ExactShape3, o?: { color?: string; radius?: number; headLength?: number; headRadius?: number }): this;
  render(): this;
}

interface ExactUi {
  el(tag: string, attrs?: Record<string, unknown> | null, ...children: unknown[]): HTMLElement;
  mount(node: Node): void;
  card(title: string | null, body: Node): HTMLElement;
  button(label: string, onclick: () => void, opts?: { primary?: boolean; on?: boolean; title?: string }): HTMLElement;
  keyValue(obj: Record<string, unknown>): HTMLElement;
  stat(value: string | number, label: string): HTMLElement;
  message(text: string, kind?: "error"): HTMLElement;
  table(rows: Record<string, unknown>[], columns?: string[], highlight?: (row: Record<string, unknown>) => boolean): HTMLElement;
  sparkline(values: number[], at?: number | null, opts?: { width?: number; height?: number }): HTMLCanvasElement & { update(values: number[], at?: number | null): void };
}

interface ExactSdk {
  version: 1;
  connect(): Promise<ExactContext>;
  on(event: "ready", cb: (ctx: ExactContext) => void): () => void;
  on(event: "frame", cb: (f: ExactFrame) => void): () => void;
  on(event: "image", cb: (i: ExactImage) => void): () => void;
  on(event: "settings", cb: (s: Record<string, unknown>) => void): () => void;
  on(event: "theme", cb: (t: Record<string, string>) => void): () => void;
  readonly image: ExactImage;
  readonly frame: ExactFrame;
  readonly surface: string;
  tables: { list(): Promise<ExactTableInfo[]>; get(nameOrId: string | number): Promise<ExactTable> };
  settings: {
    get<T = unknown>(key: string): T | undefined;
    all(): Record<string, unknown>;
    onChange(cb: (s: Record<string, unknown>) => void): () => void;
    set(key: string, value: unknown): Promise<void>;
  };
  ui: ExactUi;
  gfx: { Scene3D: typeof ExactScene3D };
  num(v: unknown): number;
  parseCsv(text: string): string[][];
  seek(frame: number): Promise<void>;
  notify(text: string): Promise<void>;
  openSettings(): Promise<void>;
  resize(height: number): void;
}

declare const exact: ExactSdk;
