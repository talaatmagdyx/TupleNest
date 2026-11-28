import { useEffect, useRef, useState } from "react";
import {
  ANTHROPIC_MODELS,
  CLAUDE_CODE_MODELS,
  claudeCodeStatus,
  errorText,
  getSettings,
  ollamaLabel,
  removeKey,
  saveKey,
  setSettings,
  testAnthropic,
  testClaudeCode,
  testOllama,
  type AssistantSettings as Settings,
  type ClaudeCodeStatus,
  type OllamaModel,
  type Provider,
} from "../assistant/api";
import EnvRulesGroup from "./EnvRulesGroup";
import ReceiveGroup from "./ReceiveGroup";

type Note = { ok: boolean; text: string } | null;

export const OLLAMA_DEFAULT_URL = "http://localhost:11434";

/** What a model listing says, cloud models counted apart. */
function modelsNote(models: OllamaModel[]): Note {
  if (!models.length) return { ok: false, text: "Ollama is running but has no models. Pull one with `ollama pull llama3.2`." };
  const cloud = models.filter((m) => m.cloud).length;
  const cloudText = cloud ? ` (${cloud} of them run${cloud === 1 ? "s" : ""} on ollama.com, not this computer)` : "";
  return { ok: true, text: `Ollama is running: ${models.length} model${models.length === 1 ? "" : "s"} found${cloudText}.` };
}

/**
 * Settings › Assistant. The key goes straight to the Rust side and into the
 * OS keychain; this component never holds it after Save, and is never told
 * the stored one — only whether there is one.
 */
export default function AssistantSettings(p: { onChanged?: () => void; focus?: boolean }) {
  const [s, setS] = useState<Settings | null>(null);
  const [loadError, setLoadError] = useState<string | null>(null);
  const [key, setKey] = useState("");
  const [keyNote, setKeyNote] = useState<Note>(null);
  const [keyBusy, setKeyBusy] = useState(false);
  const [url, setUrl] = useState("");
  const [ollamaNote, setOllamaNote] = useState<Note>(null);
  const [ollamaBusy, setOllamaBusy] = useState(false);
  const [ollamaModels, setOllamaModels] = useState<OllamaModel[]>([]);
  const [saveNote, setSaveNote] = useState<Note>(null);
  const [ccPath, setCcPath] = useState("");
  const [ccStatus, setCcStatus] = useState<ClaudeCodeStatus | null>(null);
  const [ccNote, setCcNote] = useState<Note>(null);
  const [ccBusy, setCcBusy] = useState(false);
  const ref = useRef<HTMLElement>(null);

  useEffect(() => {
    getSettings()
      .then((v) => {
        setS(v);
        setUrl(v.ollamaUrl);
        setCcPath(v.claudeCodePath ?? "");
      })
      .catch((e) => setLoadError(errorText(e)));
  }, []);

  // With Ollama on, list its models without waiting for Test — when it is
  // switched on, and on opening the section with it already on — so the
  // default-model picker is not stuck on "Set up a provider first".
  const enabled = s?.ollamaEnabled ?? false;
  const savedUrl = s?.ollamaUrl ?? "";
  const allowRemote = s?.ollamaAllowRemote ?? false;
  useEffect(() => {
    if (!enabled) return;
    let live = true;
    testOllama(savedUrl, allowRemote)
      .then((models) => {
        if (!live) return;
        setOllamaModels(models);
        setOllamaNote(modelsNote(models));
      })
      .catch((e) => live && setOllamaNote({ ok: false, text: errorText(e) }));
    return () => {
      live = false;
    };
  }, [enabled, savedUrl, allowRemote]);

  // With Claude Code on, say which `claude` would run and its version. Only
  // `claude --version` runs; nothing is sent anywhere.
  const ccEnabled = s?.claudeCodeEnabled ?? false;
  const ccSaved = s?.claudeCodePath ?? null;
  useEffect(() => {
    if (!ccEnabled) return;
    let live = true;
    claudeCodeStatus()
      .then((st) => live && setCcStatus(st))
      .catch((e) => live && setCcStatus({ path: null, version: null, error: errorText(e) }));
    return () => {
      live = false;
    };
  }, [ccEnabled, ccSaved]);

  useEffect(() => {
    if (p.focus && ref.current && typeof ref.current.scrollIntoView === "function") {
      ref.current.scrollIntoView({ block: "start" });
    }
  }, [p.focus, s]);

  if (loadError) {
    return (
      <section className="as-section" aria-labelledby="as-title" ref={ref}>
        <h3 id="as-title" className="as-title">Assistant</h3>
        <p className="as-err">{loadError}</p>
      </section>
    );
  }
  if (!s) {
    return (
      <section className="as-section" aria-labelledby="as-title" ref={ref}>
        <h3 id="as-title" className="as-title">Assistant</h3>
        <p className="as-muted">Loading…</p>
      </section>
    );
  }

  const persist = async (patch: Partial<Settings>, okText?: string): Promise<boolean> => {
    const next = { ...s, ...patch };
    try {
      const out = await setSettings({
        ollamaEnabled: next.ollamaEnabled,
        ollamaUrl: next.ollamaUrl,
        ollamaAllowRemote: next.ollamaAllowRemote,
        ollamaAllowCloud: next.ollamaAllowCloud ?? false,
        claudeCodeEnabled: next.claudeCodeEnabled ?? false,
        claudeCodePath: next.claudeCodePath ?? null,
        defaultProvider: next.defaultProvider,
        defaultModel: next.defaultModel,
        // Sent only when known: left out, the Rust side keeps what is stored.
        ...(next.schemaDetails === undefined ? {} : { schemaDetails: next.schemaDetails }),
        ...(next.allowPlans === undefined ? {} : { allowPlans: next.allowPlans }),
        ...(next.allowResultShape === undefined ? {} : { allowResultShape: next.allowResultShape }),
        ...(next.envRules === undefined ? {} : { envRules: next.envRules }),
      });
      setS(out);
      setUrl(out.ollamaUrl);
      setCcPath(out.claudeCodePath ?? "");
      setSaveNote(okText ? { ok: true, text: okText } : null);
      p.onChanged?.();
      return true;
    } catch (e) {
      setSaveNote({ ok: false, text: errorText(e) });
      return false;
    }
  };

  const doSaveKey = async () => {
    setKeyBusy(true);
    try {
      const out = await saveKey(key);
      setS(out);
      setKey("");
      setKeyNote({ ok: true, text: "Saved in the keychain." });
      p.onChanged?.();
    } catch (e) {
      setKeyNote({ ok: false, text: errorText(e) });
    } finally {
      setKeyBusy(false);
    }
  };

  const doTestKey = async () => {
    setKeyBusy(true);
    setKeyNote(null);
    try {
      setKeyNote({ ok: true, text: await testAnthropic(key.trim() ? key : null) });
    } catch (e) {
      setKeyNote({ ok: false, text: errorText(e) });
    } finally {
      setKeyBusy(false);
    }
  };

  const doRemoveKey = async () => {
    setKeyBusy(true);
    try {
      const out = await removeKey();
      setS(out);
      setKeyNote({ ok: true, text: "Removed. The key was deleted from the keychain." });
      p.onChanged?.();
    } catch (e) {
      setKeyNote({ ok: false, text: errorText(e) });
    } finally {
      setKeyBusy(false);
    }
  };

  const doTestOllama = async () => {
    setOllamaBusy(true);
    setOllamaNote(null);
    try {
      const models = await testOllama(url, s.ollamaAllowRemote);
      setOllamaModels(models);
      setOllamaNote(modelsNote(models));
    } catch (e) {
      setOllamaNote({ ok: false, text: errorText(e) });
    } finally {
      setOllamaBusy(false);
    }
  };

  const doTestClaudeCode = async () => {
    setCcBusy(true);
    setCcNote(null);
    try {
      setCcNote({ ok: true, text: await testClaudeCode() });
    } catch (e) {
      setCcNote({ ok: false, text: errorText(e) });
    } finally {
      setCcBusy(false);
    }
  };

  // The default-model picker: what is configured, plus the current default
  // even when Ollama has not been listed in this dialog.
  const defaults: { provider: Provider; model: string; label: string }[] = [];
  if (s.anthropicConfigured) {
    for (const m of ANTHROPIC_MODELS) defaults.push({ provider: "anthropic", model: m.model, label: `${m.label} · your key` });
  }
  if (s.claudeCodeEnabled) {
    for (const m of CLAUDE_CODE_MODELS) {
      defaults.push({ provider: "claudecode", model: m.model, label: `${m.label} · via your Claude Code` });
    }
  }
  if (s.ollamaEnabled) {
    // Cloud models are never offered as the default: they send the prompt
    // to ollama.com, so they are only used when picked by hand.
    const names = new Set(ollamaModels.filter((m) => !m.cloud).map((m) => m.name));
    if (s.defaultProvider === "ollama" && s.defaultModel) names.add(s.defaultModel);
    for (const m of names) defaults.push({ provider: "ollama", model: m, label: `${m} · Ollama` });
  }
  const defaultKey = s.defaultProvider && s.defaultModel ? `${s.defaultProvider}:${s.defaultModel}` : "";

  return (
    <section className="as-section" aria-labelledby="as-title" ref={ref}>
      <h3 id="as-title" className="as-title">Assistant</h3>
      <p className="as-muted">
        Use your own Anthropic key, a model on this computer, the Claude Code you already use, or any of them.
        Keys are kept in the OS keychain. The assistant is sent your question, the query and the names of tables and
        columns — never row data.
      </p>

      <EnvRulesGroup s={s} persist={persist} />

      <div className="as-card">
        <div className="as-card-head">
          <span className="as-card-title">Claude, Anthropic API</span>
          <span className={s.anthropicConfigured ? "as-ok" : "as-muted"}>
            {s.anthropicConfigured ? "Key saved in the keychain" : "No key"}
          </span>
        </div>
        <div className="as-row">
          <input
            type="password"
            className="as-input mono"
            aria-label="Anthropic API key"
            placeholder={s.anthropicConfigured ? "Paste a new key to replace the saved one" : "sk-ant-…"}
            autoComplete="off"
            spellCheck={false}
            value={key}
            onChange={(e) => setKey(e.target.value)}
          />
          <button className="btn primary xs" disabled={keyBusy || !key.trim()} onClick={doSaveKey}>
            Save key
          </button>
          <button className="btn xs" aria-label="Test the key" disabled={keyBusy || (!key.trim() && !s.anthropicConfigured)} onClick={doTestKey}>
            Test
          </button>
          {s.anthropicConfigured && (
            <button className="btn xs" disabled={keyBusy} onClick={doRemoveKey}>
              Remove
            </button>
          )}
        </div>
        {keyNote && (
          <div role="status" className={keyNote.ok ? "as-ok" : "as-err"}>
            {keyNote.text}
          </div>
        )}
        <div className="as-hint">Test sends one tiny request to api.anthropic.com. It does not include any of your data.</div>
      </div>

      <div className="as-card">
        <div className="as-card-head">
          <span className="as-card-title">Claude via your Claude Code</span>
          <button
            className={`toggle ${s.claudeCodeEnabled ? "on" : ""}`}
            role="switch"
            aria-checked={s.claudeCodeEnabled}
            aria-label="Use Claude via your Claude Code"
            onClick={() => void persist({ claudeCodeEnabled: !s.claudeCodeEnabled })}
          >
            <span className="knob" aria-hidden />
          </button>
        </div>
        <div className="as-hint">
          Runs Claude Code, the official command-line tool from Anthropic, already installed and signed in on this
          computer. TupleNest does not sign in for you and never reads its credentials; if it is not signed in, run{" "}
          <code>claude</code> in a terminal and use <code>/login</code>. Your question, the query and table names go to
          Anthropic through it, under your own account and plan, and count against that plan. Each question is a new
          session with no tools, which is not saved.
        </div>
        {s.claudeCodeEnabled && (
          <>
            <div className="as-row">
              <input
                className="as-input mono"
                aria-label="Path to claude"
                placeholder="Found automatically. Or the full path to claude"
                value={ccPath}
                spellCheck={false}
                onChange={(e) => setCcPath(e.target.value)}
              />
              <button
                className="btn xs"
                disabled={ccPath.trim() === (s.claudeCodePath ?? "")}
                onClick={() => void persist({ claudeCodePath: ccPath.trim() || null }, "Saved.")}
              >
                Save path
              </button>
              <button className="btn xs" aria-label="Test Claude Code" disabled={ccBusy} onClick={doTestClaudeCode}>
                Test
              </button>
            </div>
            {ccStatus && (
              <div className={ccStatus.error ? "as-err" : "as-muted"} aria-label="Claude Code found">
                {ccStatus.path ? (
                  <>
                    <span className="mono">{ccStatus.path}</span>
                    {ccStatus.version ? ` · ${ccStatus.version}` : ""}
                    {ccStatus.error ? ` · ${ccStatus.error}` : ""}
                  </>
                ) : (
                  ccStatus.error
                )}
              </div>
            )}
            {ccNote && (
              <div role="status" className={ccNote.ok ? "as-ok" : "as-err"}>
                {ccNote.text}
              </div>
            )}
            <div className="as-hint">Test asks Claude Code one tiny question with none of your data in it.</div>
          </>
        )}
      </div>

      <div className="as-card">
        <div className="as-card-head">
          <span className="as-card-title">Local, Ollama</span>
          <button
            className={`toggle ${s.ollamaEnabled ? "on" : ""}`}
            role="switch"
            aria-checked={s.ollamaEnabled}
            aria-label="Use Ollama"
            onClick={() => void persist({ ollamaEnabled: !s.ollamaEnabled, ollamaUrl: url })}
          >
            <span className="knob" aria-hidden />
          </button>
        </div>
        <div className="as-row">
          <input
            className="as-input mono"
            aria-label="Ollama URL"
            value={url}
            spellCheck={false}
            onChange={(e) => setUrl(e.target.value)}
          />
          <button className="btn xs" aria-label="Test Ollama" disabled={ollamaBusy} onClick={doTestOllama}>
            Test
          </button>
          <button
            className="btn xs"
            disabled={url === s.ollamaUrl}
            onClick={() => void persist({ ollamaUrl: url }, "Saved.")}
          >
            Save URL
          </button>
        </div>
        <label className="as-check">
          <input
            type="checkbox"
            checked={s.ollamaAllowRemote}
            onChange={async (e) => {
              if (e.target.checked) {
                await persist({ ollamaAllowRemote: true, ollamaUrl: url });
                return;
              }
              // Turning it off with a remote URL saved would be refused, and
              // the switch would be stuck on: fall back to this computer.
              const ok = await persist({ ollamaAllowRemote: false });
              if (!ok) await persist({ ollamaAllowRemote: false, ollamaUrl: OLLAMA_DEFAULT_URL }, "Set back to Ollama on this computer.");
            }}
          />
          Allow a server on another computer
        </label>
        <div className="as-hint">
          {s.ollamaAllowRemote
            ? "On: your questions, the query and table names go to the server at this URL."
            : "Off: only Ollama on this computer (localhost, 127.0.0.1, ::1). With a local model, nothing leaves this computer."}
        </div>
        <label className="as-check">
          <input
            type="checkbox"
            checked={s.ollamaAllowCloud ?? false}
            onChange={(e) => void persist({ ollamaAllowCloud: e.target.checked, ollamaUrl: url })}
          />
          Allow Ollama cloud models — your question, the query and table names are sent to ollama.com
        </label>
        <div className="as-hint">
          {s.ollamaAllowCloud
            ? "On: models marked “cloud via ollama.com” can be picked in the panel. They are never the default."
            : "Off: models that Ollama runs on ollama.com are listed but cannot be used."}
        </div>
        {ollamaNote && (
          <div role="status" className={ollamaNote.ok ? "as-ok" : "as-err"}>
            {ollamaNote.text}
          </div>
        )}
        {ollamaModels.length > 0 && (
          <ul className="as-models" aria-label="Ollama models">
            {ollamaModels.map((m) => (
              <li key={m.name} className={m.cloud ? "as-cloud" : undefined}>
                {ollamaLabel(m)}
              </li>
            ))}
          </ul>
        )}
      </div>

      <ReceiveGroup s={s} persist={persist} />

      <div className="section-row">
        <div>
          <div className="st">Default model</div>
          <div className="sd">What the panel starts with. You can pick another per request.</div>
        </div>
        <select
          aria-label="Default model"
          value={defaultKey}
          disabled={defaults.length === 0}
          onChange={(e) => {
            const d = defaults.find((x) => `${x.provider}:${x.model}` === e.target.value);
            void persist({ defaultProvider: d?.provider ?? null, defaultModel: d?.model ?? null }, "Saved.");
          }}
        >
          <option value="">{defaults.length ? "Choose…" : "Set up a provider first"}</option>
          {defaults.map((d) => (
            <option key={`${d.provider}:${d.model}`} value={`${d.provider}:${d.model}`}>
              {d.label}
            </option>
          ))}
        </select>
      </div>
      {saveNote && (
        <div role="status" className={saveNote.ok ? "as-ok" : "as-err"}>
          {saveNote.text}
        </div>
      )}
    </section>
  );
}
