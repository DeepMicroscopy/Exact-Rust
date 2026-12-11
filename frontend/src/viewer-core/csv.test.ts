import { describe, expect, it } from "vitest";
import { fromTSV, parseCSV, serializeCSV, toTSV } from "./csv";

describe("csv", () => {
  it("reads quotes, doubled quotes and line breaks inside fields", () => {
    expect(parseCSV('a,b\n"x, y","say ""hi""\nthere"\n\n3,\n')).toEqual([["a", "b"], ["x, y", 'say "hi"\nthere'], ["3", ""]]);
  });
  it("takes another delimiter and drops the byte order mark", () => {
    expect(parseCSV("﻿a;b\r\n1;2", ";")).toEqual([["a", "b"], ["1", "2"]]);
  });
  it("writes what it reads", () => {
    const rows = [["x, y", 'say "hi"\nthere'], ["", "3"]];
    expect(parseCSV(serializeCSV(["a", "b"], rows))).toEqual([["a", "b"], ...rows]);
  });
  it("pads short rows to the header", () => {
    expect(serializeCSV(["a", "b", "c"], [["1"]])).toBe("a,b,c\n1,,\n");
  });
  it("copies cells as tab-separated text", () => {
    expect(toTSV([["a", "b\nc"], ["d", "e"]])).toBe("a\tb c\nd\te");
    expect(fromTSV("a\tb\r\nc\td\n")).toEqual([["a", "b"], ["c", "d"]]);
  });
});
