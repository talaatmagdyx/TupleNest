import { describe, expect, it, vi } from "vitest";
import { render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import RunSettingsGroup from "./RunSettingsGroup";
import { DEFAULT_RUN_SETTINGS, readRunSettings } from "../hooks/useRunSettings";

describe("readRunSettings", () => {
  it("starts with the warning on at ten million rows, and every timeout off", () => {
    expect(readRunSettings(null)).toEqual({
      ...DEFAULT_RUN_SETTINGS,
      heavyWarn: true,
      heavyRows: 10_000_000,
      timeouts: { prod: 0, staging: 0, test: 0, dev: 0, untagged: 0 },
    });
  });

  it("reads timeouts per environment, held to PostgreSQL's ceiling", () => {
    const s = readRunSettings({ timeouts: { prod: 60_000, dev: -1, test: "x", untagged: 1e12 } });
    expect(s.timeouts).toEqual({ prod: 60_000, staging: 0, test: 0, dev: 0, untagged: 2_147_483_647 });
  });

  it("keeps a default for a field that is missing or malformed", () => {
    expect(readRunSettings({ heavyWarn: "no", heavyRows: -4 })).toMatchObject({ heavyWarn: true, heavyRows: 10_000_000 });
    expect(readRunSettings({ heavyWarn: false, heavyRows: 2500.7 })).toMatchObject({ heavyWarn: false, heavyRows: 2500 });
  });
});

describe("RunSettingsGroup — the heavy-query warning", () => {
  it("saves a new threshold, commas and all", async () => {
    const onChange = vi.fn();
    render(<RunSettingsGroup value={DEFAULT_RUN_SETTINGS} onChange={onChange} />);
    const box = screen.getByRole("textbox", { name: "Heavy query threshold in rows" });
    await userEvent.clear(box);
    await userEvent.type(box, "5,000,000{Enter}");
    expect(onChange).toHaveBeenLastCalledWith(expect.objectContaining({ heavyRows: 5_000_000 }));
  });

  it("puts back the saved value for text that is not a number", async () => {
    const onChange = vi.fn();
    render(<RunSettingsGroup value={DEFAULT_RUN_SETTINGS} onChange={onChange} />);
    const box = screen.getByRole("textbox", { name: "Heavy query threshold in rows" });
    await userEvent.clear(box);
    await userEvent.type(box, "lots");
    await userEvent.tab();
    expect(onChange).not.toHaveBeenCalled();
    expect(box).toHaveValue("10000000");
  });
});

describe("RunSettingsGroup — default statement timeouts", () => {
  it("saves a timeout typed in seconds as milliseconds", async () => {
    const onChange = vi.fn();
    render(<RunSettingsGroup value={DEFAULT_RUN_SETTINGS} onChange={onChange} />);
    const prod = screen.getByRole("textbox", { name: "Default statement timeout for prod, in seconds" });
    await userEvent.type(prod, "60{Enter}");
    expect(onChange).toHaveBeenLastCalledWith(
      expect.objectContaining({ timeouts: expect.objectContaining({ prod: 60_000, staging: 0 }) }),
    );
  });

  it("turns one off when it is emptied", async () => {
    const onChange = vi.fn();
    const value = { ...DEFAULT_RUN_SETTINGS, timeouts: { ...DEFAULT_RUN_SETTINGS.timeouts, staging: 30_000 } };
    render(<RunSettingsGroup value={value} onChange={onChange} />);
    const box = screen.getByRole("textbox", { name: "Default statement timeout for staging, in seconds" });
    expect(box).toHaveValue("30");
    await userEvent.clear(box);
    await userEvent.tab();
    expect(onChange).toHaveBeenLastCalledWith(expect.objectContaining({ timeouts: expect.objectContaining({ staging: 0 }) }));
  });
});
