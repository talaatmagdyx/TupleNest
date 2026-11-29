import { useCallback, useEffect, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { isPermissionGranted, requestPermission, sendNotification } from "@tauri-apps/plugin-notification";
import {
  NOTIFY_BLOCKED_KEY,
  NOTIFY_DEFAULTS,
  NOTIFY_KEY,
  normalizeSettings,
  noticeFor,
  shouldNotify,
  type NotifySettings,
  type RunEnd,
} from "../lib/notify";

/** Is the app's window the one in front? */
export async function windowFocused(): Promise<boolean> {
  try {
    return await getCurrentWindow().isFocused();
  } catch {
    // No window API to ask (or it was refused): the document knows too.
    return document.hasFocus();
  }
}

export type RunNotifier = {
  settings: NotifySettings;
  setSettings: (s: NotifySettings) => void;
  /** The system refused permission. The app does not ask again; Settings
   *  says so, and how to allow it. */
  blocked: boolean;
  /** Ask the system again whether notifications are allowed (Settings'
   *  "Check again", after the user changed it there). Never prompts. */
  recheck: () => Promise<void>;
  /** Call at the end of every query or script run. */
  runEnded: (e: RunEnd) => Promise<void>;
};

/**
 * "Notify when a long query finishes".
 *
 * A run that takes the threshold or longer (10 s by default) and ends while
 * the window is not focused gets one system notification, through the
 * official notification plugin: WKWebView (macOS) has no web `Notification`
 * API, so the plugin is the one path that works on every platform.
 *
 * Permission is asked for at most once, the first time a notification is
 * due, and never again once refused: the setting then reads as blocked
 * rather than prompting on every long query.
 */
export function useRunNotifier(): RunNotifier {
  const [settings, setLocal] = useState<NotifySettings>(NOTIFY_DEFAULTS);
  const [blocked, setBlocked] = useState(false);
  // Read by `runEnded`, which outlives renders (the query hook holds it).
  const now = useRef({ settings, blocked, asked: false });
  useEffect(() => {
    now.current.settings = settings;
    now.current.blocked = blocked;
  }, [settings, blocked]);

  useEffect(() => {
    let live = true;
    invoke<unknown>("settings_get", { key: NOTIFY_KEY })
      .then((v) => {
        if (live && v != null) setLocal(normalizeSettings(v));
      })
      .catch(() => {});
    invoke<unknown>("settings_get", { key: NOTIFY_BLOCKED_KEY })
      .then((v) => {
        if (live && v === true) setBlocked(true);
      })
      .catch(() => {});
    return () => {
      live = false;
    };
  }, []);

  const setSettings = useCallback((s: NotifySettings) => {
    const n = normalizeSettings(s);
    setLocal(n);
    void invoke("settings_set", { key: NOTIFY_KEY, value: n }).catch(() => {});
  }, []);

  const markBlocked = useCallback((b: boolean) => {
    setBlocked(b);
    now.current.blocked = b;
    void invoke("settings_set", { key: NOTIFY_BLOCKED_KEY, value: b }).catch(() => {});
  }, []);

  const recheck = useCallback(async () => {
    const ok = await isPermissionGranted().catch(() => false);
    if (ok && now.current.blocked) markBlocked(false);
  }, [markBlocked]);

  const runEnded = useCallback(
    async (e: RunEnd) => {
      const s = now.current.settings;
      // Cheap tests first: most runs are short, and those never ask the window.
      if (!shouldNotify(e, s, false)) return;
      if (await windowFocused()) return;
      try {
        let granted = await isPermissionGranted();
        if (!granted) {
          // Refused before, or already asked this session: no prompt loop.
          if (now.current.blocked || now.current.asked) return;
          now.current.asked = true;
          granted = (await requestPermission()) === "granted";
          if (!granted) {
            markBlocked(true);
            return;
          }
        }
        if (now.current.blocked) markBlocked(false);
        sendNotification(noticeFor(e));
      } catch {
        /* No notification system (a Linux desktop without a daemon). A
           missed notification is not worth an error in the app. */
      }
    },
    [markBlocked],
  );

  return { settings, setSettings, blocked, recheck, runEnded };
}
