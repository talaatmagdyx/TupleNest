/**
 * The window opens, and the parts of the app that need no database work.
 *
 * If a Linux build is missing a shared library, or WebView2 fails to
 * initialise on Windows, this file is where it shows up — as a session that
 * never starts or a shell that never renders. Everything after it would fail
 * too, but this says why.
 */

import { appReady, openEditor, shownText, welcomeScreen } from "../support/app.js";

describe("the app comes up", () => {
  it("renders the shell rather than a blank window", async () => {
    // A blank WebView is the specific failure this whole suite exists to
    // catch, and it is indistinguishable from a slow one until you wait.
    const shell = await $(".shell");
    await shell.waitForExist({ timeout: 60000 });
    await expect($(".brand-word")).toHaveText("TupleNest");
  });

  it("stamps the build it is running", async () => {
    // The OS and server version only appear here once a session is live, so
    // that assertion belongs in the connected spec. What the status bar can
    // prove while disconnected is which build this is — worth pinning, since
    // an installer that quietly left an older binary in place is exactly the
    // kind of thing this suite exists to catch.
    const status = await $(".statusbar");
    await status.waitForExist();
    await expect(status).toHaveText(expect.stringContaining("disconnected"));
    await expect(status).toHaveText(/[0-9a-f]{7} · \d{4}-\d{2}-\d{2}/);
  });

  it("starts disconnected, and says so", async () => {
    // The connection switcher's own label rather than the whole titlebar. The
    // name is what gives way first in a narrow window, so this also fails if
    // it is squeezed out or cut short. `shownText` explains why not getText.
    await browser.waitUntil(async () => (await shownText(".titlebar .conn-switch .name")) === "Not connected", {
      timeoutMsg: 'expected the titlebar to show "Not connected" in full',
    });
  });
});

describe("the editor works with no server", () => {
  // On a fresh install the first-run tour sits over everything.
  before(appReady);

  it("accepts typing while disconnected", async () => {
    // This regressed once already: the editor was disabled until a connection
    // was up, which is exactly when you want to draft a query.
    //
    // Disconnected, the main area opens on the Welcome screen, and the editor
    // is not mounted behind it. Getting past it is part of what is proved: a
    // user with no server can still reach the editor, by clicking the tab.
    await expect(welcomeScreen()).toBeDisplayed();
    const editor = await openEditor();
    await editor.setValue("select 1 -- typed by the smoke test");
    await expect(editor).toHaveValue(/typed by the smoke test/);
  });

  it("opens the command palette and filters it", async () => {
    const meta = process.platform === "win32" ? "Control" : "Meta";
    await browser.keys([meta, "k"]);
    const search = await $('input[aria-label="Search commands and tables"]');
    await search.waitForExist();
    // Assert on how many rows survive the filter rather than on their text.
    // The label sits in a child the driver does not return from getText on the
    // container — the palette reads as "⌕📋ACTION" — so a text assertion here
    // would be testing the driver, not the filtering.
    //
    // Whenever anything is typed, the palette also offers "Ask the assistant:
    // …" as a row of its own, in its own group, whatever the text. That row is
    // not a match, so it is counted apart: the filter must leave exactly one
    // command, and nothing besides that offer.
    await search.setValue("Analyze");
    await browser.waitUntil(
      async () => {
        const r = await paletteRows();
        return r.matches === 1 && r.assistant === 1;
      },
      { timeoutMsg: "expected exactly one command to survive the filter" },
    );

    await search.setValue("zzzz-no-such-command");
    await browser.waitUntil(
      async () => {
        const r = await paletteRows();
        return r.matches === 0 && r.assistant === 1;
      },
      { timeoutMsg: "expected a nonsense query to match nothing" },
    );
    await browser.keys(["Escape"]);
  });
});

/** The palette's rows, split into real matches and the assistant offer, told
 *  apart by the type tag the palette puts on each row's icon (`t-<type>`). */
async function paletteRows() {
  const rows = await $$('[role="listbox"][aria-label="Commands and tables"] .pal-item');
  let matches = 0;
  let assistant = 0;
  for (const row of rows) {
    if (await row.$(".pic.t-assistant").isExisting()) assistant++;
    else matches++;
  }
  return { matches, assistant };
}
