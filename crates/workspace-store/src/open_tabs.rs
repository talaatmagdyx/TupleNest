//! The editor's open tabs, kept so they reopen after a restart.
//!
//! One JSON document in the `settings` table under [`OPEN_TABS_KEY`], written
//! whole each time: the tabs in order, each one's name and text (unsaved text
//! too, as typed — it is the user's work, so it is not redacted), whether it
//! was dirty, whether it had been linked to a `.sql` file, and which was
//! active. File handles and paths are never part of it.
//!
//! The store holds the snapshot to two caps, [`MAX_OPEN_TABS`] tabs and
//! [`MAX_OPEN_TABS_BYTES`] of names and text, whatever the page sent. Beyond
//! them the active tab and then the newest (rightmost) tabs are kept, and the
//! snapshot says how many were left out.
//!
//! [`RESTORE_TABS_KEY`] is the Settings switch. Off, nothing is saved and the
//! stored snapshot is deleted.

use rusqlite::params;

use crate::{Store, StoreError};

/// The settings row holding the snapshot.
pub const OPEN_TABS_KEY: &str = "open_tabs";
/// The settings row holding the "Reopen tabs after a restart" switch.
pub const RESTORE_TABS_KEY: &str = "restore_tabs";
/// Tabs a snapshot keeps at most.
pub const MAX_OPEN_TABS: usize = 50;
/// Bytes of tab names and text a snapshot keeps at most.
pub const MAX_OPEN_TABS_BYTES: usize = 5 * 1024 * 1024;

/// One tab as kept across a restart.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OpenTab {
    pub name: String,
    pub sql: String,
    #[serde(default)]
    pub dirty: bool,
    /// It was linked to a `.sql` file. The link itself is not kept.
    #[serde(default)]
    pub was_file: bool,
}

/// The open tabs and which one is active.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OpenTabs {
    pub tabs: Vec<OpenTab>,
    pub active: usize,
    /// Tabs the caps left out when this was saved.
    #[serde(default)]
    pub dropped: usize,
}

fn tab_bytes(t: &OpenTab) -> usize {
    t.name.len() + t.sql.len()
}

/// Hold `s` to the caps: the active tab first, then from the newest tab
/// back, while both caps allow. Order is kept; `dropped` counts the rest.
pub fn cap_open_tabs(s: OpenTabs) -> OpenTabs {
    let n = s.tabs.len();
    if n == 0 {
        return OpenTabs {
            tabs: Vec::new(),
            active: 0,
            dropped: 0,
        };
    }
    let active = s.active.min(n - 1);
    let mut keep = vec![false; n];
    let (mut count, mut bytes) = (0usize, 0usize);
    let order = std::iter::once(active).chain((0..n).rev().filter(|&i| i != active));
    for i in order {
        if count == MAX_OPEN_TABS {
            break;
        }
        let b = tab_bytes(&s.tabs[i]);
        // A tab that does not fit is skipped, not cut: half a script is
        // worse than none.
        if bytes + b <= MAX_OPEN_TABS_BYTES {
            keep[i] = true;
            count += 1;
            bytes += b;
        }
    }
    let new_active = keep[..active].iter().filter(|k| **k).count();
    let active_kept = keep[active];
    let tabs: Vec<OpenTab> = s
        .tabs
        .into_iter()
        .zip(&keep)
        .filter_map(|(t, k)| k.then_some(t))
        .collect();
    let active = if active_kept {
        new_active
    } else {
        tabs.len().saturating_sub(1)
    };
    OpenTabs {
        dropped: n - tabs.len(),
        tabs,
        active,
    }
}

/// What a save did.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OpenTabsSaved {
    /// False when the switch is off and nothing was written.
    pub saved: bool,
    pub kept: usize,
    pub dropped: usize,
}

impl Store {
    /// The switch. On unless turned off.
    pub fn restore_tabs_enabled(&self) -> Result<bool, StoreError> {
        Ok(self.setting_get::<bool>(RESTORE_TABS_KEY)?.unwrap_or(true))
    }

    /// Set the switch. Off also deletes the stored snapshot.
    pub fn set_restore_tabs(&self, on: bool) -> Result<(), StoreError> {
        self.setting_set(RESTORE_TABS_KEY, &on)?;
        if !on {
            self.open_tabs_clear()?;
        }
        Ok(())
    }

    /// Replace the snapshot, held to the caps. Nothing is written while the
    /// switch is off.
    pub fn open_tabs_save(&self, snapshot: OpenTabs) -> Result<OpenTabsSaved, StoreError> {
        if !self.restore_tabs_enabled()? {
            return Ok(OpenTabsSaved {
                saved: false,
                kept: 0,
                dropped: 0,
            });
        }
        let s = cap_open_tabs(snapshot);
        self.setting_set(OPEN_TABS_KEY, &s)?;
        Ok(OpenTabsSaved {
            saved: true,
            kept: s.tabs.len(),
            dropped: s.dropped,
        })
    }

    /// The snapshot, or None when the switch is off, nothing was saved, or
    /// it holds no tabs. A row that does not parse is an error
    /// ([`StoreError::Json`]); the caller decides to ignore it.
    pub fn open_tabs_load(&self) -> Result<Option<OpenTabs>, StoreError> {
        if !self.restore_tabs_enabled()? {
            return Ok(None);
        }
        let Some(s) = self.setting_get::<OpenTabs>(OPEN_TABS_KEY)? else {
            return Ok(None);
        };
        // Held to the caps again: the row may have been written by something
        // other than `open_tabs_save`. The count left out at save time stays.
        let earlier = s.dropped;
        let mut s = cap_open_tabs(s);
        s.dropped += earlier;
        Ok((!s.tabs.is_empty()).then_some(s))
    }

    pub fn open_tabs_clear(&self) -> Result<(), StoreError> {
        self.conn
            .execute("DELETE FROM settings WHERE key=?1", params![OPEN_TABS_KEY])?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tab(name: &str, sql: &str) -> OpenTab {
        OpenTab {
            name: name.into(),
            sql: sql.into(),
            dirty: false,
            was_file: false,
        }
    }

    #[test]
    fn round_trip_keeps_order_text_dirty_file_and_active() {
        let store = Store::open_in_memory().unwrap();
        let snap = OpenTabs {
            tabs: vec![
                tab("a.sql", "select 1"),
                OpenTab {
                    dirty: true,
                    ..tab("b.sql", "ALTER ROLE x PASSWORD 'secret'")
                },
                OpenTab {
                    was_file: true,
                    ..tab("report.sql", "select 3")
                },
            ],
            active: 1,
            dropped: 0,
        };
        let r = store.open_tabs_save(snap.clone()).unwrap();
        assert_eq!(
            r,
            OpenTabsSaved {
                saved: true,
                kept: 3,
                dropped: 0
            }
        );
        // As typed: the editor's own text is not redacted.
        assert_eq!(store.open_tabs_load().unwrap(), Some(snap));
    }

    #[test]
    fn nothing_saved_loads_none() {
        let store = Store::open_in_memory().unwrap();
        assert_eq!(store.open_tabs_load().unwrap(), None);
        assert!(store.restore_tabs_enabled().unwrap(), "on by default");
    }

    #[test]
    fn tab_count_cap_keeps_the_active_and_the_newest() {
        let tabs: Vec<_> = (0..60).map(|i| tab(&format!("t{i}"), "x")).collect();
        let s = cap_open_tabs(OpenTabs {
            tabs,
            active: 2,
            dropped: 0,
        });
        assert_eq!(s.tabs.len(), MAX_OPEN_TABS);
        assert_eq!(s.dropped, 10);
        // t2 (active), then t11..t59, in their original order.
        assert_eq!(s.tabs[0].name, "t2");
        assert_eq!(s.tabs[1].name, "t11");
        assert_eq!(s.tabs.last().unwrap().name, "t59");
        assert_eq!(s.active, 0);
    }

    #[test]
    fn size_cap_drops_the_oldest_and_never_cuts_a_tab() {
        let big = "x".repeat(2 * 1024 * 1024);
        let tabs = vec![
            tab("old", &big),
            tab("mid", &big),
            tab("new", &big),
            tab("small", "select 1"),
        ];
        let store = Store::open_in_memory().unwrap();
        let r = store
            .open_tabs_save(OpenTabs {
                tabs,
                active: 3,
                dropped: 0,
            })
            .unwrap();
        assert_eq!((r.kept, r.dropped), (3, 1));
        let s = store.open_tabs_load().unwrap().unwrap();
        let names: Vec<_> = s.tabs.iter().map(|t| t.name.as_str()).collect();
        assert_eq!(names, ["mid", "new", "small"]);
        assert_eq!(s.active, 2);
        assert_eq!(s.dropped, 1);
        assert!(s
            .tabs
            .iter()
            .all(|t| t.name == "small" || t.sql.len() == big.len()));
    }

    #[test]
    fn an_active_tab_too_big_to_keep_moves_active_to_the_newest_kept() {
        let s = cap_open_tabs(OpenTabs {
            tabs: vec![
                tab("a", "1"),
                tab("huge", &"x".repeat(MAX_OPEN_TABS_BYTES + 1)),
                tab("b", "2"),
            ],
            active: 1,
            dropped: 0,
        });
        assert_eq!(s.tabs.len(), 2);
        assert_eq!(s.active, 1);
        assert_eq!(s.tabs[s.active].name, "b");
    }

    #[test]
    fn an_out_of_range_active_index_is_clamped() {
        let s = cap_open_tabs(OpenTabs {
            tabs: vec![tab("a", "1"), tab("b", "2")],
            active: 9,
            dropped: 0,
        });
        assert_eq!(s.active, 1);
    }

    #[test]
    fn corrupt_or_partial_rows_are_errors_not_panics() {
        let store = Store::open_in_memory().unwrap();
        for bad in [
            r#"{"tabs":[{"name":"a","sql":"sel"#, // cut off mid-write
            r#"{"tabs":"nope","active":0}"#,
            r#"[1,2,3]"#,
            "not json",
        ] {
            store
                .conn
                .execute(
                    "INSERT OR REPLACE INTO settings (key, value_json, updated_at)
                     VALUES (?1, ?2, 0)",
                    params![OPEN_TABS_KEY, bad],
                )
                .unwrap();
            assert!(
                matches!(store.open_tabs_load(), Err(StoreError::Json(_))),
                "{bad}"
            );
        }
        // And a good save replaces it.
        store
            .open_tabs_save(OpenTabs {
                tabs: vec![tab("a", "1")],
                active: 0,
                dropped: 0,
            })
            .unwrap();
        assert!(store.open_tabs_load().unwrap().is_some());
    }

    #[test]
    fn an_empty_snapshot_loads_none() {
        let store = Store::open_in_memory().unwrap();
        store
            .open_tabs_save(OpenTabs {
                tabs: vec![],
                active: 0,
                dropped: 0,
            })
            .unwrap();
        assert_eq!(store.open_tabs_load().unwrap(), None);
    }

    #[test]
    fn switch_off_clears_and_stops_saving() {
        let store = Store::open_in_memory().unwrap();
        let snap = OpenTabs {
            tabs: vec![tab("a", "1")],
            active: 0,
            dropped: 0,
        };
        store.open_tabs_save(snap.clone()).unwrap();
        store.set_restore_tabs(false).unwrap();
        assert!(!store.restore_tabs_enabled().unwrap());
        let raw: Option<String> = store.setting_get(OPEN_TABS_KEY).unwrap();
        assert_eq!(raw, None, "the row is deleted, not just hidden");
        assert_eq!(store.open_tabs_load().unwrap(), None);
        // Saves while off write nothing.
        assert!(!store.open_tabs_save(snap.clone()).unwrap().saved);
        store.set_restore_tabs(true).unwrap();
        assert_eq!(store.open_tabs_load().unwrap(), None);
        store.open_tabs_save(snap.clone()).unwrap();
        assert_eq!(store.open_tabs_load().unwrap(), Some(snap));
    }
}
