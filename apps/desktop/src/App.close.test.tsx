import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import App from "./App";
import { CONNECTION, PROD, backend, type Backend } from "./test/backend";

/** Every overlay can be dismissed, and the handlers that hang off the shell. */

let be: Backend;
beforeEach(() => {
  be = backend();
});

const mount = async () => {
  const user = userEvent.setup();
  render(<App />);
  await screen.findAllByText(CONNECTION.name);
  return user;
};

const palette = async (user: ReturnType<typeof userEvent.setup>, term: string) => {
  await user.keyboard("{Meta>}k{/Meta}");
  await user.type(await screen.findByPlaceholderText(/type a command/i), term);
  await user.keyboard("{Enter}");
};

const connected = async (profile = CONNECTION.name) => {
  const user = await mount();
  await palette(user, `Connect to ${profile}`);
  await waitFor(() => expect(be.sent("pg_connect")).toHaveLength(1));
  return user;
};

/** Click the modal's own close button. The glyph is aria-hidden, so it is
 *  found by its label rather than by the × a sighted user sees. */
const close = async (user: ReturnType<typeof userEvent.setup>) => {
  const modal = document.querySelector(".modal") as HTMLElement;
  await user.click(within(modal).getByRole("button", { name: "Close" }));
  await waitFor(() => expect(document.querySelector(".modal")).not.toBeInTheDocument());
};

/** An overlay with no way out but Escape is a trap for anyone reaching for
 *  the mouse. Each of these must close on its own × . */
describe("App — every overlay closes", () => {
  it("closes settings", async () => {
    const user = await mount();
    await palette(user, "Open settings");
    await close(user);
  });

  it("closes the import wizard", async () => {
    const user = await mount();
    await palette(user, "Import CSV");
    await close(user);
  });

  it("closes find usages", async () => {
    const user = await mount();
    await palette(user, "Find usages");
    await close(user);
  });

  it("closes the cheatsheet", async () => {
    const user = await mount();
    await palette(user, "Open settings");
    await close(user);
    await user.keyboard("{Escape}");
    await user.keyboard("?");
    await screen.findByText("Keyboard shortcuts");
    await close(user);
  });

  it("closes the server monitor", async () => {
    const user = await connected();
    await palette(user, "Server monitor");
    await waitFor(() => expect(be.sent("pg_activity").length).toBeGreaterThan(0));
    await close(user);
  });

  it("closes the ER diagram", async () => {
    be.on("pg_metadata", (a) => {
      const req = a.request as Record<string, unknown>;
      if (req.kind === "fk_graph") return { payload: { nodes: [], edges: [] }, cached: false };
      if (req.kind === "list_schemas") return { payload: ["public"], cached: false };
      return { payload: [], cached: false };
    });
    const user = await connected();
    await palette(user, "ER diagram");
    await close(user);
  });

  it("closes the audit log", async () => {
    const user = await connected(PROD.name);
    await palette(user, "Audit log");
    await close(user);
  });

  it("closes the health report", async () => {
    be.on("pg_metadata", (a) => {
      const req = a.request as Record<string, unknown>;
      if (req.kind === "index_health") {
        return { payload: { items: [], droppableBytes: 0, droppableIndexes: 0 }, cached: false };
      }
      if (req.kind === "list_schemas") return { payload: ["public"], cached: false };
      return { payload: [], cached: false };
    });
    const user = await connected();
    await palette(user, "Index health");
    await close(user);
  });

  it("closes the global search", async () => {
    const user = await connected();
    await user.keyboard("{Meta>}p{/Meta}");
    await waitFor(() => expect(document.querySelector(".modal")).toBeInTheDocument());
    await close(user);
  });
});

describe("App — the titlebar", () => {
  it("toggles the sidebar from the button", async () => {
    const user = await mount();
    const bar = () => document.querySelector(".sidebar") as HTMLElement;
    await user.click(screen.getByTitle("Toggle sidebar"));
    await waitFor(() => expect(bar().style.width).toBe("0px"));
    await user.click(screen.getByTitle("Toggle sidebar"));
    await waitFor(() => expect(bar().style.width).not.toBe("0px"));
  });

  it("toggles the theme from the button", async () => {
    const user = await mount();
    const before = document.documentElement.getAttribute("data-tn-theme");
    await user.click(screen.getByTitle("Toggle theme"));
    await waitFor(() => expect(document.documentElement.getAttribute("data-tn-theme")).not.toBe(before));
  });

  it("opens settings from the button", async () => {
    const user = await mount();
    // The rail has a Settings too; this is the titlebar's.
    const titlebar = document.querySelector(".titlebar") as HTMLElement;
    await user.click(within(titlebar).getByTitle("Settings"));
    expect(await screen.findByText("Telemetry")).toBeInTheDocument();
  });
});

describe("App — connecting", () => {
  it("says why the connection failed, and stays disconnected", async () => {
    // A silent failure leaves the titlebar saying "Not connected" with no
    // reason, and the user re-clicking a button that will never work.
    be.on("pg_connect", () => {
      throw new Error('password authentication failed for user "appuser"');
    });
    const user = await mount();
    await palette(user, "Connect to local dev");
    expect(await screen.findByText(/password authentication failed/)).toBeInTheDocument();
    expect(screen.getAllByText("Not connected").length).toBeGreaterThan(0);
  });

  it("will not switch profiles out from under an open transaction", async () => {
    // Switching disconnects, and disconnecting rolls back. The prompt is the
    // only thing between the user and losing their work.
    const user = await connected();
    await user.click(screen.getByRole("button", { name: /begin transaction/i }));
    await screen.findByText(/in transaction/i);
    await user.click(document.querySelector(".conn-switch > button") as HTMLElement);
    const menu = document.querySelector(".conn-menu") as HTMLElement;
    await user.click(within(menu).getByRole("menuitemradio", { name: /prod db/i }));
    expect(await screen.findByText(/commit or roll back/i)).toBeInTheDocument();
    // The switch did not happen.
    expect(be.sent("pg_connect")).toHaveLength(1);
  });
});

describe("App — the offline catalog", () => {
  it("browses the tree from the cache with no session open", async () => {
    // Opening a profile while offline fills the tree from the local copy, and
    // expanding a node there must keep reading the cache: `pg_metadata` needs
    // a live session and would only throw.
    const user = await mount();
    be.on("pg_metadata_cached", (a) => {
      const req = (a.request ?? {}) as Record<string, unknown>;
      if (req.kind === "list_schemas") return { payload: ["public"], cached: true };
      if (req.kind === "list_objects") {
        return { payload: [{ name: "users", kind: "table", isPartitioned: false, partitionCount: 0 }], cached: true };
      }
      return { payload: [], cached: true };
    });

    await user.click(document.querySelector(".conn-open") as HTMLElement);
    const dialog = await waitFor(() => document.querySelector(".modal") as HTMLElement);
    await user.click(within(dialog).getByRole("button", { name: /^Cancel$/ }));

    await user.click(await screen.findByText("public"));
    await user.click(await screen.findByText("Tables"));
    expect(await screen.findByText("users")).toBeInTheDocument();
    expect(be.sent("pg_metadata")).toHaveLength(0);
  });
});

describe("App — the EXPLAIN plan", () => {
  const explained = async () => {
    const user = await connected();
    await palette(user, "Show EXPLAIN plan");
    // The node name appears on the plan tree and again in the raw JSON tab.
    await waitFor(() => expect(document.querySelector(".modal")).toBeInTheDocument());
    await within(document.querySelector(".modal") as HTMLElement).findAllByText(/Seq Scan/);
    return user;
  };

  it("says so when the plan could not be saved", async () => {
    // A failed save that says nothing looks exactly like a successful one.
    be.on("export_save", () => {
      throw new Error("disk full");
    });
    const user = await explained();
    const modal = document.querySelector(".modal") as HTMLElement;
    // Export is a menu; the format is picked from inside it.
    await user.click(within(modal).getByRole("button", { name: /Export/i }));
    // The menu offers JSON twice: save it, or copy it. This is the save.
    const menu = await waitFor(() => document.querySelector(".drop-menu") as HTMLElement);
    await user.click(within(menu).getAllByRole("menuitem", { name: /json/i })[0]);
    expect(await screen.findByText(/Export failed: .*disk full/)).toBeInTheDocument();
  });

  it("re-runs the plan with the options it was given", async () => {
    const user = await explained();
    const before = be.sent("pg_query").length;
    const modal = document.querySelector(".modal") as HTMLElement;
    await user.click(within(modal).getByRole("button", { name: /re-?run/i }));
    await waitFor(() => expect(be.sent("pg_query").length).toBeGreaterThan(before));
  });

  it("closes", async () => {
    const user = await explained();
    await close(user);
  });
});

describe("App — closing the window with an open transaction", () => {
  /*
   * Disconnect and profile-switch both prompted; closing the window did not.
   * The `onCloseRequested` mock existed in test/setup.ts and nothing in the app
   * ever registered on it — so this suite had a listener with no listener.
   */
  const closeRequest = async () => {
    const { getCurrentWindow } = await import("@tauri-apps/api/window");
    const w = getCurrentWindow() as unknown as {
      onCloseRequested: { mock: { calls: [(e: { preventDefault: () => void }) => void][] } };
    };
    const handler = w.onCloseRequested.mock.calls[0]?.[0];
    expect(handler, "App never registered an onCloseRequested handler").toBeDefined();
    const e = { preventDefault: vi.fn() };
    await act(async () => void handler(e));
    return e;
  };

  it("stops the close and asks, rather than dropping the work", async () => {
    const user = await connected();
    await user.click(await screen.findByRole("button", { name: /Begin transaction/ }));
    await waitFor(() => expect(be.sent("pg_begin")).toHaveLength(1));

    const e = await closeRequest();
    expect(e.preventDefault).toHaveBeenCalled();
    expect(await screen.findByText(/open transaction/i)).toBeInTheDocument();
  });

  it("says quit, not disconnect — the user pressed Quit", async () => {
    const user = await connected();
    await user.click(await screen.findByRole("button", { name: /Begin transaction/ }));
    await waitFor(() => expect(be.sent("pg_begin")).toHaveLength(1));
    await closeRequest();
    expect(screen.getByRole("button", { name: /Commit & quit/ })).toBeInTheDocument();
    expect(screen.getByRole("button", { name: /Don't quit/ })).toBeInTheDocument();
  });

  it("lets the close through when there is nothing to lose", async () => {
    await connected();
    const e = await closeRequest();
    expect(e.preventDefault).not.toHaveBeenCalled();
  });
});

describe("App — closing the window on a Mac keeps the app running", () => {
  /* isMac() reads navigator.platform on every call, so pretending to be a Mac
     for these tests only is a property swap. */
  let platform: PropertyDescriptor | undefined;
  beforeEach(() => {
    platform = Object.getOwnPropertyDescriptor(Object.getPrototypeOf(navigator), "platform");
    Object.defineProperty(navigator, "platform", { value: "MacIntel", configurable: true });
  });
  afterEach(() => {
    delete (navigator as unknown as Record<string, unknown>).platform;
    if (platform) Object.defineProperty(Object.getPrototypeOf(navigator), "platform", platform);
  });

  const closeRequest = async () => {
    const { getCurrentWindow } = await import("@tauri-apps/api/window");
    const w = getCurrentWindow() as unknown as {
      onCloseRequested: { mock: { calls: [(e: { preventDefault: () => void }) => void][] } };
      hide: ReturnType<typeof vi.fn>;
      destroy: ReturnType<typeof vi.fn>;
    };
    const calls = w.onCloseRequested.mock.calls;
    const handler = calls[calls.length - 1]?.[0];
    expect(handler, "App never registered an onCloseRequested handler").toBeDefined();
    const e = { preventDefault: vi.fn() };
    await act(async () => void handler(e));
    return { e, w };
  };

  it("hides the window instead of closing it when there is nothing to settle", async () => {
    await connected();
    const { e, w } = await closeRequest();
    expect(e.preventDefault).toHaveBeenCalled();
    // The page stops being drawn first, then the window hides a frame later.
    expect(document.documentElement).toHaveClass("tn-asleep");
    await waitFor(() => expect(w.hide).toHaveBeenCalled());
    expect(w.destroy).not.toHaveBeenCalled();
    // Shown again: drawn again.
    act(() => void window.dispatchEvent(new Event("focus")));
    expect(document.documentElement).not.toHaveClass("tn-asleep");
  });

  it("still settles an open transaction first, and says close, not quit", async () => {
    const user = await connected();
    await user.click(await screen.findByRole("button", { name: /Begin transaction/ }));
    await waitFor(() => expect(be.sent("pg_begin")).toHaveLength(1));
    const { e, w } = await closeRequest();
    expect(e.preventDefault).toHaveBeenCalled();
    expect(w.hide).not.toHaveBeenCalled();
    await user.click(screen.getByRole("button", { name: /Rollback & close/ }));
    await waitFor(() => expect(w.hide).toHaveBeenCalled());
    expect(w.destroy).not.toHaveBeenCalled();
  });
});
