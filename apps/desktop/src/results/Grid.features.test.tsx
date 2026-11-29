import { beforeEach, describe, expect, it, vi } from "vitest";
import { fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { invoke } from "@tauri-apps/api/core";
import Grid, { COPY_ROW_CAP, displayOrder, drawnPositions, type GridColumn } from "./Grid";
import type { EditTarget } from "../lib/dml";

/* The quick filter, header sort notes, pinned columns and "Copy as…" on a
   row selection. The grid's older behaviour is in Grid.test.tsx. */

const invokeMock = vi.mocked(invoke);

const columns: GridColumn[] = [
  { name: "id", dbType: "int8" },
  { name: "email", dbType: "text" },
  { name: "payload", dbType: "jsonb" },
  { name: "active", dbType: "bool" },
];
const rows = [
  [1, "ada@x.com", { a: 1 }, true],
  [2, "alan@x.com", null, false],
];
const target: EditTarget = {
  schema: "public",
  table: "users",
  pk: [{ name: "id", index: 0 }],
  writable: [false, true, true, true],
};

const base = {
  columns,
  storedRows: rows.length,
  epoch: 1,
  onInspect: vi.fn(),
  onCopyable: vi.fn(),
  onToast: vi.fn(),
};

/** A backend: pg_rows answers `page(args)`, the filter counts `matches`. */
function backend(opts: { matches?: number; copied?: number; page?: (a: Record<string, unknown>) => unknown[][] } = {}) {
  invokeMock.mockImplementation(async (cmd, args) => {
    const a = (args ?? {}) as Record<string, unknown>;
    if (cmd === "pg_rows_filter") return { matches: opts.matches ?? 1, total: rows.length };
    if (cmd === "copy_rows_text") return opts.copied ?? 1;
    if (cmd === "pg_rows") return opts.page ? opts.page(a) : a.filter ? rows.slice(0, 1) : rows;
    return undefined;
  });
}

const calls = (cmd: string) => invokeMock.mock.calls.filter(([c]) => c === cmd).map(([, a]) => a as Record<string, unknown>);
const lastPage = () => {
  const all = calls("pg_rows");
  return all[all.length - 1];
};

beforeEach(() => {
  invokeMock.mockReset();
  backend();
  Object.defineProperty(HTMLElement.prototype, "clientHeight", {
    configurable: true,
    get() {
      return this.className?.includes?.("vgrid") ? 360 : 0;
    },
  });
});

describe("Grid — quick filter", () => {
  it("filters the stored result in the backend and pages the matches", async () => {
    const user = userEvent.setup();
    render(<Grid {...base} />);
    await screen.findByText("alan@x.com");
    await user.type(screen.getByRole("searchbox", { name: "Filter rows" }), "ADA");
    await waitFor(() => expect(calls("pg_rows_filter")).toEqual([{ filter: "ADA" }]));
    expect(await screen.findByText("1 of 2 rows match")).toHaveAttribute("role", "status");
    await waitFor(() => expect(lastPage()).toEqual({ offset: 0, limit: 200, sort: null, filter: "ADA" }));
    expect(screen.getByRole("grid")).toHaveAttribute("aria-rowcount", "1");
    expect(screen.queryByText("alan@x.com")).toBeNull();
  });

  it("waits for a pause in typing: one scan, not one per keystroke", async () => {
    const user = userEvent.setup();
    render(<Grid {...base} />);
    await screen.findByText("ada@x.com");
    await user.type(screen.getByRole("searchbox"), "alan");
    await screen.findByText("1 of 2 rows match");
    expect(calls("pg_rows_filter")).toEqual([{ filter: "alan" }]);
  });

  it("clears on Escape and goes back to every row", async () => {
    const user = userEvent.setup();
    render(<Grid {...base} />);
    await screen.findByText("ada@x.com");
    const box = screen.getByRole("searchbox");
    await user.type(box, "ada");
    await screen.findByText("1 of 2 rows match");
    await user.keyboard("{Escape}");
    expect(box).toHaveValue("");
    await screen.findByText("alan@x.com");
    expect(screen.queryByText(/rows match/)).toBeNull();
    expect(lastPage()).toEqual({ offset: 0, limit: 200, sort: null });
  });

  it("filters in the current sort order", async () => {
    const user = userEvent.setup();
    render(<Grid {...base} />);
    await screen.findByText("ada@x.com");
    await user.click(screen.getByText("email"));
    await user.type(screen.getByRole("searchbox"), "x");
    await waitFor(() =>
      expect(lastPage()).toEqual({ offset: 0, limit: 200, sort: { column: 1, desc: false }, filter: "x" }),
    );
  });

  it("says when nothing matches, and that the count is of the loaded rows when truncated", async () => {
    backend({ matches: 0 });
    const user = userEvent.setup();
    render(<Grid {...base} truncated />);
    await screen.findByText("ada@x.com");
    expect(screen.getByRole("searchbox")).toHaveAttribute("placeholder", "Filter the loaded rows");
    await user.type(screen.getByRole("searchbox"), "zzz");
    expect(await screen.findByText("0 of 2 loaded rows match")).toBeInTheDocument();
    expect(screen.getByRole("note")).toHaveTextContent("No loaded row contains “zzz”");
  });

  it("is cleared by a new result", async () => {
    const user = userEvent.setup();
    const { rerender } = render(<Grid {...base} />);
    await screen.findByText("ada@x.com");
    await user.type(screen.getByRole("searchbox"), "ada");
    await screen.findByText("1 of 2 rows match");
    rerender(<Grid {...base} epoch={2} />);
    expect(screen.getByRole("searchbox")).toHaveValue("");
    expect(screen.queryByText(/rows match/)).toBeNull();
  });
});

describe("Grid — sorting a truncated result", () => {
  it("says the sort is of the loaded rows, not the server's result", async () => {
    const user = userEvent.setup();
    render(<Grid {...base} truncated />);
    await screen.findByText("ada@x.com");
    expect(screen.queryByText(/not the server's full result/)).toBeNull();
    await user.click(screen.getByText("email"));
    expect(screen.getByText("Sorted the 2 loaded rows, not the server's full result")).toBeInTheDocument();
    // Off again: the note goes with the sort.
    await user.click(screen.getByText("email"));
    await user.click(screen.getByText("email"));
    expect(screen.queryByText(/not the server's full result/)).toBeNull();
  });

  it("says nothing of the kind for a whole result", async () => {
    const user = userEvent.setup();
    render(<Grid {...base} />);
    await screen.findByText("ada@x.com");
    await user.click(screen.getByText("email"));
    expect(screen.queryByText(/not the server's full result/)).toBeNull();
  });
});

describe("Grid — pinned columns", () => {
  it("orders pinned columns first and always draws them", () => {
    expect(displayOrder(4, [])).toEqual([0, 1, 2, 3]);
    expect(displayOrder(4, [2, 0])).toEqual([2, 0, 1, 3]);
    expect(displayOrder(2, [5])).toEqual([0, 1]);
    expect(drawnPositions(0, 3, 6)).toEqual([3, 4, 5]);
    expect(drawnPositions(2, 10, 12)).toEqual([0, 1, 10, 11]);
    expect(drawnPositions(2, 0, 4)).toEqual([0, 1, 2, 3]);
  });

  const heads = () => screen.getAllByRole("columnheader").slice(1);

  it("pins from the header's context menu and unpins the same way", async () => {
    const user = userEvent.setup();
    render(<Grid {...base} />);
    await screen.findByText("ada@x.com");
    fireEvent.contextMenu(screen.getByText("email"));
    const menu = screen.getByRole("menu", { name: "Column email" });
    expect(document.activeElement).toBe(within(menu).getByRole("menuitem", { name: "Pin" }));
    await user.click(within(menu).getByRole("menuitem", { name: "Pin" }));
    expect(screen.queryByRole("menu")).toBeNull();
    expect(heads()[0]).toHaveTextContent("email");
    expect(heads()[0]).toHaveClass("pinned");
    expect(heads()[0]).toHaveTextContent(", pinned");
    expect(heads()[0].style.left).toBe("56px");
    // The cells move with it, and keep their aria-colindex in display order.
    const ada = screen.getByText("ada@x.com");
    expect(ada).toHaveClass("pinned");
    expect(ada).toHaveAttribute("aria-colindex", "2");

    fireEvent.contextMenu(screen.getByText("email"));
    await user.click(screen.getByRole("menuitem", { name: "Unpin" }));
    expect(heads().map((h) => h.querySelector(".cn")!.textContent)).toEqual(["id", "email", "payload", "active"]);
    expect(screen.getByText("ada@x.com")).not.toHaveClass("pinned");
  });

  it("opens from the keyboard, and Escape closes it with the focus back on the header", async () => {
    const user = userEvent.setup();
    render(<Grid {...base} />);
    await screen.findByText("ada@x.com");
    const head = heads()[2];
    head.focus();
    await user.keyboard("{Shift>}{F10}{/Shift}");
    expect(screen.getByRole("menu")).toBeInTheDocument();
    await user.keyboard("{Escape}");
    expect(screen.queryByRole("menu")).toBeNull();
    expect(document.activeElement).toBe(head);
  });

  it("stays drawn when the view scrolls sideways past it", async () => {
    const wide: GridColumn[] = [...Array(60)].map((_, i) => ({ name: `c${i}`, dbType: "text" }));
    backend({ page: () => [wide.map((_, i) => `v${i}`)] });
    const user = userEvent.setup();
    const { container } = render(<Grid {...base} columns={wide} storedRows={1} />);
    await screen.findByText("v0");
    fireEvent.contextMenu(screen.getByText("c3"));
    await user.click(screen.getByRole("menuitem", { name: "Pin" }));
    const view = container.querySelector(".vgrid") as HTMLElement;
    view.scrollLeft = 150 * 50;
    fireEvent.scroll(view);
    expect(await screen.findByText("v50")).toBeInTheDocument();
    expect(screen.getByText("v3")).toHaveClass("pinned");
    expect(screen.queryByText("v0")).toBeNull();
  });

  it("moves the arrows in display order", async () => {
    const user = userEvent.setup();
    render(<Grid {...base} />);
    await screen.findByText("ada@x.com");
    fireEvent.contextMenu(screen.getByText("payload"));
    await user.click(screen.getByRole("menuitem", { name: "Pin" }));
    await user.click(screen.getByText('{"a":1}'));
    await user.keyboard("{ArrowRight}");
    const selected = () => screen.getAllByRole("gridcell").find((c) => c.getAttribute("aria-selected") === "true");
    expect(selected()).toHaveTextContent("1");
    await user.keyboard("{Home}");
    expect(selected()).toHaveTextContent('{"a":1}');
  });
});

describe("Grid — copying rows", () => {
  const openMenuOn = (text: string) => {
    fireEvent.contextMenu(screen.getByText(text), { clientX: 40, clientY: 60 });
    return screen.getByRole("menu", { name: /Copy [\d,]+ rows?/ });
  };

  it("copies the right-clicked row as CSV through the backend", async () => {
    const onToast = vi.fn();
    const user = userEvent.setup();
    render(<Grid {...base} onToast={onToast} />);
    await screen.findByText("alan@x.com");
    const menu = openMenuOn("alan@x.com");
    expect(within(menu).getAllByRole("menuitem").map((m) => m.textContent)).toEqual([
      "Copy as CSV",
      "Copy as Markdown",
      "Copy as INSERT statements",
    ]);
    await user.click(within(menu).getByRole("menuitem", { name: "Copy as CSV" }));
    expect(calls("copy_rows_text")).toEqual([
      {
        spec: {
          kind: "csv",
          mode: "spreadsheet-safe",
          start: 1,
          end: 2,
          sort: null,
          filter: null,
          table: null,
          engine: "postgres",
        },
      },
    ]);
    await waitFor(() => expect(onToast).toHaveBeenCalledWith("CSV copied — 1 row"));
  });

  it("copies a Shift-click range, in the grid's order and filter, as Markdown", async () => {
    backend({ copied: 2 });
    const user = userEvent.setup();
    render(<Grid {...base} csvSafe={false} />);
    await screen.findByText("alan@x.com");
    await user.click(screen.getByText("email")); // sorted
    await screen.findByText("alan@x.com");
    await user.click(screen.getByText("ada@x.com"));
    await user.keyboard("{Shift>}");
    await user.click(screen.getByText("alan@x.com"));
    await user.keyboard("{/Shift}");
    expect(screen.getByText("2 rows selected")).toBeInTheDocument();
    expect(screen.getAllByRole("row").filter((r) => r.classList.contains("sel"))).toHaveLength(2);
    await user.click(within(openMenuOn("ada@x.com")).getByRole("menuitem", { name: "Copy as Markdown" }));
    expect(calls("copy_rows_text")[0].spec).toMatchObject({
      kind: "md",
      mode: "raw",
      start: 0,
      end: 2,
      sort: { column: 1, desc: false },
    });
  });

  it("extends the selection with Shift and the arrows", async () => {
    const user = userEvent.setup();
    render(<Grid {...base} />);
    await user.click(await screen.findByText("ada@x.com"));
    await user.keyboard("{Shift>}{ArrowDown}{/Shift}");
    expect(screen.getByText("2 rows selected")).toBeInTheDocument();
    // A plain arrow collapses it again.
    await user.keyboard("{ArrowUp}");
    expect(screen.queryByText(/rows selected/)).toBeNull();
  });

  it("writes INSERT statements into the result's own table when it has one", async () => {
    const user = userEvent.setup();
    render(<Grid {...base} target={target} onStage={vi.fn()} engine="sqlite" />);
    await screen.findByText("ada@x.com");
    openMenuOn("ada@x.com");
    expect(screen.getByRole("textbox", { name: "INSERT into" })).toHaveValue('"public"."users"');
    await user.click(screen.getByRole("menuitem", { name: "Copy as INSERT statements" }));
    expect(calls("copy_rows_text")[0].spec).toMatchObject({ kind: "insert", table: '"public"."users"', engine: "sqlite" });
  });

  it("otherwise names a placeholder table the user can change", async () => {
    const onToast = vi.fn();
    const user = userEvent.setup();
    render(<Grid {...base} onToast={onToast} />);
    await screen.findByText("ada@x.com");
    openMenuOn("ada@x.com");
    const box = screen.getByRole("textbox", { name: "INSERT into" });
    expect(box).toHaveValue('"table_name"');
    await user.click(screen.getByRole("menuitem", { name: "Copy as INSERT statements" }));
    await waitFor(() => expect(onToast).toHaveBeenCalledWith("INSERT statements copied — 1 row — replace table_name"));

    openMenuOn("ada@x.com");
    const again = screen.getByRole("textbox", { name: "INSERT into" });
    await user.clear(again);
    await user.type(again, "archive.users{Enter}");
    expect(calls("copy_rows_text")[1].spec).toMatchObject({ kind: "insert", table: "archive.users" });
  });

  it("copies at most the clipboard cap, and says so", async () => {
    backend({
      copied: COPY_ROW_CAP,
      page: (a) => [...Array(200)].map((_, i) => [(a.offset as number) + i, `u${(a.offset as number) + i}@x.com`, null, true]),
    });
    const onToast = vi.fn();
    const user = userEvent.setup();
    const { container } = render(<Grid {...base} storedRows={20_000} onToast={onToast} />);
    await user.click(await screen.findByText("u0@x.com"));
    const view = container.querySelector(".vgrid") as HTMLElement;
    view.scrollTop = 24 * 15_000;
    fireEvent.scroll(view);
    const far = await screen.findByText("u15000@x.com");
    await user.keyboard("{Shift>}");
    await user.click(far);
    await user.keyboard("{/Shift}");
    const menu = openMenuOn("u15000@x.com");
    expect(menu).toHaveTextContent("15,001 rows — the first 10,000 are copied");
    await user.click(within(menu).getByRole("menuitem", { name: "Copy as CSV" }));
    expect(calls("copy_rows_text")[0].spec).toMatchObject({ start: 0, end: COPY_ROW_CAP });
    await waitFor(() =>
      expect(onToast).toHaveBeenCalledWith("CSV copied — 10,000 rows (the first 10,000 of 15,001)"),
    );
  });

  it("moves through the menu with the arrows and closes on Escape", async () => {
    const user = userEvent.setup();
    render(<Grid {...base} />);
    const cell = await screen.findByText("ada@x.com");
    await user.click(cell);
    await user.keyboard("{Shift>}{F10}{/Shift}");
    const items = screen.getAllByRole("menuitem");
    expect(document.activeElement).toBe(items[0]);
    await user.keyboard("{ArrowDown}");
    expect(document.activeElement).toBe(items[1]);
    await user.keyboard("{ArrowUp}{ArrowUp}");
    expect(document.activeElement).toBe(items[2]);
    await user.keyboard("{Escape}");
    expect(screen.queryByRole("menu")).toBeNull();
    expect(document.activeElement).toBe(cell);
    expect(calls("copy_rows_text")).toEqual([]);
  });

  it("closes when clicked away from", async () => {
    render(<Grid {...base} />);
    await screen.findByText("ada@x.com");
    openMenuOn("ada@x.com");
    fireEvent.mouseDown(document.body);
    expect(screen.queryByRole("menu")).toBeNull();
  });
});
