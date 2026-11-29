import { beforeEach, describe, expect, it, vi } from "vitest";
import { act, render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { ask } from "@tauri-apps/plugin-dialog";
import { listen } from "@tauri-apps/api/event";
import App from "./App";
import { CONNECTION, backend, type Backend } from "./test/backend";
import { DROPPED_EVENT, UNKNOWN_HANDLE } from "./lib/sqlfile";

/** Rename a tab; Save, Save As and Open a .sql file; the dirty marker and
 *  the prompts that protect it. The file side is Rust's (TAURI-01): these
 *  check that the page sends a handle or a suggested name, never a path. */

let be: Backend;
let nextHandle = 0;
beforeEach(() => {
  be = backend();
  nextHandle = 0;
  // The panel "chooses" a file named after the suggestion.
  be.on("sql_file_save_as", (a) => ({ handle: `h${++nextHandle}`, name: String(a.defaultName) }));
  be.on("sql_file_save", (a) => ({ handle: a.handle, name: "chosen.sql" }));
  be.on("sql_file_open", () => ({ handle: "h-open", name: "report.sql", text: "select 42" }));
});

/** Mounted and connected: until then the welcome screen stands where the
 *  editor would be. */
const mount = async () => {
  const user = userEvent.setup();
  render(<App />);
  await screen.findAllByText(CONNECTION.name);
  await user.keyboard("{Meta>}k{/Meta}");
  await user.type(await screen.findByPlaceholderText(/type a command/i), `Connect to ${CONNECTION.name}`);
  await user.keyboard("{Enter}");
  await waitFor(() => expect(be.sent("pg_connect")).toHaveLength(1));
  await screen.findByRole("textbox", { name: /sql editor/i });
  return user;
};

const editor = () => screen.getByRole("textbox", { name: /sql editor/i }) as HTMLTextAreaElement;

const type = async (user: ReturnType<typeof userEvent.setup>, sql: string) => {
  await user.click(editor());
  await user.clear(editor());
  await user.type(editor(), sql);
};

const tabsList = () => screen.getByRole("tablist", { name: "Query tabs" });

describe("App — renaming a tab", () => {
  it("renames on double-click, adding .sql, and Enter saves", async () => {
    const user = await mount();
    await user.dblClick(within(tabsList()).getByRole("tab", { name: "untitled-1.sql" }));
    const input = screen.getByRole("textbox", { name: /Rename tab/ });
    expect(input).toHaveFocus();
    await user.clear(input);
    await user.type(input, "monthly report{Enter}");
    expect(within(tabsList()).getByRole("tab", { name: "monthly report.sql" })).toBeInTheDocument();
    // Said where a screen reader hears it, since the field it typed in is gone.
    expect(screen.getByText("Renamed to monthly report.sql")).toBeInTheDocument();
    // And focus is back on the tab, not lost to the page.
    expect(within(tabsList()).getByRole("tab", { name: "monthly report.sql" })).toHaveFocus();
  });

  it("renames on F2 from the editor, and Escape cancels", async () => {
    const user = await mount();
    await user.click(editor());
    await user.keyboard("{F2}");
    const input = screen.getByRole("textbox", { name: /Rename tab/ });
    await user.clear(input);
    await user.type(input, "nope");
    await user.keyboard("{Escape}");
    expect(screen.queryByRole("textbox", { name: /Rename tab/ })).not.toBeInTheDocument();
    expect(within(tabsList()).getByRole("tab", { name: "untitled-1.sql" })).toBeInTheDocument();
  });

  it("renames on F2 from the tab bar", async () => {
    const user = await mount();
    within(tabsList()).getByRole("tab", { name: "untitled-1.sql" }).focus();
    await user.keyboard("{F2}");
    expect(screen.getByRole("textbox", { name: /Rename tab/ })).toBeInTheDocument();
  });

  it("does not take F2 from elsewhere on the page", async () => {
    const user = await mount();
    await user.click(document.body);
    await user.keyboard("{F2}");
    expect(screen.queryByRole("textbox", { name: /Rename tab/ })).not.toBeInTheDocument();
  });

  it("renames from the palette", async () => {
    const user = await mount();
    await user.keyboard("{Meta>}k{/Meta}");
    await user.type(await screen.findByPlaceholderText(/type a command/i), "Rename tab");
    await user.keyboard("{Enter}");
    expect(await screen.findByRole("textbox", { name: /Rename tab/ })).toBeInTheDocument();
  });
});

describe("App — Save and Save As", () => {
  it("saves from the palette as ⌘S does", async () => {
    const user = await mount();
    await type(user, "select 1");
    await user.keyboard("{Meta>}k{/Meta}");
    await user.type(await screen.findByPlaceholderText(/type a command/i), "Save");
    // "Save" also finds "Save As…" and "Save current query as snippet".
    const save = screen.getAllByRole("option").find((o) => o.querySelector(".plabel")?.textContent === "Save");
    await user.click(save!);
    await waitFor(() => expect(be.sent("sql_file_save_as")).toHaveLength(1));
    expect(be.sent("sql_file_save_as")[0]).toEqual({ defaultName: "untitled-1.sql", contents: "select 1" });
  });

  it("⌘S opens the panel the first time, then writes to the same file without it", async () => {
    const user = await mount();
    await type(user, "select 1");
    await user.keyboard("{Meta>}s{/Meta}");
    await waitFor(() => expect(be.sent("sql_file_save_as")).toHaveLength(1));
    expect(be.sent("sql_file_save_as")[0]).toEqual({ defaultName: "untitled-1.sql", contents: "select 1" });

    await user.type(editor(), " + 1");
    await user.keyboard("{Meta>}s{/Meta}");
    await waitFor(() => expect(be.sent("sql_file_save")).toHaveLength(1));
    expect(be.sent("sql_file_save")[0]).toEqual({ handle: "h1", contents: "select 1 + 1" });
    expect(be.sent("sql_file_save_as")).toHaveLength(1);
  });

  it("names the tab after the file", async () => {
    const user = await mount();
    be.on("sql_file_save_as", () => ({ handle: "h1", name: "picked-in-panel.sql" }));
    await user.keyboard("{Meta>}s{/Meta}");
    expect(await within(tabsList()).findByRole("tab", { name: "picked-in-panel.sql" })).toBeInTheDocument();
  });

  it("⇧⌘S always opens the panel", async () => {
    const user = await mount();
    await user.keyboard("{Meta>}s{/Meta}");
    await waitFor(() => expect(be.sent("sql_file_save_as")).toHaveLength(1));
    await user.keyboard("{Meta>}{Shift>}s{/Shift}{/Meta}");
    await waitFor(() => expect(be.sent("sql_file_save_as")).toHaveLength(2));
    expect(be.sent("sql_file_save")).toHaveLength(0);
  });

  it("asks again after a restart, when the backend no longer knows the handle", async () => {
    const user = await mount();
    await user.keyboard("{Meta>}s{/Meta}");
    await waitFor(() => expect(be.sent("sql_file_save_as")).toHaveLength(1));
    be.on("sql_file_save", () => {
      throw new Error(UNKNOWN_HANDLE);
    });
    await user.keyboard("{Meta>}s{/Meta}");
    await waitFor(() => expect(be.sent("sql_file_save_as")).toHaveLength(2));
  });

  it("does nothing to the tab when the panel is cancelled", async () => {
    const user = await mount();
    be.on("sql_file_save_as", () => null);
    await type(user, "select 1");
    await user.keyboard("{Meta>}s{/Meta}");
    await waitFor(() => expect(be.sent("sql_file_save_as")).toHaveLength(1));
    expect(within(tabsList()).getByRole("tab", { name: "untitled-1.sql, unsaved changes" })).toBeInTheDocument();
  });

  it("sets the dirty marker on an edit and clears it on save, and typing back clears it too", async () => {
    const user = await mount();
    await type(user, "select 1");
    await user.keyboard("{Meta>}s{/Meta}");
    const tab = await within(tabsList()).findByRole("tab", { name: "untitled-1.sql" });
    expect(tab.querySelector(".dirty")).toBeNull();

    await user.type(editor(), "0");
    expect(within(tabsList()).getByRole("tab", { name: "untitled-1.sql, unsaved changes" })).toBeInTheDocument();
    await user.type(editor(), "{Backspace}");
    expect(within(tabsList()).getByRole("tab", { name: "untitled-1.sql" })).toBeInTheDocument();
  });

  it("is in the palette with its shortcut", async () => {
    const user = await mount();
    await user.keyboard("{Meta>}k{/Meta}");
    await user.type(await screen.findByPlaceholderText(/type a command/i), "Save As");
    await user.keyboard("{Enter}");
    await waitFor(() => expect(be.sent("sql_file_save_as")).toHaveLength(1));
  });
});

describe("App — closing a tab that would lose work", () => {
  it("asks before closing a dirty file tab, and keeps it on No", async () => {
    const user = await mount();
    await user.keyboard("{Meta>}s{/Meta}");
    await within(tabsList()).findByRole("tab", { name: "untitled-1.sql" });
    await user.type(editor(), " x");
    vi.mocked(ask).mockResolvedValue(false);
    await user.click(screen.getByTitle("Close"));
    await waitFor(() => expect(vi.mocked(ask)).toHaveBeenCalled());
    expect(String(vi.mocked(ask).mock.calls[0][0])).toContain("unsaved changes");
    expect(within(tabsList()).getByRole("tab", { name: /untitled-1\.sql/ })).toBeInTheDocument();
  });

  it("closes it on Yes", async () => {
    const user = await mount();
    await type(user, "select 1");
    vi.mocked(ask).mockResolvedValue(true);
    await user.click(screen.getByTitle("Close"));
    expect(await screen.findByText(/No query open/i)).toBeInTheDocument();
    expect(String(vi.mocked(ask).mock.calls[0][0])).toContain("never been saved");
  });

  it("does not ask for a tab with nothing to lose", async () => {
    const user = await mount();
    await user.click(screen.getByTitle("Close"));
    expect(await screen.findByText(/No query open/i)).toBeInTheDocument();
    expect(vi.mocked(ask)).not.toHaveBeenCalled();
  });

  it("asks on quit with a dirty file tab, and stops the quit on No", async () => {
    const user = await mount();
    await user.keyboard("{Meta>}s{/Meta}");
    await within(tabsList()).findByRole("tab", { name: "untitled-1.sql" });
    await user.type(editor(), " x");
    vi.mocked(ask).mockResolvedValue(false);
    const { getCurrentWindow } = await import("@tauri-apps/api/window");
    const w = getCurrentWindow() as unknown as {
      onCloseRequested: { mock: { calls: [(e: { preventDefault: () => void }) => Promise<void>][] } };
    };
    const handler = w.onCloseRequested.mock.calls[0][0];
    const e = { preventDefault: vi.fn() };
    await act(async () => void (await handler(e)));
    expect(String(vi.mocked(ask).mock.calls[0][0])).toContain("untitled-1.sql");
    expect(e.preventDefault).toHaveBeenCalled();
  });
});

describe("App — opening a .sql file", () => {
  it("⇧⌘O opens a tab named after the file, linked to it so ⌘S saves back", async () => {
    const user = await mount();
    await user.keyboard("{Meta>}{Shift>}o{/Shift}{/Meta}");
    expect(await within(tabsList()).findByRole("tab", { name: "report.sql", selected: true })).toBeInTheDocument();
    expect(editor().value).toBe("select 42");
    expect(be.sent("sql_file_open")).toEqual([{}]);

    await user.type(editor(), "0");
    await user.keyboard("{Meta>}s{/Meta}");
    await waitFor(() => expect(be.sent("sql_file_save")).toEqual([{ handle: "h-open", contents: "select 420" }]));
    expect(be.sent("sql_file_save_as")).toHaveLength(0);
  });

  it("focuses the tab already open on the same file instead of opening it twice", async () => {
    const user = await mount();
    await user.keyboard("{Meta>}{Shift>}o{/Shift}{/Meta}");
    await within(tabsList()).findByRole("tab", { name: "report.sql" });
    await user.click(within(tabsList()).getByRole("tab", { name: "untitled-1.sql" }));
    await user.keyboard("{Meta>}{Shift>}o{/Shift}{/Meta}");
    await waitFor(() => expect(be.sent("sql_file_open")).toHaveLength(2));
    await waitFor(() =>
      expect(within(tabsList()).getByRole("tab", { name: "report.sql" })).toHaveAttribute("aria-selected", "true"),
    );
    expect(within(tabsList()).getAllByRole("tab", { name: "report.sql" })).toHaveLength(1);
  });

  it("is not ⌘O, which still opens a connection", async () => {
    const user = await mount();
    await user.keyboard("{Meta>}o{/Meta}");
    expect(be.sent("sql_file_open")).toHaveLength(0);
  });

  it("opens from the palette", async () => {
    const user = await mount();
    await user.keyboard("{Meta>}k{/Meta}");
    await user.type(await screen.findByPlaceholderText(/type a command/i), "Open SQL file");
    await user.keyboard("{Enter}");
    expect(await within(tabsList()).findByRole("tab", { name: "report.sql" })).toBeInTheDocument();
  });

  it("opens a file dropped on the window, from the backend's event", async () => {
    await mount();
    const call = vi.mocked(listen).mock.calls.find((c) => c[0] === DROPPED_EVENT);
    expect(call, "App never listened for dropped files").toBeDefined();
    const handler = call![1] as (e: { payload: unknown }) => void;
    act(() => handler({ payload: { handle: "h-drop", name: "dropped.sql", text: "select 7" } }));
    expect(await within(tabsList()).findByRole("tab", { name: "dropped.sql" })).toBeInTheDocument();
    expect(editor().value).toBe("select 7");
  });

  it("says why when the file cannot be opened", async () => {
    const user = await mount();
    be.on("sql_file_open", () => {
      throw new Error("latin1.sql is not UTF-8 text. Convert it to UTF-8 and open it again.");
    });
    await user.keyboard("{Meta>}{Shift>}o{/Shift}{/Meta}");
    expect(await screen.findByText(/not UTF-8/)).toBeInTheDocument();
  });
});
