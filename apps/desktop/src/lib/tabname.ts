/** What a query tab may be called.
 *
 *  A tab's name is also the file name the save panel suggests, so it follows
 *  file-name rules: no `/` or `\`, no control characters, not empty, and not
 *  absurdly long. `.sql` is added when it is missing.
 */

export const TAB_NAME_MAX = 120;

export type TabNameResult = { ok: true; name: string } | { ok: false; error: string };

// eslint-disable-next-line no-control-regex
const CONTROL = /[\u0000-\u001f\u007f-\u009f]/;

export function normalizeTabName(raw: string): TabNameResult {
  const trimmed = raw.trim();
  if (trimmed === "" || /^\.sql$/i.test(trimmed)) return { ok: false, error: "A tab needs a name." };
  if (/[/\\]/.test(trimmed)) return { ok: false, error: "A name can't contain / or \\." };
  if (CONTROL.test(trimmed)) return { ok: false, error: "A name can't contain control characters." };
  const name = /\.sql$/i.test(trimmed) ? trimmed : `${trimmed}.sql`;
  if (name.length > TAB_NAME_MAX) {
    return { ok: false, error: `A name can be at most ${TAB_NAME_MAX} characters.` };
  }
  return { ok: true, name };
}
