import { beforeEach, describe, expect, it } from "vitest";
import {
  fireEvent,
  render,
  screen,
  waitFor,
  within,
} from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import App from "./App";
import { CONNECTION, backend, type Backend } from "./test/backend";

/** Copying results, export failures, and the layout drag handles. */

let be: Backend;
beforeEach(() => {
  be = backend();
});

const mount = async () => {
  const user = userEvent.setup();
  render(<App />);
  await screen.findAllByText(CONNECTION.name);
  return user;
};

const palette = async (
  user: ReturnType<typeof userEvent.setup>,
  term: string,
) => {
  await user.keyboard("{Meta>}k{/Meta}");
  await user.type(await screen.findByPlaceholderText(/type a command/i), term);
  await user.keyboard("{Enter}");
};

const connected = async () => {
  const user = await mount();
  await palette(user, "Connect to local dev");
  await waitFor(() => expect(be.sent("pg_connect")).toHaveLength(1));
  return user;
};

const run = async (
  user: ReturnType<typeof userEvent.setup>,
  sql = "select kind, n from t",
) => {
  const ta = screen.getByRole("textbox", { name: /sql editor/i });
  await user.click(ta);
  await user.clear(ta);
  await user.type(ta, sql);
  await user.click(screen.getByRole("button", { name: /^Run(?! script)/ }));
  await waitFor(() => expect(be.sent("pg_query").length).toBeGreaterThan(0));
};

/** Open the results toolbar's Export menu. */
const exportMenu = async (user: ReturnType<typeof userEvent.setup>) => {
  await user.click(screen.getByRole("button", { name: /^Export/ }));
  return document.querySelector(".drop-menu") as HTMLElement;
};

describe("App — copying the result", () => {
  /**
   * These check the copy path runs and reports honestly — that it asked for
   * every row and said how many. There is no clipboard to assert on here:
   * the backend formats the text and puts it on the system clipboard itself
   * (`copy_result_text` in src-tauri/src/main.rs), and the page is told only
   * the row count. The formatting is covered in src-tauri/src/export.rs.
   */
  it("reads every row before copying, not just the page on screen", async () => {
    // The grid holds a window. Copying what is on screen silently truncates,
    // and the count in the toast is what makes that visible.
    const user = await connected();
    await run(user);
    const menu = await exportMenu(user);
    // "CSV .csv" saves a file; the bare "CSV" under "Copy to clipboard" is
    // the one meant here.
    const csv = within(menu).getAllByRole("menuitem", { name: /^CSV/ });
    await user.click(csv[csv.length - 1]);
    expect(await screen.findByText("CSV copied — 2 rows")).toBeInTheDocument();
    expect(be.sent("copy_result_text")).toEqual([
      { kind: "csv", mode: "spreadsheet-safe", limit: 2 },
    ]);
  });

  it("copies as markdown too", async () => {
    const user = await connected();
    await run(user);
    const menu = await exportMenu(user);
    const md = within(menu).getAllByRole("menuitem", { name: /^Markdown/ });
    await user.click(md[md.length - 1]);
    expect(await screen.findByText(/MD copied/)).toBeInTheDocument();
    expect(be.sent("copy_result_text")[0]).toMatchObject({ kind: "md" });
  });
});

describe("App — exporting the result", () => {
  it("says what a truncated export is missing", async () => {
    // A .csv has no banner. If the count does not say the file holds 2 of
    // 4,213,662 rows, the file reads as the whole answer.
    be.on("pg_query", () => ({
      columns: [
        { name: "kind", dbType: "text" },
        { name: "n", dbType: "int4" },
      ],
      totalRows: 4_213_662,
      storedRows: 2,
      truncated: true,
      rowsAffected: null,
    }));
    const user = await connected();
    await run(user);
    const menu = await exportMenu(user);
    await user.click(within(menu).getByRole("menuitem", { name: "CSV .csv" }));
    // Two places say it now, and both should: the toast at export time, and
    // the footer, which is the number someone reads to decide whether they
    // have seen everything. `findAllBy` rather than `findBy` for that reason.
    expect(
      await screen.findAllByText(/2 of 4,213,662 rows \(truncated\)/),
    ).not.toHaveLength(0);
  });

  it("gives no exact total when the backend stopped reading at the limit", async () => {
    // Past the cap the rest of the rows are never read, so their number is
    // not known: the banner, the footer and the export all say "N+".
    be.on("pg_query", () => ({
      columns: [
        { name: "kind", dbType: "text" },
        { name: "n", dbType: "int4" },
      ],
      totalRows: 2,
      totalKnown: false,
      storedRows: 2,
      truncated: true,
      rowsAffected: null,
    }));
    const user = await connected();
    await run(user);
    expect(
      await screen.findByText(
        /showing first 2 of 2\+ rows \(stopped at the limit\)/,
      ),
    ).toBeInTheDocument();
    const menu = await exportMenu(user);
    await user.click(within(menu).getByRole("menuitem", { name: "CSV .csv" }));
    expect(
      await screen.findAllByText(/2\+ rows \(stopped at the limit\)/),
    ).not.toHaveLength(0);
    expect(screen.queryByText(/\(truncated\)/)).toBeNull();
  });

  it("says when values were cut for display, and that the result is not edited, exported or copied", async () => {
    be.on("pg_query", () => ({
      columns: [{ name: "body", dbType: "text" }],
      totalRows: 1,
      storedRows: 1,
      truncated: false,
      rowsAffected: null,
      cellsTruncated: 1,
    }));
    const user = await connected();
    await run(user);
    const note = await screen.findByText(
      /1 value was too large to show whole and is cut/,
    );
    expect(note).toHaveTextContent(/can.t be edited, exported or copied/);
  });

  it("says the result is partial when the disk refused the rest", async () => {
    be.on("pg_query", () => ({
      columns: [{ name: "body", dbType: "text" }],
      totalRows: 5,
      storedRows: 1,
      truncated: true,
      rowsAffected: null,
      spillFailed: true,
    }));
    const user = await connected();
    await run(user);
    expect(
      await screen.findByText(/disk could not hold the rest of this result/),
    ).toBeInTheDocument();
  });

  it("does not cry truncation on a complete export", async () => {
    const user = await connected();
    await run(user);
    const menu = await exportMenu(user);
    await user.click(within(menu).getByRole("menuitem", { name: "CSV .csv" }));
    expect(await screen.findByText(/— 2 rows/)).toBeInTheDocument();
  });

  it("says why a write failed rather than claiming it saved", async () => {
    be.on("export_result_page", () => {
      throw new Error("disk full");
    });
    const user = await connected();
    await run(user);
    const menu = await exportMenu(user);
    await user.click(
      within(menu).getByRole("menuitem", { name: "JSON .json" }),
    );
    expect(await screen.findByText(/Export failed/)).toBeInTheDocument();
  });

  it("deletes the partial file when a write fails", async () => {
    // A half-written CSV opens, parses, and is missing rows with nothing on
    // its face to say so — worse than no file at all.
    be.on("export_result_page", () => {
      throw new Error("disk full");
    });
    const user = await connected();
    await run(user);
    const menu = await exportMenu(user);
    await user.click(within(menu).getByRole("menuitem", { name: "CSV .csv" }));
    await waitFor(() => expect(be.sent("export_abort")).toHaveLength(1));
    expect(be.sent("export_finish")).toHaveLength(0);
  });

  it("writes markdown when markdown was asked for", async () => {
    const user = await connected();
    await run(user);
    const menu = await exportMenu(user);
    await user.click(
      within(menu).getByRole("menuitem", { name: "Markdown .md" }),
    );
    await waitFor(() => expect(be.sent("export_finish")).toHaveLength(1));
    const begun = be.sent("export_begin")[0] as { extensions: string[] };
    expect(begun.extensions).toEqual(["md"]);
    expect(be.sent("export_result_page")[0]).toMatchObject({
      kind: "md",
      offset: 0,
    });
  });

  it("opens the save panel before formatting anything", async () => {
    // The old order — gather, format, then ask where to put it — froze the
    // window with nothing on screen, and threw the work away on a cancel.
    const user = await connected();
    await run(user);
    const menu = await exportMenu(user);
    // The grid fetches its own visible window, so only calls made from here on
    // belong to the export.
    const before = be.calls().length;
    await user.click(within(menu).getByRole("menuitem", { name: "CSV .csv" }));
    await waitFor(() => expect(be.sent("export_finish")).toHaveLength(1));
    const order = be
      .calls()
      .slice(before)
      .filter((c) => c.startsWith("export_"));
    expect(order[0]).toBe("export_begin");
  });

  /** A nine-page result whose pages arrive slowly enough to be seen mid-flight.
   *  Against an instant fake backend the whole export lands in one batch and
   *  there is no running state to assert on — which is a property of the
   *  fixture, not of the app. */
  const slowNinePages = () => {
    be.on("pg_query", () => ({
      columns: [{ name: "n", dbType: "int4" }],
      totalRows: 9000,
      storedRows: 9000,
      truncated: false,
      rowsAffected: null,
    }));
    be.on(
      "export_result_page",
      (a) => new Promise((resolve) => setTimeout(() => resolve(a.limit), 20)),
    );
  };

  it("stops on Cancel and removes what it had written", async () => {
    // A big export is worth starting and then thinking better of. Without a way
    // out the only exit is force-quitting the app, which leaves the partial
    // file behind — the exact thing export_abort exists to prevent.
    slowNinePages();
    const user = await connected();
    await run(user);
    const menu = await exportMenu(user);
    await user.click(within(menu).getByRole("menuitem", { name: "CSV .csv" }));

    await user.click(
      await screen.findByRole("button", { name: "Cancel export" }),
    );
    await waitFor(() => expect(be.sent("export_abort")).toHaveLength(1));
    expect(be.sent("export_finish")).toHaveLength(0);
    expect(await screen.findByText(/Export cancelled/)).toBeInTheDocument();
    // Cancelling ends the loop, so nothing is left in flight to bleed into the
    // next test — but assert it, because that is the claim.
    expect(screen.queryByRole("button", { name: "Cancel export" })).toBeNull();
  });

  it("shows how far a running export has got", async () => {
    slowNinePages();
    const user = await connected();
    await run(user);
    const menu = await exportMenu(user);
    await user.click(within(menu).getByRole("menuitem", { name: "CSV .csv" }));
    expect(
      await screen.findByText(/Exporting [\d,]+ of 9,000 rows/),
    ).toBeInTheDocument();
    // Let it finish before the test ends. Testing-library unmounts the tree
    // between tests but cannot stop an in-flight promise chain, and a nine-page
    // export left running keeps calling `invoke` — into the *next* test's fake
    // backend, whose call log then has writes nobody in that test made.
    await waitFor(() => expect(be.sent("export_finish")).toHaveLength(1));
  });

  it("takes the progress strip away once the export ends", async () => {
    const user = await connected();
    await run(user);
    const menu = await exportMenu(user);
    await user.click(within(menu).getByRole("menuitem", { name: "CSV .csv" }));
    await waitFor(() => expect(be.sent("export_finish")).toHaveLength(1));
    await waitFor(() =>
      expect(
        screen.queryByRole("button", { name: "Cancel export" }),
      ).toBeNull(),
    );
  });

  it("does no work at all when the save panel is cancelled", async () => {
    be.on("export_begin", () => null);
    const user = await connected();
    await run(user);
    const menu = await exportMenu(user);
    await user.click(within(menu).getByRole("menuitem", { name: "CSV .csv" }));
    await waitFor(() => expect(be.sent("export_begin")).toHaveLength(1));
    expect(be.sent("export_result_page")).toHaveLength(0);
    expect(be.sent("export_finish")).toHaveLength(0);
  });
});

describe("App — the layout drag handles", () => {
  it("widens the sidebar as the edge is dragged", async () => {
    await connected();
    const aside = document.querySelector(".sidebar") as HTMLElement;
    const before = parseInt(aside.style.width, 10);
    const grip = document.querySelector(".sidebar-resize") as HTMLElement;
    fireEvent.mouseDown(grip, { clientX: before });
    fireEvent.mouseMove(document, { clientX: before + 80 });
    expect(parseInt(aside.style.width, 10)).toBe(before + 80);
    fireEvent.mouseUp(document);
  });

  it("stops at a width the tree is still readable at", async () => {
    // Dragged to nothing, the sidebar is a slice with no content; dragged to
    // the moon, it eats the editor. Both ends are clamped.
    await connected();
    const aside = document.querySelector(".sidebar") as HTMLElement;
    const grip = document.querySelector(".sidebar-resize") as HTMLElement;
    fireEvent.mouseDown(grip, { clientX: 272 });
    fireEvent.mouseMove(document, { clientX: -5000 });
    expect(parseInt(aside.style.width, 10)).toBe(200);
    fireEvent.mouseMove(document, { clientX: 5000 });
    expect(parseInt(aside.style.width, 10)).toBe(480);
    fireEvent.mouseUp(document);
  });

  it("lets go of the cursor when the drag ends", async () => {
    // A body stuck on col-resize makes the whole app look frozen.
    await connected();
    const grip = document.querySelector(".sidebar-resize") as HTMLElement;
    fireEvent.mouseDown(grip, { clientX: 272 });
    expect(document.body.style.cursor).toBe("col-resize");
    fireEvent.mouseUp(document);
    expect(document.body.style.cursor).toBe("");
  });

  it("ignores a move that is not a drag", async () => {
    await connected();
    const aside = document.querySelector(".sidebar") as HTMLElement;
    const before = aside.style.width;
    fireEvent.mouseMove(document, { clientX: 999 });
    expect(aside.style.width).toBe(before);
  });
});
