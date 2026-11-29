//! Reopening the editor's tabs after a restart.
//!
//! The snapshot and its switch are settings rows the generic `settings_*`
//! commands may not touch (`reserved_setting` in main.rs): only these
//! commands write them, so the caps in the store always apply and turning
//! the switch off always clears the snapshot.
//!
//! No file handle or path is part of a snapshot (`sql_files.rs` keeps those
//! for the session only); a tab that was linked to a file comes back with
//! `wasFile` set and asks where on its next Save.

use tuplenest_workspace_store::{OpenTabs, OpenTabsSaved, Store};

fn lock(state: &crate::AppState) -> Result<std::sync::MutexGuard<'_, Store>, String> {
    state
        .store
        .lock()
        .map_err(|_| "store lock poisoned".to_string())
}

/// The snapshot, or None. Anything wrong with it — a row cut short by a
/// crash, a schema it does not match, a store error — is logged and ignored:
/// the app opens with a fresh tab rather than not at all.
pub(crate) fn load_or_ignore(store: &Store) -> Option<OpenTabs> {
    match store.open_tabs_load() {
        Ok(s) => s,
        Err(e) => {
            tracing::warn!(component = "open_tabs", error = %e, "ignoring the saved tabs");
            None
        }
    }
}

#[tauri::command]
pub fn open_tabs_load(state: tauri::State<'_, crate::AppState>) -> Option<OpenTabs> {
    lock(&state).ok().and_then(|s| load_or_ignore(&s))
}

#[tauri::command]
pub fn open_tabs_save(
    state: tauri::State<'_, crate::AppState>,
    snapshot: OpenTabs,
) -> Result<OpenTabsSaved, String> {
    lock(&state)?
        .open_tabs_save(snapshot)
        .map_err(|e| e.to_string())
}

/// The "Reopen tabs after a restart" switch.
#[tauri::command]
pub fn restore_tabs_get(state: tauri::State<'_, crate::AppState>) -> Result<bool, String> {
    lock(&state)?
        .restore_tabs_enabled()
        .map_err(|e| e.to_string())
}

/// Set the switch. Off deletes the saved tabs.
#[tauri::command]
pub fn restore_tabs_set(state: tauri::State<'_, crate::AppState>, on: bool) -> Result<(), String> {
    lock(&state)?
        .set_restore_tabs(on)
        .map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use tuplenest_workspace_store::{OpenTab, OPEN_TABS_KEY};

    #[test]
    fn a_corrupt_snapshot_is_ignored_not_fatal() {
        let store = Store::open_in_memory().unwrap();
        // Valid JSON, wrong shape: what a half-migrated or hand-edited row
        // looks like. (Truncated JSON is covered in the store's own tests.)
        store
            .setting_set(OPEN_TABS_KEY, &serde_json::json!({"tabs": [{"name": 1}]}))
            .unwrap();
        assert_eq!(load_or_ignore(&store), None);
    }

    #[test]
    fn a_good_snapshot_loads() {
        let store = Store::open_in_memory().unwrap();
        let snap = OpenTabs {
            tabs: vec![OpenTab {
                name: "a.sql".into(),
                sql: "select 1".into(),
                dirty: true,
                was_file: true,
            }],
            active: 0,
            dropped: 0,
        };
        store.open_tabs_save(snap.clone()).unwrap();
        assert_eq!(load_or_ignore(&store), Some(snap));
    }

    #[test]
    fn the_snapshot_and_switch_rows_are_reserved() {
        assert!(crate::reserved_setting(tuplenest_workspace_store::OPEN_TABS_KEY).is_err());
        assert!(crate::reserved_setting(tuplenest_workspace_store::RESTORE_TABS_KEY).is_err());
    }
}
