import { describe, expect, it } from "vitest";
import { nextOpen, popupPosition, viewWindow } from "./study";

describe("viewWindow", () => {
  it("centres on the box and is factor times as large", () => {
    const w = viewWindow({ x_min: 100, y_min: 100, x_max: 200, y_max: 200 }, 4, 50, 1);
    expect(w).toEqual({ x: -50, y: -50, w: 400, h: 400 });
  });
  it("never goes below the minimum and takes the shape of the screen", () => {
    const w = viewWindow({ x_min: 500, y_min: 500, x_max: 500, y_max: 500 }, 4, 200, 2);
    expect(w.w).toBe(400);
    expect(w.h).toBe(200);
    expect(w.x + w.w / 2).toBe(500);
  });
});

describe("popupPosition", () => {
  const area = { width: 1000, height: 600 };
  const popup = { width: 200, height: 160 };
  it("goes to the right of the frame when there is room", () => {
    const p = popupPosition({ left: 300, top: 200, width: 100, height: 100 }, popup, area);
    expect(p).toMatchObject({ left: 412, top: 200, side: "right" });
  });
  it("goes to the left at the right edge, and stays inside at the bottom", () => {
    const p = popupPosition({ left: 800, top: 550, width: 100, height: 40 }, popup, area);
    expect(p.side).toBe("left");
    expect(p.top).toBe(600 - 160 - 12);
  });
  it("goes below a frame as wide as the area", () => {
    const p = popupPosition({ left: 20, top: 20, width: 960, height: 100 }, popup, area);
    expect(p.side).toBe("below");
  });
});

describe("nextOpen", () => {
  it("finds the next unanswered item, wrapping around", () => {
    expect(nextOpen(["a", null, "b", null], 1)).toBe(3);
    expect(nextOpen(["a", null, "b", "c"], 2)).toBe(1);
    expect(nextOpen(["a", "b"], 0)).toBeNull();
  });
});
