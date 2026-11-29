import { useCallback, useEffect, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { HEAVY_DEFAULT_ROWS } from "../lib/heavy";

/** The settings row that holds how statements are run. */
export const RUN_SETTINGS_KEY = "run_settings";

/** Settings › General › Running queries. */
export type RunSettings = {
  /** Warn before a SELECT or write the planner thinks is heavy (prod, PostgreSQL). */
  heavyWarn: boolean;
  /** Above this many estimated rows read by one sequential scan. */
  heavyRows: number;
};

export const DEFAULT_RUN_SETTINGS: RunSettings = { heavyWarn: true, heavyRows: HEAVY_DEFAULT_ROWS };

/** A stored row, read defensively: a missing or malformed field keeps its
 *  default rather than switching the warning off. */
export function readRunSettings(raw: unknown): RunSettings {
  const r = (raw && typeof raw === "object" ? raw : {}) as Record<string, unknown>;
  const rows = Number(r.heavyRows);
  return {
    heavyWarn: typeof r.heavyWarn === "boolean" ? r.heavyWarn : DEFAULT_RUN_SETTINGS.heavyWarn,
    heavyRows: Number.isFinite(rows) && rows >= 0 ? Math.floor(rows) : DEFAULT_RUN_SETTINGS.heavyRows,
  };
}

/** The run settings, loaded once and saved on change. */
export function useRunSettings() {
  const [settings, setSettings] = useState<RunSettings>(DEFAULT_RUN_SETTINGS);
  useEffect(() => {
    let live = true;
    invoke<unknown>("settings_get", { key: RUN_SETTINGS_KEY })
      .then((v) => {
        if (live) setSettings(readRunSettings(v));
      })
      .catch(() => {});
    return () => {
      live = false;
    };
  }, []);
  /** Save the whole row: the caller holds the current settings. */
  const save = useCallback(async (next: RunSettings) => {
    setSettings(next);
    await invoke("settings_set", { key: RUN_SETTINGS_KEY, value: next }).catch(() => {});
  }, []);
  return { settings, save };
}
