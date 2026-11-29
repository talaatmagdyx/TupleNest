//! Settings › MCP server › Highest MCP access by environment.
//!
//! A ceiling over every connection's own access, by its environment tag. By
//! default it is what has always applied: prod and staging at most read only,
//! test and dev up to read and write. The user can lower prod and staging to
//! off, so no AI tool can see them at all, and test and dev to read only.
//!
//! Applied where the MCP server resolves a connection's access
//! (`McpServer::visible`): a connection capped at off is left out there, so
//! it is not listed and naming it gets the answer a name never saved gets.

use serde::{Deserialize, Serialize};
use tuplenest_workspace_store::{McpAccess, Store};

/// The settings row. Reserved: only the `mcp_env_caps_*` commands write it.
pub const SETTINGS_KEY: &str = "mcp_env_caps";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct EnvCaps {
    /// `read_only` (default) or `off`.
    pub prod: McpAccess,
    /// `read_only` (default) or `off`.
    pub staging: McpAccess,
    /// `read_write` (default) or `read_only`.
    pub test: McpAccess,
    /// `read_write` (default) or `read_only`.
    pub dev: McpAccess,
}

impl Default for EnvCaps {
    fn default() -> Self {
        Self {
            prod: McpAccess::ReadOnly,
            staging: McpAccess::ReadOnly,
            test: McpAccess::ReadWrite,
            dev: McpAccess::ReadWrite,
        }
    }
}

fn rank(a: McpAccess) -> u8 {
    match a {
        McpAccess::Off => 0,
        McpAccess::ReadOnly => 1,
        McpAccess::ReadWrite => 2,
    }
}

impl EnvCaps {
    /// The lowest every cap can be: what a row that cannot be read means.
    pub fn strictest() -> Self {
        Self {
            prod: McpAccess::Off,
            staging: McpAccess::Off,
            test: McpAccess::ReadOnly,
            dev: McpAccess::ReadOnly,
        }
    }

    /// Only the choices Settings offers. Read and write is never a cap for
    /// prod or staging, and test and dev are not capped at off.
    pub fn validate(&self) -> Result<(), String> {
        for (env, cap) in [("prod", self.prod), ("staging", self.staging)] {
            if cap == McpAccess::ReadWrite {
                return Err(format!(
                    "{env} can be capped at read only or off, not read and write"
                ));
            }
        }
        for (env, cap) in [("test", self.test), ("dev", self.dev)] {
            if cap == McpAccess::Off {
                return Err(format!(
                    "{env} can be capped at read and write or read only"
                ));
            }
        }
        Ok(())
    }

    /// The highest access for a connection with this tag. An unknown tag or
    /// none is not capped here; its own setting still applies.
    pub fn cap(&self, env: Option<&str>) -> McpAccess {
        match env {
            Some("prod") => self.prod,
            Some("staging") => self.staging,
            Some("test") => self.test,
            Some("dev") => self.dev,
            _ => McpAccess::ReadWrite,
        }
    }

    /// `access`, held to the cap for `env`.
    pub fn apply(&self, access: McpAccess, env: Option<&str>) -> McpAccess {
        let cap = self.cap(env);
        if rank(access) > rank(cap) {
            cap
        } else {
            access
        }
    }
}

/// The stored caps, the defaults when nothing is stored. A row that does
/// not read as caps, or holds a value Settings never offers, is an error.
pub fn load(store: &Store) -> Result<EnvCaps, String> {
    let caps = store
        .setting_get::<EnvCaps>(SETTINGS_KEY)
        .map_err(|e| e.to_string())?
        .unwrap_or_default();
    caps.validate()?;
    Ok(caps)
}

/// For the MCP server: a row that cannot be read means the strictest caps,
/// never the defaults. Nothing is widened by a damaged row.
pub fn load_or_strictest(store: &Store) -> EnvCaps {
    load(store).unwrap_or_else(|e| {
        tracing::warn!(component = "mcp", error = %e, "MCP environment caps unreadable; using the strictest");
        EnvCaps::strictest()
    })
}

pub fn save(store: &Store, caps: &EnvCaps) -> Result<(), String> {
    caps.validate()?;
    store
        .setting_set(SETTINGS_KEY, caps)
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub fn mcp_env_caps_get(state: tauri::State<'_, crate::AppState>) -> Result<EnvCaps, String> {
    load(&*state.store.lock().map_err(|_| "store lock poisoned")?)
}

#[tauri::command]
pub fn mcp_env_caps_set(
    state: tauri::State<'_, crate::AppState>,
    caps: EnvCaps,
) -> Result<EnvCaps, String> {
    let store = state.store.lock().map_err(|_| "store lock poisoned")?;
    save(&store, &caps)?;
    tracing::info!(
        component = "mcp",
        prod = caps.prod.as_str(),
        staging = caps.staging.as_str(),
        test = caps.test.as_str(),
        dev = caps.dev.as_str(),
        "MCP environment caps changed"
    );
    Ok(caps)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_default_is_todays_rule() {
        let d = EnvCaps::default();
        assert_eq!(d.cap(Some("prod")), McpAccess::ReadOnly);
        assert_eq!(d.cap(Some("staging")), McpAccess::ReadOnly);
        assert_eq!(d.cap(Some("test")), McpAccess::ReadWrite);
        assert_eq!(d.cap(Some("dev")), McpAccess::ReadWrite);
        assert_eq!(d.cap(None), McpAccess::ReadWrite);
        assert_eq!(d.cap(Some("qa")), McpAccess::ReadWrite);
        let s = Store::open_in_memory().unwrap();
        assert_eq!(load(&s).unwrap(), d, "nothing stored");
        // A row with only some environments fills in the rest.
        s.setting_set(SETTINGS_KEY, &serde_json::json!({"prod": "off"}))
            .unwrap();
        let c = load(&s).unwrap();
        assert_eq!(c.prod, McpAccess::Off);
        assert_eq!(c.staging, McpAccess::ReadOnly);
        assert_eq!(c.dev, McpAccess::ReadWrite);
    }

    #[test]
    fn a_cap_only_lowers() {
        let c = EnvCaps {
            prod: McpAccess::Off,
            test: McpAccess::ReadOnly,
            ..Default::default()
        };
        assert_eq!(c.apply(McpAccess::ReadOnly, Some("prod")), McpAccess::Off);
        assert_eq!(
            c.apply(McpAccess::ReadWrite, Some("test")),
            McpAccess::ReadOnly
        );
        assert_eq!(c.apply(McpAccess::Off, Some("test")), McpAccess::Off);
        assert_eq!(
            c.apply(McpAccess::ReadOnly, Some("staging")),
            McpAccess::ReadOnly
        );
        assert_eq!(
            c.apply(McpAccess::ReadWrite, Some("dev")),
            McpAccess::ReadWrite
        );
        assert_eq!(c.apply(McpAccess::ReadWrite, None), McpAccess::ReadWrite);
    }

    #[test]
    fn choices_settings_never_offers_are_refused_and_a_bad_row_is_strictest() {
        let s = Store::open_in_memory().unwrap();
        for bad in [
            EnvCaps {
                prod: McpAccess::ReadWrite,
                ..Default::default()
            },
            EnvCaps {
                staging: McpAccess::ReadWrite,
                ..Default::default()
            },
            EnvCaps {
                test: McpAccess::Off,
                ..Default::default()
            },
            EnvCaps {
                dev: McpAccess::Off,
                ..Default::default()
            },
        ] {
            assert!(save(&s, &bad).is_err(), "{bad:?}");
        }
        assert_eq!(load(&s).unwrap(), EnvCaps::default(), "nothing was saved");
        // Written around the commands: refused on load, and the server
        // falls back to the strictest caps rather than to the defaults.
        s.setting_set(SETTINGS_KEY, &serde_json::json!({"prod": "read_write"}))
            .unwrap();
        assert!(load(&s).is_err());
        assert_eq!(load_or_strictest(&s), EnvCaps::strictest());
        s.setting_set(SETTINGS_KEY, &serde_json::json!({"prod": "everything"}))
            .unwrap();
        assert_eq!(load_or_strictest(&s), EnvCaps::strictest());
        let ok = EnvCaps {
            prod: McpAccess::Off,
            staging: McpAccess::Off,
            test: McpAccess::ReadOnly,
            dev: McpAccess::ReadOnly,
        };
        save(&s, &ok).unwrap();
        assert_eq!(load(&s).unwrap(), ok);
        let json = serde_json::to_string(&ok).unwrap();
        assert_eq!(
            json,
            r#"{"prod":"off","staging":"off","test":"read_only","dev":"read_only"}"#
        );
    }
}
