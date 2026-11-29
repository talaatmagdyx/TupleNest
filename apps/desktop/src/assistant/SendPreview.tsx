import { useEffect, useState } from "react";
import { errorText, preview, type AskInput, type ModelOption, type PromptPreview } from "./api";
import { askInputFor, type Message, type SendInput } from "./useAssistant";

/** How long typing has to pause before the preview is rebuilt. */
export const PREVIEW_DEBOUNCE_MS = 300;

/**
 * "What will be sent": the exact system text and messages the next Send
 * would transmit, as the chosen provider would get them. Built by the Rust
 * side's own `build_prompt` (`assistant_preview`), never reimplemented here,
 * so it cannot drift from the request. Local only: computed while open, after
 * a pause in typing, and nothing leaves the machine.
 */
export default function SendPreview(p: { chosen: ModelOption | null; input: SendInput; messages: Message[] }) {
  const [open, setOpen] = useState(false);
  const [shown, setShown] = useState<PromptPreview | null>(null);
  const [error, setError] = useState<string | null>(null);
  const provider = p.chosen?.provider ?? null;
  const model = p.chosen?.model;
  const request = JSON.stringify(askInputFor(p.input, p.messages));

  useEffect(() => {
    if (!open || !provider) return;
    let live = true;
    const t = setTimeout(() => {
      preview(provider, JSON.parse(request) as AskInput, model)
        .then((v) => {
          if (!live) return;
          setShown(v);
          setError(null);
        })
        .catch((e) => {
          if (!live) return;
          setShown(null);
          setError(errorText(e));
        });
    }, PREVIEW_DEBOUNCE_MS);
    return () => {
      live = false;
      clearTimeout(t);
    };
  }, [open, provider, model, request]);

  return (
    <details className="ap-preview" onToggle={(e) => setOpen(e.currentTarget.open)}>
      <summary>What will be sent</summary>
      {open && !provider && <div className="ap-muted">Pick a model to see what it would be sent.</div>}
      {open && provider && error && <div className="ap-muted">{error}</div>}
      {open && provider && shown && (
        <div className="ap-preview-body" aria-label="The request as it would be sent">
          <div className="ap-preview-role">system</div>
          <pre>{shown.system}</pre>
          {shown.messages.map((m, i) => (
            <div key={i}>
              <div className="ap-preview-role">{m.role}</div>
              <pre>{m.text}</pre>
            </div>
          ))}
        </div>
      )}
    </details>
  );
}
