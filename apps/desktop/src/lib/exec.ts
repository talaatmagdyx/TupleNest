import { invoke } from "@tauri-apps/api/core";

/*
 * Who is running a statement, and the confirmation for one that asks first.
 *
 * The core decides both (`check_tx_owner`, `check_confirmed` in pg.rs): a
 * transaction belongs to the editor tab that began it, and a statement that
 * asks first on this connection runs only with a single-use confirmation from
 * `pg_approve`, for exactly that statement. The window still asks before it
 * sends; these are what it sends with the statement.
 */

let activeTab: string | null = null;

/** The editor tab in front, kept by App. Read once when an action starts. */
export function setActiveTab(id: string | null): void {
  activeTab = id;
}

/** The owner id the core knows the active editor tab by. */
export function activeTabOwner(): string | null {
  return activeTab ? tabOwner(activeTab) : null;
}

export function tabOwner(tabId: string): string {
  return `tab:${tabId}`;
}

/** What the core refuses a statement with when it came unconfirmed. */
export const NEEDS_CONFIRMATION = "Needs confirmation:";

export function needsConfirmation(message: string): boolean {
  return message.includes(NEEDS_CONFIRMATION);
}

/**
 * A confirmation for this exact statement, after the user has answered the
 * window's question. Null when the statement does not ask on this connection.
 */
export async function approve(
  sql: string,
  params: unknown[] | null | undefined,
  dryRun = false,
): Promise<string | null> {
  return (
    (await invoke<string | null>("pg_approve", {
      sql,
      params: params ?? null,
      dryRun,
    })) ?? null
  );
}
