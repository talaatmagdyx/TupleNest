import { PLAN_NOTE } from "./api";

/**
 * Ask the assistant about this plan: shown wherever a plan is on screen (the
 * Explain view, a pasted plan, a typed EXPLAIN's result). Nothing is sent
 * until it is pressed, and the line beside it says what pressing sends.
 */
export default function PlanAsk(p: { onAsk: () => void; disabled?: boolean }) {
  return (
    <div className="plan-ask">
      <button className="btn xs" onClick={p.onAsk} disabled={p.disabled}>
        Ask the assistant about this plan
      </button>
      <span className="muted">{PLAN_NOTE}</span>
    </div>
  );
}
