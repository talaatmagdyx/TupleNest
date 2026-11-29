import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, fireEvent, render, renderHook, screen, waitFor } from "@testing-library/react";
import { invoke } from "@tauri-apps/api/core";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { isPermissionGranted, requestPermission, sendNotification } from "@tauri-apps/plugin-notification";
import { useRunNotifier } from "./useRunNotifier";
import { useQuery } from "./useQuery";
import { NOTIFY_BLOCKED_KEY, NOTIFY_KEY, type RunEnd } from "../lib/notify";
import { NotifySettings } from "../settings/NotifySettings";
import { Settings } from "../overlays/Overlays";
import type { QueryResult } from "../ipc/types";

/* The plugin is mocked in test/setup.ts; these drive it per case. */
const invokeMock = vi.mocked(invoke);
const granted = vi.mocked(isPermissionGranted);
const ask = vi.mocked(requestPermission);
const send = vi.mocked(sendNotification);

let focused = false;
let stored: Record<string, unknown> = {};

beforeEach(() => {
  focused = false;
  stored = {};
  invokeMock.mockReset();
  invokeMock.mockImplementation(async (cmd, args) => {
    const a = (args ?? {}) as { key?: string; value?: unknown };
    if (cmd === "settings_get") return stored[a.key!] ?? null;
    if (cmd === "settings_set") {
      stored[a.key!] = a.value;
      return null;
    }
    return undefined;
  });
  granted.mockReset().mockResolvedValue(true);
  ask.mockReset().mockResolvedValue("granted");
  send.mockReset();
  // The test window mock has no isFocused, so the hook falls back to this.
  vi.spyOn(document, "hasFocus").mockImplementation(() => focused);
});
afterEach(() => vi.restoreAllMocks());

const long: RunEnd = {
  kind: "query",
  ms: 42_000,
  outcome: "ok",
  result: { columns: [{ name: "id", dbType: "int4" }], totalRows: 1_204, totalKnown: true, rowsAffected: null },
};

async function notifier() {
  const h = renderHook(() => useRunNotifier());
  // Let the stored settings load.
  await act(async () => {});
  return h;
}

describe("useRunNotifier", () => {
  it("notifies a long run that ends in the background, with timing and counts only", async () => {
    const { result } = await notifier();
    await act(() => result.current.runEnded(long));
    expect(send).toHaveBeenCalledTimes(1);
    expect(send).toHaveBeenCalledWith({ title: "TupleNest", body: "Query finished in 42 s: 1,204 rows" });
  });

  it("stays quiet under the threshold", async () => {
    const { result } = await notifier();
    await act(() => result.current.runEnded({ ...long, ms: 9_999 }));
    expect(send).not.toHaveBeenCalled();
    // A short run does not even ask about permission.
    expect(granted).not.toHaveBeenCalled();
  });

  it("stays quiet while the window is focused", async () => {
    focused = true;
    const { result } = await notifier();
    await act(() => result.current.runEnded(long));
    expect(send).not.toHaveBeenCalled();
  });

  it("asks the Tauri window whether it is focused, when it can", async () => {
    const win = getCurrentWindow() as unknown as { isFocused?: () => Promise<boolean> };
    win.isFocused = vi.fn(async () => true);
    try {
      const { result } = await notifier();
      await act(() => result.current.runEnded(long));
      expect(win.isFocused).toHaveBeenCalled();
      expect(send).not.toHaveBeenCalled();
    } finally {
      delete win.isFocused;
    }
  });

  it("follows the stored setting and threshold, and saves changes", async () => {
    stored[NOTIFY_KEY] = { enabled: true, thresholdS: 60 };
    const { result } = await notifier();
    expect(result.current.settings).toEqual({ enabled: true, thresholdS: 60 });
    await act(() => result.current.runEnded(long));
    expect(send).not.toHaveBeenCalled();
    act(() => result.current.setSettings({ enabled: false, thresholdS: 5 }));
    expect(stored[NOTIFY_KEY]).toEqual({ enabled: false, thresholdS: 5 });
    await act(() => result.current.runEnded(long));
    expect(send).not.toHaveBeenCalled();
  });

  it("says failed and cancelled", async () => {
    const { result } = await notifier();
    await act(() => result.current.runEnded({ kind: "query", ms: 15_000, outcome: "failed" }));
    await act(() => result.current.runEnded({ kind: "query", ms: 15_000, outcome: "cancelled" }));
    expect(send.mock.calls.map(([n]) => (n as { body: string }).body)).toEqual([
      "Query failed after 15 s",
      "Query cancelled after 15 s",
    ]);
  });

  it("asks for permission once; a refusal is remembered and never asked again", async () => {
    granted.mockResolvedValue(false);
    ask.mockResolvedValue("denied");
    const { result } = await notifier();
    await act(() => result.current.runEnded(long));
    expect(ask).toHaveBeenCalledTimes(1);
    expect(send).not.toHaveBeenCalled();
    expect(result.current.blocked).toBe(true);
    expect(stored[NOTIFY_BLOCKED_KEY]).toBe(true);
    await act(() => result.current.runEnded(long));
    await act(() => result.current.runEnded(long));
    expect(ask).toHaveBeenCalledTimes(1);

    // A new session that loads the refusal does not ask either.
    const again = await notifier();
    expect(again.result.current.blocked).toBe(true);
    await act(() => again.result.current.runEnded(long));
    expect(ask).toHaveBeenCalledTimes(1);
  });

  it("asks, and sends when the answer is yes", async () => {
    granted.mockResolvedValue(false);
    const { result } = await notifier();
    await act(() => result.current.runEnded(long));
    expect(ask).toHaveBeenCalledTimes(1);
    expect(send).toHaveBeenCalledTimes(1);
  });

  it("clears the blocked note once the system allows it again", async () => {
    stored[NOTIFY_BLOCKED_KEY] = true;
    const { result } = await notifier();
    expect(result.current.blocked).toBe(true);
    await act(() => result.current.recheck());
    expect(result.current.blocked).toBe(false);
    expect(stored[NOTIFY_BLOCKED_KEY]).toBe(false);
  });

  it("does not break the app when there is no notification system", async () => {
    send.mockImplementation(() => {
      throw new Error("no daemon");
    });
    const { result } = await notifier();
    await expect(act(() => result.current.runEnded(long))).resolves.toBeUndefined();
  });
});

describe("useQuery reports the end of every run", () => {
  const res = { columns: [{ name: "id", dbType: "int8" }], storedRows: 2, totalRows: 2, rowsAffected: null, elapsedMs: 12, truncated: false } as unknown as QueryResult;

  it("with the outcome and the wall-clock time, and never the SQL", async () => {
    const ended = vi.fn();
    let t = 1_000;
    vi.spyOn(Date, "now").mockImplementation(() => t);
    invokeMock.mockImplementation(async () => {
      t += 42_000;
      return res;
    });
    const { result } = renderHook(() => useQuery(ended));
    await act(() => result.current.run("SELECT secret FROM vault", { env: "dev" }));
    expect(ended).toHaveBeenCalledWith({ kind: "query", ms: 42_000, outcome: "ok", result: res });
    expect(JSON.stringify(ended.mock.calls)).not.toMatch(/secret|vault/);

    // Tauri rejects with the plain string.
    invokeMock.mockImplementation(() => {
      t += 11_000;
      return Promise.reject("Query cancelled [SQLSTATE 57014]");
    });
    await act(() => result.current.run("SELECT 1", { env: "dev" }));
    expect(ended).toHaveBeenLastCalledWith({ kind: "query", ms: 11_000, outcome: "cancelled" });

    invokeMock.mockImplementation(() => Promise.reject('Undefined column [SQLSTATE 42703]\ncolumn "x" does not exist'));
    await act(() => result.current.run("SELECT x", { env: "dev" }));
    expect(ended).toHaveBeenLastCalledWith({ kind: "query", ms: 0, outcome: "failed" });
  });

  it("not for a run that never started", async () => {
    const ended = vi.fn();
    const { result } = renderHook(() => useQuery(ended));
    await act(() => result.current.run("   ", { env: "dev" }));
    expect(ended).not.toHaveBeenCalled();
  });
});

describe("Settings › Notifications", () => {
  const props = (over: Partial<Parameters<typeof NotifySettings>[0]> = {}) => ({
    settings: { enabled: true, thresholdS: 10 },
    onChange: vi.fn(),
    blocked: false,
    onRecheck: vi.fn(),
    ...over,
  });

  it("is a switch, on by default, and a threshold in seconds", () => {
    const p = props();
    render(<NotifySettings {...p} />);
    const box = screen.getByRole("checkbox", { name: "Notify when a long query finishes" });
    expect(box).toBeChecked();
    fireEvent.click(box);
    expect(p.onChange).toHaveBeenCalledWith({ enabled: false, thresholdS: 10 });
    const s = screen.getByRole("spinbutton", { name: "Long means at least" });
    expect(s).toHaveValue(10);
    fireEvent.change(s, { target: { value: "30" } });
    fireEvent.blur(s);
    expect(p.onChange).toHaveBeenLastCalledWith({ enabled: true, thresholdS: 30 });
  });

  it("puts a bad threshold back instead of saving it", () => {
    const p = props();
    render(<NotifySettings {...p} />);
    const s = screen.getByRole("spinbutton");
    fireEvent.change(s, { target: { value: "0" } });
    fireEvent.blur(s);
    expect(p.onChange).not.toHaveBeenCalled();
    expect(s).toHaveValue(10);
  });

  it("says when the system blocked it, offers a re-check, and does not prompt", async () => {
    const p = props({ blocked: true });
    render(<NotifySettings {...p} />);
    expect(screen.getByRole("status")).toHaveTextContent("Blocked: the system refused TupleNest permission");
    await waitFor(() => expect(p.onRecheck).toHaveBeenCalledTimes(1));
    fireEvent.click(screen.getByRole("button", { name: "Check again" }));
    expect(p.onRecheck).toHaveBeenCalledTimes(2);
    expect(ask).not.toHaveBeenCalled();
  });

  it("sits in Settings › General", () => {
    render(<Settings theme="dark" onTheme={vi.fn()} onClose={vi.fn()} notify={<NotifySettings {...props()} />} />);
    expect(screen.getByRole("heading", { name: "Notifications" })).toBeInTheDocument();
  });
});
