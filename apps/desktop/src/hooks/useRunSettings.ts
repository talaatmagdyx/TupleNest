import { useCallback, useEffect, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { HEAVY_DEFAULT_ROWS } from "../lib/heavy";

/** The settings row that holds how statements are run. */
export const RUN_SETTINGS_KEY = "run_settings";

/** The environments a default statement timeout is set for. */
export const TIMEOUT_ENVS = ["prod", "staging", "test", "dev", "untagged"] as const;
export type TimeoutEnv = (typeof TIMEOUT_ENVS)[number];

/** Settings › General › Running queries. */
export type RunSettings = {
  /** Warn before a SELECT or write the planner thinks is heavy (prod, PostgreSQL). */
  heavyWarn: boolean;
  /** Above this many estimated rows read by one sequential scan. */
  heavyRows: number;
  /** Default statement timeout per environment, in milliseconds; 0 is none.
   *  Read by the core at connect (`run_settings.rs`), where a connection's
   *  own timeout wins over it. PostgreSQL only. */
  timeouts: Record<TimeoutEnv, number>;
};

/** Every timeout starts off: upgrading must not start cancelling statements
 *  that ran yesterday. Settings suggests 60 s for prod. */
/** What applies when Settings leaves an environment empty (run_settings.rs BUILTIN_TIMEOUTS). */
export const BUILTIN_TIMEOUTS: Record<TimeoutEnv, number> = {
  prod: 60_000,
  staging: 60_000,
  test: 300_000,
  dev: 300_000,
  untagged: 300_000,
};
export const DEFAULT_TIMEOUTS: Record<TimeoutEnv, number> = { prod: 0, staging: 0, test: 0, dev: 0, untagged: 0 };

export const DEFAULT_RUN_SETTINGS: RunSettings = {
  heavyWarn: true,
  heavyRows: HEAVY_DEFAULT_ROWS,
  timeouts: DEFAULT_TIMEOUTS,
};

/** PostgreSQL's ceiling on `statement_timeout` (an int of milliseconds). */
export const MAX_TIMEOUT_MS = 2_147_483_647;

/** A stored row, read defensively: a missing or malformed field keeps its
 *  default rather than switching the warning off. */
export function readRunSettings(raw: unknown): RunSettings {
  const r = (raw && typeof raw === "object" ? raw : {}) as Record<string, unknown>;
  const rows = Number(r.heavyRows);
  const t = (r.timeouts && typeof r.timeouts === "object" ? r.timeouts : {}) as Record<string, unknown>;
  const timeouts = { ...DEFAULT_TIMEOUTS };
  for (const env of TIMEOUT_ENVS) {
    const ms = Number(t[env]);
    if (Number.isFinite(ms) && ms >= 0) timeouts[env] = Math.min(Math.floor(ms), MAX_TIMEOUT_MS);
  }
  return {
    heavyWarn: typeof r.heavyWarn === "boolean" ? r.heavyWarn : DEFAULT_RUN_SETTINGS.heavyWarn,
    heavyRows: Number.isFinite(rows) && rows >= 0 ? Math.floor(rows) : DEFAULT_RUN_SETTINGS.heavyRows,
    timeouts,
  };
}

/** The run settings, loaded once and saved on change. */
export function useRunSettings() {
  const [settings, setSettings] = useState<RunSettings>(DEFAULT_RUN_SETTINGS);
  /** A save made before the stored row came back: the load must not undo it. */
  const saved = useRef(false);
  useEffect(() => {
    let live = true;
    invoke<unknown>("settings_get", { key: RUN_SETTINGS_KEY })
      .then((v) => {
        if (live && !saved.current) setSettings(readRunSettings(v));
      })
      .catch(() => {});
    return () => {
      live = false;
    };
  }, []);
  /** Save the whole row: the caller holds the current settings. */
  const save = useCallback(async (next: RunSettings) => {
    saved.current = true;
    setSettings(next);
    await invoke("settings_set", { key: RUN_SETTINGS_KEY, value: next }).catch(() => {});
  }, []);
  return { settings, save };
}
