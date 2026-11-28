import { PLAN_NOTE, RESULT_NOTE } from "./api";

/** A per-click assistant button and the one line that says what it sends. */
function AskBar(p: { label: string; note: string; onAsk: () => void; disabled?: boolean }) {
  return (
    <div className="plan-ask">
      <button className="btn xs" onClick={p.onAsk} disabled={p.disabled}>
        {p.label}
      </button>
      <span className="muted">{p.note}</span>
    </div>
  );
}

/**
 * Ask the assistant about this plan: shown wherever a plan is on screen (the
 * Explain view, a pasted plan, a typed EXPLAIN's result). Nothing is sent
 * until it is pressed, and the line beside it says what pressing sends.
 */
export default function PlanAsk(p: { onAsk: () => void; disabled?: boolean }) {
  return <AskBar label="Ask the assistant about this plan" note={PLAN_NOTE} {...p} />;
}

/** Ask the assistant about this result: its shape only, never a value. */
export function ResultAsk(p: { onAsk: () => void; disabled?: boolean }) {
  return <AskBar label="Ask the assistant about this result" note={RESULT_NOTE} {...p} />;
}
