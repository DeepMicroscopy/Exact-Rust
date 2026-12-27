import OpenSeadragon from "openseadragon";

/** The speeds a browser plays a video at reliably; outside them the viewer keeps reading frame by frame. */
export const DIRECT_RATE_RANGE: [number, number] = [0.25, 4];

/** What the viewer needs of a player that draws a playing movie over the image (`DirectVideo`, `LiveVideo`). */
export interface StreamPlayer {
  frame: number;
  readonly playing: boolean;
  play(frame: number, rate: number): Promise<void>;
  seek(frame: number): void;
  pause(): number;
  hide(): void;
  setRate(rate: number): void;
  destroy(): void;
}

/**
 * A movie file played by the browser's own `<video>` element, lying over the image as an overlay of the viewer: it follows
 * zoom and pan like the image, the annotations are drawn above it. Used while a movie plays; a paused frame is the exact
 * frame of the tile pipeline again. The frame number is the presentation time times the frame rate, as the server's reader
 * counts (the server only offers a file for this when the two agree).
 */
export class DirectVideo implements StreamPlayer {
  private video: HTMLVideoElement;
  private overlayed = false;
  private fps: number;
  private frames: number;
  private running = false;
  private handle = 0;
  /** the frame of the picture on display */
  frame = 0;
  /** a picture has been presented since the last start; the frame of the last one the browser reports as presented */
  private shown = false;
  private lastShown = -1;

  constructor(
    private viewer: OpenSeadragon.Viewer,
    url: string,
    private size: { w: number; h: number },
    fps: number,
    frames: number,
    private cb: { onFrame(frame: number): void; onEnded(): void; onError(): void },
  ) {
    this.fps = fps;
    this.frames = frames;
    const v = document.createElement("video");
    v.src = url;
    v.muted = true;
    v.playsInline = true;
    v.preload = "auto";
    v.disablePictureInPicture = true;
    v.setAttribute("playsinline", "");
    v.setAttribute("data-testid", "direct-video");
    Object.assign(v.style, { objectFit: "fill", visibility: "hidden", pointerEvents: "none", background: "#000" });
    v.addEventListener("ended", () => {
      this.running = false;
      this.cb.onFrame(this.frames - 1);
      this.cb.onEnded();
    });
    v.addEventListener("error", () => {
      this.running = false;
      this.cb.onError();
    });
    this.video = v;
  }

  /** The frame a presentation time belongs to (the frame lasts from its time to the next one). */
  private frameAt(t: number): number {
    return Math.min(Math.max(Math.floor(t * this.fps + 0.001), 0), this.frames - 1);
  }

  private mount(): void {
    if (this.overlayed) return;
    const item = this.viewer.world.getItemCount() ? this.viewer.world.getItemAt(0) : null;
    if (!item) return;
    this.viewer.addOverlay({ element: this.video, location: item.imageToViewportRectangle(0, 0, this.size.w, this.size.h), checkResize: false });
    this.overlayed = true;
  }

  setRate(rate: number): void {
    this.video.playbackRate = rate;
  }

  /** Starts playing at `frame`; the video shows as soon as it stands on that frame. */
  async play(frame: number, rate: number): Promise<void> {
    this.mount();
    const v = this.video;
    this.running = true;
    this.shown = false;
    this.lastShown = -1;
    this.frame = frame;
    v.playbackRate = rate;
    const target = (frame + 0.5) / this.fps; // the middle of the frame: no rounding can land on its neighbour
    if (Math.abs(v.currentTime - target) > 0.5 / this.fps || v.readyState < 2) {
      await new Promise<void>((resolve) => {
        const done = () => {
          v.removeEventListener("seeked", done);
          resolve();
        };
        v.addEventListener("seeked", done);
        v.currentTime = target;
        setTimeout(done, 8000); // a browser that never answers (no range requests, ...): the checks below decide
      });
    }
    if (!this.running) return;
    v.style.visibility = "visible"; // not `display`: the viewer sets that itself whenever it places an overlay
    try {
      await v.play();
    } catch {
      this.running = false;
      this.cb.onError();
      return;
    }
    // no picture within a few seconds: this browser does not manage the file, the viewer reads frame by frame again
    const started = window.setTimeout(() => {
      if (this.running && !this.shown) {
        this.running = false;
        v.pause();
        this.cb.onError();
      }
    }, 6000);
    const tick = (_now: number, meta: { mediaTime: number }) => {
      if (!this.running) return;
      this.shown = true;
      window.clearTimeout(started);
      this.lastShown = this.frameAt(meta.mediaTime);
      const f = this.lastShown;
      if (f !== this.frame) {
        this.frame = f;
        this.cb.onFrame(f);
      }
      this.handle = (v as HTMLVideoElement & { requestVideoFrameCallback(cb: typeof tick): number }).requestVideoFrameCallback(tick);
    };
    this.handle = (v as HTMLVideoElement & { requestVideoFrameCallback(cb: typeof tick): number }).requestVideoFrameCallback(tick);
  }

  /** The user moved to `frame` while the movie plays. */
  seek(frame: number): void {
    this.video.currentTime = (frame + 0.5) / this.fps;
    this.frame = frame;
    this.lastShown = -1;
  }

  /** Stops; the picture stays on display (call `hide` once the exact frame is shown by the tiles). Returns the frame it stood on. */
  pause(): number {
    this.running = false;
    this.video.pause();
    const v = this.video as HTMLVideoElement & { cancelVideoFrameCallback?(h: number): void };
    v.cancelVideoFrameCallback?.(this.handle);
    // what the browser presented last is what is on display (the playback position can already be a frame further)
    this.frame = this.lastShown >= 0 ? this.lastShown : this.frameAt(this.video.currentTime);
    return this.frame;
  }

  hide(): void {
    this.video.style.visibility = "hidden";
  }

  get playing(): boolean {
    return this.running;
  }

  destroy(): void {
    this.running = false;
    this.video.pause();
    if (this.overlayed) this.viewer.removeOverlay(this.video);
    this.video.removeAttribute("src");
    this.video.load();
    this.overlayed = false;
  }
}

/** Does this browser tell the time of every presented frame? Without it the viewer keeps reading frame by frame. */
export const canStreamFrames = (): boolean => typeof HTMLVideoElement !== "undefined" && "requestVideoFrameCallback" in HTMLVideoElement.prototype;
