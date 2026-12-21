import { describe, expect, it } from "vitest";

import { formatBytes, formatEta, formatSpeed, middleTruncate, percentOf, plural } from "../lib/format";

describe("formatBytes", () => {
  it("uses decimal units like the OS", () => {
    expect(formatBytes(0)).toBe("0 B");
    expect(formatBytes(999)).toBe("999 B");
    expect(formatBytes(2_400_000_000)).toBe("2.4 GB");
    expect(formatBytes(32_000_000_000)).toBe("32 GB");
    expect(formatBytes(250_000_000_000)).toBe("250 GB");
    expect(formatBytes(null)).toBe("—");
  });
  it("shows shortfalls as negative", () => {
    expect(formatBytes(-5_000_000_000)).toBe("−5 GB");
  });
});

describe("formatSpeed and formatEta", () => {
  it("formats speed", () => {
    expect(formatSpeed(18_400_000)).toBe("18.4 MB/s");
    expect(formatSpeed(0)).toBe("0 KB/s");
  });
  it("formats task ETA", () => {
    expect(formatEta(16 * 60)).toBe("ETA 16 min");
    expect(formatEta(3600 + 120)).toBe("ETA 1 hr 2 min");
    expect(formatEta(null)).toBe("ETA —");
  });
  it("formats verbose file ETA", () => {
    expect(formatEta(195, true)).toBe("3 min 15 sec remaining");
    expect(formatEta(9, true)).toBe("9 sec remaining");
  });
});

describe("helpers", () => {
  it("computes percentages from bytes", () => {
    expect(percentOf(32, 50)).toBe(64);
    expect(percentOf(10, 0)).toBeNull();
    expect(percentOf(80, 50)).toBe(100);
  });
  it("truncates in the middle", () => {
    const p = "/Volumes/External SSD/Projects/2026/Client/Video project/Day 1/Clips";
    const t = middleTruncate(p, 30);
    expect(t.length).toBe(30);
    expect(t.startsWith("/Volumes")).toBe(true);
    expect(t.endsWith("Clips")).toBe(true);
    expect(t).toContain("…");
  });
  it("pluralises", () => {
    expect(plural(1, "file")).toBe("1 file");
    expect(plural(24, "file")).toBe("24 files");
  });
});
