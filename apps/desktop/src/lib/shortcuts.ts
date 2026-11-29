/**
 * Every global keyboard shortcut, defined once.
 *
 * There used to be two lists: the `if/else` chain in App's keydown handler,
 * and a hand-written array in the cheatsheet the `?` key opens. They drifted,
 * as two lists of the same thing do — the app bound ⌘⇧L, ⌘O, ⌘B and ⌘P and
 * the cheatsheet, whose entire job is to say which keys exist, mentioned none
 * of them. The website's shortcut table had drifted from both.
 *
 * So the table below is the only place a shortcut is described. The handler
 * asks it what was pressed and the cheatsheet renders it; neither has its own
 * opinion. A test asserts the handler contains no key comparisons of its own,
 * because the failure mode is not a wrong entry here — it is someone adding a
 * binding somewhere else and this file never hearing about it.
 */

export type ShortcutId =
  | "run"
  | "runScript"
  | "format"
  | "theme"
  | "openConnection"
  | "toggleExplorer"
  | "palette"
  | "search"
  | "newTab"
  | "save"
  | "saveAs"
  | "openFile"
  | "renameTab"
  | "copyCell"
  | "cheatsheet"
  | "toggleComment"
  | "find"
  | "assistant"
  | "escape";

export type Shortcut = {
  id: ShortcutId;
  /** How the cheatsheet names it. */
  label: string;
  /** Parts for `kbd()`, so the keys shown match the platform. */
  keys: string[];
  /** A condition worth stating next to the key, or nothing. */
  note?: string;
  /** True when the binding does nothing while a text field has focus. */
  needsNotTyping?: boolean;
  /** Handled by the editor rather than the window, and only when it has
   *  focus. Listed all the same: a key that works somewhere is a key people
   *  need to be told about. */
  scope?: "editor";
  match: (e: KeyboardEvent, mod: boolean) => boolean;
};

/** Letter keys arrive as either case depending on Shift and caps lock. */
const letter = (k: string) => (e: KeyboardEvent, mod: boolean) =>
  mod && !e.shiftKey && e.key.toLowerCase() === k;

const shiftLetter = (k: string) => (e: KeyboardEvent, mod: boolean) =>
  mod && e.shiftKey && e.key.toLowerCase() === k;

export const SHORTCUTS: Shortcut[] = [
  {
    id: "run",
    label: "Run the statement at the cursor, or the selection",
    keys: ["mod", "enter"],
    match: (e, mod) => mod && !e.shiftKey && e.key === "Enter",
  },
  {
    id: "runScript",
    label: "Run every statement as a script",
    keys: ["mod", "shift", "enter"],
    note: "stops at the first error",
    match: (e, mod) => mod && e.shiftKey && e.key === "Enter",
  },
  { id: "palette", label: "Command palette", keys: ["mod", "K"], match: letter("k") },
  { id: "newTab", label: "New query tab", keys: ["mod", "T"], match: letter("t") },
  // ⌘S and ⇧⌘S work from inside the editor too: that is where people are
  // when they reach for them. The editor binds neither itself.
  { id: "save", label: "Save the tab to a .sql file", keys: ["mod", "S"], match: letter("s") },
  { id: "saveAs", label: "Save the tab as a new .sql file", keys: ["mod", "shift", "S"], match: shiftLetter("s") },
  // ⇧⌘O, because ⌘O is Open connection.
  { id: "openFile", label: "Open a .sql file", keys: ["mod", "shift", "O"], match: shiftLetter("o") },
  {
    id: "renameTab",
    label: "Rename the tab",
    keys: ["F2"],
    note: "in the tab bar or the editor",
    match: (e, mod) => !mod && !e.shiftKey && e.key === "F2",
  },
  { id: "format", label: "Format SQL", keys: ["mod", "shift", "F"], match: shiftLetter("f") },
  {
    id: "search",
    label: "Search database objects",
    keys: ["mod", "P"],
    note: "while connected",
    match: letter("p"),
  },
  { id: "openConnection", label: "Open connection", keys: ["mod", "O"], match: letter("o") },
  { id: "toggleExplorer", label: "Show or hide the sidebar", keys: ["mod", "B"], match: letter("b") },
  { id: "theme", label: "Switch light / dark", keys: ["mod", "shift", "L"], match: shiftLetter("l") },
  { id: "assistant", label: "Show or hide the assistant", keys: ["mod", "J"], match: letter("j") },
  {
    id: "copyCell",
    label: "Copy the selected cell",
    keys: ["mod", "C"],
    note: "when nothing else is selected",
    needsNotTyping: true,
    match: letter("c"),
  },
  {
    id: "find",
    label: "Find and replace",
    keys: ["mod", "F"],
    note: "in the editor",
    scope: "editor",
    match: letter("f"),
  },
  {
    id: "toggleComment",
    label: "Comment or uncomment the selected lines",
    keys: ["mod", "/"],
    note: "in the editor",
    scope: "editor",
    match: (e, mod) => mod && e.key === "/",
  },
  {
    id: "escape",
    label: "Close the overlay or page, else cancel the query",
    keys: ["Esc"],
    match: (e) => e.key === "Escape",
  },
  {
    id: "cheatsheet",
    label: "This cheatsheet",
    keys: ["?"],
    needsNotTyping: true,
    match: (e) => e.key === "?",
  },
];

/**
 * Which shortcut was pressed, if any.
 *
 * `typing` is passed in rather than derived here so the caller keeps one
 * definition of what counts as a text field. Bindings that would otherwise
 * swallow a keystroke meant for an input are skipped while typing.
 */
export function matchShortcut(e: KeyboardEvent, mod: boolean, typing: boolean): ShortcutId | null {
  for (const s of SHORTCUTS) {
    if (s.needsNotTyping && typing) continue;
    if (s.match(e, mod)) return s.id;
  }
  return null;
}
