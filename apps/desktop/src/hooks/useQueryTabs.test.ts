import { describe, expect, it } from "vitest";
import { act, renderHook } from "@testing-library/react";
import { FIRST_TAB, useQueryTabs } from "./useQueryTabs";

const three = [
  { id: "t-a", name: "a.sql", sql: "select 1", dirty: false },
  { id: "t-b", name: "b.sql", sql: "select 2", dirty: false },
  { id: "t-c", name: "c.sql", sql: "select 3", dirty: false },
];

describe("useQueryTabs — several new tabs at once", () => {
  it("appends them in order, focuses the first, and leaves the others alone", () => {
    const { result } = renderHook(() => useQueryTabs(three));
    act(() => result.current.setActiveTab(1));
    act(() =>
      result.current.newTabs([
        { name: "step 1 of 2 · x.sql", sql: "set a = 1;", dirty: true },
        { name: "step 2 of 2 · y.sql", sql: "select 1;", dirty: true },
      ]),
    );
    expect(result.current.tabs.map((t) => t.name)).toEqual(["a.sql", "b.sql", "c.sql", "step 1 of 2 · x.sql", "step 2 of 2 · y.sql"]);
    expect(result.current.tabs.slice(0, 3)).toEqual(three);
    expect(result.current.activeTab).toBe(3);
    expect(result.current.activeSql).toBe("set a = 1;");
    expect(new Set(result.current.tabs.map((t) => t.id)).size).toBe(5);
  });

  it("does nothing for none", () => {
    const { result } = renderHook(() => useQueryTabs(three));
    act(() => result.current.newTabs([]));
    expect(result.current.tabs).toEqual(three);
    expect(result.current.activeTab).toBe(0);
  });
});

describe("useQueryTabs — defaults", () => {
  it("opens with one tab, active", () => {
    const { result } = renderHook(() => useQueryTabs());
    expect(result.current.tabs).toEqual([FIRST_TAB]);
    expect(result.current.activeTab).toBe(0);
    expect(result.current.activeSql).toBe(FIRST_TAB.sql);
  });

  it("exposes the active tab's sql", () => {
    const { result } = renderHook(() => useQueryTabs(three));
    act(() => result.current.setActiveTab(2));
    expect(result.current.activeSql).toBe("select 3");
  });
});

describe("useQueryTabs — editing", () => {
  it("marks a tab dirty when the user types", () => {
    const { result } = renderHook(() => useQueryTabs(three));
    act(() => result.current.setActiveSql("select 99"));
    expect(result.current.tabs[0]).toMatchObject({ sql: "select 99", dirty: true });
  });

  it("does not dirty a tab the app filled in itself", () => {
    // Loading a history entry or a generated script is not an unsaved edit.
    const { result } = renderHook(() => useQueryTabs(three));
    act(() => result.current.setActiveSql("select 99", { markClean: true }));
    expect(result.current.tabs[0].dirty).toBe(false);
  });

  it("edits the active tab, not the first one", () => {
    const { result } = renderHook(() => useQueryTabs(three));
    act(() => result.current.setActiveTab(1));
    act(() => result.current.setActiveSql("edited"));
    expect(result.current.tabs[1].sql).toBe("edited");
    expect(result.current.tabs[0].sql).toBe("select 1");
  });

  it("re-seeds rather than throwing if there are somehow no tabs", () => {
    const { result } = renderHook(() => useQueryTabs([]));
    act(() => result.current.setActiveSql("x"));
    expect(result.current.tabs).toHaveLength(1);
    expect(result.current.tabs[0].sql).toBe("x");
  });
});

describe("useQueryTabs — opening", () => {
  it("appends a tab and selects it", () => {
    // The bug this guards: two setTabs calls in a row read a stale length and
    // selected the wrong tab once React batched them.
    const { result } = renderHook(() => useQueryTabs(three));
    act(() => result.current.newTab());
    expect(result.current.tabs).toHaveLength(4);
    expect(result.current.activeTab).toBe(3);
    expect(result.current.activeSql).toBe("");
  });

  it("names untitled tabs in sequence, never colliding", () => {
    const { result } = renderHook(() => useQueryTabs(three));
    act(() => result.current.newTab());
    act(() => result.current.newTab());
    const names = result.current.tabs.map((t) => t.name);
    expect(new Set(names).size).toBe(names.length);
  });

  it("opens a named script tab, pre-filled and dirty", () => {
    const { result } = renderHook(() => useQueryTabs(three));
    act(() => result.current.newTab({ name: "drop.sql", sql: "DROP INDEX x;", dirty: true }));
    expect(result.current.tabs[3]).toMatchObject({ name: "drop.sql", sql: "DROP INDEX x;", dirty: true });
    expect(result.current.activeTab).toBe(3);
  });

  it("selects the tab it just opened even across two opens in one batch", () => {
    const { result } = renderHook(() => useQueryTabs(three));
    act(() => {
      result.current.newTab();
      result.current.newTab();
    });
    expect(result.current.tabs).toHaveLength(5);
    expect(result.current.activeTab).toBe(4);
  });
});

describe("useQueryTabs — closing", () => {
  it("removes the tab", () => {
    const { result } = renderHook(() => useQueryTabs(three));
    act(() => result.current.closeTab(1));
    expect(result.current.tabs.map((t) => t.name)).toEqual(["a.sql", "c.sql"]);
  });

  it("keeps the same tab active when closing one after it", () => {
    const { result } = renderHook(() => useQueryTabs(three));
    act(() => result.current.setActiveTab(0));
    act(() => result.current.closeTab(2));
    expect(result.current.activeTab).toBe(0);
  });

  it("shifts the active index down when closing one before it", () => {
    const { result } = renderHook(() => useQueryTabs(three));
    act(() => result.current.setActiveTab(2));
    act(() => result.current.closeTab(0));
    expect(result.current.activeSql).toBe("select 3");
  });

  it("never leaves the index past the end", () => {
    const { result } = renderHook(() => useQueryTabs(three));
    act(() => result.current.setActiveTab(2));
    act(() => result.current.closeTab(2));
    expect(result.current.activeTab).toBe(1);
    expect(result.current.activeSql).toBe("select 2");
  });

  it("closes the last tab, leaving none for the empty state to answer", () => {
    // It used to re-seed a blank tab here. That made closing the last tab look
    // like it had failed, and left App's onboarding card unreachable.
    const { result } = renderHook(() => useQueryTabs([three[0]]));
    act(() => result.current.closeTab(0));
    expect(result.current.tabs).toEqual([]);
    expect(result.current.activeTab).toBe(0);
  });
});

describe("useQueryTabs — selection is always valid", () => {
  it("clamps a too-high index", () => {
    const { result } = renderHook(() => useQueryTabs(three));
    act(() => result.current.setActiveTab(99));
    expect(result.current.activeTab).toBe(2);
  });

  it("clamps a negative index", () => {
    const { result } = renderHook(() => useQueryTabs(three));
    act(() => result.current.setActiveTab(-5));
    expect(result.current.activeTab).toBe(0);
  });
});

describe("useQueryTabs — files", () => {
  const file = { handle: "h1", name: "report.sql", text: "select 42" };

  it("opens a file into a new, clean, linked tab and focuses it", () => {
    const { result } = renderHook(() => useQueryTabs(three));
    let already = true;
    act(() => {
      already = result.current.openFile(file);
    });
    expect(already).toBe(false);
    const t = result.current.tabs[3];
    expect(t).toMatchObject({ name: "report.sql", sql: "select 42", file: "h1", savedSql: "select 42", dirty: false });
    expect(result.current.activeTab).toBe(3);
  });

  it("focuses the tab already linked to the file instead of opening another", () => {
    const { result } = renderHook(() => useQueryTabs(three));
    act(() => void result.current.openFile(file));
    act(() => result.current.setActiveTab(0));
    let already = false;
    act(() => {
      already = result.current.openFile(file);
    });
    expect(already).toBe(true);
    expect(result.current.tabs).toHaveLength(4);
    expect(result.current.activeTab).toBe(3);
  });

  it("is dirty exactly when the text differs from the file", () => {
    const { result } = renderHook(() => useQueryTabs(three));
    act(() => void result.current.openFile(file));
    act(() => result.current.setActiveSql("select 43"));
    expect(result.current.tabs[3].dirty).toBe(true);
    act(() => result.current.setActiveSql("select 42"));
    expect(result.current.tabs[3].dirty).toBe(false);
    // Loaded text counts too: it is not what the file holds.
    act(() => result.current.setActiveSql("select 1", { markClean: true }));
    expect(result.current.tabs[3].dirty).toBe(true);
  });

  it("links a saved tab, names it after the file and clears dirty", () => {
    const { result } = renderHook(() => useQueryTabs(three));
    act(() => result.current.setActiveSql("select 9"));
    expect(result.current.tabs[0].dirty).toBe(true);
    act(() => result.current.markSaved("t-a", { handle: "h7", name: "nine.sql" }, "select 9"));
    expect(result.current.tabs[0]).toMatchObject({ name: "nine.sql", file: "h7", savedSql: "select 9", dirty: false });
  });

  it("stays dirty when the text changed while the save was in flight", () => {
    const { result } = renderHook(() => useQueryTabs(three));
    act(() => result.current.markSaved("t-a", { handle: "h7", name: "a.sql" }, "older text"));
    expect(result.current.tabs[0].dirty).toBe(true);
  });

  it("renames a tab", () => {
    const { result } = renderHook(() => useQueryTabs(three));
    act(() => result.current.renameTab(1, "renamed.sql"));
    expect(result.current.tabs.map((t) => t.name)).toEqual(["a.sql", "renamed.sql", "c.sql"]);
  });

  it("closes by id, wherever the tab has moved to", () => {
    const { result } = renderHook(() => useQueryTabs(three));
    act(() => result.current.setActiveTab(2));
    act(() => result.current.closeTabById("t-b"));
    expect(result.current.tabs.map((t) => t.id)).toEqual(["t-a", "t-c"]);
    expect(result.current.activeTab).toBe(1);
    act(() => result.current.closeTabById("missing"));
    expect(result.current.tabs).toHaveLength(2);
  });
});

describe("useQueryTabs — reopening tabs after a restart", () => {
  it("replaces the tabs in order, with the active one, dirty state and the file mark, and no handle", () => {
    const { result } = renderHook(() => useQueryTabs());
    act(() =>
      result.current.restore(
        [
          { name: "untitled-4.sql", sql: "select 1", dirty: true, wasFile: false },
          { name: "report.sql", sql: "select 2", dirty: false, wasFile: true },
        ],
        1,
      ),
    );
    expect(result.current.tabs.map((t) => [t.name, t.sql, t.dirty, t.wasFile, t.file])).toEqual([
      ["untitled-4.sql", "select 1", true, undefined, undefined],
      ["report.sql", "select 2", false, true, undefined],
    ]);
    expect(result.current.activeTab).toBe(1);
    expect(result.current.tabs.every((t) => t.id !== FIRST_TAB.id)).toBe(true);
    // The next untitled tab is numbered past the reopened ones.
    act(() => result.current.newTab());
    expect(result.current.tabs[2].name).toBe("untitled-5.sql");
    // Saving a former file tab links it again and drops the mark.
    act(() => result.current.markSaved(result.current.tabs[1].id, { handle: "h1", name: "report.sql" }, "select 2"));
    expect(result.current.tabs[1]).toMatchObject({ file: "h1", wasFile: undefined, dirty: false });
  });

  it("clamps an active index past the end, and ignores an empty list", () => {
    const { result } = renderHook(() => useQueryTabs());
    act(() => result.current.restore([], 0));
    expect(result.current.tabs).toEqual([FIRST_TAB]);
    act(() => result.current.restore([{ name: "a.sql", sql: "", dirty: false, wasFile: false }], 9));
    expect(result.current.activeTab).toBe(0);
  });
});
