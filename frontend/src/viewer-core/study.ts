/** Geometry of the study view: the field of view around an annotation and where the class popup goes next to its frame. */

export interface Box {
  x_min: number;
  y_min: number;
  x_max: number;
  y_max: number;
}

/**
 * The part of the slide to show for an annotation: centred on its box, `factor` times as large as the box (but at least `minPx` slide
 * pixels on a side). The shape follows the aspect ratio of the screen, so that nothing of it is cut off.
 */
export function viewWindow(box: Box, factor: number, minPx: number, aspect: number): { x: number; y: number; w: number; h: number } {
  const cx = (box.x_min + box.x_max) / 2;
  const cy = (box.y_min + box.y_max) / 2;
  let w = Math.max((box.x_max - box.x_min) * factor, minPx);
  let h = Math.max((box.y_max - box.y_min) * factor, minPx);
  // the same field of view in the shape of the screen: widen the shorter side
  if (w / h < aspect) w = h * aspect;
  else h = w / aspect;
  return { x: cx - w / 2, y: cy - h / 2, w, h };
}

export interface Rect {
  left: number;
  top: number;
  width: number;
  height: number;
}

/**
 * Where the popup of the classes goes: beside the frame, on the side with room (right, then left, then below, then above), its top aligned
 * with the frame and kept inside the area. `frame` and `area` are in the same pixels.
 */
export function popupPosition(frame: Rect, popup: { width: number; height: number }, area: { width: number; height: number }, gap = 12): { left: number; top: number; side: "right" | "left" | "below" | "above" } {
  const clampTop = (t: number) => Math.max(gap, Math.min(t, area.height - popup.height - gap));
  const clampLeft = (l: number) => Math.max(gap, Math.min(l, area.width - popup.width - gap));
  if (frame.left + frame.width + gap + popup.width <= area.width - gap) return { left: frame.left + frame.width + gap, top: clampTop(frame.top), side: "right" };
  if (frame.left - gap - popup.width >= gap) return { left: frame.left - gap - popup.width, top: clampTop(frame.top), side: "left" };
  if (frame.top + frame.height + gap + popup.height <= area.height - gap) return { left: clampLeft(frame.left), top: frame.top + frame.height + gap, side: "below" };
  return { left: clampLeft(frame.left), top: Math.max(gap, frame.top - gap - popup.height), side: "above" };
}

/** The next item without an answer after `from` (wrapping around), or null when all are answered. */
export function nextOpen(answers: (string | null)[], from: number): number | null {
  const n = answers.length;
  for (let k = 1; k <= n; k++) {
    const i = (from + k) % n;
    if (answers[i] == null) return i;
  }
  return null;
}
