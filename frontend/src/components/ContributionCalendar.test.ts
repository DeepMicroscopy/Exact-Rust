import { describe, expect, it } from "vitest";
import { calendarCells } from "./ContributionCalendar";

describe("calendarCells", () => {
  const day = (d: string, annotations: number) => ({ day: d, annotations, images: 0, verifications: 0 });
  it("ends with today in the last column, Monday on top", () => {
    const cells = calendarCells("2026-11-30", []); // a Monday
    expect(cells.length).toBe(53 * 7);
    const today = cells.find((c) => c.day === "2026-11-30")!;
    expect(today.week).toBe(52);
    expect(today.row).toBe(0);
    expect(cells.filter((c) => c.future).length).toBe(6);
  });
  it("darkens by quartiles of the busy days", () => {
    const cells = calendarCells("2026-11-30", [day("2026-11-01", 1), day("2026-11-02", 2), day("2026-11-03", 3), day("2026-11-04", 100)]);
    const lv = (d: string) => cells.find((c) => c.day === d)!.level;
    expect(lv("2026-11-05")).toBe(0);
    expect(lv("2026-11-01")).toBe(1);
    expect(lv("2026-11-04")).toBe(4);
  });
});
