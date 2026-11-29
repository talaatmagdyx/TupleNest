import { describe, expect, it } from "vitest";
import { TAB_NAME_MAX, normalizeTabName } from "./tabname";

describe("normalizeTabName", () => {
  it("adds .sql when it is missing", () => {
    expect(normalizeTabName("report")).toEqual({ ok: true, name: "report.sql" });
  });

  it("keeps an existing .sql, in any case, and trims", () => {
    expect(normalizeTabName("  report.sql ")).toEqual({ ok: true, name: "report.sql" });
    expect(normalizeTabName("REPORT.SQL")).toEqual({ ok: true, name: "REPORT.SQL" });
  });

  it("refuses an empty name, or one that is only the extension", () => {
    expect(normalizeTabName("   ").ok).toBe(false);
    expect(normalizeTabName(".sql").ok).toBe(false);
  });

  it("refuses path separators", () => {
    expect(normalizeTabName("a/b").ok).toBe(false);
    expect(normalizeTabName("a\\b").ok).toBe(false);
    expect(normalizeTabName("../etc/passwd").ok).toBe(false);
  });

  it("refuses control characters", () => {
    expect(normalizeTabName("a\u0000b").ok).toBe(false);
    expect(normalizeTabName("a\tb").ok).toBe(false);
    expect(normalizeTabName("a\u007fb").ok).toBe(false);
  });

  it("caps the length, counting the extension", () => {
    expect(normalizeTabName("x".repeat(TAB_NAME_MAX - 4))).toEqual({ ok: true, name: `${"x".repeat(TAB_NAME_MAX - 4)}.sql` });
    expect(normalizeTabName("x".repeat(TAB_NAME_MAX - 3)).ok).toBe(false);
  });

  it("allows ordinary punctuation and non-ASCII letters", () => {
    expect(normalizeTabName("café report (v2)")).toEqual({ ok: true, name: "café report (v2).sql" });
  });
});
