import { beforeEach, describe, expect, it, vi } from "vitest";
import { invoke } from "@tauri-apps/api/core";
import { UNKNOWN_HANDLE, openSqlFile, saveTab } from "./sqlfile";

// The panels, the paths and the writes are all Rust-side (TAURI-01). These pin
// what the WebView sends: contents, a suggested name and a handle — no path.
const invokeMock = vi.mocked(invoke);

beforeEach(() => {
  invokeMock.mockReset();
});

describe("saveTab", () => {
  it("opens the save panel for a tab with no file, suggesting the tab's name", async () => {
    invokeMock.mockResolvedValueOnce({ handle: "h1", name: "report.sql" });
    const out = await saveTab({ name: "report.sql", sql: "select 1" });
    expect(out).toEqual({ handle: "h1", name: "report.sql" });
    expect(invokeMock).toHaveBeenCalledWith("sql_file_save_as", { defaultName: "report.sql", contents: "select 1" });
  });

  it("writes to the tab's file without a panel when it has one", async () => {
    invokeMock.mockResolvedValueOnce({ handle: "h1", name: "report.sql" });
    await saveTab({ name: "report.sql", sql: "select 2", file: "h1" });
    expect(invokeMock).toHaveBeenCalledTimes(1);
    expect(invokeMock).toHaveBeenCalledWith("sql_file_save", { handle: "h1", contents: "select 2" });
  });

  it("always uses the panel for Save As", async () => {
    invokeMock.mockResolvedValueOnce({ handle: "h2", name: "copy.sql" });
    await saveTab({ name: "report.sql", sql: "x", file: "h1" }, { saveAs: true });
    expect(invokeMock).toHaveBeenCalledTimes(1);
    expect(invokeMock.mock.calls[0][0]).toBe("sql_file_save_as");
  });

  it("falls back to the panel when the backend no longer knows the handle", async () => {
    invokeMock.mockRejectedValueOnce(UNKNOWN_HANDLE).mockResolvedValueOnce({ handle: "h9", name: "a.sql" });
    const out = await saveTab({ name: "a.sql", sql: "x", file: "stale" });
    expect(out?.handle).toBe("h9");
    expect(invokeMock.mock.calls.map((c) => c[0])).toEqual(["sql_file_save", "sql_file_save_as"]);
  });

  it("passes any other failure on rather than asking again", async () => {
    invokeMock.mockRejectedValueOnce("disk full");
    await expect(saveTab({ name: "a.sql", sql: "x", file: "h1" })).rejects.toBe("disk full");
    expect(invokeMock).toHaveBeenCalledTimes(1);
  });

  it("returns null when the panel is cancelled", async () => {
    invokeMock.mockResolvedValueOnce(null);
    expect(await saveTab({ name: "a.sql", sql: "x" })).toBeNull();
  });
});

describe("openSqlFile", () => {
  it("sends no arguments at all: the panel chooses the file", async () => {
    invokeMock.mockResolvedValueOnce(null);
    await openSqlFile();
    expect(invokeMock).toHaveBeenCalledWith("sql_file_open");
  });
});
