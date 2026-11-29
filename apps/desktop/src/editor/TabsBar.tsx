import { useEffect, useId, useRef, useState } from "react";
import { kbd } from "../lib/platform";
import { tabKeyDown, tabProps } from "../lib/a11y";
import { normalizeTabName } from "../lib/tabname";
/** `id` is stable for the life of the tab. Index is not: closing a tab to
 *  the left renumbers every tab after it, so anything that has to remember
 *  *which* tab (the open transaction's owner) must hold the id. */
export type QueryTab = {
  id: string;
  name: string;
  sql: string;
  dirty: boolean;
  /** The opaque handle of the `.sql` file this tab is linked to, from the
   *  backend (lib/sqlfile). Never a path. */
  file?: string;
  /** The text as last saved or opened; set only for a tab with a file. */
  savedSql?: string;
  /** Reopened after a restart from a tab that was linked to a file. The
   *  handle did not survive (it is never persisted), so Save asks where. */
  wasFile?: boolean;
};

/** The tab's tooltip: whether it is, or was, a file. */
export const tabTitle = (t: QueryTab): string | undefined =>
  t.file ? `${t.name} (saved to a file)` : t.wasFile ? `${t.name}: was saved to a file; Save will ask where.` : undefined;

/** The element the editor tabs control: the query panel below the strip. */
export const QUERY_PANEL_ID = "query-tabpanel";
export const queryTabId = (t: QueryTab) => `qtab-${t.id}`;

type Props = {
  tabs: QueryTab[];
  active: number;
  onSelect: (i: number) => void;
  onClose: (i: number) => void;
  onNew: () => void;
  /** The id of the tab whose name is being edited in place, if any. */
  renaming?: string | null;
  /** Start editing tab `i`'s name (double-click, the context menu, F2). */
  onRenameStart?: (i: number) => void;
  /** A valid new name for tab `i`, already normalized (lib/tabname). */
  onRename?: (i: number, name: string) => void;
  /** Editing ended, saved or not. */
  onRenameEnd?: () => void;
};

export default function TabsBar(p: Props) {
  const [menu, setMenu] = useState<{ i: number; x: number; y: number } | null>(null);
  // What a screen reader hears once a rename lands. The input it was typing
  // in is gone by then, so the new name has to be said somewhere that stays.
  const [announce, setAnnounce] = useState("");

  // Focus goes back to the tab when editing ends, rather than to the page.
  const wasRenaming = useRef<string | null>(null);
  useEffect(() => {
    const was = wasRenaming.current;
    wasRenaming.current = p.renaming ?? null;
    if (was && !p.renaming) document.getElementById(`qtab-${was}`)?.focus();
  }, [p.renaming]);

  return (
    <div className="qtabs">
      <div className="qtab-list" role="tablist" aria-label="Query tabs">
        {p.tabs.map((t, i) =>
          p.renaming === t.id ? (
            <RenameInput
              key={t.id}
              tab={t}
              onCommit={(name) => {
                p.onRename?.(i, name);
                setAnnounce(`Renamed to ${name}`);
                p.onRenameEnd?.();
              }}
              onCancel={() => p.onRenameEnd?.()}
            />
          ) : (
            <button
              key={t.id}
              {...tabProps(queryTabId(t), QUERY_PANEL_ID, i === p.active)}
              className={`qtab ${i === p.active ? "on" : ""}`}
              title={tabTitle(t)}
              onClick={() => p.onSelect(i)}
              onDoubleClick={() => p.onRenameStart?.(i)}
              onContextMenu={(e) => {
                if (!p.onRenameStart) return;
                e.preventDefault();
                setMenu({ i, x: e.clientX, y: e.clientY });
              }}
              onKeyDown={(e) => {
                if (tabKeyDown(e, i, p.tabs.length, p.onSelect)) return;
                // The × is a mouse target only (a button inside a button is not
                // valid markup), so Delete is its keyboard twin.
                if (e.key === "Delete") {
                  e.preventDefault();
                  p.onClose(i);
                }
              }}
              onAuxClick={(e) => {
                if (e.button === 1) {
                  e.preventDefault();
                  p.onClose(i);
                }
              }}
            >
              <span>{t.name}</span>
              {/* The dot is colour alone; the words go in the tab's name. Their
                  own span, with the comma, so they are not run into the name. */}
              {t.dirty && (
                <>
                  <span className="dirty" aria-hidden />
                  <span className="sr-only">, unsaved changes</span>
                </>
              )}
              <span
                className="x"
                title="Close"
                aria-hidden
                onClick={(e) => {
                  e.stopPropagation();
                  p.onClose(i);
                }}
              >
                ×
              </span>
            </button>
          ),
        )}
      </div>
      <button
        className="qtab-new"
        title={`New tab (${kbd("mod", "T")})`}
        aria-label="New tab"
        onClick={p.onNew}
      >
        ＋
      </button>
      <span className="sr-only" role="status" aria-live="polite">
        {announce}
      </span>
      {menu && (
        <TabMenu
          x={menu.x}
          y={menu.y}
          onRename={() => {
            setMenu(null);
            p.onRenameStart?.(menu.i);
          }}
          onClose={() => {
            setMenu(null);
            p.onClose(menu.i);
          }}
          onDismiss={() => setMenu(null)}
        />
      )}
    </div>
  );
}

/** The tab's name as a text field. Enter and blur save, Escape cancels. */
function RenameInput(p: { tab: QueryTab; onCommit: (name: string) => void; onCancel: () => void }) {
  const [value, setValue] = useState(p.tab.name);
  const [error, setError] = useState<string | null>(null);
  const ref = useRef<HTMLInputElement>(null);
  const done = useRef(false);
  const errId = useId();

  useEffect(() => {
    const el = ref.current;
    if (!el) return;
    el.focus();
    // The part before `.sql`, which is what people mean to change.
    el.setSelectionRange(0, p.tab.name.replace(/\.sql$/i, "").length);
    // Once, when editing starts; the name it selects is the one it began with.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  const commit = (fromBlur: boolean) => {
    if (done.current) return;
    const r = normalizeTabName(value);
    if (r.ok) {
      done.current = true;
      p.onCommit(r.name);
    } else if (fromBlur) {
      // Focus has gone elsewhere; keeping a refused name on screen with
      // nobody looking at it helps nobody. The old name stays.
      done.current = true;
      p.onCancel();
    } else {
      setError(r.error);
    }
  };

  return (
    <span className="qtab on qtab-editing">
      <input
        ref={ref}
        className="qtab-rename"
        aria-label={`Rename tab ${p.tab.name}`}
        aria-invalid={error ? true : undefined}
        aria-describedby={error ? errId : undefined}
        value={value}
        spellCheck={false}
        onChange={(e) => {
          setValue(e.target.value);
          setError(null);
        }}
        onKeyDown={(e) => {
          if (e.key === "Enter") {
            e.preventDefault();
            commit(false);
          } else if (e.key === "Escape") {
            // Stopped here so the window's Escape (cancel the query, close
            // the page) does not also run.
            e.preventDefault();
            e.stopPropagation();
            done.current = true;
            p.onCancel();
          }
        }}
        onBlur={() => commit(true)}
      />
      {error && (
        <span id={errId} className="qtab-rename-error" role="alert">
          {error}
        </span>
      )}
    </span>
  );
}

/** Right-click on a tab: Rename and Close. */
function TabMenu(p: { x: number; y: number; onRename: () => void; onClose: () => void; onDismiss: () => void }) {
  const ref = useRef<HTMLDivElement>(null);
  useEffect(() => {
    ref.current?.querySelector<HTMLButtonElement>("button")?.focus();
  }, []);
  return (
    <div
      ref={ref}
      className="qtab-menu"
      role="menu"
      aria-label="Tab"
      style={{ left: p.x, top: p.y }}
      onKeyDown={(e) => {
        if (e.key === "Escape") {
          e.preventDefault();
          e.stopPropagation();
          p.onDismiss();
        } else if (e.key === "ArrowDown" || e.key === "ArrowUp") {
          e.preventDefault();
          const items = [...(ref.current?.querySelectorAll<HTMLButtonElement>("button") ?? [])];
          const at = items.indexOf(document.activeElement as HTMLButtonElement);
          const next = (at + (e.key === "ArrowDown" ? 1 : items.length - 1)) % items.length;
          items[next]?.focus();
        }
      }}
      onBlur={(e) => {
        if (!ref.current?.contains(e.relatedTarget)) p.onDismiss();
      }}
    >
      <button role="menuitem" className="qtab-menu-item" onClick={p.onRename}>
        Rename <span className="kbd">F2</span>
      </button>
      <button role="menuitem" className="qtab-menu-item" onClick={p.onClose}>
        Close
      </button>
    </div>
  );
}
