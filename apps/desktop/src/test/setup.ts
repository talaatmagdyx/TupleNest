import "@testing-library/jest-dom/vitest";
import { cleanup } from "@testing-library/react";
import { afterEach, beforeAll, vi } from "vitest";
import { preloadOverlays } from "../overlays/lazy";

afterEach(() => {
  cleanup();
  vi.clearAllMocks();
});

/* Tauri's IPC does not exist in jsdom. Every module that imports `invoke`
   would throw on load, so the whole plugin surface is mocked here rather than
   in each test file — a test that forgets one would fail for the wrong
   reason. `invoke` is a bare mock: tests set its behaviour per case, and an
   unstubbed call returning undefined is a signal the test is incomplete. */
vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));
vi.mock("@tauri-apps/api/event", () => ({
  listen: vi.fn(async () => () => {}),
  emit: vi.fn(async () => {}),
}));
/* One window object across the whole test, so a test can reach the same
   `onCloseRequested` mock the component registered on and fire it. A fresh
   object per call would hand the test a listener nobody is holding. */
const win = {
  setTitle: vi.fn(async () => {}),
  onCloseRequested: vi.fn(async () => () => {}),
  destroy: vi.fn(async () => {}),
  hide: vi.fn(async () => {}),
};
vi.mock("@tauri-apps/api/window", () => ({ getCurrentWindow: () => win }));
vi.mock("@tauri-apps/plugin-dialog", () => ({ save: vi.fn(), open: vi.fn(), ask: vi.fn() }));
vi.mock("@tauri-apps/plugin-fs", () => ({ writeTextFile: vi.fn(), readTextFile: vi.fn() }));
vi.mock("@tauri-apps/plugin-updater", () => ({ check: vi.fn(async () => null) }));
vi.mock("@tauri-apps/plugin-process", () => ({ relaunch: vi.fn(async () => {}) }));
vi.mock("@tauri-apps/plugin-opener", () => ({ openUrl: vi.fn(async () => {}) }));
vi.mock("@tauri-apps/plugin-notification", () => ({
  isPermissionGranted: vi.fn(async () => true),
  requestPermission: vi.fn(async () => "granted"),
  sendNotification: vi.fn(),
}));

/* jsdom implements neither of these, and the virtualized grid measures with
   both. Without them Grid throws on mount. */
if (!window.matchMedia) {
  window.matchMedia = ((q: string) => ({
    matches: false,
    media: q,
    onchange: null,
    addEventListener: vi.fn(),
    removeEventListener: vi.fn(),
    addListener: vi.fn(),
    removeListener: vi.fn(),
    dispatchEvent: vi.fn(),
  })) as unknown as typeof window.matchMedia;
}
if (!window.ResizeObserver) {
  // The constructor must DECLARE the callback parameter even though this stub
  // never fires it. CodeQL resolves `new ResizeObserver(cb)` in Grid.tsx to
  // this class — the only definition it can see — and a zero-parameter
  // constructor made it report the app's perfectly correct call as passing a
  // "superfluous trailing argument". The stub was lying about the shape of
  // the thing it stubs; the alert was the lie being noticed.
  window.ResizeObserver = class {
    constructor(_callback: ResizeObserverCallback) {}
    observe() {}
    unobserve() {}
    disconnect() {}
  } as unknown as typeof ResizeObserver;
}
/* jsdom has no layout, so it ships no scrollIntoView. The completion popup
   calls it to keep the highlighted item visible. */
if (!Element.prototype.scrollIntoView) {
  Element.prototype.scrollIntoView = vi.fn();
}
if (!navigator.clipboard) {
  Object.defineProperty(navigator, "clipboard", {
    value: { writeText: vi.fn(async () => {}) },
    configurable: true,
  });
}
/* jsdom's File predates Blob.text(). Every browser the app ships in has had it
   for years — the import wizard reads the picked file with it — so this is a
   gap in the test environment, not a shim for the app. */
/* jsdom has no `Blob.stream()` either, and the CSV import reads files through
   it so a large file never has to be held in memory. The chunk size here is
   deliberately tiny: it makes every test that imports a file exercise the
   parser's chunk-boundary handling — a quoted field split across reads — which
   is the part that a single-shot `text()` could never reach. */
if (!Blob.prototype.stream) {
  const CHUNK = 16;
  Blob.prototype.stream = function (this: Blob) {
    const read = (b: Blob) =>
      new Promise<ArrayBuffer>((resolve, reject) => {
        const r = new FileReader();
        r.onload = () => resolve(r.result as ArrayBuffer);
        r.onerror = () => reject(r.error);
        r.readAsArrayBuffer(b);
      });
    // Bound before the stream starts, so the callback never needs `this`.
    const pending = read(this);
    return new ReadableStream<Uint8Array>({
      async start(controller) {
        const buf = await pending;
        const bytes = new Uint8Array(buf);
        for (let i = 0; i < bytes.length; i += CHUNK) controller.enqueue(bytes.subarray(i, i + CHUNK));
        controller.close();
      },
    }) as unknown as ReturnType<Blob["stream"]>;
  };
}
if (!File.prototype.text) {
  File.prototype.text = function (this: File) {
    return new Promise<string>((resolve, reject) => {
      const r = new FileReader();
      r.onload = () => resolve(typeof r.result === "string" ? r.result : "");
      r.onerror = () => reject(r.error);
      r.readAsText(this);
    });
  };
}

/* The rarely-opened modals are split into their own chunks (overlays/lazy).
   Loading them all here means App renders them on the same tick it opens
   them, exactly as before the split, so tests can query a modal right after
   the click that opens it. The on-demand path is covered in lazy.test.tsx. */
await preloadOverlays();
/* Again once the test file is imported, before its tests: pages and panels
   that App.tsx and the page registry split out register their loaders only
   when those modules are imported, which is after this file runs. Not before
   each test: lazy.test.tsx registers loaders that fail on purpose. */
beforeAll(async () => {
  await preloadOverlays();
});
