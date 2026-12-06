import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { isMac, kbd } from "./lib/platform";
import { errText } from "./lib/text";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { check, type Update } from "@tauri-apps/plugin-updater";
import { meetsUpdateFloor } from "./lib/version";
import { buildLabel } from "./lib/build";
import { relaunch } from "@tauri-apps/plugin-process";
import { ask } from "@tauri-apps/plugin-dialog";
import Titlebar from "./app-shell/Titlebar";
import StatusBar from "./app-shell/StatusBar";
import ActivityRail, { type RailView } from "./app-shell/ActivityRail";
import Welcome from "./app-shell/Welcome";
import SavedList from "./connections/SavedList";
import ExplorerTree from "./explorer/ExplorerTree";
import TabsBar, { queryTabId } from "./editor/TabsBar";
import QueryPanel, {
  type ChartDatum,
  type ResultTab,
} from "./editor/QueryPanel";
import {
  About,
  Cheatsheet,
  ConnLost,
  Guard,
  HeavyQuery,
  Inspector,
  NamePrompt,
  Palette,
  Settings,
  TxPrompt,
  type PaletteItem,
} from "./overlays/Overlays";
import { BrandMark } from "./lib/icons";
import type { Catalog, CatalogTable } from "./lib/complete";
import type { PlanSummary } from "./lib/intel";
import type { ExportablePlan } from "./lib/explain";
import { loadedExplain } from "./lib/explain-load";
import {
  FILTERS,
  abortSave,
  baseName,
  beginSave,
  finishSave,
  saveText,
} from "./lib/save";
import {
  DROPPED_EVENT,
  DROP_ERROR_EVENT,
  openSqlFile,
  saveTab,
  type OpenedFile,
} from "./lib/sqlfile";
import {
  MAX_BARS,
  chartSubtitle,
  chartTitle,
  pickChartColumns,
} from "./lib/chart";
import type { Pane as IntelPane } from "./overlays/IntelModal";
import type { ObjectDetails } from "./overlays/DetailsModal";
import {
  HAS_STRUCTURE,
  loadStructure,
  type TableStructure,
} from "./lib/structure";
import { FIRST_TAB, useQueryTabs } from "./hooks/useQueryTabs";
import { useTabRestore } from "./hooks/useTabRestore";
import { useSearch } from "./hooks/useSearch";
import { useHealth } from "./hooks/useHealth";
import {
  useConnectionForm,
  timeoutMs,
  parseSsh,
} from "./hooks/useConnectionForm";
import { matchShortcut } from "./lib/shortcuts";
import type { AssistantRequest } from "./assistant/AssistantPanel";
import {
  getSettings as getAssistantSettings,
  type AssistantSettings as AssistantCfg,
  type ResultShape,
} from "./assistant/api";
import {
  isCancelled,
  isConnectionLost,
  isNotRolledBack,
  resultSummary,
  useQuery,
} from "./hooks/useQuery";
import { useRunNotifier } from "./hooks/useRunNotifier";
import { NotifySettings } from "./settings/NotifySettings";
import {
  runTarget,
  scriptLine,
  scriptStatements,
  type ScriptReport,
  type ScriptStep,
} from "./lib/script";
import { defaultSearchPath } from "./lib/nodes";
import { useTransaction } from "./hooks/useTransaction";
import { serverInTransaction } from "./lib/tx";
import {
  activeTabOwner,
  setActiveTab as setExecTab,
  tabOwner,
} from "./lib/exec";
import { lostDetail, useConnectionLost } from "./hooks/useConnectionLost";
import { useExplain } from "./hooks/useExplain";
import { useRowEdits } from "./hooks/useRowEdits";
import { useHistory } from "./hooks/useHistory";
import { useExplorerTree } from "./hooks/useExplorerTree";
import { useConnection } from "./hooks/useConnection";
import { suggestName, useSnippets } from "./hooks/useSnippets";
import type { HealthTab } from "./overlays/HealthModal";
import { analyzeEditability, qualifiedName } from "./lib/dml";
import {
  fileName,
  sessionKey,
  unsupported,
  type Engine,
  type Feature,
} from "./lib/engine";
import type { SchemaExtra } from "./overlays/SchemaModal";
import {
  AuditModal,
  DetailsModal,
  DiagramModal,
  DictionaryModal,
  EditReviewModal,
  ExplainModal,
  HealthModal,
  ImportModal,
  IntelModal,
  lazyModal,
  MonitorModal,
  PartitionsModal,
  PastePlanModal,
  SchemaModal,
  SearchModal,
} from "./overlays/lazy";
import { UpdateToast } from "./overlays/Overlays";
import { needsPassword } from "./lib/share";
import { ParamPrompt } from "./overlays/Overlays";
import {
  FirstRun,
  PageHost,
  isRegistryPage,
  pageCommands,
  type FirstRunRequest,
  type Page,
  type AppPageContext,
} from "./pages/registry";
import {
  coerceParam,
  dryRunVerb,
  writeReason,
  endsTransaction,
  EXPORT_CAPS,
  formatSQL,
  needsGuard,
  paramCount,
  rowCountNote,
  type ExportKind,
} from "./lib/sql";
import { stepTabName } from "./lib/locks";
import {
  estimate,
  heavyCandidate,
  isHeavy,
  shouldPrecheck,
  type HeavyEstimate,
} from "./lib/heavy";
import { useRunSettings } from "./hooks/useRunSettings";
import type {
  AppInfo,
  ConnectionRecord,
  DbColumn,
  MetadataOut,
  PartitionOverview,
  PgParams,
  QueryResult,
  SearchHit,
  SshParams,
} from "./ipc/types";

type OverlayKind =
  | null
  | "palette"
  | "connEditor"
  | "txPrompt"
  | "guard"
  | "connLost"
  | "settings"
  | "explain"
  | "pastePlan"
  | "schema"
  | "cheatsheet"
  | "about"
  | "inspect"
  | "monitor"
  | "params"
  | "diagram"
  | "intel"
  | "import"
  | "details"
  | "health"
  | "search"
  | "parts"
  | "snippetName"
  | "heavy"
  | "audit"
  | "dictionary";

/** What the editor says when an imported profile is opened to connect. */
const PASSWORD_PROMPT =
  "Imported profile: enter its password, then Save & Connect. Leave it empty if the server needs none.";

/** Rows a "Copy as…" will build into a string.
 *
 *  A file export streams and needs no such limit, but the clipboard takes the
 *  whole document at once — so this is the ceiling on how long that can block
 *  the window. Ten thousand rows is already far more than anyone pastes
 *  anywhere; the count in the toast says when it capped. */
const COPY_ROW_CAP = 10_000;

/* Not on the first screen, so not in the start-up bundle: each loads the
   first time it is shown. See overlays/lazy.tsx for why not React.lazy. */
const ConnectionForm = lazyModal(() => import("./connections/ConnectionForm"));
const HistoryPage = lazyModal(() => import("./pages/HistoryPage"));
const SavedPage = lazyModal(() => import("./pages/SavedPage"));
const AssistantPanel = lazyModal(() => import("./assistant/AssistantPanel"));
const AssistantSettings = lazyModal(
  () => import("./settings/AssistantSettings"),
);
const McpSection = lazyModal(async () => ({
  default: (await import("./settings/McpSection")).McpSection,
}));
const ShareSection = lazyModal(async () => ({
  default: (await import("./settings/ShareSection")).ShareSection,
}));
const RunSettingsGroup = lazyModal(() => import("./settings/RunSettingsGroup"));

/**
 * Hide the window, keeping the app running (macOS).
 *
 * The page stops being drawn first. A hidden WKWebView keeps its rendered
 * layers, and they grew from about 43 MB to 64–85 MB once the window was
 * ordered out; with `#root` not displayed there is nothing to keep. React and
 * every piece of state stay as they are, and the page is drawn again when the
 * window becomes visible (see the `visibilitychange` effect in App).
 */
async function hideWindow() {
  document.documentElement.classList.add("tn-asleep");
  // Let WebKit draw that empty frame first: once the window is hidden it
  // draws nothing more, and would keep the last frame's layers.
  await new Promise<void>((r) =>
    requestAnimationFrame(() => requestAnimationFrame(() => r())),
  );
  await getCurrentWindow().hide();
}

/** How long after start-up the update check waits. Tests check at once. */
const UPDATE_CHECK_DELAY_MS = import.meta.env.MODE === "test" ? 0 : 8000;

export default function App() {
  const [info, setInfo] = useState<AppInfo | null>(null);
  const [theme, setTheme] = useState<"dark" | "light">("dark");

  // The connection form and profile identity move as one unit, so they live
  // in one hook. Destructured to keep every read site unchanged; writes go
  // through `form.set`.
  const form = useConnectionForm();
  const {
    host,
    port,
    database,
    username,
    password,
    secretRef,
    tlsMode,
    tlsCaPath,
    sshEnabled,
    sshHost,
    sshPort,
    sshUser,
    sshKeyPath,
    sshFingerprint,
    sshPassphrase,
    sshPassphraseRef,
    profileId,
    profileName,
    environment,
    engine,
  } = form;

  const [saved, setSaved] = useState<ConnectionRecord[]>([]);

  // The session. `connected` follows the server, never the form — the hook
  // owns that rule.
  const session = useConnection();
  const {
    connected,
    connectedEnv,
    connectedTo,
    serverVersion,
    status,
    setStatus,
    stages,
    testing,
    testSummary,
  } = session;
  /** The live session's engine: what the explorer, the guard's dialect and
   *  the PostgreSQL-only panels follow. */
  const liveEngine: Engine =
    connected && connectedTo ? connectedTo.engine : engine;
  const [updateInfo, setUpdateInfo] = useState<{
    version: string;
    notes: string;
  } | null>(null);
  // Execution and its result state live in a hook; App keeps the overlays.
  // A long run that ends while the window is in the background gets a
  // system notification (timing and counts only).
  const notifier = useRunNotifier();
  const { runEnded } = notifier;
  const query = useQuery(runEnded);
  const { running, result, lastError, ranSql, ranParams } = query;
  const queryEpoch = query.epoch;
  /** Recent EXPLAIN summaries, oldest first — Phase 3 plan comparison. */
  // The raw root is kept beside the summary: a node-by-node diff needs the tree,
  // and the summary deliberately throws the tree away.
  const [plans, setPlans] = useState<
    { label: string; summary: PlanSummary; root: Record<string, unknown> }[]
  >([]);
  /** Server major version, so options the server is too old for are disabled
   *  rather than offered and rejected. */
  const serverMajor = useMemo(() => {
    const m = /^(\d+)/.exec(serverVersion ?? "");
    return m ? Number(m[1]) : undefined;
  }, [serverVersion]);
  // `inTx` is a claim about the server, so it only moves when the server
  // confirms. The hook owns that rule.
  const tx = useTransaction();
  const { inTx } = tx;
  const txOpenSince = tx.openSince;
  /** Now, refreshed once a second while a transaction is open. The status
   *  bar reads the clock from here so that it stays a pure function of props. */

  // Workspace / UI
  // Tabs live in a hook so their invariants (valid active index, dirty means
  // "user edited", never zero tabs) are stated and tested in one place.
  const {
    tabs,
    activeTab,
    setActiveTab,
    setActiveSql,
    newTab,
    newTabs,
    closeTabById,
    renameTab,
    markSaved,
    openFile,
    restore: restoreTabs,
    setTabs,
  } = useQueryTabs();
  /** The id of the tab whose name is being edited in place. */
  const [renaming, setRenaming] = useState<string | null>(null);
  /* The welcome screen holds the main area until there is something to work
     on: a first connection, or a tab the user opened, picked or edited. Once
     gone it stays gone for the session — a dropped connection must not hide
     the SQL that was being written. Adjusted during render, not in an effect,
     so the editor never flashes in first. */
  const [welcome, setWelcome] = useState(true);
  const pristine =
    tabs.length === 1 && tabs[0].id === FIRST_TAB.id && !tabs[0].dirty;
  if (welcome && (connected || !pristine)) setWelcome(false);
  const showWelcome = welcome && !connected && pristine;
  const [overlay, setOverlay] = useState<OverlayKind>(null);
  /** What's new or the tour, asked for again from About. */
  const [firstRun, setFirstRun] = useState<FirstRunRequest>(null);
  const reopenFirstRun = (kind: NonNullable<FirstRunRequest>["kind"]) => {
    setOverlay(null);
    setFirstRun((r) => ({ kind, n: (r?.n ?? 0) + 1 }));
  };
  // The assistant: a right-hand island panel. Everything it produces lands in
  // the editor only on the user's click, and runs only on the user's Run.
  const [assistantOpen, setAssistantOpen] = useState(false);
  const [assistantReq, setAssistantReq] = useState<AssistantRequest | null>(
    null,
  );
  const [assistantReload, setAssistantReload] = useState(0);
  const [settingsAssistant, setSettingsAssistant] = useState(false);
  // What the assistant may receive, for hiding the buttons a switch turns
  // off. The Rust side refuses those requests whatever this says; until it
  // is read, the defaults (both on) apply.
  const [assistantCfg, setAssistantCfg] = useState<AssistantCfg | null>(null);
  useEffect(() => {
    let live = true;
    getAssistantSettings()
      .then((v) => {
        if (live) setAssistantCfg(v);
      })
      .catch(() => {});
    return () => {
      live = false;
    };
  }, [assistantReload]);
  const plansAllowed = assistantCfg?.allowPlans ?? true;
  const resultShapeAllowed = assistantCfg?.allowResultShape ?? true;
  /** The statement a Fix was asked for, so applying it replaces just that. */
  const fixTarget = useRef("");
  /** Three palette commands share the SQL-intelligence modal; this is which of
   *  its panes the chosen command meant. */
  const [intelPane, setIntelPane] = useState<IntelPane>("usages");
  /** The schema "Export data dictionary…" was opened on; null is the whole
   *  database (the palette, or the explorer's database menu). */
  const [dictSchema, setDictSchema] = useState<string | null>(null);
  const openDictionary = useCallback((schema: string | null) => {
    setDictSchema(schema);
    setOverlay("dictionary");
  }, []);
  const [paletteQ, setPaletteQ] = useState("");
  const [paletteIdx, setPaletteIdx] = useState(0);
  const [sidebarCollapsed, setSidebarCollapsed] = useState(false);
  const [sidebarWidth, setSidebarWidth] = useState(272);
  const sidebarDragRef = useRef<{ x: number; w: number } | null>(null);
  /** What the main area shows: the editor ("explorer"), or a page in its
   *  place — the rail's own (history, saved) or one from pages/registry. */
  const [page, setPage] = useState<RailView | Page>("explorer");
  const [connMenu, setConnMenu] = useState(false);
  const [exportMenu, setExportMenu] = useState(false);
  // A run that leaves nothing to export closes the menu, so it does not pop
  // back open when the next result arrives.
  const exportable = !!result && result.columns.length > 0;
  useEffect(() => {
    if (!exportable) setExportMenu(false);
  }, [exportable]);
  // CSV export neutralizes spreadsheet formulas by default (security FILE-01).
  const [csvSafe, setCsvSafe] = useState(true);
  const [resultTab, setResultTab] = useState<ResultTab>("results");
  const [editorH, setEditorH] = useState(200);
  const dragRef = useRef<{ y: number; h: number } | null>(null);
  const [toast, setToast] = useState<string | null>(null);
  const toastTimer = useRef<ReturnType<typeof setTimeout> | null>(null);
  const [inspectText, setInspectText] = useState("");
  const copyable = useRef<string | null>(null);
  const [guardSql, setGuardSql] = useState<string | null>(null);
  /** Set while a script waits on the guard: answering it resolves this
   *  instead of re-running through `doRun`. */
  const guardAsk = useRef<((run: boolean) => void) | null>(null);
  /** The same for the parameter prompt: the values, or null for Cancel. */
  const paramsAsk = useRef<((values: unknown[] | null) => void) | null>(null);
  /** The heavy-query warning on screen, and the run waiting on its answer. */
  const [heavy, setHeavy] = useState<HeavyEstimate | null>(null);
  const heavyAsk = useRef<((run: boolean) => void) | null>(null);
  const runSettings = useRunSettings();
  /** Reads the editor's selection, so Run takes the statement under the
   *  cursor or the selected text. Filled by SqlEditor. */
  const editorSelection = useRef<(() => { start: number; end: number }) | null>(
    null,
  );
  /** The statement just sent, highlighted in the editor for a moment. */
  const [flash, setFlash] = useState<{ start: number; end: number } | null>(
    null,
  );
  const flashTimer = useRef<ReturnType<typeof setTimeout> | null>(null);
  /** Run script's progress and outcome; null when the last run was a Run. */
  const [script, setScript] = useState<ScriptReport | null>(null);
  /** True from a script's start to its end, guard questions included. */
  const scriptBusy = useRef(false);
  /** Cancel was pressed during a script: no further statement starts. */
  const scriptCancel = useRef(false);
  const [paramValues, setParamValues] = useState<string[]>([]);
  /** The statement the parameter prompt is binding values for. */
  const [paramSql, setParamSql] = useState<string | null>(null);
  /** The guard or the parameter prompt is open for a dry run, not a Run:
   *  answering it carries on with the dry run. */
  const [pendingDry, setPendingDry] = useState(false);
  /** …or for Run without timeout, which answering it carries on with. */
  const [pendingNoTimeout, setPendingNoTimeout] = useState(false);
  const [connLostDetail, setConnLostDetail] = useState("");
  const [rowsInfo, setRowsInfo] = useState("");
  const [chart, setChart] = useState<{
    title: string;
    sub: string;
    data: ChartDatum[];
  } | null>(null);
  const [schemaTarget, setSchemaTarget] = useState<{
    schema: string;
    name: string;
    kind: string;
  } | null>(null);
  const [schemaCols, setSchemaCols] = useState<DbColumn[] | null>(null);
  const [schemaExtra, setSchemaExtra] = useState<SchemaExtra | null>(null);
  const [inspectCol, setInspectCol] = useState<string | undefined>(undefined);
  const [snippetName, setSnippetName] = useState("");
  /** What the name prompt saves when it is not the editor's text. */
  const [snippetBody, setSnippetBody] = useState<string | null>(null);
  const {
    explain,
    opts: explainOpts,
    setOpts: setExplainOpts,
    busy: explainBusy,
    run: runExplainRaw,
  } = useExplain(serverMajor);
  // The core knows which tab is acting (transaction ownership): the tab in
  // front, read once by each action as it starts.
  useEffect(() => setExecTab(tabs[activeTab]?.id ?? null), [tabs, activeTab]);

  // Explorer
  const [schemas, setSchemas] = useState<string[] | null>(null);
  /** Why the catalog did not load, when it did not. */
  const [schemasError, setSchemasError] = useState<string | null>(null);
  const [details, setDetails] = useState<{
    schema: string;
    name: string;
    data: ObjectDetails | null;
    error: string | null;
    /** Undefined for kinds without columns; null while it loads. */
    structure?: TableStructure | null;
  } | null>(null);

  // Health + global search
  const health = useHealth();
  // Search lives in a hook: the keystroke race it guards against is a real
  // invariant, and it is worth stating once and testing.
  const search = useSearch();
  const [parts, setParts] = useState<{
    schema: string;
    table: string;
    data: PartitionOverview | null;
    error: string | null;
  } | null>(null);

  const {
    items: historyItems,
    search: historySearch,
    setSearch: setHistorySearch,
    refresh: refreshHistory,
    toggleFavorite: toggleHistoryFavorite,
    clear: clearHistory,
  } = useHistory();

  const {
    items: snippets,
    refresh: refreshSnippets,
    save: saveSnippetRecord,
  } = useSnippets();

  /** True while an export pages rows out of the backend's single result
   *  store. Anything that runs SQL would replace that store mid-export and
   *  the file would get the old header over the new query's rows. */
  const exportingRef = useRef(false);
  /** True while row edits are applying or an import is running: each holds
   *  its own BEGIN…COMMIT on the one shared session. Anything run then lands
   *  inside that transaction — committed with it, or silently rolled back
   *  with it after the status bar already called it done. */
  const writingRef = useRef(false);
  const showToast = useCallback((t: string) => {
    setToast(t);
    if (toastTimer.current) clearTimeout(toastTimer.current);
    toastTimer.current = setTimeout(() => setToast(null), 2100);
  }, []);
  // The dismiss timer must die with the component. It was the one timer in
  // the codebase with no unmount cleanup — every other setTimeout/setInterval
  // here clears itself — and CI caught it: a toast shown in the last 2.1s of
  // a test file fired setToast(null) after jsdom was torn down, and React
  // walked into `window is not defined`. In the app it is the classic
  // setState-after-unmount; in tests it failed the suite. Same bug, one line.
  useEffect(
    () => () => {
      if (toastTimer.current) clearTimeout(toastTimer.current);
      if (flashTimer.current) clearTimeout(flashTimer.current);
    },
    [],
  );
  /* Tabs reopen after a restart: names and text only, from the local store
     (hooks/useTabRestore). Never results, connections or file handles. */
  const tabRestore = useTabRestore({
    tabs,
    activeTab,
    restore: restoreTabs,
    notify: showToast,
  });
  const flushTabsRef = useRef(tabRestore.flush);
  const restoreOnRef = useRef(tabRestore.enabled);
  useEffect(() => {
    flushTabsRef.current = tabRestore.flush;
    restoreOnRef.current = tabRestore.enabled;
  }, [tabRestore.flush, tabRestore.enabled]);

  /** Highlight a statement that has just been sent, for a moment. */
  const flashStatement = useCallback(
    (span: { start: number; end: number } | null) => {
      if (!span) return;
      setFlash(span);
      if (flashTimer.current) clearTimeout(flashTimer.current);
      flashTimer.current = setTimeout(() => setFlash(null), 900);
    },
    [],
  );

  /* ---------------- bootstrap ---------------- */

  const refreshSaved = useCallback(async () => {
    try {
      setSaved(await invoke<ConnectionRecord[]>("connection_list"));
    } catch (e) {
      console.error(e);
    }
  }, []);

  useEffect(() => {
    invoke<AppInfo>("app_get_info").then(setInfo).catch(console.error);
    invoke<"dark" | "light" | null>("settings_get", { key: "theme" })
      .then((t) => t && setTheme(t))
      .catch(() => {});
    // Loading on mount is what an effect is for: both await their IPC call
    // before setting anything.
    void refreshSaved();
    void refreshSnippets();
  }, [refreshSaved, refreshSnippets]);

  useEffect(() => {
    document.documentElement.setAttribute("data-tn-theme", theme);
  }, [theme]);

  /* macOS's menu bar owns "About TupleNest", but the About box lives here, so
     the menu item only emits and this opens it. Without this the menu bar fell
     through to the system's bare version panel — a second, worse About. */
  useEffect(() => {
    const stop = listen("menu:about", () => setOverlay("about"));
    return () => {
      void stop.then((off) => off());
    };
  }, []);

  /* The File menu reaches the pasted-plan analyser. It is the only feature that
     works with no connection, so it is also the one nobody thinks to look for
     in a sidebar built around a database. */
  useEffect(() => {
    const stop = listen("menu:paste-plan", () => setOverlay("pastePlan"));
    return () => {
      void stop.then((off) => off());
    };
  }, []);

  const applyTheme = useCallback(async (t: "dark" | "light") => {
    setTheme(t);
    await invoke("settings_set", { key: "theme", value: t }).catch(() => {});
  }, []);

  /* ---------------- params & connection ---------------- */

  const savePassword = useCallback(async () => {
    if (!password) return null;
    // Reuse the ref the form already holds so repeated Test/connect (or editing
    // a profile) overwrites one keychain entry instead of orphaning a new one
    // each time (CRED-01).
    const ref = await invoke<string>("pg_secret_save", {
      password,
      reuseRef: secretRef,
    });
    form.set("password", "");
    form.set("secretRef", ref);
    return ref;
  }, [password, secretRef, form]);

  /** The SSH key passphrase, exactly as the password: into the keychain via
   *  the same command, reusing the form's ref, and the box cleared. */
  const savePassphrase = useCallback(async () => {
    if (!sshPassphrase) return null;
    const ref = await invoke<string>("pg_secret_save", {
      password: sshPassphrase,
      reuseRef: sshPassphraseRef,
    });
    form.set("sshPassphrase", "");
    form.set("sshPassphraseRef", ref);
    return ref;
  }, [sshPassphrase, sshPassphraseRef, form]);

  /** Params for the backend, saving the password and SSH key passphrase to
   *  the keychain first if the user typed new ones. The shape itself is the
   *  hook's business. */
  const withSecret = useCallback(async (): Promise<PgParams> => {
    const ref = password ? await savePassword() : secretRef;
    const passphraseRef = sshPassphrase
      ? await savePassphrase()
      : sshPassphraseRef;
    return form.toParams(ref, passphraseRef);
  }, [
    password,
    savePassword,
    secretRef,
    sshPassphrase,
    savePassphrase,
    sshPassphraseRef,
    form,
  ]);

  const metaFetch = useCallback(
    async (
      request: Record<string, unknown>,
    ): Promise<MetadataOut<unknown> | null> => {
      if (connected)
        return await invoke<MetadataOut<unknown>>("pg_metadata", { request });
      return await invoke<MetadataOut<unknown> | null>("pg_metadata_cached", {
        params: {
          engine,
          host,
          port,
          database,
          username,
          secretRef: null,
          tlsMode,
          tlsCaPath: null,
        },
        request,
      });
    },
    [connected, engine, host, port, database, username, tlsMode],
  );

  /** The lazy schema tree. Declared after `metaFetch` because it takes it. */
  const tree = useExplorerTree(metaFetch, setStatus);
  const {
    openNodes,
    objects,
    columns,
    indexes,
    constraints,
    partitions,
    types,
    routines,
    metaCached,
    setMetaCached,
  } = tree;
  const toggleNode = tree.toggle;

  /** A new connection is a new catalog. */
  const resetExplorer = useCallback(() => {
    setSchemas(null);
    setSchemasError(null);
    tree.reset();
  }, [tree]);

  /** Load the catalog for a session the hook has just opened. */
  const afterConnect = useCallback(() => {
    resetExplorer();
    invoke<MetadataOut<string[]>>("pg_metadata", {
      request: { kind: "list_schemas" },
    })
      .then((r) => {
        setSchemas(r.payload);
        setMetaCached(r.cached);
      })
      .catch((e) => {
        // In the tree, where the user is looking. The status line alone left
        // "Loading schemas…" on screen for ever.
        setSchemasError(errText(e));
        setStatus(`Explorer error: ${errText(e)}`);
      });
  }, [resetExplorer, setMetaCached, setStatus]);

  /**
   * Drop everything on screen that came from the session just left.
   *
   * One place, because there are three ways to leave a session — disconnect,
   * the titlebar switcher, and connecting from the form while connected — and
   * only disconnect used to clean up. After a switch the previous database's
   * rows sat under the new connection's name (dev rows under the PRODUCTION
   * banner), and edits staged against them could be applied to the new
   * database.
   */
  const forgetSession = useCallback(() => {
    query.reset();
    tx.forget(); // the session is gone; the transaction went with it
    // Nothing below can be shown without its session, and each is refetched on
    // open — holding the last payloads only pins them in memory until then.
    setChart(null);
    setDetails(null);
    setParts(null);
    setSchemaCols(null);
    setSchemaExtra(null);
  }, [query, tx]);

  const doConnect = useCallback(
    async (savedId?: string) => {
      // `savedId`: Save & Connect has the new profile's id before the form's
      // state has caught up with it.
      const out = await session.connect(
        await withSecret(),
        environment,
        savedId ?? profileId,
      );
      if (!out.ok) {
        showToast(out.message.slice(0, 90));
        return;
      }
      forgetSession(); // connecting replaces whatever session there was
      afterConnect();
      showToast(
        `Connected — ${engine === "sqlite" ? fileName(database) : `${username}@${host}/${database}`}`,
      );
    },
    [
      session,
      withSecret,
      environment,
      profileId,
      forgetSession,
      afterConnect,
      showToast,
      engine,
      username,
      host,
      database,
    ],
  );

  const reallyDisconnect = useCallback(async () => {
    await session.disconnect();
    forgetSession();
    setOverlay(null);
    resetExplorer();
  }, [session, resetExplorer, forgetSession]);

  /**
   * Is there a transaction to lose — whoever opened it?
   *
   * `inTx` follows only the Begin button. A `BEGIN` typed in the editor opens
   * one it never hears about, so Disconnect, the connection switcher and the
   * updater all dropped the session and its uncommitted work without a word.
   * Closing the window already asked the server; this is that question, for
   * the other three doors.
   *
   * A check that fails means the session is gone, and there is nothing left
   * to lose with it.
   */
  const transactionOpen = useCallback(
    async () =>
      inTx ||
      (connected &&
        (await invoke<boolean>("pg_in_transaction").catch(() => false))),
    [inTx, connected],
  );

  const doDisconnect = useCallback(async () => {
    if (await transactionOpen()) {
      setOverlay("txPrompt");
      return;
    }
    await reallyDisconnect();
  }, [transactionOpen, reallyDisconnect]);

  const loadProfile = useCallback(
    (c: ConnectionRecord) => {
      // Field copying, ssh parsing and the "never restore the password" rule
      // all live in the hook now.
      form.load(c);
      if (connected) return;
      resetExplorer();
      // Cached metadata is keyed by the target, not the credentials.
      invoke<MetadataOut<string[]> | null>("pg_metadata_cached", {
        params: {
          engine: c.engine,
          host: c.host,
          port: c.port,
          database: c.database,
          username: c.username,
          secretRef: null,
          tlsMode: c.tlsMode || "verify-full",
          tlsCaPath: null,
        },
        request: { kind: "list_schemas" },
      })
        .then((r) => {
          if (r) {
            setSchemas(r.payload);
            setMetaCached(true);
          }
        })
        .catch(() => {});
    },
    [form, connected, resetExplorer, setMetaCached],
  );

  /** Titlebar switcher: load profile AND connect (HUD behavior). */
  const selectProfile = useCallback(
    async (c: ConnectionRecord) => {
      setConnMenu(false);
      // An imported profile carries no password. Its first connect asks for
      // one in the editor instead of failing at the server.
      if (needsPassword(c)) {
        loadProfile(c);
        session.clearTest();
        setStatus(PASSWORD_PROMPT);
        setOverlay("connEditor");
        return;
      }
      if (await transactionOpen()) {
        setOverlay("txPrompt");
        return;
      }
      await session.disconnect();
      forgetSession();
      loadProfile(c);
      const ssh = c.sshJson ? (JSON.parse(c.sshJson) as SshParams) : null;
      const out = await session.connect(
        {
          engine: c.engine,
          host: c.host,
          port: c.port,
          database: c.database,
          username: c.username,
          secretRef: c.secretRef,
          // A profile saved before TLS existed has no mode. Defaulting to
          // verify-full fails closed rather than silently downgrading.
          tlsMode: c.tlsMode || "verify-full",
          tlsCaPath: c.tlsCaPath,
          environment: c.environment,
          readOnly: c.readOnly,
          statementTimeoutMs: c.statementTimeoutMs ?? 0,
          ssh,
        },
        c.environment ?? "dev",
        c.id,
      );
      if (!out.ok) {
        showToast(out.message.slice(0, 90));
        return;
      }
      afterConnect();
      showToast(`Connected — ${c.name}`);
    },
    [
      transactionOpen,
      session,
      forgetSession,
      loadProfile,
      afterConnect,
      showToast,
      setStatus,
    ],
  );

  /* ---------------- test / save profile ---------------- */

  const doTest = useCallback(async () => {
    await session.test(await withSecret());
  }, [session, withSecret]);

  const doSaveProfile =
    useCallback(async (): Promise<ConnectionRecord | null> => {
      try {
        const rec = await invoke<ConnectionRecord>("connection_save", {
          input: {
            id: profileId,
            engine,
            name:
              profileName ||
              (engine === "sqlite"
                ? fileName(database) || "SQLite file"
                : `${username || "user"}@${host}/${database}`),
            environment,
            color: null,
            readOnly: form.readOnly,
            host,
            port,
            database,
            username,
            password: password || null,
            // Adopt the ref created during a prior Test (which cleared the typed
            // password) instead of leaving it orphaned and saving no password.
            secretRef: password ? null : secretRef,
            tlsMode,
            tlsCaPath: tlsCaPath || null,
            // The passphrase as the password: typed → sent once, consumed by the
            // backend; otherwise the ref from a prior Test, to be adopted.
            sshJson: form.ssh()
              ? JSON.stringify(
                  form.ssh(sshPassphrase ? null : sshPassphraseRef),
                )
              : null,
            sshPassphrase: sshPassphrase || null,
            statementTimeoutMs: timeoutMs(form.statementTimeoutSec),
          },
        });
        form.set("password", "");
        form.set("profileId", rec.id);
        form.set("profileName", rec.name);
        form.set("secretRef", rec.secretRef);
        form.set("sshPassphrase", "");
        form.set(
          "sshPassphraseRef",
          parseSsh(rec.sshJson)?.passphraseRef || null,
        );
        setStatus(`Saved "${rec.name}"`);
        await refreshSaved();
        return rec;
      } catch (e) {
        setStatus(`Save error: ${errText(e)}`);
        return null;
      }
    }, [
      profileId,
      engine,
      profileName,
      environment,
      host,
      port,
      database,
      username,
      password,
      secretRef,
      sshPassphrase,
      sshPassphraseRef,
      tlsMode,
      tlsCaPath,
      form,
      refreshSaved,
      setStatus,
    ]);

  const saveAndConnect = useCallback(async () => {
    const rec = await doSaveProfile();
    if (!rec) return;
    setOverlay(null);
    await doConnect(rec.id);
  }, [doSaveProfile, doConnect]);

  /** Open the SQL-intelligence modal on a named pane. */
  const openIntel = useCallback((pane: IntelPane) => {
    setIntelPane(pane);
    setOverlay("intel");
  }, []);

  const newProfile = useCallback(() => {
    // A new connection starts on PostgreSQL; the picker is at the top.
    form.chooseEngine("postgres");
    form.set("profileId", null);
    form.set("profileName", "");
    form.set("secretRef", null);
    form.set("password", "");
    form.set("sshEnabled", false);
    form.set("sshHost", "");
    form.set("sshUser", "");
    form.set("sshKeyPath", "");
    form.set("sshFingerprint", "");
    form.set("sshPassphrase", "");
    form.set("sshPassphraseRef", null);
    session.clearTest();
    setStatus("");
    setOverlay("connEditor");
    setConnMenu(false);
  }, [form, session, setStatus]);

  const editProfile = useCallback(
    (c: ConnectionRecord) => {
      loadProfile(c);
      session.clearTest();
      if (needsPassword(c)) setStatus(PASSWORD_PROMPT);
      setOverlay("connEditor");
    },
    [loadProfile, session, setStatus],
  );

  const doDeleteProfile = useCallback(
    async (c: ConnectionRecord) => {
      // The × is small and sits next to the row you click to open. Deleting a
      // profile takes its keychain reference with it, so it cannot be undone
      // by retyping the host — ask first.
      //
      // `ask` from the dialog plugin, not `window.confirm`: the webview's
      // confirm returns true without ever drawing a dialog, so a guard built
      // on it deletes silently while looking like it asked.
      const ok = await ask(`Delete the connection "${c.name}"?`, {
        title: "Delete connection",
        kind: "warning",
        okLabel: "Delete",
        cancelLabel: "Keep",
      });
      if (!ok) return;
      try {
        await invoke("connection_delete", { id: c.id });
        if (profileId === c.id) form.set("profileId", null);
        showToast(`Deleted "${c.name}"`);
        await refreshSaved();
      } catch (e) {
        setStatus(`Delete error: ${errText(e)}`);
      }
    },
    [profileId, refreshSaved, showToast, form, setStatus],
  );

  /* ---------------- explorer ---------------- */

  /** Everything the server knows about one object. Always fetched live —
   *  sizes and scan counters are the whole point, and a cached copy of either
   *  is just a stale number wearing a confident face. */
  const showDetails = useCallback(
    async (schema: string, name: string, kind: string) => {
      const tabular = HAS_STRUCTURE.has(kind);
      setDetails({
        schema,
        name,
        data: null,
        error: null,
        structure: tabular ? null : undefined,
      });
      setOverlay("details");
      // Only the answer for the object still on screen is kept: a slow read
      // for the last table must not fill in the next one's dialog.
      const mine = (d: { schema: string; name: string }) =>
        d.schema === schema && d.name === name;
      if (tabular) {
        void loadStructure(metaFetch, schema, name).then((s) =>
          setDetails((d) => (d && mine(d) ? { ...d, structure: s } : d)),
        );
      }
      try {
        const r = await invoke<MetadataOut<ObjectDetails>>("pg_metadata", {
          request: { kind: "object_details", schema, name, objectKind: kind },
        });
        setDetails((d) =>
          d && mine(d) ? { ...d, data: r.payload, error: null } : d,
        );
      } catch (e) {
        setDetails((d) =>
          d && mine(d) ? { ...d, data: null, error: String(e) } : d,
        );
      }
    },
    [metaFetch],
  );

  /** Open the health report on a tab. The fetching and caching live in the
   *  hook; App only owns which overlay is on screen. */
  const loadHealth = useCallback(
    (tab: HealthTab) => {
      setOverlay("health");
      void health.load(tab);
    },
    [health],
  );

  /** Partitions of one table, with bounds and sizes. */
  const showPartitions = useCallback(async (schema: string, table: string) => {
    setParts({ schema, table, data: null, error: null });
    setOverlay("parts");
    try {
      const r = await invoke<MetadataOut<PartitionOverview>>("pg_metadata", {
        request: { kind: "partition_overview", schema, table },
      });
      setParts({ schema, table, data: r.payload, error: null });
    } catch (e) {
      setParts({ schema, table, data: null, error: String(e) });
    }
  }, []);

  /** Put generated DDL in a tab instead of running it.
   *
   *  Everything routed through here is destructive or long-running. The app's
   *  job is to write the statement correctly; deciding to run it is the
   *  user's, and they need to see it first to make that decision. */
  const openScript = useCallback(
    (name: string, sql: string) => {
      newTab({ name, sql, dirty: true });
      setOverlay(null);
      showToast("Opened as a script — nothing was executed.");
    },
    [newTab, showToast],
  );

  /* ---------------- completion catalog ---------------- */

  const searchPath = useMemo(() => defaultSearchPath(schemas), [schemas]);

  const catalog: Catalog | undefined = useMemo(() => {
    if (!schemas) return undefined;
    const tables: CatalogTable[] = [];
    for (const [schema, objs] of Object.entries(objects)) {
      for (const o of objs) tables.push({ schema, name: o.name, kind: o.kind });
    }
    return { schemas, tables, columns, searchPath, engine: liveEngine };
  }, [schemas, objects, columns, searchPath, liveEngine]);

  /** Load object lists / column lists the editor needs but the explorer
   *  hasn't lazily opened yet. Guarded so each key is fetched once. */
  const { prefetchSchemaObjects, prefetchTables } = tree;

  // Warm the default schema's object list so `from <tab>` works immediately.
  useEffect(() => {
    if (connected && schemas) void prefetchSchemaObjects(searchPath[0]);
  }, [connected, schemas, searchPath, prefetchSchemaObjects]);

  const insertSelect = useCallback(
    (schema: string, name: string) => {
      setActiveSql(`select * from ${qualifiedName(schema, name)} limit 100`);
      showToast(`Inserted select for ${schema}.${name}`);
    },
    [setActiveSql, showToast],
  );

  const describeObject = useCallback(
    async (schema: string, name: string) => {
      const kind =
        (objects[schema] ?? []).find((o) => o.name === name)?.kind ?? "table";
      setSchemaTarget({ schema, name, kind });
      setSchemaCols(null);
      setSchemaExtra(null);
      setOverlay("schema");
      try {
        const r = await metaFetch({ kind: "describe_object", schema, name });
        if (r) {
          const payload = r.payload as {
            columns: DbColumn[];
            indexes?: { name: string; def: string }[];
            rowsEstimate?: number | null;
            totalSize?: string | null;
            comment?: string | null;
          };
          setSchemaCols(payload.columns);
          setSchemaExtra({
            indexes: payload.indexes ?? [],
            rowsEstimate: payload.rowsEstimate ?? null,
            totalSize: payload.totalSize ?? null,
            comment: payload.comment ?? null,
          });
        }
      } catch (e) {
        showToast(`Describe failed: ${String(e).slice(0, 60)}`);
      }
    },
    [objects, metaFetch, showToast],
  );

  const doFormat = useCallback(() => {
    const sql = tabs[activeTab]?.sql ?? "";
    if (!sql.trim()) return;
    setActiveSql(formatSQL(sql));
    showToast("Formatted");
  }, [tabs, activeTab, setActiveSql, showToast]);

  /** Open the name prompt for the current query. `window.prompt` cannot be
   *  used here — see NamePrompt. */
  const saveSnippet = useCallback(() => {
    const body = tabs[activeTab]?.sql ?? "";
    if (!body.trim()) {
      showToast("Nothing to save");
      return;
    }
    setSnippetBody(null);
    setSnippetName(suggestName(body));
    setOverlay("snippetName");
  }, [tabs, activeTab, showToast]);

  /** The same prompt for a statement that is not in the editor — one picked
   *  on the history page. Callers only offer it for a statement with text. */
  const saveSnippetFrom = useCallback((body: string) => {
    setSnippetBody(body);
    setSnippetName(suggestName(body));
    setOverlay("snippetName");
  }, []);

  const commitSnippet = useCallback(async () => {
    const body = snippetBody ?? tabs[activeTab]?.sql ?? "";
    const name = snippetName.trim();
    if (!name || !body.trim()) return;
    setOverlay(null);
    const out = await saveSnippetRecord({ name, body });
    showToast(out.ok ? `Saved snippet "${name}"` : out.message.slice(0, 70));
  }, [tabs, activeTab, snippetBody, snippetName, showToast, saveSnippetRecord]);

  /* ---------------- tabs ---------------- */

  /* ---------------- run / transactions / explain ---------------- */

  const currentSql = tabs[activeTab]?.sql ?? "";

  /** "Insert into editor": appended to the active tab (or a new one). Never
   *  run — the toast says so, because a read-only suggestion looks runnable. */
  const insertFromAssistant = useCallback(
    (sql: string) => {
      if (tabs.length === 0)
        newTab({ name: "assistant.sql", sql, dirty: true });
      else {
        // Behind the welcome screen the tab holds only its starter text,
        // which nobody has seen: replace it rather than append to it.
        const cur = showWelcome ? "" : (tabs[activeTab]?.sql ?? "");
        setActiveSql(cur.trim() ? `${cur.replace(/\s+$/, "")}\n\n${sql}` : sql);
      }
      showToast("Inserted into the editor — nothing runs until you press Run");
    },
    [tabs, activeTab, newTab, setActiveSql, showToast, showWelcome],
  );

  /** "Apply the fix": replaces the statement the fix was for — just that
   *  statement when the editor holds more, else the whole text. Never run. */
  const applyFromAssistant = useCallback(
    (sql: string) => {
      if (tabs.length === 0) {
        newTab({ name: "assistant.sql", sql, dirty: true });
      } else {
        const cur = tabs[activeTab]?.sql ?? "";
        const target = fixTarget.current;
        setActiveSql(
          target && cur !== target && cur.includes(target)
            ? cur.replace(target, sql)
            : sql,
        );
      }
      showToast(
        "Applied the fix in the editor — nothing runs until you press Run",
      );
    },
    [tabs, activeTab, newTab, setActiveSql, showToast],
  );

  const fixWithAssistant = useCallback(() => {
    const sql = ranSql.trim() ? ranSql : currentSql;
    fixTarget.current = sql;
    setAssistantOpen(true);
    setAssistantReq((r) => ({
      n: (r?.n ?? 0) + 1,
      action: "fix",
      sql,
      error: lastError,
    }));
  }, [ranSql, currentSql, lastError]);

  /** Ask about this plan: the plan the user pressed the button on, and the
   *  query it belongs to (null for a pasted plan). Sent only from that
   *  press; the answer lands in the panel, so a plan window closes for it. */
  const askAboutPlan = useCallback((plan: string, sql: string | null) => {
    setOverlay(null);
    setAssistantOpen(true);
    setAssistantReq((r) => ({
      n: (r?.n ?? 0) + 1,
      action: "explainPlan",
      sql: sql ?? "",
      plan,
    }));
  }, []);

  /** Ask about this result: the statement that ran, its error if it failed,
   *  and the result's shape — never a value. Sent only from that press. */
  const askAboutResult = useCallback(
    (result: ResultShape) => {
      setAssistantOpen(true);
      setAssistantReq((r) => ({
        n: (r?.n ?? 0) + 1,
        action: "askResult",
        sql: ranSql.trim() ? ranSql : currentSql,
        error: lastError,
        result,
      }));
    },
    [ranSql, currentSql, lastError],
  );

  /** The backend says the session is gone ("Connection lost: …"). Run was
   *  the only path that noticed; Begin, Commit, Apply and Import failures left
   *  the app showing a live session and an open transaction. */
  const noticeLost = useCallback(
    (message: string): boolean => {
      if (!isConnectionLost(message)) return false;
      session.markLost();
      tx.forget(); // no server left to hold a transaction open
      setConnLostDetail(lostDetail(message, tx.inTx));
      setOverlay("connLost");
      return true;
    },
    [session, tx],
  );

  /* The backend noticed the socket end by itself — a terminated backend, a
     restart — so an idle window stops showing a live session at once rather
     than on the next statement. */
  useConnectionLost(session.isLive, noticeLost);

  /**
   * Refuse to end a transaction from a tab that did not start it.
   *
   * One session serves every tab, so a COMMIT here would commit whatever the
   * owning tab has pending — work that is not on screen. Naming the owner is
   * the point: "you are about to commit something you cannot see" is only
   * useful if it says where to look. The buttons and a typed COMMIT, END,
   * ROLLBACK or ABORT (TN-035) are held to it alike.
   */
  const notOwner = useCallback((): string | null => {
    const cur = tabs[activeTab];
    if (!tx.owner || !cur || tx.owner.tabId === cur.id) return null;
    return `The open transaction belongs to ${tx.owner.tabName}. Switch to that tab to commit or roll it back.`;
  }, [tx.owner, tabs, activeTab]);

  /**
   * The heavy-query warning, asked after the guard and the parameters and
   * before the statement is sent: prod, PostgreSQL, a SELECT or a write. A
   * plain EXPLAIN (FORMAT JSON), detached so the grid's result is left alone,
   * with the statement's own values bound. If the EXPLAIN fails, or says
   * nothing of a sequential scan, the statement runs as normal: this never
   * blocks a run.
   */
  const heavyCheck = useCallback(
    async (sql: string, params: unknown[] | undefined): Promise<boolean> => {
      const settings = {
        enabled: runSettings.settings.heavyWarn,
        rows: runSettings.settings.heavyRows,
      };
      if (
        !shouldPrecheck({ env: connectedEnv, engine: liveEngine, settings }) ||
        !heavyCandidate(sql)
      )
        return true;
      // Never inside an open transaction: an EXPLAIN that fails there aborts
      // the whole transaction (25P02), even when the statement itself would
      // have run. The server is asked, so a typed BEGIN counts too; a failed
      // check reads as "open" (serverInTransaction), and the EXPLAIN is
      // skipped rather than risk the user's transaction.
      if (inTx || (await serverInTransaction())) return true;
      const est = await estimate(
        (q, p) =>
          invoke<QueryResult>("pg_query", {
            sql: q,
            params: p ?? null,
            detached: true,
            maxRows: 1,
            owner: activeTabOwner(),
          }),
        sql,
        params,
      );
      if (!isHeavy(est, settings)) return true;
      return new Promise<boolean>((resolve) => {
        heavyAsk.current = resolve;
        setHeavy(est);
        setOverlay("heavy");
      });
    },
    [connectedEnv, liveEngine, runSettings.settings, inTx],
  );

  const doRun = useCallback(
    async (
      force = false,
      boundParams?: unknown[],
      sqlOverride?: string,
      dryRun = false,
      noTimeout = false,
    ) => {
      if (exportingRef.current) {
        showToast(
          "Wait for the export to finish — it is still reading this result",
        );
        return;
      }
      if (writingRef.current) {
        showToast(
          "Wait — the app is writing in its own transaction, and this would run inside it",
        );
        return;
      }
      if (scriptBusy.current) {
        showToast("A script is running — wait for it, or cancel it");
        return;
      }
      // `sqlOverride` runs a specific statement (the guarded one, or the one
      // behind the grid) instead of whatever the editor holds right now.
      const editorSql = tabs[activeTab]?.sql ?? "";
      let sql = sqlOverride ?? editorSql;
      /** Where `sql` sits in the editor, when Run picked it from there. */
      let span: { start: number; end: number } | null = null;
      if (!connected) return;
      // Run takes the statement under the cursor, or the selection. An
      // editor of one statement still sends its whole text, as it always
      // has; only text with several is split, and then one statement goes
      // (TN-032: one prepared statement per call). A dry run judges the
      // editor's text, as its button does.
      if (sqlOverride === undefined && !dryRun) {
        const sel = editorSelection.current?.() ?? {
          start: editorSql.length,
          end: editorSql.length,
        };
        const target = runTarget(editorSql, sel.start, sel.end, liveEngine);
        if (target.kind === "many") {
          showToast(
            `The selection holds ${target.count} statements — Run script (${kbd("mod", "shift", "enter")}) runs them in order`,
          );
          return;
        }
        if (target.kind === "one") {
          sql = target.sql;
          span = target.span;
        } else if (target.kind === "all") sql = target.sql;
      }
      if (dryRun) {
        // The server would refuse the write; the button is not offered.
        if (connectedTo?.readOnly)
          return showToast("Dry run is not offered on a read-only connection");
        // It runs inside the open transaction (to a savepoint), so it is held
        // to the owner rule like Commit and Rollback (TN-035).
        const cur = tabs[activeTab];
        if (tx.owner && cur && tx.owner.tabId !== cur.id) {
          return showToast(
            `The open transaction belongs to ${tx.owner.tabName}. Dry-run from that tab.`.slice(
              0,
              90,
            ),
          );
        }
      }
      const wrong = endsTransaction(sql) ? notOwner() : null;
      if (wrong) return showToast(wrong.slice(0, 90));
      // The hook decides what is needed and reports back; App owns the
      // overlays, so nothing here has to re-derive that from state. A dry run
      // really executes, so it meets the same guard and prompt as Run.
      const out = await query.run(sql, {
        env: connectedEnv,
        force,
        params: boundParams,
        dryRun,
        precheck: heavyCheck,
        noTimeout,
      });
      if (out.kind === "needs-guard") {
        setGuardSql(sql);
        setPendingDry(dryRun);
        setPendingNoTimeout(noTimeout);
        setOverlay("guard");
        return;
      }
      if (out.kind === "needs-params") {
        setParamSql(sql);
        setPendingDry(dryRun);
        setPendingNoTimeout(noTimeout);
        setParamValues(Array(out.count).fill(""));
        setOverlay("params");
        return;
      }
      if (out.kind === "blocked" || out.kind === "declined") return;
      setScript(null);
      // The span Run picked, not a text search: with the same statement
      // twice, indexOf lit the first copy while the cursor was on the second.
      const at = editorSql.indexOf(sql);
      flashStatement(
        span ?? (at === -1 ? null : { start: at, end: at + sql.length }),
      );
      // A COMMIT or ROLLBACK typed in the owning tab ends the transaction
      // without the hook hearing of it; left alone, the stale owner would
      // keep refusing the other tabs (TN-035). The server says which.
      if (endsTransaction(sql) && tx.inTx && !(await serverInTransaction()))
        tx.forget();

      setChart(null);
      if (out.kind === "error" && dryRun && isNotRolledBack(out.message)) {
        // Loud, and the transaction state shown as the server has it — as a
        // failed Commit or Rollback does. Owned by this tab, which ran it.
        const cur = tabs[activeTab];
        const open = await serverInTransaction();
        if (open && cur) tx.adopt({ tabId: cur.id, tabName: cur.name });
        showToast(
          open
            ? "Dry run NOT rolled back: a transaction is still open. Roll it back."
            : "Dry run NOT rolled back, but the server reports no open transaction",
        );
      }
      if (out.kind === "ok") {
        setResultTab("results");
        // The tab matches what the server just ran, so it is no longer dirty.
        // Not for a tab with a file: there dirty means "differs from the
        // file", and running it saved nothing.
        if (sql === editorSql && !dryRun)
          setTabs((ts) => {
            const o = [...ts];
            if (o[activeTab] && !o[activeTab].file)
              o[activeTab] = { ...o[activeTab], dirty: false };
            return o;
          });
      } else if (out.connectionLost) {
        noticeLost(out.message);
      }
      void refreshHistory();
    },
    [
      tabs,
      activeTab,
      connected,
      connectedEnv,
      connectedTo,
      liveEngine,
      query,
      setTabs,
      refreshHistory,
      showToast,
      noticeLost,
      notOwner,
      tx,
      flashStatement,
      heavyCheck,
    ],
  );

  /** What the script loop reads between statements: the transaction and its
   *  owner change while it runs (a COMMIT in the script), and a closure
   *  taken at its start would keep judging by the old ones. */
  const live = useRef({ tx, notOwner, connectedEnv });
  useEffect(() => {
    live.current = { tx, notOwner, connectedEnv };
  });

  /** The guard, asked by a script: resolves true for "Run anyway". */
  const askGuard = useCallback(
    (sql: string) =>
      new Promise<boolean>((resolve) => {
        guardAsk.current = resolve;
        setGuardSql(sql);
        setPendingDry(false);
        setPendingNoTimeout(false);
        setOverlay("guard");
      }),
    [],
  );

  /** The parameter prompt, asked by a script: the values, or null. */
  const askParams = useCallback(
    (sql: string, count: number) =>
      new Promise<unknown[] | null>((resolve) => {
        paramsAsk.current = resolve;
        setParamSql(sql);
        setPendingDry(false);
        setParamValues(Array(count).fill(""));
        setOverlay("params");
      }),
    [],
  );

  /* A question a script is waiting on that went away some other way — the
     dialog closed by Escape from outside it, a connection lost over it — is a
     "don't run it", never a script left waiting for ever. */
  useEffect(() => {
    if (overlay !== "guard" && guardAsk.current) {
      const answer = guardAsk.current;
      guardAsk.current = null;
      answer(false);
    }
    if (overlay !== "heavy" && heavyAsk.current) {
      const answer = heavyAsk.current;
      heavyAsk.current = null;
      answer(false);
    }
    if (overlay !== "params" && paramsAsk.current) {
      const answer = paramsAsk.current;
      paramsAsk.current = null;
      answer(null);
    }
  }, [overlay]);

  /**
   * Run script: every statement of the editor (or of the selection), in
   * order, each one sent on its own — never the text as one (TN-032).
   *
   * Each statement meets exactly what a Run meets: the guard (asked, and
   * "Don't run it" ends the script), the parameter prompt, the transaction
   * owner rule (TN-035), the audit row and history (the backend's, per call).
   * It stops at the first error, and Cancel stops the running statement and
   * everything after it.
   */
  const runScript = useCallback(async () => {
    if (exportingRef.current)
      return showToast(
        "Wait for the export to finish — it is still reading this result",
      );
    if (writingRef.current)
      return showToast(
        "Wait — the app is writing in its own transaction, and this would run inside it",
      );
    if (!connected || running || scriptBusy.current) return;
    const editorSql = tabs[activeTab]?.sql ?? "";
    const sel = editorSelection.current?.() ?? { start: 0, end: 0 };
    const stmts = scriptStatements(editorSql, sel.start, sel.end, liveEngine);
    if (stmts.length === 0) return;
    scriptBusy.current = true;
    scriptCancel.current = false;
    const steps: ScriptStep[] = stmts.map((st) => ({
      sql: st.text,
      span: { start: st.start, end: st.end },
      status: "pending",
    }));
    const publish = (at: number, done: boolean) =>
      setScript({ steps: steps.map((x) => ({ ...x })), at, done });
    setResultTab("results");
    setChart(null);
    const t0 = Date.now();
    /** The last result with rows, else the last result: what the long-run
     *  notification counts. */
    let shown: QueryResult | undefined;
    try {
      for (let i = 0; i < steps.length; i++) {
        const st = steps[i];
        if (scriptCancel.current) {
          st.status = "cancelled";
          break;
        }
        st.status = "running";
        publish(i, false);
        const { notOwner: owner, connectedEnv: env } = live.current;
        const wrong = endsTransaction(st.sql) ? owner() : null;
        if (wrong) {
          st.status = "error";
          st.error = wrong;
          break;
        }
        if (
          (needsGuard(st.sql, env) || writeReason(st.sql, env)) &&
          !(await askGuard(st.sql))
        ) {
          st.status = "declined";
          break;
        }
        const pc = paramCount(st.sql);
        const params = pc > 0 ? await askParams(st.sql, pc) : undefined;
        if (params === null) {
          st.status = "declined";
          break;
        }
        if (scriptCancel.current) {
          st.status = "cancelled";
          break;
        }
        flashStatement(st.span);
        // `force`: the guard was asked above, for this statement.
        // `quietEnd`: the script reports its end once, below, not per statement.
        const out = await query.run(st.sql, {
          env,
          force: true,
          params,
          keepRows: true,
          quietEnd: true,
          precheck: heavyCheck,
        });
        if (out.kind === "ok") {
          if (
            !shown ||
            out.result.columns.length > 0 ||
            shown.columns.length === 0
          )
            shown = out.result;
          st.status = "ok";
          st.ms = out.result.elapsedMs;
          st.summary = resultSummary(out.result, st.sql);
          const { tx: t } = live.current;
          if (
            endsTransaction(st.sql) &&
            t.inTx &&
            !(await serverInTransaction())
          )
            t.forget();
          continue;
        }
        if (out.kind === "error") {
          st.status = isCancelled(out.message) ? "cancelled" : "error";
          st.error = out.message;
          if (out.connectionLost) noticeLost(out.message);
          break;
        }
        // Blocked (a reset under it) or declined: nothing was sent.
        st.status = out.kind === "declined" ? "declined" : "cancelled";
        break;
      }
      for (const st of steps)
        if (st.status === "pending") st.status = "skipped";
      publish(-1, true);
    } finally {
      scriptBusy.current = false;
      // Once, for the whole script: a long one notifies once when it ends.
      // Stopped by the user (Cancel, Don't run it) is "cancelled".
      const failed = steps.some((s) => s.status === "error");
      const stopped = steps.some(
        (s) => s.status === "cancelled" || s.status === "declined",
      );
      void runEnded({
        kind: "script",
        ms: Date.now() - t0,
        outcome: failed ? "failed" : stopped ? "cancelled" : "ok",
        result: failed || stopped ? undefined : shown,
      });
      void refreshHistory();
    }
  }, [
    connected,
    running,
    tabs,
    activeTab,
    liveEngine,
    query,
    askGuard,
    askParams,
    flashStatement,
    noticeLost,
    refreshHistory,
    showToast,
    runEnded,
    heavyCheck,
  ]);

  /** Dry run: the statement runs and is rolled back, in one backend call. */
  const doDryRun = useCallback(
    () => doRun(false, undefined, undefined, true),
    [doRun],
  );

  /** Run for real what the dry run ran: the normal Run path, guard and all,
   *  with the values it was run with. Never `force`. */
  const runForReal = useCallback(
    () => doRun(false, ranParams, ranSql),
    [doRun, ranParams, ranSql],
  );

  /* ---------------- safe row editing ---------------- */

  const {
    edits,
    stage: stageEdit,
    discard: discardEdits,
    reviewOpen,
    setReviewOpen,
    applying,
    applyError,
    apply: applyRowEdits,
  } = useRowEdits(queryEpoch);

  /** Whether the current result maps back to editable rows of exactly one table. */
  const editability = useMemo(
    // A dry run's rows were rolled back: nothing to edit.
    () =>
      // Nor one whose cells were cut for display: their text is not the data,
      // and an edit would compare against, or keep, the cut text.
      result &&
      result.columns.length > 0 &&
      !result.dryRun &&
      !result.cellsTruncated
        ? analyzeEditability(ranSql, result.columns, catalog)
        : null,
    [result, ranSql, catalog],
  );
  const editTarget = editability?.editable ? editability.target : null;

  /** Apply the staged edits and tell the user what became of them. The hook
   *  owns the transaction; this owns what the rest of the app does after. */
  const applyEdits = useCallback(async () => {
    writingRef.current = true;
    let out: Awaited<ReturnType<typeof applyRowEdits>>;
    try {
      out = await applyRowEdits({ target: editTarget, inTx });
    } finally {
      writingRef.current = false;
    }
    if (out.kind === "error") {
      noticeLost(out.message);
      return;
    }
    if (out.kind === "noop") return;
    void refreshHistory();
    if (out.kind === "staged") {
      showToast(`${out.count} statement(s) staged in your transaction`);
      return; // their transaction, their commit — and no re-read, see below
    }
    showToast(`Applied ${out.count} statement${out.count === 1 ? "" : "s"}`);
    // Re-read so the grid shows what is actually stored. Only safe once the
    // commit has landed: re-reading inside the user's open transaction would
    // show uncommitted rows as though they were.
    // Re-run the statement behind the grid, not the editor's current text,
    // and never with `force`: the editor may hold something else by now.
    // With the values it was run with: a parameterised query used to prompt
    // for its `$1` again here, and leave the grid stale if dismissed.
    void doRun(false, ranParams, ranSql);
  }, [
    applyRowEdits,
    editTarget,
    inTx,
    doRun,
    ranSql,
    ranParams,
    refreshHistory,
    showToast,
    noticeLost,
  ]);

  const doCancel = useCallback(async () => {
    // A script stops here too: the statement running now is cancelled, and
    // none after it starts.
    if (scriptBusy.current) scriptCancel.current = true;
    try {
      await invoke("pg_cancel");
      showToast("Cancel requested");
    } catch (e) {
      showToast(`Cancel error: ${String(e).slice(0, 60)}`);
    }
  }, [showToast]);

  const doBegin = useCallback(async () => {
    const cur = tabs[activeTab];
    if (!cur) return;
    const r = await tx.begin({ tabId: cur.id, tabName: cur.name });
    if (!r.ok && noticeLost(String(r.message))) return;
    showToast(
      r.ok
        ? `Transaction started in ${cur.name}`
        : String(r.message).slice(0, 80),
    );
  }, [tx, showToast, tabs, activeTab, noticeLost]);

  const doCommit = useCallback(async () => {
    const wrong = notOwner();
    if (wrong) return showToast(wrong.slice(0, 90));
    const r = await tx.commit();
    if (!r.ok && noticeLost(String(r.message))) return;
    showToast(
      r.ok ? "COMMIT" : `Commit error: ${String(r.message).slice(0, 70)}`,
    );
  }, [tx, showToast, notOwner, noticeLost]);

  const doRollback = useCallback(async () => {
    const wrong = notOwner();
    if (wrong) return showToast(wrong.slice(0, 90));
    const r = await tx.rollback();
    if (!r.ok && noticeLost(String(r.message))) return;
    showToast(
      r.ok ? "ROLLBACK" : `Rollback error: ${String(r.message).slice(0, 70)}`,
    );
  }, [tx, showToast, notOwner, noticeLost]);

  /* ---------------- .sql files ----------------
     The panels, the paths and the writes are all Rust-side (TAURI-01, see
     lib/sqlfile): a tab holds an opaque handle and the file's name. */

  /** Save the active tab: to its file, or through the panel the first time
   *  (and always for Save As). The tab is then named after the file. */
  const doSave = useCallback(
    async (saveAs = false) => {
      const tab = tabs[activeTab];
      if (!tab) return;
      try {
        const saved = await saveTab(tab, { saveAs });
        if (!saved) return; // cancelled
        markSaved(tab.id, saved, tab.sql);
        showToast(`Saved ${saved.name}`);
      } catch (e) {
        showToast(`Save failed: ${errText(e)}`.slice(0, 120));
      }
    },
    [tabs, activeTab, markSaved, showToast],
  );

  const openedFile = useCallback(
    (file: OpenedFile) => {
      setWelcome(false);
      setPage("explorer");
      const already = openFile(file);
      showToast(
        already ? `${file.name} is already open` : `Opened ${file.name}`,
      );
    },
    [openFile, showToast],
  );

  const doOpenFile = useCallback(async () => {
    try {
      const file = await openSqlFile();
      if (file) openedFile(file);
    } catch (e) {
      showToast(`Open failed: ${errText(e)}`.slice(0, 120));
    }
  }, [openedFile, showToast]);

  // A `.sql` file dropped on the window. Rust reads it from the path the OS
  // gave it and sends the text and a handle; the page names no file.
  const openedFileRef = useRef(openedFile);
  useEffect(() => {
    openedFileRef.current = openedFile;
  }, [openedFile]);
  useEffect(() => {
    const dropped = listen<OpenedFile>(DROPPED_EVENT, (e) =>
      openedFileRef.current(e.payload),
    );
    const failed = listen<string>(DROP_ERROR_EVENT, (e) =>
      showToast(`Open failed: ${e.payload}`.slice(0, 120)),
    );
    return () => {
      void dropped.then((off) => off());
      void failed.then((off) => off());
    };
  }, [showToast]);

  /** Close tab `i`, asking first if that would lose work: a tab whose file
   *  has unsaved changes, or typed text that was never saved anywhere. */
  const requestCloseTab = useCallback(
    async (i: number) => {
      const t = tabs[i];
      if (!t) return;
      const losing = t.dirty && (t.file !== undefined || t.sql.trim() !== "");
      if (losing) {
        // `ask`, not `window.confirm`, for the reason deleteProfile gives.
        const ok = await ask(
          t.file
            ? `${t.name} has unsaved changes. Close it and lose them?`
            : `${t.name} has never been saved. Close it and lose its text?`,
          {
            title: "Close tab",
            kind: "warning",
            okLabel: "Close without saving",
            cancelLabel: "Keep open",
          },
        );
        if (!ok) return;
      }
      // By id, not index: the tabs may have moved while the dialog was up.
      closeTabById(t.id);
    },
    [tabs, closeTabById],
  );

  /** Names of tabs whose file has unsaved changes, for the quit prompt. */
  const dirtyFilesRef = useRef<string[]>([]);
  useEffect(() => {
    dirtyFilesRef.current = tabs
      .filter((t) => t.file && t.dirty)
      .map((t) => t.name);
  }, [tabs]);

  /**
   * Closing the window with a transaction open.
   *
   * Disconnect and profile-switch both prompted; closing the window did not,
   * so ⌘Q or the red button dropped the session and threw away uncommitted
   * work without a word. It is the same decision, reached by a different door,
   * and it deserves the same three-way prompt.
   *
   * `inTx` is read through a ref so the listener is registered once. Re-running
   * this effect on every transaction change would leave a window with no
   * handler for the moment between unlisten and re-listen.
   */
  const inTxRef = useRef(inTx);
  const connectedRef = useRef(connected);
  useEffect(() => {
    connectedRef.current = connected;
  }, [connected]);
  // In an effect, not during render: writing a ref while rendering is the
  // thing that makes a component not re-render when you expect it to, and the
  // compiler lint is right to refuse it.
  useEffect(() => {
    inTxRef.current = inTx;
  }, [inTx]);
  const [closing, setClosing] = useState(false);

  // Draw the page again when the hidden window comes back (see hideWindow).
  useEffect(() => {
    const wake = () => {
      if (!document.hidden)
        document.documentElement.classList.remove("tn-asleep");
    };
    document.addEventListener("visibilitychange", wake);
    window.addEventListener("focus", wake);
    return () => {
      document.removeEventListener("visibilitychange", wake);
      window.removeEventListener("focus", wake);
    };
  }, []);

  useEffect(() => {
    const win = getCurrentWindow();
    const stop = win.onCloseRequested(async (e) => {
      // The open tabs first, before any prompt: whatever is decided below,
      // what is on screen now is what reopens. A pending debounced write
      // would otherwise die with the window.
      await flushTabsRef.current();
      // On a Mac the red X hides the window and the app keeps running, as Mac
      // apps do, so clicking the Dock icon brings it back at once instead of
      // starting cold. Nothing is lost by hiding, so unsaved files need no
      // prompt; ⌘Q still quits. An open transaction is still settled first:
      // it must not sit holding locks in a window nobody can see.
      const keepRunning = isMac();
      // Unsaved .sql files next, in the same prompt-before-quitting path
      // rather than a second one: losing a file's edits is decided before
      // the transaction is.
      const unsaved = dirtyFilesRef.current;
      if (!keepRunning && unsaved.length > 0) {
        const list =
          unsaved.length === 1
            ? unsaved[0]
            : `${unsaved.length} files (${unsaved.slice(0, 3).join(", ")}${unsaved.length > 3 ? ", …" : ""})`;
        // With tabs reopening, the text is not lost, only not in the file.
        const question = restoreOnRef.current
          ? "Quit without saving them to the file? They reopen as unsaved tabs."
          : "Quit and lose them?";
        const ok = await ask(
          `${list} ${unsaved.length === 1 ? "has" : "have"} unsaved changes. ${question}`,
          {
            title: "Unsaved changes",
            kind: "warning",
            okLabel: "Quit without saving",
            cancelLabel: "Keep open",
          },
        );
        if (!ok) {
          e.preventDefault();
          return;
        }
      }
      // The UI flag follows only the Begin button; a transaction opened by
      // typing BEGIN (or joined by an import) closed silently, rolled back.
      const open =
        inTxRef.current ||
        (connectedRef.current &&
          (await invoke<boolean>("pg_in_transaction").catch(() => false)));
      if (!open) {
        if (keepRunning) {
          e.preventDefault();
          await hideWindow();
        }
        return;
      }
      e.preventDefault();
      setClosing(true);
      setOverlay("txPrompt");
    });
    return () => {
      void stop.then((off) => off());
    };
  }, []);

  /** Close for real. `destroy` rather than `close`: `close` would fire
   *  onCloseRequested again and we would prompt about a transaction the user
   *  has just finished deciding. */
  const finishClose = useCallback(async () => {
    setClosing(false);
    setOverlay(null);
    if (isMac()) await hideWindow();
    else await getCurrentWindow().destroy();
  }, []);

  /** The prompts that end the session act for the transaction's own tab. */
  const txOwnerId = tx.owner ? tabOwner(tx.owner.tabId) : undefined;

  const commitAndDisconnect = useCallback(async () => {
    const r = await tx.commit(txOwnerId);
    if (!r.ok) {
      // Still open on the server. Disconnecting now would abandon it silently,
      // so stop and let the user see what happened.
      showToast(`Commit error: ${String(r.message).slice(0, 70)}`);
      setOverlay(null);
      return;
    }
    await reallyDisconnect();
    showToast("Committed & disconnected");
  }, [tx, txOwnerId, reallyDisconnect, showToast]);

  const rollbackAndDisconnect = useCallback(async () => {
    // Best-effort: we are dropping the session either way, and an unreachable
    // server has already rolled it back for us.
    await tx.rollback(txOwnerId);
    tx.forget();
    await reallyDisconnect();
    showToast("Rolled back & disconnected");
  }, [tx, txOwnerId, reallyDisconnect, showToast]);

  /**
   * Run EXPLAIN for the active tab and show it.
   *
   * The hook owns the statement and the plan; this decides what the rest of
   * the app does about it — open the modal (on start, so a slow ANALYZE shows
   * a spinner rather than nothing) and keep the summary for comparison.
   *
   * The result grid is not touched. EXPLAIN runs detached (see useExplain):
   * the backend keeps the last Run's rows, so the grid behind the plan still
   * pages them, and an export in progress can keep reading them.
   */
  const runExplain = useCallback(
    async (override?: unknown) => {
      if (writingRef.current) {
        showToast(
          "Wait — the app is writing in its own transaction, and this would run inside it",
        );
        return;
      }
      const title = tabs[activeTab]?.name ?? "query";
      // SQLite has no plan JSON to draw: its plan is EXPLAIN QUERY PLAN's
      // rows, shown in the grid like any result. Never run, only planned.
      if (connected && liveEngine === "sqlite") {
        const sql = (tabs[activeTab]?.sql ?? "").trim().replace(/;\s*$/, "");
        if (!sql) return;
        await doRun(false, undefined, `EXPLAIN QUERY PLAN ${sql}`);
        return;
      }
      const out = await runExplainRaw({
        sql: tabs[activeTab]?.sql ?? "",
        title,
        connected,
        env: connectedEnv,
        override,
        // Lets the index advisor read column types, so it can tell an
        // indexable expression from one PostgreSQL would refuse to index.
        catalog,
        onStart: () => setOverlay("explain"),
      });
      if (out.kind === "blocked" && out.reason === "guard") {
        showToast(
          "ANALYZE would run this for real — untick it, or run EXPLAIN ANALYZE from the editor to confirm",
        );
      }
      if (out.kind !== "ok") return;
      // Phase 3: keep the last few summaries so two runs can be compared.
      if (out.root) {
        const { summarizePlan } = await import("./lib/intel");
        const summary = summarizePlan(out.root);
        setPlans((ps) =>
          [
            ...ps,
            {
              label: `${title} · ${new Date().toLocaleTimeString()}`,
              summary,
              root: out.root!,
            },
          ].slice(-6),
        );
      }
    },
    [
      tabs,
      activeTab,
      connected,
      connectedEnv,
      liveEngine,
      doRun,
      runExplainRaw,
      catalog,
      showToast,
    ],
  );

  /** Everything the exporters need from the current plan. */
  const exportablePlan = useCallback((): ExportablePlan | null => {
    if (!explain) return null;
    return {
      sql: explain.sql,
      statement: explain.statement,
      options: explainOpts,
      raw: explain.raw,
      nodes: explain.nodes ?? [],
      stats: explain.stats,
    };
  }, [explain, explainOpts]);

  // A plan on screen means `useExplain` has already loaded the exporters, so
  // they are reached synchronously here (see lib/explain-load).
  const renderPlan = (kind: "json" | "txt" | "md", p: ExportablePlan) => {
    const { planToJson, planToMarkdown, planToText } = loadedExplain()!;
    return kind === "json"
      ? planToJson(p)
      : kind === "txt"
        ? planToText(p)
        : planToMarkdown(p);
  };

  const exportPlan = useCallback(
    async (kind: "json" | "txt" | "md") => {
      const p = exportablePlan();
      if (!p) return;
      // A raw TEXT/YAML/XML payload isn't JSON, whatever menu item was clicked —
      // don't hand it a .json extension.
      const { planFilename, rawExtension } = loadedExplain()!;
      const ext = kind === "json" ? rawExtension(p.options) : kind;
      try {
        const path = await saveText(
          planFilename(explain?.title ?? "query", ext),
          renderPlan(kind, p),
          FILTERS[ext],
        );
        if (path) showToast(`Saved ${baseName(path)}`);
      } catch (e) {
        showToast(`Export failed: ${String(e).slice(0, 60)}`);
      }
    },
    [exportablePlan, explain, showToast],
  );

  const copyPlan = useCallback(
    async (kind: "json" | "txt" | "md") => {
      const p = exportablePlan();
      if (!p) return;
      await navigator.clipboard.writeText(renderPlan(kind, p));
      showToast(`Plan ${kind.toUpperCase()} copied`);
    },
    [exportablePlan, showToast],
  );

  /* ---------------- export / chart ---------------- */

  /** Progress of a running file export, or null when none is running. */
  const [exportRun, setExportRun] = useState<{
    written: number;
    total: number;
  } | null>(null);
  /** Set by the Cancel button; read between pages by the export loop. A ref
   *  rather than state because the loop closes over it and must see the change
   *  without being re-created. */
  const cancelExport = useRef(false);

  /**
   * Export the result grid to a file the user picks.
   *
   * Streamed, a page of rows at a time, for the reason described in lib/sql:
   * gathering every row and formatting the whole document in one pass blocked
   * the main thread for as long as it took, and on a large result that read as
   * the app hanging. Each page is a bounded piece of work with an IPC round
   * trip either side of it, so the window keeps painting and can report where
   * it has got to.
   *
   * The save panel comes first. Cancelling now costs nothing, and there is
   * never a moment where the app is busy with nothing on screen to say so.
   */
  const doExport = useCallback(
    async (kind: ExportKind) => {
      setExportMenu(false);
      if (!result || result.columns.length === 0) return;
      const ext = kind === "md" ? "md" : kind;
      const name = `${(tabs[activeTab]?.name ?? "result").replace(/\.sql$/i, "")}-${new Date()
        .toISOString()
        .slice(0, 19)
        .replace(/[:T]/g, "-")}.${ext}`;

      const path = await beginSave(name, FILTERS[ext]);
      if (!path) return; // cancelled before any work was done

      const mode = csvSafe ? "spreadsheet-safe" : "raw";
      const cap = EXPORT_CAPS[kind];
      const total =
        cap === undefined
          ? result.storedRows
          : Math.min(result.storedRows, cap);
      let written = 0;
      cancelExport.current = false;
      setExportRun({ written: 0, total });
      exportingRef.current = true;
      try {
        // The backend formats each page from its store and appends it to the
        // file; rows never come into the page. One call even for an empty
        // result, which still gets its header (and JSON its brackets).
        for (let off = 0; off < Math.max(total, 1); off += 1000) {
          // Checked between pages rather than mid-write: stopping halfway
          // through a chunk would leave the file's last row torn in half, and
          // the whole point of aborting is to leave nothing behind.
          if (cancelExport.current) {
            await abortSave().catch(() => {});
            showToast("Export cancelled — the partial file was removed");
            return;
          }
          const limit = Math.min(1000, total - off);
          const n = await invoke<number>("export_result_page", {
            kind,
            mode,
            offset: off,
            limit,
            total,
          });
          written += n;
          setExportRun({ written, total });
          if (n < limit) break; // the result ended early
        }
        await finishSave();
        showToast(`Saved ${baseName(path)} — ${rowCountNote(written, result)}`);
      } catch (e) {
        // Leave no half-written file behind: it opens and parses and is
        // missing rows, with nothing on its face to say so.
        await abortSave().catch(() => {});
        showToast(`Export failed: ${String(e).slice(0, 60)}`);
      } finally {
        exportingRef.current = false;
        setExportRun(null);
      }
    },
    [result, showToast, tabs, activeTab, csvSafe],
  );

  const doCopyResult = useCallback(
    async (kind: ExportKind) => {
      setExportMenu(false);
      if (!result || result.columns.length === 0) return;
      // The clipboard takes one string or nothing, so this cannot stream — and
      // that is exactly why it is capped. Pasting a hundred thousand rows into
      // something is not a thing anyone does on purpose, and building the
      // string to find out costs the same freeze the file export just lost.
      const cap = Math.min(EXPORT_CAPS[kind] ?? COPY_ROW_CAP, COPY_ROW_CAP);
      const n = Math.min(result.storedRows, cap);
      const mode = csvSafe ? "spreadsheet-safe" : "raw";
      // Formatted by the backend and put on the clipboard there: the text never
      // enters the page, only the count of rows it held.
      const rows = await invoke<number>("copy_result_text", {
        kind,
        mode,
        limit: n,
      });
      showToast(`${kind.toUpperCase()} copied — ${rowCountNote(rows, result)}`);
    },
    [result, showToast, csvSafe],
  );

  const buildChart = useCallback(async () => {
    const pick =
      result && result.storedRows > 0 ? pickChartColumns(result.columns) : null;
    if (!result || !pick) {
      setChart(null);
      return;
    }
    // Summed in the backend over every stored row; only the bars come back.
    const out = await invoke<{ rows: number; bars: ChartDatum[] }>("pg_chart", {
      label: pick.label,
      value: pick.value,
      maxBars: MAX_BARS,
    });
    setChart({
      title: chartTitle(result.columns, pick),
      sub: chartSubtitle(
        out.rows,
        result.totalRows,
        result.totalKnown !== false,
      ),
      data: out.bars,
    });
  }, [result]);

  const pickResultTab = useCallback(
    (t: ResultTab) => {
      setResultTab(t);
      if (t === "chart" && !chart) void buildChart();
    },
    [chart, buildChart],
  );

  /* ---------------- splitter / shortcuts / palette ---------------- */

  const onSplitStart = useCallback(
    (e: React.MouseEvent) => {
      dragRef.current = { y: e.clientY, h: editorH };
      document.body.style.cursor = "row-resize";
    },
    [editorH],
  );

  useEffect(() => {
    const move = (e: MouseEvent) => {
      if (!dragRef.current) return;
      setEditorH(
        Math.max(
          120,
          Math.min(480, dragRef.current.h + (e.clientY - dragRef.current.y)),
        ),
      );
    };
    const up = () => {
      dragRef.current = null;
      document.body.style.cursor = "";
    };
    document.addEventListener("mousemove", move);
    document.addEventListener("mouseup", up);
    return () => {
      document.removeEventListener("mousemove", move);
      document.removeEventListener("mouseup", up);
    };
  }, []);

  // Sidebar width drag
  useEffect(() => {
    const move = (e: MouseEvent) => {
      if (!sidebarDragRef.current) return;
      const w =
        sidebarDragRef.current.w + (e.clientX - sidebarDragRef.current.x);
      setSidebarWidth(Math.max(200, Math.min(480, w)));
    };
    const up = () => {
      sidebarDragRef.current = null;
      document.body.style.cursor = "";
    };
    document.addEventListener("mousemove", move);
    document.addEventListener("mouseup", up);
    return () => {
      document.removeEventListener("mousemove", move);
      document.removeEventListener("mouseup", up);
    };
  }, []);

  // Explorer: clicking it while it shows collapses the sidebar, otherwise it
  // brings the editor and the sidebar back. A page: clicking it opens it, and
  // clicking it again goes back to the editor.
  const handleRailView = useCallback(
    (v: RailView) => {
      if (v === "explorer") {
        if (page === "explorer" && !sidebarCollapsed) setSidebarCollapsed(true);
        else {
          setPage("explorer");
          setSidebarCollapsed(false);
        }
      } else setPage(page === v ? "explorer" : v);
    },
    [page, sidebarCollapsed],
  );

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      const mod = e.metaKey || e.ctrlKey;
      const tag = (e.target as HTMLElement | null)?.tagName ?? "";
      const typing = tag === "INPUT" || tag === "TEXTAREA" || tag === "SELECT";
      // What was pressed is decided by lib/shortcuts; this only says what each
      // one does. Adding a binding here without adding it there would make the
      // cheatsheet lie, which is the bug this arrangement exists to prevent.
      switch (matchShortcut(e, mod, typing)) {
        case "run":
          e.preventDefault();
          void doRun();
          break;
        case "runScript":
          e.preventDefault();
          void runScript();
          break;
        case "format":
          e.preventDefault();
          doFormat();
          break;
        case "theme":
          e.preventDefault();
          void applyTheme(theme === "dark" ? "light" : "dark");
          break;
        case "openConnection":
          e.preventDefault();
          setOverlay("connEditor");
          break;
        case "toggleExplorer":
          e.preventDefault();
          setSidebarCollapsed((v) => !v);
          break;
        case "palette":
          e.preventDefault();
          setPaletteQ("");
          setPaletteIdx(0);
          setOverlay("palette");
          break;
        case "search":
          // Only useful against a live server: the search reads pg_catalog.
          e.preventDefault();
          if (connected) {
            search.reset();
            setOverlay("search");
          }
          break;
        case "newTab":
          e.preventDefault();
          newTab();
          break;
        case "save":
          e.preventDefault();
          void doSave(false);
          break;
        case "saveAs":
          e.preventDefault();
          void doSave(true);
          break;
        case "openFile":
          e.preventDefault();
          void doOpenFile();
          break;
        case "renameTab": {
          // Only where a tab is what F2 would mean: the tab bar or the
          // editor. The result grid has its own F2 (edit a cell).
          const el = e.target as HTMLElement | null;
          // Not from the rename field itself: that tab is already being renamed.
          const here =
            (!!el?.closest?.(".qtabs") && tag !== "INPUT") ||
            el?.getAttribute?.("aria-label") === "SQL editor";
          const cur = tabs[activeTab];
          if (here && cur && !overlay) {
            e.preventDefault();
            setRenaming(cur.id);
          }
          break;
        }
        case "copyCell": {
          // Deliberately no preventDefault: with a real selection this must
          // stay the browser's own copy.
          const noSel =
            !window.getSelection || String(window.getSelection()) === "";
          if (copyable.current !== null && noSel) {
            navigator.clipboard.writeText(copyable.current).catch(() => {});
            showToast(`Copied cell: ${copyable.current.slice(0, 48)}`);
          }
          break;
        }
        case "cheatsheet":
          e.preventDefault();
          setOverlay("cheatsheet");
          break;
        case "assistant":
          e.preventDefault();
          setAssistantOpen((v) => !v);
          break;
        case "escape":
          // Overlay handles Escape itself and stops propagation, so this arm
          // rarely runs for a dialog. It stays because the other two cases
          // have no other owner: cancelling a running query, and closing the
          // connection and export menus, which are not overlays.
          if (overlay) {
            // Not while the app is writing. With focus outside the dialog —
            // a click on the backdrop moves it to the page — this arm does
            // run, and it closed the import while its inserts carried on with
            // no progress and no Cancel button.
            if (!writingRef.current) setOverlay(null);
          } else if (page !== "explorer") setPage("explorer");
          else if (running) void doCancel();
          else {
            setConnMenu(false);
            setExportMenu(false);
          }
          break;
      }
    };
    document.addEventListener("keydown", onKey);
    return () => document.removeEventListener("keydown", onKey);
  }, [
    doRun,
    runScript,
    newTab,
    overlay,
    page,
    running,
    doCancel,
    showToast,
    doFormat,
    applyTheme,
    theme,
    connected,
    search,
    doSave,
    doOpenFile,
    tabs,
    activeTab,
  ]);

  /**
   * Everything the palette can do.
   *
   * A `useMemo`, not a `useCallback` called from the JSX. It was the latter,
   * which meant the memo did nothing: the list was rebuilt on every render of
   * App — and App re-renders once a second while a transaction is open. The
   * loop below walks every object in every loaded schema, twice, so on a
   * database with thousands of relations that was thousands of allocations a
   * second to draw a list nobody had opened.
   */
  const paletteItems = useMemo<PaletteItem[]>(() => {
    // A PostgreSQL-only command is not offered on a session of another
    // engine: it would open a panel that can only fail.
    const lacks = (f: Feature) =>
      connected && unsupported(liveEngine, f) !== null;
    const items: PaletteItem[] = [
      {
        icon: "▶",
        label: "Run query",
        type: "Action",
        kbd: kbd("mod", "enter"),
        exec: () => doRun(),
      },
      {
        icon: "▶",
        label: "Run script (every statement, in order)",
        type: "Action",
        kbd: kbd("mod", "shift", "enter"),
        exec: () => void runScript(),
      },
      ...(connected && liveEngine === "postgres"
        ? [
            {
              icon: "▶",
              label: "Run without timeout",
              type: "Action",
              exec: () => void doRun(false, undefined, undefined, false, true),
            } as PaletteItem,
          ]
        : []),
      {
        icon: "⧉",
        label: "Format SQL",
        type: "Action",
        kbd: kbd("mod", "shift", "F"),
        exec: doFormat,
      },
      {
        icon: "✎",
        label: "Save current query as snippet",
        type: "Action",
        exec: saveSnippet,
      },
      {
        icon: "＋",
        label: "New query tab",
        type: "Action",
        kbd: kbd("mod", "T"),
        exec: newTab,
      },
      {
        icon: "⇩",
        label: "Save",
        type: "Action",
        kbd: kbd("mod", "S"),
        exec: () => doSave(false),
      },
      {
        icon: "⇩",
        label: "Save As…",
        type: "Action",
        kbd: kbd("mod", "shift", "S"),
        exec: () => doSave(true),
      },
      {
        icon: "⇧",
        label: "Open SQL file…",
        type: "Action",
        kbd: kbd("mod", "shift", "O"),
        exec: doOpenFile,
      },
      ...(tabs[activeTab]
        ? [
            {
              icon: "✎",
              label: "Rename tab",
              type: "Action",
              kbd: "F2",
              exec: () => setRenaming(tabs[activeTab].id),
            } as PaletteItem,
          ]
        : []),
      {
        icon: "◐",
        label: "Toggle theme",
        type: "Action",
        kbd: kbd("mod", "shift", "L"),
        exec: () => applyTheme(theme === "dark" ? "light" : "dark"),
      },
      {
        icon: "⛁",
        label: "Open connection…",
        type: "Action",
        kbd: kbd("mod", "O"),
        exec: () => setOverlay("connEditor"),
      },
      // Works with no connection at all: the plan came from somewhere else.
      {
        icon: "📋",
        label: "Analyze a pasted plan…",
        type: "Action",
        exec: () => setOverlay("pastePlan"),
      },
      {
        icon: "＋",
        label: "New connection…",
        type: "Action",
        exec: newProfile,
      },
      {
        icon: "⌥",
        label: "Show EXPLAIN plan",
        type: "Action",
        exec: () => runExplain(),
      },
      ...(lacks("csvImport")
        ? []
        : [
            {
              icon: "⤓",
              label: "Import CSV…",
              type: "Action",
              exec: () => setOverlay("import"),
            } as PaletteItem,
          ]),
      {
        icon: "⌕",
        label: "Find usages & rename…",
        type: "Action",
        exec: () => openIntel("usages"),
      },
      ...(lacks("schemaCompare")
        ? []
        : [
            {
              icon: "⇄",
              label: "Compare schemas…",
              type: "Action",
              exec: () => openIntel("diff"),
            } as PaletteItem,
          ]),
      ...(lacks("planCompare")
        ? []
        : [
            {
              icon: "◫",
              label: "Compare EXPLAIN plans…",
              type: "Action",
              exec: () => openIntel("plans"),
            } as PaletteItem,
          ]),
      {
        icon: "↺",
        label: "Show query history",
        type: "Action",
        exec: () => setPage("history"),
      },
      {
        icon: "★",
        label: "Show saved queries",
        type: "Action",
        exec: () => setPage("saved"),
      },
      {
        icon: "⚙",
        label: "Open settings",
        type: "Action",
        exec: () => setOverlay("settings"),
      },
      {
        icon: "◈",
        label: "About TupleNest",
        type: "Action",
        exec: () => setOverlay("about"),
      },
    ];

    /** Needs a live server: every one of these reads the catalog or the
     *  session. Offline they would open and immediately fail. */
    const live: PaletteItem[] = !connected
      ? []
      : [
          {
            icon: "⌕",
            label: "Find anything (all schemas)…",
            type: "Action",
            kbd: kbd("mod", "P"),
            exec: () => setOverlay("search"),
          },
          ...(lacks("health")
            ? []
            : [
                {
                  icon: "◱",
                  label: "Index health (unused & recoverable)…",
                  type: "Action",
                  exec: () => loadHealth("indexes"),
                } as PaletteItem,
              ]),
          ...(lacks("health")
            ? []
            : [
                {
                  icon: "☰",
                  label: "Vacuum & bloat…",
                  type: "Action",
                  exec: () => loadHealth("tables"),
                } as PaletteItem,
              ]),
          ...(lacks("health")
            ? []
            : [
                {
                  icon: "⏱",
                  label: "Top queries…",
                  type: "Action",
                  exec: () => loadHealth("queries"),
                } as PaletteItem,
              ]),
          ...(lacks("monitor")
            ? []
            : [
                {
                  icon: "📊",
                  label: "Server monitor (sessions & locks)",
                  type: "Action",
                  exec: () => setOverlay("monitor"),
                } as PaletteItem,
              ]),
          {
            icon: "◫",
            label: "ER diagram (relationships)",
            type: "Action",
            exec: () => setOverlay("diagram"),
          },
          {
            icon: "▤",
            label: "Export data dictionary…",
            type: "Action",
            exec: () => openDictionary(null),
          },
          // The log only records statements run against prod and staging.
          ...(connectedEnv === "prod" || connectedEnv === "staging"
            ? [
                {
                  icon: "🛡",
                  label: "Audit log",
                  type: "Action",
                  exec: () => setOverlay("audit"),
                } as PaletteItem,
              ]
            : []),
          {
            icon: "⏻",
            label: "Disconnect current session",
            type: "Action",
            exec: doDisconnect,
          },
          ...(inTx
            ? [
                {
                  icon: "✓",
                  label: "Commit transaction",
                  type: "Action",
                  exec: doCommit,
                } as PaletteItem,
                {
                  icon: "↩",
                  label: "Rollback transaction",
                  type: "Action",
                  exec: doRollback,
                } as PaletteItem,
              ]
            : [
                {
                  icon: "▣",
                  label: "Begin transaction",
                  type: "Action",
                  exec: doBegin,
                } as PaletteItem,
              ]),
        ];

    const connections: PaletteItem[] = saved.map((c) => ({
      icon: "⇄",
      label: `Connect to ${c.name}`,
      type: "Connection",
      exec: () => selectProfile(c),
    }));

    const catalogItems: PaletteItem[] = Object.entries(objects).flatMap(
      ([schema, objs]) =>
        objs.flatMap((o): PaletteItem[] => [
          {
            icon: o.kind === "view" || o.kind === "matview" ? "V" : "T",
            label: `${schema}.${o.name}`,
            type: "Table",
            exec: () => insertSelect(schema, o.name),
          },
          {
            icon: "▤",
            label: `Describe ${schema}.${o.name}`,
            type: "Table",
            exec: () => describeObject(schema, o.name),
          },
        ]),
    );

    const snippetItems: PaletteItem[] = snippets.map((sn) => ({
      icon: "✎",
      label: sn.name,
      type: "Snippet",
      exec: () => {
        setActiveSql(sn.body);
        showToast(`Inserted snippet "${sn.name}"`);
      },
    }));

    const recent: PaletteItem[] = historyItems
      .slice(0, 6)
      .filter((h): h is typeof h & { sqlText: string } => !!h.sqlText)
      .map((h) => ({
        icon: "↺",
        label: h.sqlText.slice(0, 70),
        type: "Recent",
        exec: () => setActiveSql(h.sqlText),
      }));

    return [
      ...items,
      ...pageCommands(setPage, lacks),
      ...live,
      ...connections,
      ...catalogItems,
      ...snippetItems,
      ...recent,
    ];
  }, [
    doRun,
    runScript,
    doFormat,
    saveSnippet,
    newTab,
    doSave,
    doOpenFile,
    tabs,
    activeTab,
    applyTheme,
    theme,
    newProfile,
    runExplain,
    openIntel,
    connected,
    connectedEnv,
    liveEngine,
    inTx,
    doDisconnect,
    doBegin,
    doCommit,
    doRollback,
    saved,
    selectProfile,
    objects,
    insertSelect,
    describeObject,
    snippets,
    historyItems,
    setActiveSql,
    showToast,
    loadHealth,
    openDictionary,
  ]);

  /* ---------------- render ---------------- */

  const isProd = connected && connectedEnv === "prod";
  // What the bars call the connection. While a session is live that is the
  // session's own target: the form (`profileId`, `host`, `tlsMode`, …) is
  // rewritten as soon as another profile is opened for editing, and the bars
  // then named a database the queries were not going to.
  const liveId = connected && connectedTo ? connectedTo.profileId : profileId;
  const liveUser = connected && connectedTo ? connectedTo.username : username;
  const liveHost = connected && connectedTo ? connectedTo.host : host;
  const livePort = connected && connectedTo ? connectedTo.port : port;
  const liveTls = connected && connectedTo ? connectedTo.tlsMode : tlsMode;
  const liveProfile = saved.find((c) => c.id === liveId) ?? null;
  // A SQLite session is named by its file; there is no user or host.
  const liveFile =
    liveEngine === "sqlite"
      ? connected && connectedTo
        ? connectedTo.database
        : database
      : null;
  const liveLabel =
    liveFile !== null ? fileName(liveFile) : `${liveUser || "?"}@${liveHost}`;
  const liveTarget =
    liveFile !== null
      ? liveFile
      : liveHost
        ? `${liveUser || "?"}@${liveHost}:${livePort}`
        : "";
  const pageCtx = useMemo<AppPageContext>(
    () => ({
      live: connected,
      engine: liveEngine,
      env: connected ? connectedEnv : null,
      liveProfile: connected ? liveProfile : null,
      saved,
      snippets,
      currentSql,
      toast: showToast,
    }),
    [
      connected,
      liveEngine,
      connectedEnv,
      liveProfile,
      saved,
      snippets,
      currentSql,
      showToast,
    ],
  );
  // HUD design: two-state label — live when connected, cached otherwise.
  const explorerSource: "live" | "cached" | "—" =
    connected && !metaCached
      ? "live"
      : schemas !== null || metaCached
        ? "cached"
        : "—";

  /* ---------------- auto-update ---------------- */

  // Held so the toast's "Update" button installs the very update we found,
  // rather than re-checking and racing.
  const pendingUpdate = useRef<Update | null>(null);
  const [updating, setUpdating] = useState(false);

  useEffect(() => {
    let cancelled = false;
    // Not during start-up: the check is a TLS round trip to GitHub, and the
    // window has better things to do in its first seconds than wait on it.
    const timer = setTimeout(
      () =>
        void (async () => {
          try {
            const up = await check();
            if (!up || cancelled) return;
            // Anti-rollback floor (UPD-01): refuse an update advertised below the
            // compiled-in minimum, so an honestly-advertised downgrade to a known
            // bad line is never offered. Not a full defense — see lib/version.ts.
            if (!meetsUpdateFloor(up.version)) return;
            pendingUpdate.current = up;
            setUpdateInfo({ version: up.version, notes: up.body ?? "" });
          } catch {
            // No endpoint configured, offline, or a dev build — never bother the
            // user about a failed update check.
          }
        })(),
      UPDATE_CHECK_DELAY_MS,
    );
    return () => {
      cancelled = true;
      clearTimeout(timer);
    };
  }, []);

  /** "Check for updates" in About. Unlike the quiet check at start-up, this
   *  one was asked for, so it always says what it found. */
  const checkForUpdates = useCallback(async () => {
    try {
      const up = await check();
      if (!up || !meetsUpdateFloor(up.version)) {
        showToast("TupleNest is up to date");
        return;
      }
      pendingUpdate.current = up;
      setUpdateInfo({ version: up.version, notes: up.body ?? "" });
    } catch (e) {
      // The updater's own text ("Could not fetch a valid release JSON from the
      // remote") means GitHub had no latest.json to give: offline, or no
      // stable release published yet (pre-releases are never "latest").
      const why = /release JSON|404|not found/i.test(errText(e))
        ? "no update information was found on GitHub"
        : errText(e).slice(0, 80);
      showToast(
        `Could not check for updates: ${why}. New versions are also on the Releases page.`,
      );
    }
  }, [showToast]);

  const installUpdate = useCallback(async () => {
    const up = pendingUpdate.current;
    if (!up) return;
    if (await transactionOpen()) {
      showToast("Commit or roll back your transaction before updating");
      return;
    }
    setUpdating(true);
    try {
      showToast("Downloading update…");
      await up.downloadAndInstall();
      await relaunch();
    } catch (e) {
      setUpdating(false);
      showToast(`Update failed: ${String(e).slice(0, 60)}`);
    }
  }, [transactionOpen, showToast]);

  return (
    <div
      className={`shell ${connected ? `env-frame env-${connectedEnv ?? "dev"}` : ""}`}
    >
      {connected && <div className="env-glow" aria-hidden />}
      <Titlebar
        theme={theme}
        connected={connected}
        activeName={
          liveProfile?.name ??
          (connected ? liveLabel : profileName || "No connection")
        }
        activeUserHost={liveTarget}
        activeEnv={connected ? (connectedEnv ?? "dev") : environment}
        activeEngine={liveEngine}
        readOnly={connected && !!connectedTo?.readOnly}
        saved={saved}
        activeId={liveId}
        connMenu={connMenu}
        onToggleConnMenu={() => setConnMenu((v) => !v)}
        onSelectProfile={selectProfile}
        onNewConnection={newProfile}
        onToggleSidebar={() => setSidebarCollapsed((v) => !v)}
        sidebarCollapsed={sidebarCollapsed}
        onOpenPalette={() => {
          setPaletteQ("");
          setPaletteIdx(0);
          setOverlay("palette");
        }}
        onToggleTheme={() => applyTheme(theme === "dark" ? "light" : "dark")}
        onOpenSettings={() => setOverlay("settings")}
        assistantOpen={assistantOpen}
        onToggleAssistant={() => setAssistantOpen((v) => !v)}
      />
      {isProd && (
        <div className="prod-banner">
          ⚠ PRODUCTION — changes are live. Query text is excluded from history.
        </div>
      )}
      <div className="body">
        <ActivityRail
          view={page}
          collapsed={sidebarCollapsed}
          connected={connected}
          onView={handleRailView}
          onMonitor={() => setOverlay("monitor")}
          monitorUnavailable={
            connected ? unsupported(liveEngine, "monitor") : null
          }
          onPastePlan={() => setOverlay("pastePlan")}
          onDiagram={() => setOverlay("diagram")}
          onAudit={() => setOverlay("audit")}
          onSettings={() => setOverlay("settings")}
          onPage={(next) =>
            setPage((cur) => (cur === next ? "explorer" : next))
          }
        />
        <aside
          className={`sidebar ${sidebarCollapsed ? "collapsed" : ""}`}
          style={{ width: sidebarCollapsed ? 0 : sidebarWidth }}
        >
          <SavedList
            saved={saved}
            activeId={liveId}
            connected={connected}
            onLoad={editProfile}
            onNew={newProfile}
            onDelete={doDeleteProfile}
          />
          <div className="side-sep" />
          <ExplorerTree
            schemas={schemas}
            loadError={schemasError}
            onRetry={afterConnect}
            metaCached={metaCached}
            connected={connected}
            open={openNodes}
            onToggle={toggleNode}
            objects={objects}
            columns={columns}
            indexes={indexes}
            constraints={constraints}
            partitions={partitions}
            types={types}
            routines={routines}
            onInsertSelect={insertSelect}
            onDescribe={describeObject}
            onDetails={showDetails}
            onPartitions={showPartitions}
            onDictionary={connected ? openDictionary : undefined}
            onConnect={saved.length ? () => setConnMenu(true) : newProfile}
          />
        </aside>
        {!sidebarCollapsed && (
          <div
            className="sidebar-resize"
            title="Drag to resize"
            onMouseDown={(e) => {
              sidebarDragRef.current = { x: e.clientX, w: sidebarWidth };
              document.body.style.cursor = "col-resize";
            }}
          />
        )}
        {isRegistryPage(page) && (
          <PageHost
            page={page}
            ctx={pageCtx}
            onClose={() => setPage("explorer")}
          />
        )}
        {/* Hidden rather than unmounted while a page is up: the editor keeps
            its scroll, selection and undo history for the way back. */}
        <main className="main-col" hidden={page !== "explorer"}>
          <TabsBar
            tabs={tabs}
            active={activeTab}
            onSelect={(i) => {
              setWelcome(false);
              setActiveTab(i);
            }}
            onClose={(i) => void requestCloseTab(i)}
            onNew={() => newTab()}
            renaming={renaming}
            onRenameStart={(i) => {
              const t = tabs[i];
              if (t) setRenaming(t.id);
            }}
            onRename={renameTab}
            onRenameEnd={() => setRenaming(null)}
          />
          {showWelcome ? (
            <Welcome saved={saved} onNew={newProfile} onOpen={editProfile} />
          ) : tabs.length === 0 ? (
            <div className="onboard">
              <div className="card">
                <div className="onboard-glyph">
                  <BrandMark size={32} />
                </div>
                <div className="big">No query open</div>
                <p>
                  Open a new query tab, pick a table from the Explorer to insert
                  a select, or jump anywhere with the command palette.
                </p>
                <div className="row">
                  {/* Not `onClick={newTab}` — that hands the MouseEvent to
                      newTab as its init options. */}
                  <button className="btn primary" onClick={() => newTab()}>
                    New query <span className="kbd">{kbd("mod", "T")}</span>
                  </button>
                  <button className="btn" onClick={() => setOverlay("palette")}>
                    Command palette{" "}
                    <span className="kbd">{kbd("mod", "K")}</span>
                  </button>
                </div>
              </div>
            </div>
          ) : (
            <QueryPanel
              tabId={tabs[activeTab] ? queryTabId(tabs[activeTab]) : undefined}
              sql={currentSql}
              onSqlChange={(s) => setActiveSql(s)}
              connected={connected}
              running={running || (!!script && !script.done)}
              inTx={inTx}
              editorH={editorH}
              onSplitStart={onSplitStart}
              status={script ? scriptLine(script) : query.status}
              script={script}
              selectionRef={editorSelection}
              flash={flash}
              onRunScript={() => void runScript()}
              onRunNoTimeout={
                connected && liveEngine === "postgres"
                  ? () => void doRun(false, undefined, undefined, false, true)
                  : undefined
              }
              result={result}
              lastError={lastError}
              onFix={fixWithAssistant}
              ranSql={ranSql}
              onAskPlan={
                plansAllowed ? (plan) => askAboutPlan(plan, ranSql) : undefined
              }
              onAskResult={resultShapeAllowed ? askAboutResult : undefined}
              queryEpoch={queryEpoch}
              resultTab={resultTab}
              onResultTab={pickResultTab}
              onRun={() => doRun()}
              onDryRun={
                connected && !connectedTo?.readOnly && dryRunVerb(currentSql)
                  ? doDryRun
                  : undefined
              }
              onRunForReal={runForReal}
              onCancel={doCancel}
              onBegin={doBegin}
              onCommit={doCommit}
              onRollback={doRollback}
              onExplain={runExplain}
              onFormat={doFormat}
              exportMenu={exportMenu}
              onToggleExport={() => setExportMenu((v) => !v)}
              onExport={doExport}
              onCopyResult={doCopyResult}
              csvSafe={csvSafe}
              onCsvSafe={setCsvSafe}
              chart={chart}
              onInspect={(t, col) => {
                setInspectText(t);
                setInspectCol(col);
                setOverlay("inspect");
              }}
              onCopyable={(v) => {
                copyable.current = v;
              }}
              onToast={showToast}
              onVisibleRows={(a, b) =>
                // `totalRows`, not `storedRows`. The grid keeps the first
                // 20,000; the query may have matched five million. Counting
                // "of 20,000" turns the cap into the answer and hides that
                // there is anything else — the one number a person reads to
                // decide whether they have seen it all.
                setRowsInfo(
                  result
                    ? `rows ${a.toLocaleString()}–${b.toLocaleString()} of ${rowCountNote(result.storedRows, result)}`
                    : "",
                )
              }
              catalog={catalog}
              onPrefetchTables={prefetchTables}
              onPrefetchSchema={prefetchSchemaObjects}
              editTarget={editTarget}
              editReason={
                editability && !editability.editable ? editability.reason : null
              }
              edits={edits}
              onStageEdit={stageEdit}
              onReviewEdits={() => setReviewOpen(true)}
              onDiscardEdits={discardEdits}
              history={{
                items: historyItems,
                search: historySearch,
                onSearch: setHistorySearch,
                onClear: async () => {
                  await clearHistory();
                  showToast("Cleared history — favorites kept");
                },
                onToggleFavorite: (h) =>
                  toggleHistoryFavorite(h.id, !h.favorite),
                onLoad: (sql) => {
                  setActiveSql(sql);
                  showToast("Loaded into editor");
                },
              }}
            />
          )}
        </main>
        {page === "history" && (
          <HistoryPage
            items={historyItems}
            search={historySearch}
            onSearch={setHistorySearch}
            connectionKey={
              connected && connectedTo ? sessionKey(connectedTo) : null
            }
            onClear={async () => {
              await clearHistory();
              showToast("Cleared history — favorites kept");
            }}
            onToggleFavorite={(h) => toggleHistoryFavorite(h.id, !h.favorite)}
            onOpen={(sql) => {
              setActiveSql(sql);
              setPage("explorer");
              showToast("Loaded into editor");
            }}
            onSave={saveSnippetFrom}
            onClose={() => setPage("explorer")}
          />
        )}
        {page === "saved" && (
          <SavedPage
            items={snippets}
            onOpen={(sn) => {
              setActiveSql(sn.body);
              setPage("explorer");
              showToast(`Inserted snippet "${sn.name}"`);
            }}
            onNew={() => {
              newTab();
              setPage("explorer");
            }}
            onClose={() => setPage("explorer")}
          />
        )}
        {assistantOpen && (
          <AssistantPanel
            sql={currentSql}
            env={connected ? (connectedEnv ?? "dev") : null}
            request={assistantReq}
            reloadKey={assistantReload}
            onInsert={insertFromAssistant}
            onApply={applyFromAssistant}
            onOpenSettings={() => {
              setSettingsAssistant(true);
              setOverlay("settings");
            }}
            onClose={() => setAssistantOpen(false)}
            onToast={showToast}
          />
        )}
      </div>
      <StatusBar
        engine={liveEngine}
        connected={connected}
        isProd={isProd}
        connName={liveProfile?.name ?? liveLabel}
        tlsMode={liveTls}
        explorerSource={explorerSource}
        rowsInfo={result && result.columns.length > 0 ? rowsInfo : ""}
        txOpenSince={txOpenSince}
        serverVersion={serverVersion}
        osLabel={info?.os ?? ""}
        buildLabel={buildLabel()}
      />

      {/* The live region stays mounted and only its text changes: screen readers
          often skip a region that appears already holding its message. */}
      <div role="status" aria-live="polite" className="toast-live">
        {toast && <div className="toast">{toast}</div>}
      </div>

      {/* Query outcomes get a region of their own, separate from the toast: the
          grid appearing says nothing to a screen reader, and a toast can be
          replaced before it is read. Keyed by run, so a second "42 rows" is a
          new node and is announced again rather than ignored as unchanged. */}
      <div
        role="status"
        aria-live="polite"
        aria-atomic="true"
        aria-label="Query result"
        className="sr-only"
      >
        {query.announcement && (
          <span key={query.announcement.n}>{query.announcement.text}</span>
        )}
      </div>

      {/* A running export gets its own persistent strip rather than the toast:
          it lasts longer than a toast should, and it needs a way out. */}
      {exportRun && (
        <div className="export-progress" role="status" aria-live="polite">
          <div className="ep-bar">
            <div
              className="ep-fill"
              style={{
                width: `${exportRun.total > 0 ? Math.round((exportRun.written / exportRun.total) * 100) : 0}%`,
              }}
            />
          </div>
          <span className="ep-text">
            Exporting {exportRun.written.toLocaleString()} of{" "}
            {exportRun.total.toLocaleString()} rows
          </span>
          {/* "Cancel export", not "Cancel": the toolbar already has a Cancel,
              for the running query, and two of them is a coin toss. */}
          <button
            className="btn xs"
            aria-label="Cancel export"
            onClick={() => (cancelExport.current = true)}
          >
            Cancel
          </button>
        </div>
      )}

      {overlay === "palette" && (
        <Palette
          items={paletteItems}
          q={paletteQ}
          idx={paletteIdx}
          onQ={setPaletteQ}
          onIdx={setPaletteIdx}
          onPick={(it) => {
            setOverlay(null);
            // Nearly everything here acts on the editor, so it comes back
            // into view first; the page commands below set their page after.
            setPage("explorer");
            void it.exec();
          }}
          onAsk={(text) => {
            setAssistantOpen(true);
            setAssistantReq((r) => ({
              n: (r?.n ?? 0) + 1,
              action: "chat",
              sql: currentSql,
              draft: text,
            }));
          }}
          onClose={() => setOverlay(null)}
        />
      )}
      {overlay === "connEditor" && (
        <ConnectionForm
          engine={engine}
          onEngine={form.chooseEngine}
          createFile={form.createFile}
          onCreateFile={(v) => form.set("createFile", v)}
          onChooseFile={async () => {
            try {
              // The native panel runs in the backend; only the chosen path
              // comes back. A new file is picked with the save panel.
              const path = await invoke<string | null>("sqlite_choose_file", {
                create: form.createFile,
              });
              if (path) form.set("database", path);
            } catch (e) {
              setStatus(`Could not open the file chooser: ${errText(e)}`);
            }
          }}
          isEdit={profileId !== null}
          profileName={profileName}
          environment={environment}
          readOnly={form.readOnly}
          host={host}
          port={port}
          database={database}
          username={username}
          password={password}
          hasSecret={secretRef !== null}
          tlsMode={tlsMode}
          tlsCaPath={tlsCaPath}
          connected={connected}
          status={status}
          stages={stages}
          testing={testing}
          testSummary={testSummary}
          sshEnabled={sshEnabled}
          sshHost={sshHost}
          sshPort={sshPort}
          sshUser={sshUser}
          sshKeyPath={sshKeyPath}
          sshFingerprint={sshFingerprint}
          sshPassphrase={sshPassphrase}
          hasSshPassphrase={sshPassphraseRef !== null}
          onSshPassphrase={(v) => form.set("sshPassphrase", v)}
          onSshEnabled={(v) => form.set("sshEnabled", v)}
          onSshHost={(v) => form.set("sshHost", v)}
          onSshPort={(v) => form.set("sshPort", v)}
          onSshUser={(v) => form.set("sshUser", v)}
          onSshKeyPath={(v) => form.set("sshKeyPath", v)}
          onSshFingerprint={(v) => form.set("sshFingerprint", v)}
          onProfileName={(v) => form.set("profileName", v)}
          onEnvironment={(v) => form.set("environment", v)}
          onReadOnly={(v) => form.set("readOnly", v)}
          statementTimeoutSec={form.statementTimeoutSec}
          onStatementTimeoutSec={(v) => form.set("statementTimeoutSec", v)}
          onHost={(v) => form.set("host", v)}
          onPort={(v) => form.set("port", v)}
          onDatabase={(v) => form.set("database", v)}
          onUsername={(v) => form.set("username", v)}
          onPassword={(v) => form.set("password", v)}
          onTlsMode={(v) => form.set("tlsMode", v)}
          onTlsCaPath={(v) => form.set("tlsCaPath", v)}
          onSave={doSaveProfile}
          onTest={doTest}
          onSaveConnect={saveAndConnect}
          onClose={() => setOverlay(null)}
        />
      )}
      {overlay === "txPrompt" && (
        <TxPrompt
          closing={closing}
          onCommit={async () => {
            await commitAndDisconnect();
            if (closing) await finishClose();
          }}
          onRollback={async () => {
            await rollbackAndDisconnect();
            if (closing) await finishClose();
          }}
          onStay={() => {
            setClosing(false);
            setOverlay(null);
          }}
        />
      )}
      {overlay === "import" && (
        <ImportModal
          schemas={schemas ?? ["public"]}
          env={connectedEnv}
          inTx={inTx}
          onBusy={(b) => (writingRef.current = b)}
          onError={(m) => void noticeLost(m)}
          onDone={(m) => {
            showToast(m);
            // An import can create a table, so the catalog has to be re-read —
            // not merely dropped. `resetExplorer` alone leaves `schemas` null,
            // which strands the tree on "Loading schemas…" and empties every
            // schema picker in the app.
            afterConnect();
            void refreshHistory();
          }}
          onClose={() => setOverlay(null)}
        />
      )}
      {overlay === "details" && details && (
        <DetailsModal
          schema={details.schema}
          details={details.data}
          error={details.error}
          structure={details.structure}
          onQuery={
            details.structure !== undefined
              ? () => {
                  insertSelect(details.schema, details.name);
                  setPage("explorer");
                  setOverlay(null);
                }
              : undefined
          }
          onDiagram={connected ? () => setOverlay("diagram") : undefined}
          onClose={() => setOverlay(null)}
        />
      )}
      {overlay === "health" && (
        <HealthModal
          tab={health.tab}
          onTab={loadHealth}
          indexes={health.indexes}
          tables={health.tables}
          queries={health.queries}
          error={health.error}
          // Opened as a tab, never executed. Dropping 580 indexes is not a
          // thing an app should offer to do on one click, and the comments at
          // the top of the script are the point of generating it.
          onOpenScript={(sql) => openScript("drop-unused-indexes.sql", sql)}
          onClose={() => setOverlay(null)}
        />
      )}
      {overlay === "parts" && parts && (
        <PartitionsModal
          schema={parts.schema}
          table={parts.table}
          data={parts.data}
          error={parts.error}
          onOpenScript={openScript}
          onClose={() => setOverlay(null)}
        />
      )}
      {overlay === "search" && (
        <SearchModal
          results={search.results}
          busy={search.busy}
          error={search.error}
          onSearch={search.run}
          onPick={(h: SearchHit) => {
            setOverlay(null);
            void showDetails(
              h.schema,
              h.name,
              h.kind === "column" ? "table" : h.kind,
            );
          }}
          onClose={() => setOverlay(null)}
        />
      )}
      {overlay === "intel" && (
        <IntelModal
          tabs={tabs.map((t) => ({ name: t.name, sql: t.sql }))}
          catalog={catalog}
          plans={plans}
          pane={intelPane}
          onJump={(tabIndex) => setActiveTab(tabIndex)}
          onRename={(tabIndex, sql) =>
            setTabs((ts) => {
              const out = [...ts];
              if (out[tabIndex])
                out[tabIndex] = { ...out[tabIndex], sql, dirty: true };
              return out;
            })
          }
          onClose={() => setOverlay(null)}
        />
      )}
      {reviewOpen && editTarget && edits.length > 0 && (
        <EditReviewModal
          target={editTarget}
          edits={edits}
          env={connectedEnv}
          applying={applying}
          error={applyError}
          onApply={applyEdits}
          onDiscard={discardEdits}
          onClose={() => setReviewOpen(false)}
        />
      )}
      {overlay === "guard" && guardSql && (
        <Guard
          sql={guardSql}
          dryRun={pendingDry}
          env={connectedEnv}
          engine={liveEngine}
          onUseSafer={(form) => {
            const guarded = guardSql;
            // A script asking about this statement stops: the safer form is
            // text in the editor, to be run when the user chooses.
            const answer = guardAsk.current;
            guardAsk.current = null;
            answer?.(false);
            setGuardSql(null);
            setOverlay(null);
            // Nothing is sent either way. The editor runs one statement per
            // Run, so a form of several never lands in one editor: each step
            // gets a tab of its own, in order, and the original tab is left
            // as it was.
            if (form.kind === "steps") {
              newTabs(
                form.steps.map((st, i) => ({
                  name: stepTabName(i, form.steps.length, st.label),
                  sql: st.sql,
                  dirty: true,
                })),
              );
              showToast(
                `Opened ${form.steps.length} steps in new tabs. Run them in order. Nothing was run.`,
              );
              return;
            }
            // One statement takes the guarded statement's place. One that is
            // not in the editor (a re-run of the last) replaces its text.
            setTabs((ts) => {
              const out = [...ts];
              const cur = out[activeTab];
              if (!cur) return out;
              const at = cur.sql.indexOf(guarded);
              const sql =
                at === -1
                  ? form.sql
                  : cur.sql.slice(0, at) +
                    form.sql +
                    cur.sql.slice(at + guarded.length);
              out[activeTab] = { ...cur, sql, dirty: true };
              return out;
            });
            showToast("Safer form in the editor — nothing was run");
          }}
          onCancel={() => {
            const answer = guardAsk.current;
            guardAsk.current = null;
            setGuardSql(null);
            setOverlay(null);
            answer?.(false);
          }}
          onRun={() => {
            const confirmed = guardSql;
            const answer = guardAsk.current;
            guardAsk.current = null;
            setGuardSql(null);
            setOverlay(null);
            // A script's question: it carries on with this statement.
            if (answer) return answer(true);
            // Run exactly what the user confirmed, not the editor's text, and
            // as what was asked for: a dry run stays a dry run.
            void doRun(
              true,
              undefined,
              confirmed,
              pendingDry,
              pendingNoTimeout,
            );
          }}
        />
      )}
      {overlay === "heavy" && heavy && (
        <HeavyQuery
          rows={heavy.rows}
          relation={heavy.relation}
          threshold={runSettings.settings.heavyRows}
          onCancel={() => {
            const answer = heavyAsk.current;
            heavyAsk.current = null;
            setOverlay(null);
            answer?.(false);
          }}
          onRun={() => {
            const answer = heavyAsk.current;
            heavyAsk.current = null;
            setOverlay(null);
            answer?.(true);
          }}
        />
      )}
      {overlay === "connLost" && (
        <ConnLost
          detail={connLostDetail}
          onReconnect={async () => {
            setOverlay(null);
            await doConnect();
          }}
          onClose={() => setOverlay(null)}
        />
      )}
      {overlay === "settings" && (
        <Settings
          theme={theme}
          onTheme={applyTheme}
          restoreTabs={tabRestore.enabled}
          onRestoreTabs={(on) => void tabRestore.setEnabled(on)}
          section={settingsAssistant ? "assistant" : "general"}
          version={info?.version ?? ""}
          os={info?.os ?? ""}
          onCheckUpdates={checkForUpdates}
          onNews={() => reopenFirstRun("news")}
          onTour={() => reopenFirstRun("tour")}
          mcp={<McpSection />}
          share={
            <ShareSection
              connections={saved}
              onImported={() => void refreshSaved()}
            />
          }
          notify={
            <NotifySettings
              settings={notifier.settings}
              onChange={notifier.setSettings}
              blocked={notifier.blocked}
              onRecheck={() => void notifier.recheck()}
            />
          }
          run={
            <RunSettingsGroup
              key={runSettings.settings.heavyRows}
              value={runSettings.settings}
              onChange={(next) => void runSettings.save(next)}
            />
          }
          onClose={() => {
            setSettingsAssistant(false);
            setOverlay(null);
          }}
        >
          <AssistantSettings
            focus={settingsAssistant}
            onChanged={() => setAssistantReload((n) => n + 1)}
          />
        </Settings>
      )}
      {overlay === "params" && (
        <ParamPrompt
          count={paramValues.length}
          values={paramValues}
          onChange={(i, v) =>
            setParamValues((vs) => vs.map((x, j) => (j === i ? v : x)))
          }
          onRun={() => {
            const answer = paramsAsk.current;
            paramsAsk.current = null;
            setOverlay(null);
            if (answer) return answer(paramValues.map(coerceParam));
            // Bind to the statement the prompt was opened for. The guard has
            // already been answered for it, which is why `force` is safe here.
            void doRun(
              true,
              paramValues.map(coerceParam),
              paramSql ?? undefined,
              pendingDry,
              pendingNoTimeout,
            );
          }}
          onCancel={() => {
            const answer = paramsAsk.current;
            paramsAsk.current = null;
            setOverlay(null);
            answer?.(null);
          }}
        />
      )}
      {overlay === "monitor" && (
        // `connectedEnv` and not the form's `environment`: the form may have
        // been edited since, and a kill is aimed at the live session.
        <MonitorModal
          env={connectedEnv}
          onToast={showToast}
          onClose={() => setOverlay(null)}
        />
      )}
      {overlay === "diagram" && (
        <DiagramModal
          schema={
            (schemas ?? []).includes("public")
              ? "public"
              : (schemas?.[0] ?? "public")
          }
          onClose={() => setOverlay(null)}
        />
      )}
      {overlay === "audit" && <AuditModal onClose={() => setOverlay(null)} />}
      {overlay === "dictionary" && (
        <DictionaryModal
          schemas={schemas ?? []}
          initialSchema={dictSchema}
          onDone={(m) => {
            setOverlay(null);
            showToast(m);
          }}
          onClose={() => setOverlay(null)}
        />
      )}
      {overlay === "snippetName" && (
        <NamePrompt
          title="Save snippet"
          label="Name"
          value={snippetName}
          onChange={setSnippetName}
          onSave={commitSnippet}
          onCancel={() => setOverlay(null)}
        />
      )}
      {overlay === "cheatsheet" && (
        <Cheatsheet onClose={() => setOverlay(null)} />
      )}
      {overlay === "about" && (
        <About
          version={info?.version ?? ""}
          os={info?.os ?? ""}
          onCheckUpdates={checkForUpdates}
          onClose={() => setOverlay(null)}
          onNews={() => reopenFirstRun("news")}
          onTour={() => reopenFirstRun("tour")}
        />
      )}
      <FirstRun version={info?.version ?? ""} request={firstRun} />
      {overlay === "inspect" && (
        <Inspector
          text={inspectText}
          colName={inspectCol}
          onClose={() => setOverlay(null)}
        />
      )}
      {overlay === "schema" && schemaTarget && (
        <SchemaModal
          schema={schemaTarget.schema}
          name={schemaTarget.name}
          kind={schemaTarget.kind}
          columns={schemaCols}
          extra={schemaExtra}
          onClose={() => setOverlay(null)}
        />
      )}
      {updateInfo && (
        <UpdateToast
          version={updateInfo.version}
          notes={updateInfo.notes}
          busy={updating}
          onUpdate={installUpdate}
          onDismiss={() => setUpdateInfo(null)}
        />
      )}
      {overlay === "pastePlan" && (
        <PastePlanModal
          onClose={() => setOverlay(null)}
          onAskAssistant={
            plansAllowed ? (plan) => askAboutPlan(plan, null) : undefined
          }
        />
      )}

      {overlay === "explain" && explain && (
        <ExplainModal
          title={explain.title}
          sql={explain.sql}
          statement={explain.statement}
          raw={explain.raw}
          stale={
            JSON.stringify(explain.ranOpts) !== JSON.stringify(explainOpts)
          }
          options={explainOpts}
          serverMajor={serverMajor}
          nodes={explain.nodes}
          stats={explain.stats}
          suggestion={explain.suggestion}
          insights={explain.insights}
          indexSuggestions={explain.indexSuggestions}
          error={explain.error}
          busy={explainBusy}
          onOptions={setExplainOpts}
          onRerun={() => runExplain(explainOpts)}
          onExport={exportPlan}
          onCopy={copyPlan}
          onAskAssistant={
            plansAllowed
              ? () => askAboutPlan(explain.raw, explain.sql)
              : undefined
          }
          planId={explain.historyId}
          onClose={() => setOverlay(null)}
        />
      )}
    </div>
  );
}
