import { beforeEach, describe, expect, it, vi } from "vitest";
import { act, render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import App from "./App";
import { CONNECTION, backend, type Backend } from "./test/backend";
import { FIRST_TAB } from "./hooks/useQueryTabs";
import type { OpenTabs } from "./lib/opentabs";

/** Tabs reopening after a restart: what comes back, what a former file tab's
 *  Save does, the close handler's flush, the Settings switch, and the
 *  Welcome screen on a pristine restore. The store side is Rust's
 *  (open_tabs.rs); these check what the page sends and shows. */

let be: Backend;
beforeEach(() => {
  be = backend();
  be.on("sql_file_save_as", (a) => ({ handle: "h1", name: String(a.defaultName) }));
});

const SNAPSHOT: OpenTabs = {
  tabs: [
    { name: "first.sql", sql: "select 1", dirty: false, wasFile: false },
    { name: "draft.sql", sql: "select 'typed, never saved'", dirty: true, wasFile: false },
    { name: "report.sql", sql: "select 3", dirty: false, wasFile: true },
  ],
  active: 1,
  dropped: 0,
};

const last = <T,>(xs: T[]): T | undefined => xs[xs.length - 1];
const tabsList = () => screen.getByRole("tablist", { name: "Query tabs" });
const editor = () => screen.getByRole("textbox", { name: /sql editor/i }) as HTMLTextAreaElement;
const welcome = () => screen.queryByRole("region", { name: "Connect to a database" });

const mount = async () => {
  const user = userEvent.setup();
  render(<App />);
  await screen.findAllByText(CONNECTION.name);
  return user;
};

const closeRequest = async () => {
  const { getCurrentWindow } = await import("@tauri-apps/api/window");
  const w = getCurrentWindow() as unknown as {
    onCloseRequested: { mock: { calls: [(e: { preventDefault: () => void }) => Promise<void>][] } };
  };
  const handler = last(w.onCloseRequested.mock.calls)?.[0];
  expect(handler, "App never registered an onCloseRequested handler").toBeDefined();
  const e = { preventDefault: vi.fn() };
  await act(async () => handler!(e));
  return e;
};

describe("App — reopening tabs after a restart", () => {
  it("restores the tabs in order, their names, text, dirty state and the active tab", async () => {
    be.on("open_tabs_load", () => SNAPSHOT);
    await mount();
    const tabs = await within(await screen.findByRole("tablist", { name: "Query tabs" })).findAllByRole("tab");
    expect(tabs.map((t) => t.querySelector("span")?.textContent)).toEqual(["first.sql", "draft.sql", "report.sql"]);
    // The active one, with its unsaved text in the editor.
    expect(within(tabsList()).getByRole("tab", { name: /draft\.sql/ })).toHaveAttribute("aria-selected", "true");
    expect(editor().value).toBe("select 'typed, never saved'");
    // Dirty is kept, not recomputed.
    expect(within(tabsList()).getByRole("tab", { name: "draft.sql, unsaved changes" })).toBeInTheDocument();
    expect(within(tabsList()).getByRole("tab", { name: "first.sql" })).toBeInTheDocument();
    // Restored work is something to work on, so the Welcome screen steps aside.
    expect(welcome()).not.toBeInTheDocument();
  });

  it("says a former file tab was a file, and its first Save opens the panel with its name", async () => {
    be.on("open_tabs_load", () => SNAPSHOT);
    const user = await mount();
    const tab = await within(tabsList()).findByRole("tab", { name: "report.sql" });
    expect(tab).toHaveAttribute("title", "report.sql: was saved to a file; Save will ask where.");
    await user.click(tab);
    await user.keyboard("{Meta>}s{/Meta}");
    await waitFor(() => expect(be.sent("sql_file_save_as")).toHaveLength(1));
    expect(be.sent("sql_file_save_as")[0]).toEqual({ defaultName: "report.sql", contents: "select 3" });
    // No handle was restored, so none was tried.
    expect(be.sent("sql_file_save")).toHaveLength(0);
    // Linked again: the "was a file" note gives way to the live one.
    await waitFor(() => expect(tab).toHaveAttribute("title", "report.sql (saved to a file)"));
  });

  it("keeps the file mark in what it saves, and never a handle", async () => {
    be.on("open_tabs_load", () => SNAPSHOT);
    await mount();
    const report = await within(tabsList()).findByRole("tab", { name: "report.sql" });
    // Unchanged since it was restored: closing writes nothing.
    await closeRequest();
    expect(be.sent("open_tabs_save")).toHaveLength(0);
    // Changed (another tab is active): the write carries the file mark.
    await userEvent.setup().click(report);
    await closeRequest();
    const snap = last(be.sent("open_tabs_save"))?.snapshot as OpenTabs;
    expect(snap.tabs[2]).toEqual({ name: "report.sql", sql: "select 3", dirty: false, wasFile: true });
    expect(JSON.stringify(snap)).not.toMatch(/handle|file"/);
  });

  it("opens a fresh tab, without failing, when the snapshot will not load", async () => {
    const warn = vi.spyOn(console, "warn").mockImplementation(() => {});
    be.on("open_tabs_load", () => {
      throw new Error("database error");
    });
    await mount();
    expect(welcome()).toBeInTheDocument();
    await waitFor(() => expect(warn).toHaveBeenCalled());
    warn.mockRestore();
  });

  it("ignores a snapshot of the wrong shape", async () => {
    const warn = vi.spyOn(console, "warn").mockImplementation(() => {});
    be.on("open_tabs_load", () => ({ tabs: [{ name: 7 }], active: 0 }));
    await mount();
    await waitFor(() => expect(warn).toHaveBeenCalledWith(expect.stringMatching(/Ignoring the saved tabs/)));
    expect(welcome()).toBeInTheDocument();
    warn.mockRestore();
  });

  it("still shows the Welcome screen when what is restored is the pristine first tab", async () => {
    be.on("open_tabs_load", () => ({
      tabs: [{ name: FIRST_TAB.name, sql: FIRST_TAB.sql, dirty: false, wasFile: false }],
      active: 0,
    }));
    await mount();
    await waitFor(() => expect(be.sent("open_tabs_load")).toHaveLength(1));
    expect(welcome()).toBeInTheDocument();
  });

  it("says so when the caps left tabs out", async () => {
    be.on("open_tabs_load", () => ({ ...SNAPSHOT, dropped: 4 }));
    await mount();
    expect(await screen.findByText("Reopened 3 tabs; 4 older tabs were not kept")).toBeInTheDocument();
  });
});

describe("App — saving the open tabs", () => {
  it("the close handler writes the tabs at once, before the debounce would", async () => {
    be.on("open_tabs_load", () => SNAPSHOT);
    const user = await mount();
    await within(tabsList()).findByRole("tab", { name: /draft\.sql/ });
    const before = be.sent("open_tabs_save").length;
    await user.type(editor(), " -- more");
    await closeRequest();
    const sent = be.sent("open_tabs_save");
    expect(sent.length).toBeGreaterThan(before);
    const snap = last(sent)?.snapshot as OpenTabs;
    expect(snap.active).toBe(1);
    expect(snap.tabs[1]).toEqual({
      name: "draft.sql",
      sql: "select 'typed, never saved' -- more",
      dirty: true,
      wasFile: false,
    });
  });

  it("with the switch off, nothing is restored and nothing is saved", async () => {
    be.on("restore_tabs_get", () => false);
    be.on("open_tabs_load", () => SNAPSHOT);
    await mount();
    await waitFor(() => expect(be.sent("restore_tabs_get")).toHaveLength(1));
    expect(be.sent("open_tabs_load")).toHaveLength(0);
    expect(welcome()).toBeInTheDocument();
    await closeRequest();
    expect(be.sent("open_tabs_save")).toHaveLength(0);
  });

  it("turning the switch off in Settings clears the saved tabs", async () => {
    const user = await mount();
    await user.keyboard("{Meta>}k{/Meta}");
    await user.type(await screen.findByPlaceholderText(/type a command/i), "Open settings");
    await user.keyboard("{Enter}");
    const sw = await screen.findByRole("switch", { name: "Reopen tabs after a restart" });
    expect(sw).toHaveAttribute("aria-checked", "true");
    await user.click(sw);
    await waitFor(() => expect(be.sent("restore_tabs_set")).toEqual([{ on: false }]));
    expect(sw).toHaveAttribute("aria-checked", "false");
    // And from then on, a close writes nothing.
    const before = be.sent("open_tabs_save").length;
    await closeRequest();
    expect(be.sent("open_tabs_save")).toHaveLength(before);
  });

  it("the quit prompt for an unsaved file says the text reopens", async () => {
    const { ask } = await import("@tauri-apps/plugin-dialog");
    vi.mocked(ask).mockResolvedValueOnce(false);
    be.on("sql_file_open", () => ({ handle: "h-open", name: "q.sql", text: "select 1" }));
    const user = await mount();
    await user.keyboard("{Meta>}{Shift>}o{/Shift}{/Meta}");
    await within(tabsList()).findByRole("tab", { name: "q.sql" });
    await user.type(editor(), " + 1");
    await closeRequest();
    expect(last(vi.mocked(ask).mock.calls)?.[0]).toMatch(/They reopen as unsaved tabs/);
  });
});
