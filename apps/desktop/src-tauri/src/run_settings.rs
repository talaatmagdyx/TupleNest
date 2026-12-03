//! Settings › General › Running queries, the part the core enforces: a
//! default statement timeout per environment.
//!
//! The row (`run_settings`) is written by the WebView through the generic
//! settings commands; the heavy-query warning's fields in it are the
//! WebView's alone and are ignored here. What is read here is a ceiling the
//! server enforces, so it is applied at connect, the way a connection's own
//! timeout always has been: `SET statement_timeout` on the session
//! (`default_statement_timeout_ms` in the driver config). The server's own
//! timer then cancels a runaway statement whatever the window is doing.
//!
//! Precedence: the connection's own timeout, when it has one (non-zero),
//! wins; then the default for its environment; then the built-in default
//! ([`BUILTIN_TIMEOUTS`]: 60 s on prod and staging, 5 min elsewhere). So
//! every query has a limit; Run ▾ › Run without timeout lifts it for one
//! statement on PostgreSQL. On SQLite the driver's own timer enforces it.

use crate::connections::MAX_STATEMENT_TIMEOUT_MS;

/// The settings row's key, shared with the WebView (`RUN_SETTINGS_KEY`).
pub const SETTINGS_KEY: &str = "run_settings";

/// Applied when neither the connection nor Settings sets a timeout.
pub const BUILTIN_TIMEOUTS: EnvTimeouts = EnvTimeouts {
    prod: 60_000,
    staging: 60_000,
    test: 300_000,
    dev: 300_000,
    untagged: 300_000,
};

/// Default statement timeouts, in milliseconds; 0 is the built-in default.
#[derive(serde::Deserialize, serde::Serialize, Clone, Copy, Debug, Default, PartialEq, Eq)]
#[serde(default, rename_all = "camelCase")]
pub struct EnvTimeouts {
    pub prod: u64,
    pub staging: u64,
    pub test: u64,
    pub dev: u64,
    /// A connection with no environment tag, or one this build does not know.
    pub untagged: u64,
}

impl EnvTimeouts {
    /// The default for an environment tag.
    /// A value left at 0 (not set) takes the built-in default, so every
    /// query has a limit.
    pub fn for_env(&self, env: Option<&str>) -> u64 {
        let pick = |t: &EnvTimeouts| match env.map(str::trim) {
            Some("prod") => t.prod,
            Some("staging") => t.staging,
            Some("test") => t.test,
            Some("dev") => t.dev,
            _ => t.untagged,
        };
        match pick(self) {
            0 => pick(&BUILTIN_TIMEOUTS),
            ms => ms,
        }
    }
}

/// The part of the row the core reads. Unknown fields (the WebView's own)
/// are ignored; a missing or malformed row is all defaults.
#[derive(serde::Deserialize, Clone, Copy, Debug, Default, PartialEq, Eq)]
#[serde(default, rename_all = "camelCase")]
pub struct RunSettings {
    pub timeouts: EnvTimeouts,
}

impl RunSettings {
    pub fn from_json(v: Option<serde_json::Value>) -> Self {
        v.and_then(|v| serde_json::from_value(v).ok())
            .unwrap_or_default()
    }

    /// Read from the store; any failure is the defaults (no timeout).
    pub fn load(store: &std::sync::Mutex<tuplenest_workspace_store::Store>) -> Self {
        let Ok(store) = store.lock() else {
            return Self::default();
        };
        Self::from_json(store.setting_get(SETTINGS_KEY).ok().flatten())
    }
}

/// Where a session's statement timeout came from.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TimeoutSource {
    /// No timeout.
    #[default]
    None,
    /// The connection's own setting.
    Connection,
    /// The default for the connection's environment.
    Environment,
}

/// The statement timeout a session was opened with.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SessionTimeout {
    pub ms: u64,
    pub source: TimeoutSource,
    /// The environment tag, for saying which default applied.
    pub env: Option<String>,
    /// SQLite: the driver's own timer, with no "Run without timeout".
    pub sqlite: bool,
}

/// Connection setting > environment default > none. The environment default
/// is held to PostgreSQL's own ceiling, as the connection's is when saved.
pub fn resolve(
    connection_ms: Option<u64>,
    env: Option<&str>,
    defaults: &EnvTimeouts,
) -> SessionTimeout {
    let env_owned = env.map(str::to_string);
    match connection_ms.filter(|ms| *ms > 0) {
        Some(ms) => SessionTimeout {
            ms,
            source: TimeoutSource::Connection,
            env: env_owned,
            sqlite: false,
        },
        None => match defaults.for_env(env).min(MAX_STATEMENT_TIMEOUT_MS) {
            0 => SessionTimeout {
                ms: 0,
                source: TimeoutSource::None,
                env: env_owned,
                sqlite: false,
            },
            ms => SessionTimeout {
                ms,
                source: TimeoutSource::Environment,
                env: env_owned,
                sqlite: false,
            },
        },
    }
}

/// A timeout as people say it: "60 s", "1.5 s", "250 ms".
fn human(ms: u64) -> String {
    if ms < 1_000 {
        format!("{ms} ms")
    } else if ms % 1_000 == 0 {
        format!("{} s", ms / 1_000)
    } else {
        format!("{:.1} s", ms as f64 / 1_000.0)
    }
}

/// What is added to a "Statement timed out" error: which limit it ran into,
/// where that limit is set, and the way round it.
pub fn timeout_note(t: &SessionTimeout) -> Option<String> {
    let whence = match t.source {
        TimeoutSource::None => return None,
        TimeoutSource::Connection => "this connection's own statement timeout".to_string(),
        TimeoutSource::Environment => format!(
            "the default statement timeout for {} connections (Settings › General)",
            t.env
                .as_deref()
                .filter(|e| matches!(*e, "prod" | "staging" | "test" | "dev"))
                .unwrap_or("untagged")
        ),
    };
    let way_round = if t.sqlite {
        "To allow longer, raise this connection's Query timeout."
    } else {
        "To run it with no limit, use Run ▾ › Run without timeout."
    };
    Some(format!(
        "It ran longer than {} — {whence}. {way_round}",
        human(t.ms)
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn defaults() -> EnvTimeouts {
        EnvTimeouts {
            prod: 60_000,
            staging: 120_000,
            test: 0,
            dev: 0,
            untagged: 30_000,
        }
    }

    #[test]
    fn the_connection_setting_wins() {
        let t = resolve(Some(5_000), Some("prod"), &defaults());
        assert_eq!(t.ms, 5_000);
        assert_eq!(t.source, TimeoutSource::Connection);
    }

    #[test]
    fn then_the_environment_default() {
        let t = resolve(None, Some("prod"), &defaults());
        assert_eq!((t.ms, t.source), (60_000, TimeoutSource::Environment));
        // 0 on the connection is "not set", as it is in the connection form.
        let t = resolve(Some(0), Some("staging"), &defaults());
        assert_eq!((t.ms, t.source), (120_000, TimeoutSource::Environment));
        // No tag, or one this build does not know, takes the untagged default.
        assert_eq!(resolve(None, None, &defaults()).ms, 30_000);
        assert_eq!(resolve(None, Some("qa"), &defaults()).ms, 30_000);
    }

    #[test]
    fn then_the_built_in_default() {
        let t = resolve(None, Some("dev"), &defaults());
        assert_eq!((t.ms, t.source), (300_000, TimeoutSource::Environment));
        assert_eq!(
            resolve(None, Some("prod"), &EnvTimeouts::default()).ms,
            60_000
        );
    }

    #[test]
    fn an_environment_default_is_held_to_the_server_ceiling() {
        let huge = EnvTimeouts {
            prod: u64::MAX,
            ..Default::default()
        };
        assert_eq!(
            resolve(None, Some("prod"), &huge).ms,
            MAX_STATEMENT_TIMEOUT_MS
        );
    }

    #[test]
    fn every_query_has_a_limit() {
        for env in [
            Some("prod"),
            Some("staging"),
            Some("test"),
            Some("dev"),
            None,
        ] {
            assert!(EnvTimeouts::default().for_env(env) > 0);
        }
    }

    #[test]
    fn reads_the_row_the_window_writes_and_ignores_its_other_fields() {
        let v = serde_json::json!({
            "heavyWarn": true,
            "heavyRows": 10_000_000,
            "timeouts": { "prod": 60000, "untagged": 1000 }
        });
        let s = RunSettings::from_json(Some(v));
        assert_eq!(s.timeouts.prod, 60_000);
        assert_eq!(s.timeouts.untagged, 1_000);
        assert_eq!(s.timeouts.dev, 0);
        // Malformed is defaults, not an error: the connect must not fail on it.
        assert_eq!(
            RunSettings::from_json(Some(serde_json::json!("nonsense"))),
            RunSettings::default()
        );
        assert_eq!(RunSettings::from_json(None), RunSettings::default());
    }

    #[test]
    fn the_timeout_error_says_which_limit_and_the_way_round_it() {
        let env = resolve(None, Some("prod"), &defaults());
        assert_eq!(
            timeout_note(&env).unwrap(),
            "It ran longer than 60 s — the default statement timeout for prod connections \
             (Settings › General). To run it with no limit, use Run ▾ › Run without timeout."
        );
        let own = resolve(Some(1_500), Some("dev"), &defaults());
        assert!(timeout_note(&own)
            .unwrap()
            .starts_with("It ran longer than 1.5 s — this connection's own statement timeout."));
        let short = resolve(Some(250), None, &defaults());
        assert!(timeout_note(&short).unwrap().contains("250 ms"));
        assert!(timeout_note(&resolve(None, Some("dev"), &defaults()))
            .unwrap()
            .contains("300 s"));
    }
}
