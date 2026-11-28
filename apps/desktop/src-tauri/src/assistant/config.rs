//! Assistant settings, and the Anthropic key's place in the keychain.
//!
//! The key is stored exactly as database passwords are: the value in the OS
//! keychain, an opaque `tn-secret-…` reference in `tuplenest.db`. The
//! reference never reaches the WebView — `AssistantSettingsOut` says only
//! whether a key is set — and `settings_get`/`settings_set` refuse the
//! settings key this lives under (see `main.rs`), so the WebView cannot point
//! the assistant at some other keychain entry, such as a database password,
//! and have it sent to api.anthropic.com as an API key.

use std::sync::Mutex;

use serde::{Deserialize, Serialize};
use tuplenest_credential_store::{CredentialStore, Secret};
use tuplenest_driver_api::SecretRef;
use tuplenest_workspace_store::Store;

use super::{anthropic, claude_code, ollama};

/// The settings row. Reserved: only the assistant commands read or write it.
pub const SETTINGS_KEY: &str = "assistant";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Provider {
    Anthropic,
    Ollama,
    /// The user's own Claude Code CLI, signed in by them (`"claudecode"`).
    ClaudeCode,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct AssistantConfig {
    /// Keychain reference for the Anthropic key. Never serialised to the WebView.
    pub anthropic_key_ref: Option<String>,
    pub ollama_enabled: bool,
    pub ollama_url: String,
    pub ollama_allow_remote: bool,
    /// The user's remembered opt-in to Ollama's cloud models, which run on
    /// ollama.com. Off by default; `assistant_ask` refuses them without it.
    pub ollama_allow_cloud: bool,
    /// Claude via the user's own Claude Code. Off by default.
    pub claude_code_enabled: bool,
    /// An explicit path to `claude`, checked before PATH and the usual places.
    pub claude_code_path: Option<String>,
    pub default_provider: Option<Provider>,
    pub default_model: Option<String>,
    /// What the assistant may receive: keys, index definitions and table
    /// sizes in the schema digest. Off by default; `build_prompt` is given
    /// them only when this is on.
    pub schema_details: bool,
    /// What the assistant may receive: a query plan, when the user presses
    /// Ask about this plan. On by default; `assistant_ask` and
    /// `assistant_preview` refuse `explainPlan` when it is off.
    pub allow_plans: bool,
    /// What the assistant may receive: a result's shape, when the user
    /// presses Ask about this result. On by default; `askResult` is refused
    /// when it is off.
    pub allow_result_shape: bool,
}

/// Refuse an action the user has switched off in Settings › Assistant ›
/// What the assistant may receive, whatever the WebView asked for.
pub fn check_allowed(c: &AssistantConfig, action: super::context::Action) -> Result<(), String> {
    use super::context::Action;
    match action {
        Action::ExplainPlan if !c.allow_plans => Err(
            "Sending query plans to the assistant is turned off. Turn on \u{201c}Query plans\u{201d} \
             in Settings \u{203a} Assistant \u{203a} What the assistant may receive."
                .into(),
        ),
        Action::AskResult if !c.allow_result_shape => Err(
            "Sending a result\u{2019}s shape to the assistant is turned off. Turn on \u{201c}Result \
             shape\u{201d} in Settings \u{203a} Assistant \u{203a} What the assistant may receive."
                .into(),
        ),
        _ => Ok(()),
    }
}

impl Default for AssistantConfig {
    fn default() -> Self {
        Self {
            anthropic_key_ref: None,
            ollama_enabled: false,
            ollama_url: ollama::DEFAULT_URL.to_string(),
            ollama_allow_remote: false,
            ollama_allow_cloud: false,
            claude_code_enabled: false,
            claude_code_path: None,
            default_provider: None,
            default_model: None,
            schema_details: false,
            allow_plans: true,
            allow_result_shape: true,
        }
    }
}

/// What the WebView is told. No reference, no key.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AssistantSettingsOut {
    pub anthropic_configured: bool,
    pub ollama_enabled: bool,
    pub ollama_url: String,
    pub ollama_allow_remote: bool,
    pub ollama_allow_cloud: bool,
    pub claude_code_enabled: bool,
    pub claude_code_path: Option<String>,
    pub default_provider: Option<Provider>,
    pub default_model: Option<String>,
    pub schema_details: bool,
    pub allow_plans: bool,
    pub allow_result_shape: bool,
}

impl From<&AssistantConfig> for AssistantSettingsOut {
    fn from(c: &AssistantConfig) -> Self {
        Self {
            schema_details: c.schema_details,
            allow_plans: c.allow_plans,
            allow_result_shape: c.allow_result_shape,
            anthropic_configured: c.anthropic_key_ref.is_some(),
            ollama_enabled: c.ollama_enabled,
            ollama_url: c.ollama_url.clone(),
            ollama_allow_remote: c.ollama_allow_remote,
            ollama_allow_cloud: c.ollama_allow_cloud,
            claude_code_enabled: c.claude_code_enabled,
            claude_code_path: c.claude_code_path.clone(),
            default_provider: c.default_provider,
            default_model: c.default_model.clone(),
        }
    }
}

/// The fields the WebView may change.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AssistantSettingsIn {
    /// What the assistant may receive. Missing (an older WebView) keeps what
    /// is stored, so nothing is turned on or off by accident.
    #[serde(default)]
    pub schema_details: Option<bool>,
    #[serde(default)]
    pub allow_plans: Option<bool>,
    #[serde(default)]
    pub allow_result_shape: Option<bool>,
    pub ollama_enabled: bool,
    pub ollama_url: String,
    pub ollama_allow_remote: bool,
    /// Missing means off: an older WebView never opts in by accident.
    #[serde(default)]
    pub ollama_allow_cloud: bool,
    /// Missing means off, as above.
    #[serde(default)]
    pub claude_code_enabled: bool,
    #[serde(default)]
    pub claude_code_path: Option<String>,
    pub default_provider: Option<Provider>,
    pub default_model: Option<String>,
}

fn lock(store: &Mutex<Store>) -> Result<std::sync::MutexGuard<'_, Store>, String> {
    store.lock().map_err(|_| "store lock poisoned".to_string())
}

pub fn load(store: &Mutex<Store>) -> Result<AssistantConfig, String> {
    Ok(lock(store)?
        .setting_get::<AssistantConfig>(SETTINGS_KEY)
        .map_err(|e| e.to_string())?
        .unwrap_or_default())
}

fn save(store: &Mutex<Store>, c: &AssistantConfig) -> Result<(), String> {
    lock(store)?
        .setting_set(SETTINGS_KEY, c)
        .map_err(|e| e.to_string())
}

/// Apply the WebView's changes, refusing a non-loopback Ollama URL unless the
/// same update turns remote servers on.
pub fn update(store: &Mutex<Store>, input: AssistantSettingsIn) -> Result<AssistantConfig, String> {
    let url = ollama::validate_url(&input.ollama_url, input.ollama_allow_remote)?;
    if let (Some(p), Some(m)) = (input.default_provider, input.default_model.as_deref()) {
        let ok = match p {
            Provider::Anthropic => anthropic::is_known_model(m),
            Provider::Ollama => ollama::is_valid_model(m),
            Provider::ClaudeCode => claude_code::is_known_model(m),
        };
        if !ok {
            return Err(format!("{m} is not a model this provider offers."));
        }
        if p == Provider::Ollama && ollama::is_cloud_name(m) {
            return Err(format!(
                "{m} runs on {}, so it cannot be the default. Pick it in the panel when you \
                 mean to use it.",
                ollama::CLOUD_HOST
            ));
        }
    }
    let path = check_claude_code_path(input.claude_code_path.as_deref())?;
    let mut c = load(store)?;
    c.ollama_enabled = input.ollama_enabled;
    c.ollama_url = url;
    c.ollama_allow_remote = input.ollama_allow_remote;
    c.ollama_allow_cloud = input.ollama_allow_cloud;
    c.claude_code_enabled = input.claude_code_enabled;
    c.claude_code_path = path;
    c.default_provider = input.default_provider;
    c.default_model = input.default_model.filter(|m| !m.is_empty());
    if let Some(v) = input.schema_details {
        c.schema_details = v;
    }
    if let Some(v) = input.allow_plans {
        c.allow_plans = v;
    }
    if let Some(v) = input.allow_result_shape {
        c.allow_result_shape = v;
    }
    save(store, &c)?;
    Ok(c)
}

/// An explicit `claude` path: absolute, or nothing. Whether the file is safe
/// to run is checked each time it is used (`claude_code::vet`).
pub fn check_claude_code_path(p: Option<&str>) -> Result<Option<String>, String> {
    let Some(p) = p.map(str::trim).filter(|p| !p.is_empty()) else {
        return Ok(None);
    };
    if p.len() > 4096 || p.chars().any(char::is_control) {
        return Err("That is not a file path.".into());
    }
    if !std::path::Path::new(p).is_absolute() {
        return Err(
            "Give the full path to claude, for example /Users/you/.local/bin/claude.".into(),
        );
    }
    Ok(Some(p.to_string()))
}

/// Check the shape of a pasted key without sending it anywhere.
pub fn check_key(key: &str) -> Result<&str, String> {
    let key = key.trim();
    if key.is_empty() {
        return Err("Paste an API key first.".into());
    }
    if key.len() > 512 || key.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err("That does not look like an API key.".into());
    }
    Ok(key)
}

/// Store the key in the keychain and point the settings at it. A key that was
/// there before is deleted once the new one is in place.
///
/// The store is not locked while the keychain is called: a keychain call can
/// wait on a system prompt (see `pg::sweep_pending_secrets`).
pub fn save_key(
    store: &Mutex<Store>,
    keychain: &dyn CredentialStore,
    key: &str,
) -> Result<AssistantConfig, String> {
    let key = check_key(key)?;
    let new_ref = keychain.set(Secret::new(key)).map_err(|e| e.to_string())?;
    let mut c = match load(store) {
        Ok(c) => c,
        Err(e) => {
            let _ = keychain.delete(&new_ref);
            return Err(e);
        }
    };
    let old = c.anthropic_key_ref.replace(new_ref.key().to_string());
    if c.default_provider.is_none() {
        c.default_provider = Some(Provider::Anthropic);
        c.default_model = Some(anthropic::DEFAULT_MODEL.to_string());
    }
    if let Err(e) = save(store, &c) {
        // Nothing points at the new entry: do not leave it behind.
        let _ = keychain.delete(&new_ref);
        return Err(e);
    }
    if let Some(old) = old {
        let _ = keychain.delete(&SecretRef::new(old));
    }
    Ok(c)
}

/// Delete the key from the keychain and forget its reference.
pub fn remove_key(
    store: &Mutex<Store>,
    keychain: &dyn CredentialStore,
) -> Result<AssistantConfig, String> {
    let mut c = load(store)?;
    let Some(old) = c.anthropic_key_ref.take() else {
        return Ok(c);
    };
    keychain
        .delete(&SecretRef::new(old))
        .map_err(|e| e.to_string())?;
    if c.default_provider == Some(Provider::Anthropic) {
        c.default_provider = if c.ollama_enabled {
            Some(Provider::Ollama)
        } else {
            c.claude_code_enabled.then_some(Provider::ClaudeCode)
        };
        c.default_model = None;
    }
    save(store, &c)?;
    Ok(c)
}

/// The stored key, for a request. Backend-only.
pub fn load_key(store: &Mutex<Store>, keychain: &dyn CredentialStore) -> Result<Secret, String> {
    let c = load(store)?;
    let r = c
        .anthropic_key_ref
        .ok_or("No Anthropic key is set. Add one in Settings › Assistant.")?;
    keychain.get(&SecretRef::new(r)).map_err(|_| {
        "The Anthropic key is missing from the keychain. Add it again in Settings › Assistant."
            .to_string()
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use tuplenest_credential_store::MemoryStore;

    fn store() -> Mutex<Store> {
        Mutex::new(Store::open_in_memory().unwrap())
    }

    #[test]
    fn a_saved_key_lives_in_the_keychain_and_only_a_ref_in_settings() {
        let s = store();
        let kc = MemoryStore::new();
        let c = save_key(&s, &kc, "  sk-ant-test-123  ").unwrap();
        let r = c.anthropic_key_ref.clone().unwrap();
        assert!(r.starts_with("tn-secret-"));
        assert_eq!(
            kc.get(&SecretRef::new(r)).unwrap().expose(),
            "sk-ant-test-123"
        );
        // The row on disk holds the reference, not the value.
        let raw: serde_json::Value = s
            .lock()
            .unwrap()
            .setting_get(SETTINGS_KEY)
            .unwrap()
            .unwrap();
        assert!(!raw.to_string().contains("sk-ant-test-123"));
        // And the WebView's view holds neither.
        let out = serde_json::to_string(&AssistantSettingsOut::from(&c)).unwrap();
        assert!(!out.contains("tn-secret-"));
        assert!(!out.contains("sk-ant"));
        assert!(out.contains("\"anthropicConfigured\":true"));
        assert_eq!(c.default_provider, Some(Provider::Anthropic));
        assert_eq!(load_key(&s, &kc).unwrap().expose(), "sk-ant-test-123");
    }

    #[test]
    fn replacing_a_key_deletes_the_old_entry() {
        let s = store();
        let kc = MemoryStore::new();
        let first = save_key(&s, &kc, "sk-one")
            .unwrap()
            .anthropic_key_ref
            .unwrap();
        let second = save_key(&s, &kc, "sk-two")
            .unwrap()
            .anthropic_key_ref
            .unwrap();
        assert_ne!(first, second);
        assert!(kc.get(&SecretRef::new(first)).is_err());
        assert_eq!(load_key(&s, &kc).unwrap().expose(), "sk-two");
    }

    #[test]
    fn removing_the_provider_deletes_the_key() {
        let s = store();
        let kc = MemoryStore::new();
        let r = save_key(&s, &kc, "sk-gone")
            .unwrap()
            .anthropic_key_ref
            .unwrap();
        let c = remove_key(&s, &kc).unwrap();
        assert!(c.anthropic_key_ref.is_none());
        assert!(c.default_provider.is_none());
        assert!(kc.get(&SecretRef::new(r)).is_err());
        assert!(load_key(&s, &kc).unwrap_err().contains("No Anthropic key"));
        // Twice is fine.
        assert!(remove_key(&s, &kc).is_ok());
    }

    #[test]
    fn removing_the_key_falls_back_to_ollama_when_it_is_on() {
        let s = store();
        let kc = MemoryStore::new();
        save_key(&s, &kc, "sk-x").unwrap();
        update(
            &s,
            AssistantSettingsIn {
                ollama_enabled: true,
                ollama_url: "http://localhost:11434".into(),
                ollama_allow_remote: false,
                ollama_allow_cloud: false,
                claude_code_enabled: false,
                claude_code_path: None,
                default_provider: Some(Provider::Anthropic),
                default_model: Some("claude-haiku-5-5".into()),
                ..Default::default()
            },
        )
        .unwrap();
        let c = remove_key(&s, &kc).unwrap();
        assert_eq!(c.default_provider, Some(Provider::Ollama));
    }

    #[test]
    fn a_key_missing_from_the_keychain_says_so() {
        let s = store();
        let kc = MemoryStore::new();
        let r = save_key(&s, &kc, "sk-x")
            .unwrap()
            .anthropic_key_ref
            .unwrap();
        kc.delete(&SecretRef::new(r)).unwrap();
        assert!(load_key(&s, &kc)
            .unwrap_err()
            .contains("missing from the keychain"));
    }

    #[test]
    fn bad_keys_are_refused_before_the_keychain() {
        let s = store();
        let kc = MemoryStore::new();
        assert!(save_key(&s, &kc, "   ").is_err());
        assert!(save_key(&s, &kc, "sk ant").is_err());
        assert!(load(&s).unwrap().anthropic_key_ref.is_none());
    }

    #[test]
    fn a_remote_ollama_url_needs_the_switch() {
        let s = store();
        let input = |allow| AssistantSettingsIn {
            ollama_enabled: true,
            ollama_url: "http://gpu-box.lan:11434/".into(),
            ollama_allow_remote: allow,
            ollama_allow_cloud: false,
            claude_code_enabled: false,
            claude_code_path: None,
            default_provider: Some(Provider::Ollama),
            default_model: Some("llama3.2".into()),
            ..Default::default()
        };
        assert!(update(&s, input(false))
            .unwrap_err()
            .contains("not this computer"));
        assert_eq!(load(&s).unwrap().ollama_url, ollama::DEFAULT_URL);
        let c = update(&s, input(true)).unwrap();
        assert_eq!(c.ollama_url, "http://gpu-box.lan:11434");
    }

    #[test]
    fn an_unknown_default_model_is_refused() {
        let s = store();
        let err = update(
            &s,
            AssistantSettingsIn {
                ollama_enabled: false,
                ollama_url: ollama::DEFAULT_URL.into(),
                ollama_allow_remote: false,
                ollama_allow_cloud: false,
                claude_code_enabled: false,
                claude_code_path: None,
                default_provider: Some(Provider::Anthropic),
                default_model: Some("gpt-9".into()),
                ..Default::default()
            },
        )
        .unwrap_err();
        assert!(err.contains("gpt-9"));
    }

    #[test]
    fn the_cloud_opt_in_is_off_by_default_remembered_and_never_a_default() {
        let s = store();
        assert!(!load(&s).unwrap().ollama_allow_cloud);
        let input = |cloud, model: &str| AssistantSettingsIn {
            ollama_enabled: true,
            ollama_url: ollama::DEFAULT_URL.into(),
            ollama_allow_remote: false,
            ollama_allow_cloud: cloud,
            claude_code_enabled: false,
            claude_code_path: None,
            default_provider: Some(Provider::Ollama),
            default_model: Some(model.into()),
            ..Default::default()
        };
        // Even with the opt-in on, a cloud model is not made the default.
        let err = update(&s, input(true, "glm-5.2:cloud")).unwrap_err();
        assert!(err.contains("ollama.com"), "{err}");
        let c = update(&s, input(true, "llama3.2")).unwrap();
        assert!(c.ollama_allow_cloud);
        assert!(load(&s).unwrap().ollama_allow_cloud, "remembered");
        assert!(AssistantSettingsOut::from(&c).ollama_allow_cloud);
        // An older WebView that does not send the field turns it off.
        let old: AssistantSettingsIn = serde_json::from_str(
            r#"{"ollamaEnabled":true,"ollamaUrl":"http://localhost:11434","ollamaAllowRemote":false,"defaultProvider":null,"defaultModel":null}"#,
        )
        .unwrap();
        assert!(!old.ollama_allow_cloud);
    }

    fn claude_code_input(
        enabled: bool,
        path: Option<&str>,
        model: Option<&str>,
    ) -> AssistantSettingsIn {
        AssistantSettingsIn {
            ollama_enabled: false,
            ollama_url: ollama::DEFAULT_URL.into(),
            ollama_allow_remote: false,
            ollama_allow_cloud: false,
            claude_code_enabled: enabled,
            claude_code_path: path.map(str::to_string),
            default_provider: model.map(|_| Provider::ClaudeCode),
            default_model: model.map(str::to_string),
            ..Default::default()
        }
    }

    #[test]
    fn claude_code_is_off_by_default_and_remembered_when_turned_on() {
        let s = store();
        let c = load(&s).unwrap();
        assert!(!c.claude_code_enabled && c.claude_code_path.is_none());
        let abs = if cfg!(windows) {
            r"C:\tools\claude.exe"
        } else {
            "/opt/tools/claude"
        };
        let c = update(&s, claude_code_input(true, Some(abs), Some("sonnet"))).unwrap();
        assert!(c.claude_code_enabled);
        assert_eq!(c.claude_code_path.as_deref(), Some(abs));
        let out = serde_json::to_string(&AssistantSettingsOut::from(&c)).unwrap();
        assert!(out.contains("\"claudeCodeEnabled\":true"), "{out}");
        assert!(out.contains("\"defaultProvider\":\"claudecode\""), "{out}");
        assert!(update(&s, claude_code_input(true, Some("claude"), None))
            .unwrap_err()
            .contains("full path"));
        assert!(
            update(&s, claude_code_input(true, None, Some("claude-opus-5-5")))
                .unwrap_err()
                .contains("not a model")
        );
        // A blank path means search; an older WebView turns it off.
        assert!(update(&s, claude_code_input(true, Some("  "), None))
            .unwrap()
            .claude_code_path
            .is_none());
        let old: AssistantSettingsIn = serde_json::from_str(
            r#"{"ollamaEnabled":false,"ollamaUrl":"http://localhost:11434","ollamaAllowRemote":false,"defaultProvider":null,"defaultModel":null}"#,
        )
        .unwrap();
        assert!(!old.claude_code_enabled);
    }

    #[test]
    fn schema_details_are_off_by_default_kept_when_not_sent_and_remembered() {
        let s = store();
        assert!(!load(&s).unwrap().schema_details);
        // A settings row written before the switch existed loads with it off.
        let old: AssistantConfig =
            serde_json::from_str(r#"{"ollamaEnabled":true,"ollamaUrl":"http://localhost:11434"}"#)
                .unwrap();
        assert!(!old.schema_details);
        let on = AssistantSettingsIn {
            ollama_url: ollama::DEFAULT_URL.into(),
            schema_details: Some(true),
            ..Default::default()
        };
        assert!(update(&s, on).unwrap().schema_details);
        // A WebView that does not send it leaves it as it is.
        let silent = AssistantSettingsIn {
            ollama_url: ollama::DEFAULT_URL.into(),
            ..Default::default()
        };
        let c = update(&s, silent).unwrap();
        assert!(c.schema_details);
        assert!(serde_json::to_string(&AssistantSettingsOut::from(&c))
            .unwrap()
            .contains("\"schemaDetails\":true"));
    }

    #[test]
    fn plans_and_result_shapes_are_allowed_by_default_even_for_an_old_row() {
        let s = store();
        let c = load(&s).unwrap();
        assert!(c.allow_plans && c.allow_result_shape && !c.schema_details);
        // A row saved by 0.2.0, before these switches existed.
        s.lock()
            .unwrap()
            .setting_set(
                SETTINGS_KEY,
                &serde_json::json!({
                    "anthropicKeyRef": null, "ollamaEnabled": true,
                    "ollamaUrl": "http://localhost:11434", "ollamaAllowRemote": false,
                    "ollamaAllowCloud": false, "claudeCodeEnabled": false,
                    "claudeCodePath": null, "defaultProvider": "ollama",
                    "defaultModel": "llama3.2"
                }),
            )
            .unwrap();
        let old = load(&s).unwrap();
        assert!(old.ollama_enabled, "the row was read");
        assert!(old.allow_plans && old.allow_result_shape && !old.schema_details);
        let out = serde_json::to_string(&AssistantSettingsOut::from(&old)).unwrap();
        assert!(out.contains("\"allowPlans\":true"), "{out}");
        assert!(out.contains("\"allowResultShape\":true"), "{out}");
        assert!(out.contains("\"schemaDetails\":false"), "{out}");
    }

    #[test]
    fn switched_off_actions_are_refused_and_others_are_not() {
        use crate::assistant::context::Action;
        let s = store();
        let off = AssistantSettingsIn {
            ollama_url: ollama::DEFAULT_URL.into(),
            allow_plans: Some(false),
            allow_result_shape: Some(false),
            ..Default::default()
        };
        let c = update(&s, off).unwrap();
        assert!(!c.allow_plans && !c.allow_result_shape);
        assert!(check_allowed(&c, Action::ExplainPlan)
            .unwrap_err()
            .contains("Query plans"));
        assert!(check_allowed(&c, Action::AskResult)
            .unwrap_err()
            .contains("Result shape"));
        for a in [Action::Chat, Action::Explain, Action::Fix, Action::Write] {
            assert!(check_allowed(&c, a).is_ok(), "{a:?}");
        }
        // Not sent: kept off.
        let silent = AssistantSettingsIn {
            ollama_url: ollama::DEFAULT_URL.into(),
            ..Default::default()
        };
        assert!(!update(&s, silent).unwrap().allow_plans);
        let d = AssistantConfig::default();
        assert!(check_allowed(&d, Action::ExplainPlan).is_ok());
        assert!(check_allowed(&d, Action::AskResult).is_ok());
    }

    #[test]
    fn defaults_point_at_local_ollama_and_nothing_configured() {
        let c = load(&store()).unwrap();
        assert_eq!(c, AssistantConfig::default());
        assert_eq!(c.ollama_url, "http://localhost:11434");
        assert!(!c.ollama_allow_remote);
    }
}
