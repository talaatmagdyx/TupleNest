import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, renderHook } from "@testing-library/react";
import { backend, type Backend } from "../test/backend";
import type { QueryTab } from "../editor/TabsBar";
import { FIRST_TAB } from "./useQueryTabs";
import { useTabRestore } from "./useTabRestore";
import { SAVE_DEBOUNCE_MS, isPristine, isSnapshot, toSnapshot } from "../lib/opentabs";

let be: Backend;
beforeEach(() => {
  be = backend();
});
afterEach(() => {
  vi.useRealTimers();
});

const tab = (sql: string, extra: Partial<QueryTab> = {}): QueryTab => ({
  id: "t1",
  name: "a.sql",
  sql,
  dirty: true,
  ...extra,
});

/** Let the mount's IPC promises settle under fake timers. */
const settle = () => act(async () => {});

describe("useTabRestore — the debounced write", () => {
  it("writes once, a second after the last change, not on every keystroke", async () => {
    vi.useFakeTimers();
    const props = { tabs: [tab("s")], activeTab: 0, restore: vi.fn(), notify: vi.fn() };
    const { rerender } = renderHook((p: typeof props) => useTabRestore(p), { initialProps: props });
    await settle();
    // The load finishing schedules one write of what is there.
    await act(async () => vi.advanceTimersByTime(SAVE_DEBOUNCE_MS));
    const base = be.sent("open_tabs_save").length;

    for (const sql of ["se", "sel", "sele", "select"]) {
      rerender({ ...props, tabs: [tab(sql)] });
      await act(async () => vi.advanceTimersByTime(SAVE_DEBOUNCE_MS / 2));
    }
    expect(be.sent("open_tabs_save")).toHaveLength(base);
    await act(async () => vi.advanceTimersByTime(SAVE_DEBOUNCE_MS / 2 - 1));
    expect(be.sent("open_tabs_save")).toHaveLength(base);
    await act(async () => vi.advanceTimersByTime(1));
    expect(be.sent("open_tabs_save")).toHaveLength(base + 1);
    const sent = be.sent("open_tabs_save");
    expect((sent[sent.length - 1]?.snapshot as { tabs: { sql: string }[] }).tabs[0].sql).toBe("select");
  });

  it("writes nothing before the saved tabs have loaded", async () => {
    vi.useFakeTimers();
    let answer: (v: unknown) => void = () => {};
    be.on("open_tabs_load", () => new Promise((r) => (answer = r)));
    const props = { tabs: [FIRST_TAB], activeTab: 0, restore: vi.fn(), notify: vi.fn() };
    const { result } = renderHook((p: typeof props) => useTabRestore(p), { initialProps: props });
    await settle();
    await act(async () => vi.advanceTimersByTime(SAVE_DEBOUNCE_MS * 5));
    await act(async () => result.current.flush());
    expect(be.sent("open_tabs_save")).toHaveLength(0);
    await act(async () => answer(null));
  });

  it("flush writes at once and cancels the pending write", async () => {
    vi.useFakeTimers();
    const props = { tabs: [tab("x")], activeTab: 0, restore: vi.fn(), notify: vi.fn() };
    const { result, rerender } = renderHook((p: typeof props) => useTabRestore(p), { initialProps: props });
    await settle();
    rerender({ ...props, tabs: [tab("xy")] });
    await act(async () => result.current.flush());
    expect(be.sent("open_tabs_save")).toHaveLength(1);
    await act(async () => vi.advanceTimersByTime(SAVE_DEBOUNCE_MS * 2));
    expect(be.sent("open_tabs_save")).toHaveLength(1);
  });

  it("says once, not per write, that the caps left tabs out", async () => {
    vi.useFakeTimers();
    be.on("open_tabs_save", () => ({ saved: true, kept: 50, dropped: 2 }));
    const props = { tabs: [tab("x")], activeTab: 0, restore: vi.fn(), notify: vi.fn() };
    const { result, rerender } = renderHook((p: typeof props) => useTabRestore(p), { initialProps: props });
    await settle();
    rerender({ ...props, tabs: [tab("y")] });
    await act(async () => result.current.flush());
    rerender({ ...props, tabs: [tab("z")] });
    await act(async () => result.current.flush());
    expect(be.sent("open_tabs_save")).toHaveLength(2);
    expect(props.notify).toHaveBeenCalledTimes(1);
    expect(props.notify).toHaveBeenCalledWith("Only the 50 newest tabs will reopen after a restart");
  });
});

describe("useTabRestore — the switch", () => {
  it("off: no load, no restore, no write", async () => {
    vi.useFakeTimers();
    be.on("restore_tabs_get", () => false);
    const props = { tabs: [tab("x")], activeTab: 0, restore: vi.fn(), notify: vi.fn() };
    const { result } = renderHook((p: typeof props) => useTabRestore(p), { initialProps: props });
    await settle();
    expect(result.current.enabled).toBe(false);
    await act(async () => vi.advanceTimersByTime(SAVE_DEBOUNCE_MS * 2));
    await act(async () => result.current.flush());
    expect(be.sent("open_tabs_load")).toHaveLength(0);
    expect(be.sent("open_tabs_save")).toHaveLength(0);
    expect(props.restore).not.toHaveBeenCalled();
  });

  it("turning it back on writes the tabs as they are now", async () => {
    be.on("restore_tabs_get", () => false);
    const props = { tabs: [tab("x")], activeTab: 0, restore: vi.fn(), notify: vi.fn() };
    const { result } = renderHook((p: typeof props) => useTabRestore(p), { initialProps: props });
    await settle();
    await act(async () => result.current.setEnabled(true));
    expect(be.sent("restore_tabs_set")).toEqual([{ on: true }]);
    expect(be.sent("open_tabs_save")).toHaveLength(1);
    expect(result.current.enabled).toBe(true);
  });

  it("a failed change goes back and says so", async () => {
    be.on("restore_tabs_set", () => {
      throw new Error("store lock poisoned");
    });
    const props = { tabs: [tab("x")], activeTab: 0, restore: vi.fn(), notify: vi.fn() };
    const { result } = renderHook((p: typeof props) => useTabRestore(p), { initialProps: props });
    await settle();
    await act(async () => result.current.setEnabled(false));
    expect(result.current.enabled).toBe(true);
    expect(props.notify).toHaveBeenCalledWith(expect.stringMatching(/Could not change the setting/));
  });
});

describe("useTabRestore — restoring", () => {
  it("does not overwrite tabs the user already changed while it loaded", async () => {
    let answer: (v: unknown) => void = () => {};
    be.on("open_tabs_load", () => new Promise((r) => (answer = r)));
    const props = { tabs: [FIRST_TAB], activeTab: 0, restore: vi.fn(), notify: vi.fn() };
    const { rerender } = renderHook((p: typeof props) => useTabRestore(p), { initialProps: props });
    await settle();
    rerender({ ...props, tabs: [{ ...FIRST_TAB, sql: "typed", dirty: true }] });
    await act(async () => answer({ tabs: [{ name: "a.sql", sql: "1", dirty: false, wasFile: false }], active: 0 }));
    expect(props.restore).not.toHaveBeenCalled();
  });
});

describe("lib/opentabs", () => {
  it("a snapshot marks file tabs and holds no handle", () => {
    const s = toSnapshot([tab("a", { file: "h-secret" }), tab("b", { id: "t2", wasFile: true }), tab("c", { id: "t3" })], 7);
    expect(s.active).toBe(2);
    expect(s.tabs.map((t) => t.wasFile)).toEqual([true, true, false]);
    expect(JSON.stringify(s)).not.toContain("h-secret");
  });

  it("checks the shape", () => {
    expect(isSnapshot(null)).toBe(false);
    expect(isSnapshot({ tabs: [], active: 0 })).toBe(false);
    expect(isSnapshot({ tabs: [{ name: "a", sql: 1 }], active: 0 })).toBe(false);
    expect(isSnapshot({ tabs: [{ name: "a", sql: "1" }], active: 0 })).toBe(true);
  });

  it("knows the pristine first tab", () => {
    const first = { name: FIRST_TAB.name, sql: FIRST_TAB.sql, dirty: false, wasFile: false };
    expect(isPristine({ tabs: [first], active: 0 }, FIRST_TAB)).toBe(true);
    expect(isPristine({ tabs: [{ ...first, dirty: true }], active: 0 }, FIRST_TAB)).toBe(false);
    expect(isPristine({ tabs: [first, first], active: 0 }, FIRST_TAB)).toBe(false);
  });
});

describe("useTabRestore — nothing changed, nothing written", () => {
  it("writes nothing at start-up, or on flush, until the tabs change", async () => {
    vi.useFakeTimers();
    const props = { tabs: [tab("x")], activeTab: 0, restore: vi.fn(), notify: vi.fn() };
    const { result, rerender } = renderHook((p: typeof props) => useTabRestore(p), { initialProps: props });
    await settle();
    await act(async () => vi.advanceTimersByTime(SAVE_DEBOUNCE_MS * 2));
    await act(async () => result.current.flush());
    expect(be.sent("open_tabs_save")).toHaveLength(0);
    rerender({ ...props, tabs: [tab("x2")] });
    await act(async () => vi.advanceTimersByTime(SAVE_DEBOUNCE_MS * 2));
    expect(be.sent("open_tabs_save")).toHaveLength(1);
    await act(async () => result.current.flush());
    expect(be.sent("open_tabs_save")).toHaveLength(1);
  });
});
