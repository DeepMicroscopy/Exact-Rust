import OpenSeadragon from "openseadragon";
import type { StreamPlayer } from "./directVideo";

/** Does this browser decode H.264 itself (WebCodecs)? Without it the viewer keeps reading frame by frame. */
export const canLiveVideo = (): boolean => typeof VideoDecoder !== "undefined" && typeof EncodedVideoChunk !== "undefined";

interface Group {
  codec: string;
  codedWidth: number;
  codedHeight: number;
  frames: { key: boolean; data: Uint8Array }[];
}

/** The wire format of `exact_wsi::live`: u32 count, then per frame u8 key, u32 length and the access unit (little endian). */
function parseGroup(buf: ArrayBuffer): Group["frames"] {
  const v = new DataView(buf);
  const n = v.getUint32(0, true);
  const out: Group["frames"] = [];
  let o = 4;
  for (let i = 0; i < n; i++) {
    const key = v.getUint8(o) === 1;
    const len = v.getUint32(o + 1, true);
    out.push({ key, data: new Uint8Array(buf, o + 5, len) });
    o += 5 + len;
  }
  return out;
}

/**
 * A time series (Cellvizio) that the server encodes to H.264 on request, in groups of `gop` frames that each start with a key
 * frame. The browser decodes them with WebCodecs and this class draws the frames onto a canvas lying over the image, so it knows
 * exactly which frame is on display: the number comes with the picture, not from a clock. A paused frame is the exact frame of the
 * tile pipeline again, like with `DirectVideo`.
 */
export class LiveVideo implements StreamPlayer {
  private canvas: HTMLCanvasElement;
  private ctx: CanvasRenderingContext2D;
  private overlayed = false;
  private running = false;
  private run = 0;
  private rate = 1;
  private decoder: VideoDecoder | null = null;
  private ready: VideoFrame[] = [];
  private eof = false;
  private raf = 0;
  /** the clock: this frame was due at this time (null: waiting for a picture to start) */
  private anchor: { t: number; f: number } | null = null;
  private groups = new Map<number, Promise<{ meta: Omit<Group, "frames">; frames: Group["frames"] }>>();
  private shown = false;
  private lastShown = -1;
  /** the frame of the picture on display */
  frame = 0;

  constructor(
    private viewer: OpenSeadragon.Viewer,
    private base: string,
    private size: { w: number; h: number },
    private fps: number,
    private frames: number,
    private gop: number,
    private cb: { onFrame(frame: number): void; onEnded(): void; onError(): void },
  ) {
    const c = document.createElement("canvas");
    c.width = size.w;
    c.height = size.h;
    c.setAttribute("data-testid", "live-video");
    Object.assign(c.style, { width: "100%", height: "100%", visibility: "hidden", pointerEvents: "none", background: "#000" });
    this.canvas = c;
    this.ctx = c.getContext("2d")!;
  }

  private mount(): void {
    if (this.overlayed) return;
    const item = this.viewer.world.getItemCount() ? this.viewer.world.getItemAt(0) : null;
    if (!item) return;
    this.viewer.addOverlay({ element: this.canvas, location: item.imageToViewportRectangle(0, 0, this.size.w, this.size.h), checkResize: false });
    this.overlayed = true;
  }

  private group(k: number) {
    let g = this.groups.get(k);
    if (!g) {
      g = fetch(`${this.base}/${k}`, { credentials: "same-origin" }).then(async (r) => {
        if (!r.ok) throw new Error(`group ${k}: ${r.status}`);
        const [codec, cw, ch] = [r.headers.get("x-video-codec"), r.headers.get("x-video-coded-width"), r.headers.get("x-video-coded-height")];
        if (!codec || !cw || !ch) throw new Error("no codec in the answer");
        return { meta: { codec, codedWidth: Number(cw), codedHeight: Number(ch) }, frames: parseGroup(await r.arrayBuffer()) };
      });
      g.catch(() => this.groups.delete(k)); // asked again next time
      this.groups.set(k, g);
      while (this.groups.size > 10) this.groups.delete(this.groups.keys().next().value as number);
    }
    return g;
  }

  private stopDecoding(): void {
    cancelAnimationFrame(this.raf);
    this.run++;
    try {
      if (this.decoder && this.decoder.state !== "closed") this.decoder.close();
    } catch {
      /* closed already */
    }
    this.decoder = null;
    for (const f of this.ready) f.close();
    this.ready = [];
    this.eof = false;
    this.anchor = null;
  }

  private fail(run: number): void {
    if (run !== this.run) return;
    this.stopDecoding();
    this.running = false;
    this.cb.onError();
  }

  /** Decodes from the group of `frame` onwards, drawing from the frame itself. */
  private async start(frame: number): Promise<void> {
    this.stopDecoding();
    const run = this.run;
    const k0 = Math.floor(frame / this.gop);
    let first;
    try {
      first = await this.group(k0);
      const cfg: VideoDecoderConfig = { codec: first.meta.codec, codedWidth: first.meta.codedWidth, codedHeight: first.meta.codedHeight, optimizeForLatency: true };
      if (!(await VideoDecoder.isConfigSupported(cfg)).supported) return this.fail(run);
      if (run !== this.run) return;
      const decoder = new VideoDecoder({
        output: (vf) => {
          // the timestamp carries the frame number; what comes before the frame asked for (the start of its group) is not shown
          if (run !== this.run || vf.timestamp < frame) return vf.close();
          this.ready.push(vf);
        },
        error: () => this.fail(run),
      });
      decoder.configure(cfg);
      this.decoder = decoder;
    } catch {
      return this.fail(run);
    }
    this.raf = requestAnimationFrame(this.render);
    const started = window.setTimeout(() => {
      if (run === this.run && this.running && !this.shown) this.fail(run); // no picture within a few seconds: back to the tiles
    }, 6000);
    try {
      for (let k = k0; k * this.gop < this.frames; k++) {
        const g = k === k0 ? first : await this.group(k);
        void this.group(k + 1).catch(() => undefined); // the next one is on its way while this one is decoded
        for (let i = 0; i < g.frames.length; i++) {
          // not further ahead than a second or so: decoded pictures take memory
          while (run === this.run && (this.decoder!.decodeQueueSize > 6 || this.ready.length > this.gop)) await new Promise((r) => setTimeout(r, 8));
          if (run !== this.run) return;
          const f = g.frames[i];
          this.decoder!.decode(new EncodedVideoChunk({ type: f.key ? "key" : "delta", timestamp: k * this.gop + i, data: f.data }));
        }
      }
      await this.decoder!.flush();
      if (run === this.run) this.eof = true;
    } catch {
      this.fail(run);
    } finally {
      window.clearTimeout(started);
    }
  }

  private render = (): void => {
    if (!this.running || !this.decoder) return;
    const now = performance.now();
    const ready = this.ready;
    if (!this.anchor && ready.length) this.anchor = { t: now, f: ready[0].timestamp };
    if (this.anchor) {
      const due = this.anchor.f + Math.floor(((now - this.anchor.t) * this.fps * this.rate) / 1000);
      let pick = -1;
      for (let i = 0; i < ready.length && ready[i].timestamp <= due; i++) pick = i;
      if (pick >= 0) {
        for (const old of ready.splice(0, pick)) old.close(); // frames that were due and are skipped
        const vf = ready.shift()!;
        const idx = vf.timestamp;
        this.ctx.drawImage(vf, 0, 0, this.size.w, this.size.h, 0, 0, this.size.w, this.size.h);
        vf.close();
        this.canvas.style.visibility = "visible"; // not `display`: the viewer sets that itself whenever it places an overlay
        this.shown = true;
        this.lastShown = idx;
        if (idx !== this.frame) {
          this.frame = idx;
          this.cb.onFrame(idx);
        }
      } else if (!ready.length && !this.eof) {
        this.anchor = null; // the decoder is behind: the clock waits for the next picture instead of racing ahead
      }
    }
    if (this.lastShown >= this.frames - 1) {
      this.running = false;
      this.stopDecoding();
      this.cb.onFrame(this.frames - 1);
      this.cb.onEnded();
      return;
    }
    if (this.eof && !ready.length) {
      // the data ended before the last frame (a short file): stop where we are
      this.running = false;
      this.stopDecoding();
      this.cb.onEnded();
      return;
    }
    this.raf = requestAnimationFrame(this.render);
  };

  setRate(rate: number): void {
    this.rate = rate;
    if (this.anchor && this.lastShown >= 0) this.anchor = { t: performance.now(), f: this.lastShown };
  }

  /** Starts playing at `frame`; the canvas shows as soon as the first picture is decoded. */
  async play(frame: number, rate: number): Promise<void> {
    if (!canLiveVideo()) {
      this.cb.onError();
      return;
    }
    this.mount();
    this.running = true;
    this.shown = false;
    this.lastShown = -1;
    this.frame = frame;
    this.rate = rate;
    await this.start(frame);
  }

  /** The user moved to `frame` while the movie plays. */
  seek(frame: number): void {
    this.frame = frame;
    this.lastShown = -1;
    this.shown = false;
    void this.start(frame);
  }

  /** Stops; the picture stays on display (call `hide` once the exact frame is shown by the tiles). Returns the frame it stood on. */
  pause(): number {
    this.running = false;
    this.stopDecoding();
    this.frame = this.lastShown >= 0 ? this.lastShown : this.frame;
    return this.frame;
  }

  hide(): void {
    this.canvas.style.visibility = "hidden";
  }

  get playing(): boolean {
    return this.running;
  }

  destroy(): void {
    this.running = false;
    this.stopDecoding();
    if (this.overlayed) this.viewer.removeOverlay(this.canvas);
    this.overlayed = false;
    this.groups.clear();
  }
}
