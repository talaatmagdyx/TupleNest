import { beforeEach, describe, expect, it, vi } from "vitest";
import { act, renderHook, waitFor } from "@testing-library/react";
import { invoke } from "@tauri-apps/api/core";
import { DEFAULT_RUN_SETTINGS, RUN_SETTINGS_KEY, useRunSettings } from "./useRunSettings";

const invokeMock = vi.mocked(invoke);

describe("useRunSettings", () => {
  beforeEach(() => invokeMock.mockReset());

  it("loads the stored row, made whole", async () => {
    invokeMock.mockImplementation(async (cmd: string) =>
      cmd === "settings_get" ? { heavyWarn: false, timeouts: { prod: 60_000 } } : undefined,
    );
    const { result } = renderHook(() => useRunSettings());
    await waitFor(() => expect(result.current.settings.heavyWarn).toBe(false));
    expect(result.current.settings.heavyRows).toBe(DEFAULT_RUN_SETTINGS.heavyRows);
    expect(result.current.settings.timeouts.prod).toBe(60_000);
    expect(invokeMock).toHaveBeenCalledWith("settings_get", { key: RUN_SETTINGS_KEY });
  });

  it("keeps the defaults when the row cannot be read: the warning stays on", async () => {
    invokeMock.mockImplementation(async (cmd: string) => {
      if (cmd === "settings_get") throw new Error("store locked");
      return undefined;
    });
    const { result } = renderHook(() => useRunSettings());
    await waitFor(() => expect(invokeMock).toHaveBeenCalledWith("settings_get", { key: RUN_SETTINGS_KEY }));
    await act(async () => {});
    expect(result.current.settings).toEqual(DEFAULT_RUN_SETTINGS);
  });

  it("saves the whole row, and keeps the change for this session even if the write fails", async () => {
    invokeMock.mockImplementation(async (cmd: string) => {
      if (cmd === "settings_set") throw new Error("disk full");
      return null;
    });
    const { result } = renderHook(() => useRunSettings());
    const next = { ...DEFAULT_RUN_SETTINGS, heavyRows: 5_000 };
    await act(() => result.current.save(next));
    expect(invokeMock).toHaveBeenCalledWith("settings_set", { key: RUN_SETTINGS_KEY, value: next });
    expect(result.current.settings.heavyRows).toBe(5_000);
  });
});
