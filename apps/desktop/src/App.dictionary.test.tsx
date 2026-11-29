import { beforeEach, describe, expect, it } from "vitest";
import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import App from "./App";
import { CONNECTION, backend, type Backend } from "./test/backend";

/**
 * "Export data dictionary…", wired into the app: the palette entry, the
 * explorer's context menu, and what crosses the bridge while it runs.
 */

let be: Backend;
beforeEach(() => {
  be = backend();
  be.on("dictionary_begin", () => ({ path: "/Users/me/appdb-dictionary.md", total: 2, overCap: 0 }));
  be.on("dictionary_step", () => ({ done: 2, total: 2, finished: true, cutBySize: 0, cancelled: false }));
  be.on("dictionary_abort", () => undefined);
});

const palette = async (user: ReturnType<typeof userEvent.setup>, term: string) => {
  await user.keyboard("{Meta>}k{/Meta}");
  await user.type(await screen.findByPlaceholderText(/type a command/i), term);
};

const connected = async () => {
  const user = userEvent.setup();
  render(<App />);
  await screen.findAllByText(CONNECTION.name);
  await palette(user, "Connect to local dev");
  await user.keyboard("{Enter}");
  await waitFor(() => expect(be.sent("pg_connect")).toHaveLength(1));
  return user;
};

/** Every command that runs SQL or reads the rows of a result. */
const ROW_READS = ["pg_query", "pg_query_read", "pg_rows", "pg_dry_run", "pg_chart", "export_result_page"];

describe("App — data dictionary", () => {
  it("is not in the palette without a connection", async () => {
    const user = userEvent.setup();
    render(<App />);
    await screen.findAllByText(CONNECTION.name);
    await palette(user, "data dictionary");
    expect(screen.queryByText("Export data dictionary…")).not.toBeInTheDocument();
  });

  it("exports from the palette, and sends no query and reads no rows", async () => {
    const user = await connected();
    const before = ROW_READS.map((c) => be.sent(c).length);
    await palette(user, "Export data dictionary");
    await user.keyboard("{Enter}");
    expect(await screen.findByText("Structure only. No rows are read.")).toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: "Export…" }));
    expect(await screen.findByText(/Data dictionary saved to appdb-dictionary\.md: 2 objects\./)).toBeInTheDocument();
    expect(be.sent("dictionary_begin")).toEqual([{ format: "md", schema: null, includeViews: true }]);
    expect(ROW_READS.map((c) => be.sent(c).length)).toEqual(before);
    // The dialog closed itself once the file was written.
    expect(screen.queryByText("Structure only. No rows are read.")).not.toBeInTheDocument();
  });

  it("opens on a schema from the explorer's context menu", async () => {
    const user = await connected();
    const row = (await screen.findAllByText("public")).find((el) => el.closest("[role=treeitem]"))!;
    fireEvent.contextMenu(row);
    await user.click(screen.getByRole("menuitem", { name: "Export data dictionary…" }));
    expect(await screen.findByLabelText("Schema")).toHaveValue("public");
    await user.click(screen.getByRole("button", { name: "Export…" }));
    await waitFor(() =>
      expect(be.sent("dictionary_begin")).toEqual([{ format: "md", schema: "public", includeViews: true }]),
    );
  });
});
