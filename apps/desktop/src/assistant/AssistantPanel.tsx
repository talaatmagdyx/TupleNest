import { useEffect, useRef, useState } from "react";
import { errorText, listModels, PRIVACY_NOTE, type Action, type ModelOption, type ResultShape } from "./api";
import { renderMarkdown } from "../lib/markdown";
import { isSqlBlock, splitAnswer } from "./answer";
import CodeCard from "./CodeCard";
import { isSmallModel, SMALL_MODEL_NOTE, wantsLargeModel } from "./modelSize";
import SendPreview from "./SendPreview";
import { useAssistant, type Message } from "./useAssistant";

/** An action asked for from outside the panel: Fix from the error view, Ask
 *  about this plan from a plan on screen, or a question typed into the
 *  command palette. */
export type AssistantRequest = {
  /** Bumped per request, so the same Fix twice is two requests. */
  n: number;
  action: Action;
  sql: string;
  error?: string | null;
  /** For `explainPlan`: the plan the user pressed Ask about this plan on. */
  plan?: string | null;
  /** For `askResult`: the shape of the result the button was pressed on. */
  result?: ResultShape | null;
  /** Put this in the message box instead of sending anything: what was typed
   *  in the palette is a draft, and the person sends it when it reads right. */
  draft?: string;
};

type Props = {
  /** The active editor tab's SQL. */
  sql: string;
  /** Environment of the live session, or null when not connected. */
  env: string | null;
  request: AssistantRequest | null;
  /** Bump to re-read the model list (after Settings changes it). */
  reloadKey?: number;
  onInsert: (sql: string) => void;
  onApply: (sql: string) => void;
  onOpenSettings: () => void;
  onClose: () => void;
  onToast: (text: string) => void;
};

const keyOf = (o: ModelOption) => `${o.provider}:${o.model}`;

const GROUPS = [
  { provider: "anthropic", cloud: false, label: "Claude · your key" },
  { provider: "claudecode", cloud: false, label: "Claude · via your Claude Code" },
  { provider: "ollama", cloud: false, label: "Local · Ollama" },
  { provider: "ollama", cloud: true, label: "Cloud via ollama.com · leaves this computer" },
] as const;

const ACTION_WORDS: Record<Action, string> = {
  chat: "",
  explain: "Explain this query: what it does and why it might be slow.",
  fix: "Fix this error.",
  write: "",
  explainPlan: "Review this query plan.",
  askResult: "What does this result tell me?",
};

export default function AssistantPanel(p: Props) {
  const [options, setOptions] = useState<ModelOption[] | null>(null);
  const [loadError, setLoadError] = useState<string | null>(null);
  const [ollamaError, setOllamaError] = useState<string | null>(null);
  const [claudeCodeError, setClaudeCodeError] = useState<string | null>(null);
  const [envNotice, setEnvNotice] = useState<string | null>(null);
  /** The last action asked for, for the small-model note. */
  const [lastAsk, setLastAsk] = useState<{ action: Action; sql: string | null } | null>(null);
  const [pick, setPick] = useState<string>("");
  const [mode, setMode] = useState<"chat" | "write">("chat");
  const [draft, setDraft] = useState("");
  const { messages, busy, send, stop, clear } = useAssistant();
  const handled = useRef<number | null>(null);
  const bodyRef = useRef<HTMLDivElement>(null);

  useEffect(() => {
    let live = true;
    listModels()
      .then((m) => {
        if (!live) return;
        setOptions(m.options);
        setOllamaError(m.ollamaError);
        setClaudeCodeError(m.claudeCodeError ?? null);
        setEnvNotice(m.envNotice ?? null);
        setLoadError(null);
        // A cloud model is never picked for the user: only by hand. Nor is
        // one the rule for the connected environment does not allow.
        const local = m.options.filter((o) => !o.cloud && o.available !== false);
        const preferred = local.find((o) => o.provider === m.defaultProvider && o.model === m.defaultModel);
        const first = preferred ?? local.find((o) => o.provider === m.defaultProvider) ?? local[0];
        const usable = (cur: string) => m.options.some((o) => keyOf(o) === cur && o.available !== false);
        setPick((cur) => (usable(cur) ? cur : first ? keyOf(first) : ""));
      })
      .catch((e) => {
        if (!live) return;
        setOptions([]);
        setLoadError(errorText(e));
      });
    return () => {
      live = false;
    };
    // Re-read on connecting elsewhere: the rule by environment, which the
    // Rust side works out from the live session, may differ there.
  }, [p.reloadKey, p.env]);

  const chosen = options?.find((o) => keyOf(o) === pick && o.available !== false) ?? null;

  // A question typed in the palette lands in the box, once per request. Set
  // while rendering rather than in an effect: it only follows a prop.
  const [drafted, setDrafted] = useState<number | null>(null);
  const r0 = p.request;
  if (r0?.draft !== undefined && drafted !== r0.n) {
    setDrafted(r0.n);
    setDraft(r0.draft);
  }

  const run = (action: Action, message: string, sql: string | null, error?: string | null) => {
    if (!chosen || busy) return;
    setLastAsk({ action, sql });
    void send(chosen, { action, message: message || ACTION_WORDS[action], sql, error });
  };

  // Advice only: a very small model asked to read a plan or a long query.
  const smallNote =
    chosen !== null && isSmallModel(chosen) && lastAsk !== null && wantsLargeModel(lastAsk.action, lastAsk.sql);

  // A Fix asked for from the error view, once the model list is in.
  useEffect(() => {
    const r = p.request;
    if (!r || r.draft !== undefined || handled.current === r.n || !chosen || busy) return;
    handled.current = r.n;
    setLastAsk({ action: r.action, sql: r.sql });
    void send(chosen, {
      action: r.action,
      message: ACTION_WORDS[r.action],
      sql: r.sql,
      error: r.error,
      plan: r.action === "explainPlan" ? r.plan : undefined,
      result: r.action === "askResult" ? r.result : undefined,
    });
  }, [p.request, chosen, busy, send]);

  useEffect(() => {
    const el = bodyRef.current;
    if (el && typeof el.scrollTo === "function") el.scrollTo({ top: el.scrollHeight });
  }, [messages]);

  const submit = () => {
    const text = draft.trim();
    if (!text) return;
    setDraft("");
    run(mode, text, mode === "write" ? null : p.sql);
  };

  const copy = (sql: string) => {
    navigator.clipboard.writeText(sql).then(
      () => p.onToast("Copied the statement"),
      () => p.onToast("Could not copy"),
    );
  };

  const empty = options !== null && options.length === 0;

  return (
    <aside className="assistant-panel" aria-label="Assistant">
      <div className="ap-head">
        <span className="ap-title">Assistant</span>
        <div className="grow" />
        {options && options.length > 0 && (
          <label className="ap-model">
            Model
            <select aria-label="Model" value={pick} onChange={(e) => setPick(e.target.value)} disabled={busy}>
              {!chosen && <option value="">Choose a model…</option>}
              {GROUPS.map((g) => {
                const group = options.filter((o) => o.provider === g.provider && !!o.cloud === g.cloud);
                if (!group.length) return null;
                return (
                  <optgroup key={g.label} label={g.label}>
                    {group.map((o) => (
                      <option key={keyOf(o)} value={keyOf(o)} disabled={o.available === false}>
                        {o.available === false
                          ? `${o.label} (${o.unavailableReason ?? "allow cloud models in Settings"})`
                          : o.label}
                      </option>
                    ))}
                  </optgroup>
                );
              })}
            </select>
          </label>
        )}
        {messages.length > 0 && (
          <button className="btn xs" onClick={clear} disabled={busy}>
            Clear
          </button>
        )}
        <button className="icon-btn" aria-label="Close the assistant" title="Close" onClick={p.onClose}>
          ×
        </button>
      </div>

      <div className="ap-body" ref={bodyRef}>
        {options === null && <div className="ap-muted">Loading models…</div>}
        {empty && (
          <div className="ap-empty">
            <div className="ap-empty-title">No assistant is set up</div>
            <p>
              Add your own Anthropic API key, point TupleNest at Ollama running on this computer, or use Claude
              through the Claude Code you already have installed and signed in. Keys are kept in the OS keychain.
            </p>
            {loadError && <p className="ap-error">{loadError}</p>}
            {ollamaError && <p className="ap-error">{ollamaError}</p>}
            {claudeCodeError && <p className="ap-error">{claudeCodeError}</p>}
            <button className="btn primary" onClick={p.onOpenSettings}>
              Open Settings › Assistant
            </button>
          </div>
        )}
        {!empty && options !== null && ollamaError && <div className="ap-warn">{ollamaError}</div>}
        {!empty && options !== null && claudeCodeError && <div className="ap-warn">{claudeCodeError}</div>}
        {!empty && options !== null && envNotice && (
          <div className="ap-warn" role="note" aria-label="Rule for this environment">
            {envNotice}
          </div>
        )}
        {smallNote && (
          <div className="ap-muted" role="note" aria-label="Small model">
            {SMALL_MODEL_NOTE}
          </div>
        )}
        {chosen?.cloud && (
          <div className="ap-warn" role="note">
            {chosen.model} runs on ollama.com, not this computer: your question, the query and table names are sent
            there.
          </div>
        )}
        {!empty && options !== null && messages.length === 0 && (
          <div className="ap-intro">
            <p>Ask about the query in the editor or the tables in this database, or describe the query you want.</p>
            <p className="ap-muted">Suggestions go into the editor only when you say so. Nothing runs until you press Run.</p>
          </div>
        )}
        {messages.map((m) => (
          <MessageView
            key={m.id}
            m={m}
            env={p.env}
            onInsert={p.onInsert}
            onApply={p.onApply}
            onCopy={copy}
            onOpenSettings={p.onOpenSettings}
          />
        ))}
      </div>

      <div className="ap-foot">
        {!empty && (
          <div className="ap-actions">
            <div className="seg ap-mode" role="group" aria-label="What to ask for">
              <button className={mode === "chat" ? "on" : ""} aria-pressed={mode === "chat"} onClick={() => setMode("chat")}>
                Ask
              </button>
              <button className={mode === "write" ? "on" : ""} aria-pressed={mode === "write"} onClick={() => setMode("write")}>
                Write SQL
              </button>
            </div>
            <button
              className="btn xs"
              disabled={!chosen || busy || !p.sql.trim()}
              onClick={() => run("explain", "", p.sql)}
            >
              Explain the query
            </button>
          </div>
        )}
        <form
          className="ap-input"
          onSubmit={(e) => {
            e.preventDefault();
            submit();
          }}
        >
          <textarea
            aria-label="Ask the assistant"
            placeholder={mode === "write" ? "Describe the query you want, in plain English" : "Ask about this query or the schema"}
            value={draft}
            rows={2}
            disabled={empty}
            onChange={(e) => setDraft(e.target.value)}
            onKeyDown={(e) => {
              if (e.key === "Enter" && !e.shiftKey) {
                e.preventDefault();
                submit();
              }
            }}
          />
          {busy ? (
            <button type="button" className="btn xs" aria-label="Stop" onClick={stop}>
              Stop
            </button>
          ) : (
            <button type="submit" className="btn primary xs" aria-label="Send" disabled={!chosen || !draft.trim()}>
              Send
            </button>
          )}
        </form>
        {!empty && (
          <SendPreview
            chosen={chosen}
            input={{ action: mode, message: draft.trim(), sql: mode === "write" ? null : p.sql }}
            messages={messages}
          />
        )}
        <span className="ap-privacy">{PRIVACY_NOTE}</span>
      </div>
    </aside>
  );
}

function MessageView(p: {
  m: Message;
  env: string | null;
  onInsert: (sql: string) => void;
  onApply: (sql: string) => void;
  onCopy: (sql: string) => void;
  onOpenSettings: () => void;
}) {
  const { m } = p;
  if (m.role === "user") return <div className="ap-q">{m.text}</div>;
  const segments = splitAnswer(m.text);
  const streaming = m.status === "streaming";
  return (
    <div className="ap-a" aria-busy={streaming}>
      {segments.map((s, i) =>
        s.kind === "text" ? (
          // Prose as a safe Markdown subset, built as React elements: a
          // model's `<script>` is shown as text. Fenced code is a card below.
          <div key={i} className="ap-text md">
            {renderMarkdown(s.text)}
          </div>
        ) : isSqlBlock(s) ? (
          <CodeCard
            key={i}
            sql={s.code}
            env={p.env}
            baseSql={m.action === "fix" ? m.baseSql : undefined}
            streaming={streaming}
            onInsert={p.onInsert}
            onApply={p.onApply}
            onCopy={p.onCopy}
          />
        ) : (
          <pre key={i} className="ap-code">
            {s.code}
          </pre>
        ),
      )}
      {streaming && !m.text && <div className="ap-muted">Thinking…</div>}
      {m.status === "cancelled" && <div className="ap-muted">Stopped.</div>}
      {m.status === "error" && (
        <div className="ap-error" role="alert">
          {m.error}
          {m.error?.includes("Settings › Assistant") && (
            <button className="btn xs" onClick={p.onOpenSettings}>
              Open Settings
            </button>
          )}
        </div>
      )}
    </div>
  );
}
