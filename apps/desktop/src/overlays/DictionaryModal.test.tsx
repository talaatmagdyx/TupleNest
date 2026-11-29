import { beforeEach, describe, expect, it, vi } from "vitest";
import { render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import DictionaryModal from "./DictionaryModal";
import { backend, type Backend } from "../test/backend";
import { doneMessage } from "../lib/dictionary";

let be: Backend;
beforeEach(() => {
  be = backend();
});

const base = () => ({
  schemas: ["public", "sales"],
  initialSchema: null as string | null,
  onDone: vi.fn(),
  onClose: vi.fn(),
});

/** A backend that describes `total` objects in steps of `page`. */
function stepping(total: number, page: number, extra: Partial<{ overCap: number; cutBySize: number }> = {}) {
  let done = 0;
  be.on("dictionary_begin", () => ({ path: "/Users/me/Desktop/appdb-dictionary.md", total, overCap: extra.overCap ?? 0 }));
  be.on("dictionary_step", () => {
    done = Math.min(total, done + page);
    return { done, total, finished: done >= total, cutBySize: done >= total ? (extra.cutBySize ?? 0) : 0, cancelled: false };
  });
  be.on("dictionary_abort", () => undefined);
}

describe("DictionaryModal", () => {
  it("says it reads structure only", () => {
    render(<DictionaryModal {...base()} />);
    expect(screen.getByText("Structure only. No rows are read.")).toBeInTheDocument();
    expect(screen.getByRole("dialog", { name: "Export data dictionary" })).toBeInTheDocument();
  });

  it("exports the whole database as Markdown with views by default", async () => {
    stepping(250, 100);
    const p = base();
    render(<DictionaryModal {...p} />);
    await userEvent.click(screen.getByRole("button", { name: "Export…" }));
    await waitFor(() => expect(p.onDone).toHaveBeenCalled());
    expect(be.sent("dictionary_begin")).toEqual([{ format: "md", schema: null, includeViews: true }]);
    expect(be.sent("dictionary_step")).toHaveLength(3);
    expect(p.onDone).toHaveBeenCalledWith("Data dictionary saved to appdb-dictionary.md: 250 objects.");
  });

  it("sends one schema, HTML and no views when chosen", async () => {
    stepping(1, 100);
    const p = { ...base(), initialSchema: "sales" };
    render(<DictionaryModal {...p} />);
    // Opened on a schema: that schema is already chosen.
    expect(screen.getByRole("button", { name: "One schema" })).toHaveAttribute("aria-pressed", "true");
    expect(screen.getByLabelText("Schema")).toHaveValue("sales");
    await userEvent.click(screen.getByRole("button", { name: "HTML (.html)" }));
    await userEvent.click(screen.getByLabelText("Include views"));
    await userEvent.click(screen.getByRole("button", { name: "Export…" }));
    await waitFor(() => expect(p.onDone).toHaveBeenCalled());
    expect(be.sent("dictionary_begin")).toEqual([{ format: "html", schema: "sales", includeViews: false }]);
  });

  it("shows progress while it builds, and Cancel removes the partial file", async () => {
    let release: () => void = () => {};
    be.on("dictionary_begin", () => ({ path: "/tmp/x.md", total: 400, overCap: 0 }));
    be.on("dictionary_abort", () => undefined);
    let steps = 0;
    be.on("dictionary_step", () => {
      steps++;
      if (steps === 1) return { done: 100, total: 400, finished: false, cutBySize: 0, cancelled: false };
      // The second step waits on the server until the test lets it go.
      return new Promise((r) => {
        release = () => r({ done: 0, total: 400, finished: false, cutBySize: 0, cancelled: true });
      });
    });
    const p = base();
    render(<DictionaryModal {...p} />);
    await userEvent.click(screen.getByRole("button", { name: "Export…" }));
    expect(await screen.findByText("Described 100 of 400 objects")).toBeInTheDocument();
    await userEvent.click(screen.getByRole("button", { name: "Cancel export" }));
    expect(be.sent("dictionary_abort")).toHaveLength(1);
    expect(p.onClose).toHaveBeenCalled();
    release();
    await waitFor(() => expect(steps).toBe(2));
    // No third step after the Cancel, and nothing reported as saved.
    await new Promise((r) => setTimeout(r, 20));
    expect(steps).toBe(2);
    expect(p.onDone).not.toHaveBeenCalled();
  });

  it("closing the dialog mid-export is a Cancel", async () => {
    be.on("dictionary_begin", () => ({ path: "/tmp/x.md", total: 10, overCap: 0 }));
    be.on("dictionary_abort", () => undefined);
    be.on("dictionary_step", () => new Promise(() => {}));
    const p = base();
    render(<DictionaryModal {...p} />);
    await userEvent.click(screen.getByRole("button", { name: "Export…" }));
    await waitFor(() => expect(be.sent("dictionary_step")).toHaveLength(1));
    await userEvent.keyboard("{Escape}");
    expect(be.sent("dictionary_abort")).toHaveLength(1);
    expect(p.onClose).toHaveBeenCalled();
  });

  it("does nothing more when the save panel is dismissed", async () => {
    be.on("dictionary_begin", () => null);
    be.on("dictionary_step", () => {
      throw new Error("must not step");
    });
    const p = base();
    render(<DictionaryModal {...p} />);
    await userEvent.click(screen.getByRole("button", { name: "Export…" }));
    await waitFor(() => expect(be.sent("dictionary_begin")).toHaveLength(1));
    expect(be.sent("dictionary_step")).toHaveLength(0);
    expect(screen.getByRole("button", { name: "Export…" })).toBeEnabled();
    expect(p.onDone).not.toHaveBeenCalled();
  });

  it("shows a failure and lets the user try again", async () => {
    be.on("dictionary_begin", () => {
      throw new Error("Connect to a database first.");
    });
    render(<DictionaryModal {...base()} />);
    await userEvent.click(screen.getByRole("button", { name: "Export…" }));
    expect(await screen.findByRole("alert")).toHaveTextContent("Connect to a database first.");
    expect(screen.getByRole("button", { name: "Export…" })).toBeEnabled();
  });

  it("sends no query: only the dictionary commands", async () => {
    stepping(3, 100);
    const p = base();
    render(<DictionaryModal {...p} />);
    await userEvent.click(screen.getByRole("button", { name: "Export…" }));
    await waitFor(() => expect(p.onDone).toHaveBeenCalled());
    expect(new Set(be.calls())).toEqual(new Set(["dictionary_begin", "dictionary_step"]));
  });

  it("the saved message says what was cut", () => {
    const msg = doneMessage(
      "big.html",
      { path: "/x/big.html", total: 5000, overCap: 5001 },
      { done: 4990, total: 5000, finished: true, cutBySize: 10, cancelled: false },
    );
    expect(msg).toBe(
      "Data dictionary saved to big.html: 4,990 objects. 5,001 more were left out at the 5,000-object limit. 10 were not written: the file reached its size limit.",
    );
  });
});
