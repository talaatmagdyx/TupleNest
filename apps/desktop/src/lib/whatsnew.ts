/**
 * What's new, bundled with the app: a few lines per version, shown once after
 * an update. The full story is CHANGELOG.md, one click away.
 *
 * A version with no entry here shows nothing — a patch release need not say
 * anything — and is still recorded as seen.
 */

export type NewsItem = { icon: string; title: string; text: string; tone: "accent" | "info" | "success" | "warn" };

export const RELEASE_NOTES: Record<string, NewsItem[]> = {
  "0.2.4": [
    {
      icon: "◇",
      title: "Confirmations are checked by the app's core",
      text: "A write on prod or staging that needs your OK can't run without it, and a transaction can only be committed or rolled back from the tab that opened it.",
      tone: "success",
    },
    {
      icon: "◷",
      title: "Safer cancel and terminate",
      text: "Cancel and Terminate in the session monitor act only on the session you picked, ask on prod and staging, and are recorded in the audit log.",
      tone: "accent",
    },
  ],
  "0.2.3": [
    {
      icon: "◷",
      title: "A time limit on every query",
      text: "Set per connection or per environment; otherwise 60 s on prod and staging and 5 minutes elsewhere. Run ▾ › Run without timeout lifts it for one statement.",
      tone: "accent",
    },
    {
      icon: "◇",
      title: "Every write asks on prod and staging",
      text: "An UPDATE or DELETE with a WHERE, or an INSERT, now asks first with one click. Dry runs also check deferred constraints and wait at most 5 s for a lock.",
      tone: "success",
    },
    {
      icon: "⚡",
      title: "Faster on big, remote and pooled databases",
      text: "Opening a schema no longer reads the whole catalog, and connecting takes fewer round trips: about twice as fast through a port-forward and a pooler.",
      tone: "info",
    },
  ],
  "0.2.2": [
    {
      icon: "▶",
      title: "Run the statement at the cursor, or a script",
      text: "⌘↵ runs the statement under the cursor; ⇧⌘↵ runs every statement in order and stops at the first error.",
      tone: "accent",
    },
    {
      icon: "▦",
      title: "A faster results grid",
      text: "Filter every loaded row, pin columns, and copy rows as CSV, Markdown or INSERT statements.",
      tone: "info",
    },
    {
      icon: "◇",
      title: "Safer on production",
      text: "A warning before a query that would scan a huge table, a default timeout per environment, and a notification when a long query finishes.",
      tone: "success",
    },
    {
      icon: "▤",
      title: "Tabs and files that stay",
      text: "Tabs reopen after a restart, can be renamed, and save to or open from .sql files. Export a data dictionary as Markdown or HTML.",
      tone: "info",
    },
  ],
  "0.2.1": [
    {
      icon: "◇",
      title: "Dry run, and safer schema changes",
      text: "See what an UPDATE or DELETE would change before it does, rolled back. On prod and staging, schema changes say which lock they take and offer a safer form.",
      tone: "success",
    },
    {
      icon: "✦",
      title: "The assistant reads plans, not rows",
      text: "Ask about a plan or a result's shape, see exactly what will be sent, and choose what it may receive per environment. Claude can run through your own Claude Code.",
      tone: "accent",
    },
    {
      icon: "⇄",
      title: "Compare plans, share a workspace",
      text: "Put two plans side by side, and share connection profiles (never passwords) or keep queries and notebooks as files.",
      tone: "info",
    },
  ],
  // 0.1.1 was never published; its notes are 0.2.0's, so beta.11 users see them.
  "0.2.0": [
    {
      icon: "◆",
      title: "Safer by default",
      text: "Read-only holds in more cases, the guard asks on every connection, staging is audited, and CSV import never changes a value.",
      tone: "success",
    },
    {
      icon: "✦",
      title: "The assistant",
      text: "Ask in plain English, explain a slow query, fix an error. Your own Anthropic key, or a model on this computer.",
      tone: "accent",
    },
    {
      icon: "⇄",
      title: "MCP server",
      text: "Claude Desktop, Claude Code and Cursor can query the connections you allow, with read-only and guard rules applied.",
      tone: "info",
    },
    {
      icon: "▦",
      title: "Dashboards and notebooks",
      text: "Pin saved queries as charts that refresh, and keep notes, queries and charts together in a notebook.",
      tone: "success",
    },
    {
      icon: "⇩",
      title: "Backup, restore, users and roles",
      text: "Back up and restore with your own pg_dump and pg_restore, and see what each role may do to each table.",
      tone: "warn",
    },
  ],
};

/** Notes for `version`, or none. */
export function notesFor(version: string): NewsItem[] {
  return RELEASE_NOTES[version] ?? [];
}

/** Settings keys: the version whose notes were last seen, and whether the
 *  first-run tour has been finished or skipped. */
export const SEEN_VERSION_KEY = "whats_new_seen";
export const TOUR_DONE_KEY = "tour_done";

/**
 * What to show at start-up, given the stored settings.
 *
 * - The first launch — no tour finished or skipped, and no saved
 *   connection — shows the tour. Someone upgrading from a build before the
 *   tour has connections, so it is not their first launch and they get what's
 *   new instead.
 * - Otherwise what's new, for a version not seen before that has notes; never
 *   for a new user, who has nothing to compare with.
 */
export function startupDialog(
  version: string,
  seen: { tourDone: boolean; version: string | null; hasProfiles: boolean },
): "tour" | "news" | null {
  if (!version) return null;
  if (!seen.tourDone && !seen.hasProfiles) return "tour";
  const known = seen.version !== null || seen.hasProfiles;
  if (known && seen.version !== version && notesFor(version).length > 0) return "news";
  return null;
}
