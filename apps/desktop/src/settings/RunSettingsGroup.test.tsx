import { describe, expect, it, vi } from "vitest";
import { render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import RunSettingsGroup from "./RunSettingsGroup";
import { DEFAULT_RUN_SETTINGS, readRunSettings } from "../hooks/useRunSettings";

describe("readRunSettings", () => {
  it("starts with the warning on at ten million rows", () => {
    expect(readRunSettings(null)).toEqual({ ...DEFAULT_RUN_SETTINGS, heavyWarn: true, heavyRows: 10_000_000 });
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
