import type { Action, ModelOption } from "./api";

/** Shown in the panel when a very small model is asked to read a plan or a
 *  long query. Advice only: nothing is blocked. */
export const SMALL_MODEL_NOTE = "Small models give shallow plan reviews. A larger model, or Claude, reads plans much better.";

/** Under this many billion parameters, a model is "very small". */
export const SMALL_BILLIONS = 3;

/** An Explain on a query this long (characters or lines) counts as long. */
export const LONG_EXPLAIN_CHARS = 800;
export const LONG_EXPLAIN_LINES = 20;

/** `"494.03M"`, `"1.5B"`, `"7.6B"` (Ollama's `details.parameter_size`) in billions. */
export function parseParameterSize(size: string): number | null {
  const m = /^\s*(\d+(?:\.\d+)?)\s*([KMBT])\s*$/i.exec(size);
  if (!m) return null;
  const n = Number(m[1]);
  const unit = m[2].toUpperCase();
  return unit === "T" ? n * 1000 : unit === "B" ? n : unit === "M" ? n / 1000 : n / 1_000_000;
}

/** The parameter count a model's name or tag shows, in billions: `qwen2.5:0.5b`
 *  is 0.5, `llama3.2:1b-instruct` 1, `smollm:135m` 0.135. A size has to stand
 *  on its own after `:`, `-`, `_` or `/`, so `qwen2.5` alone says nothing and
 *  `mixtral:8x7b` is not read as 7. */
export function sizeFromName(name: string): number | null {
  const m = /(?:^|[:\-_/])(\d+(?:\.\d+)?)([bm])(?=$|[-_:.])/i.exec(name);
  if (!m) return null;
  const n = Number(m[1]);
  return m[2].toLowerCase() === "m" ? n / 1000 : n;
}

/** Is this a very small Ollama model? Its listed `parameterSize` when the
 *  model list already carries one, otherwise what its name shows. No size
 *  known means not small. */
export function isSmallModel(o: Pick<ModelOption, "provider" | "model" | "parameterSize">): boolean {
  if (o.provider !== "ollama") return false;
  const listed = o.parameterSize ? parseParameterSize(o.parameterSize) : null;
  const size = listed ?? sizeFromName(o.model);
  return size !== null && size < SMALL_BILLIONS;
}

/** Whether an action on this SQL is the kind a small model reads poorly. */
export function wantsLargeModel(action: Action, sql: string | null | undefined): boolean {
  if (action === "explainPlan") return true;
  if (action !== "explain" || !sql) return false;
  return sql.length > LONG_EXPLAIN_CHARS || sql.split("\n").length > LONG_EXPLAIN_LINES;
}
