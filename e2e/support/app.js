/**
 * Getting the app from "the window opened" to "a user could start working",
 * shared by every spec.
 *
 * Each spec file runs in its own WebDriver session, which means a fresh
 * launch of the app, so any of them can meet the start-up screens:
 *
 *   - The first-run tour, a modal over everything, on a launch with no tour
 *     finished and no saved connections (FirstRun.tsx). Skipping it is stored,
 *     so normally only the first spec sees it, but a spec must not depend on
 *     which one ran first.
 *   - The what's-new dialog, after a version change. Not expected on a fresh
 *     runner, handled anyway because it would block clicks the same way.
 *   - The Welcome screen, which holds the main area while the app is
 *     disconnected and the only tab is the untouched starter tab
 *     (App.tsx: `showWelcome`). Tabs are not persisted, so every launch that
 *     starts disconnected shows it. The editor is not mounted behind it.
 *
 * Each is dismissed the way a user would: the tour's own Skip button, the
 * dialog's own button, a click on the query tab.
 */

const TOUR = ".modal.tour";
const WHATS_NEW = ".modal.whatsnew";

/** Long enough for FirstRun's three settings reads to come back after the
 *  window loads; it decides once, so nothing appears after this. */
const FIRST_RUN_WINDOW_MS = 8000;

/** Wait for the shell, then close whichever start-up dialog FirstRun opened. */
export async function appReady() {
  await $(".shell").waitForExist({ timeout: 60000 });

  // What the window actually got. The layout assertions in this suite are
  // only meaningful at a realistic size, so put it in the log.
  const [w, h] = await browser.execute(() => [window.innerWidth, window.innerHeight]);
  console.log(`[e2e] viewport ${w}x${h}`);

  let seen = null;
  await browser
    .waitUntil(
      async () => {
        if (await $(TOUR).isExisting()) seen = "tour";
        else if (await $(WHATS_NEW).isExisting()) seen = "news";
        return seen !== null;
      },
      { timeout: FIRST_RUN_WINDOW_MS, interval: 250 },
    )
    .catch(() => {});

  if (seen === "tour") {
    await $(TOUR).$("button=Skip the tour").click();
    await $(TOUR).waitForExist({ reverse: true });
  } else if (seen === "news") {
    await $(WHATS_NEW).$("button=Got it").click();
    await $(WHATS_NEW).waitForExist({ reverse: true });
  }
}

/**
 * The text of an element that is laid out on screen, or "" if it is not.
 *
 * For the titlebar's ellipsis spans (`overflow: hidden; text-overflow:
 * ellipsis`) WebKitWebDriver's getText returns "" even while the words are
 * plainly on screen; the failure screenshots of the 0.2.0 run show "Not
 * connected" and "smoke" drawn in full where getText read nothing. So this
 * reads the text itself, and stands in for "visible" by requiring a real box
 * inside the viewport, with the text not cut short by the ellipsis.
 */
export async function shownText(selector) {
  return browser.execute((sel) => {
    const el = document.querySelector(sel);
    if (!el) return "";
    const r = el.getBoundingClientRect();
    const onScreen =
      r.width > 0 && r.height > 0 && r.right <= window.innerWidth && r.bottom <= window.innerHeight;
    const style = getComputedStyle(el);
    const visible = style.visibility !== "hidden" && style.display !== "none";
    const whole = el.scrollWidth <= el.clientWidth + 1;
    return onScreen && visible && whole ? el.textContent : "";
  }, selector);
}

/** The Welcome screen's heading; present only while Welcome holds the main area. */
export const welcomeScreen = () => $("#welcome-title");

/**
 * Bring the SQL editor up the way a user does from the Welcome screen: click
 * the query tab. Returns the editor's textarea, displayed.
 */
export async function openEditor() {
  const welcome = await welcomeScreen();
  if (await welcome.isExisting()) {
    await $('[role="tablist"][aria-label="Query tabs"] [role="tab"]').click();
    await welcome.waitForExist({ reverse: true });
  }
  const editor = await $('textarea[aria-label="SQL editor"]');
  await editor.waitForDisplayed({ timeout: 30000 });
  return editor;
}
