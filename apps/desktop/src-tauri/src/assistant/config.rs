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
    /// Rules by environment: which providers may be used while the live
    /// session is tagged prod, staging, test or dev, or has no tag. Any
    /// provider everywhere by default, so a row saved before this existed
    /// loads unchanged.
    pub env_rules: EnvRules,
}

/// What the assistant may use while connected to one environment.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum EnvRule {
    /// Every configured provider, as before this rule existed.
    #[default]
    Any,
    /// Ollama on this computer only: no Ollama cloud model, no Ollama on
    /// another computer, no Anthropic, no Claude Code.
    LocalOnly,
    /// Nothing is sent.
    Off,
}

/// One rule per environment tag. A tag other than these four is treated as
/// untagged.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct EnvRules {
    pub prod: EnvRule,
    pub staging: EnvRule,
    pub test: EnvRule,
    pub dev: EnvRule,
    pub untagged: EnvRule,
}

impl EnvRules {
    pub fn for_env(&self, env: Option<&str>) -> EnvRule {
        match env {
            Some("prod") => self.prod,
            Some("staging") => self.staging,
            Some("test") => self.test,
            Some("dev") => self.dev,
            _ => self.untagged,
        }
    }
}

const RULES_PLACE: &str = "Settings \u{203a} Assistant \u{203a} Rules by environment";

/// How a message names the environment.
fn env_words(env: Option<&str>) -> String {
    match env {
        Some(e) => e.to_string(),
        None => "a connection with no environment tag".into(),
    }
}

/// The rule for the live session's environment. `env` is
/// `pg::assistant_environment`: `None` when no session is live, and then no
/// rule applies, since nothing of a database is in the request.
pub fn env_rule(c: &AssistantConfig, env: Option<Option<&str>>) -> EnvRule {
    env.map_or(EnvRule::Any, |e| c.env_rules.for_env(e))
}

/// Refuse `provider` (and `model`, when known) under the rule for the live
/// session's environment. Everything that can be told without the network:
/// the provider, the Ollama URL's host and a cloud model's name. A cloud
/// model whose name does not say so is caught by [`check_env_listed`].
pub fn check_env(
    c: &AssistantConfig,
    env: Option<Option<&str>>,
    provider: Provider,
    model: Option<&str>,
) -> Result<(), String> {
    let Some(e) = env else {
        return Ok(());
    };
    let words = env_words(e);
    match c.env_rules.for_env(e) {
        EnvRule::Any => Ok(()),
        EnvRule::Off => Err(format!(
            "The assistant is off while you are connected to {words}, by the rule in {RULES_PLACE}. \
             Nothing was sent."
        )),
        EnvRule::LocalOnly => {
            let why = match provider {
                Provider::Anthropic => {
                    Some("Claude through your key sends the request to api.anthropic.com".to_string())
                }
                Provider::ClaudeCode => {
                    Some("Claude via your Claude Code sends the request to Anthropic".to_string())
                }
                Provider::Ollama if !ollama::is_local_url(&c.ollama_url) => Some(format!(
                    "Ollama at {} is not on this computer",
                    ollama::url_host(&c.ollama_url)
                )),
                Provider::Ollama if model.is_some_and(ollama::is_cloud_name) => Some(format!(
                    "{} is an Ollama cloud model and runs on {}",
                    model.unwrap_or_default(),
                    ollama::CLOUD_HOST
                )),
                Provider::Ollama => None,
            };
            match why {
                Some(why) => Err(local_only_refusal(&words, &why)),
                None => Ok(()),
            }
        }
    }
}

fn local_only_refusal(words: &str, why: &str) -> String {
    format!(
        "Only models on this computer may be used while you are connected to {words}, by the rule \
         in {RULES_PLACE}: {why}. Pick an Ollama model on this computer, or change the rule. \
         Nothing was sent."
    )
}

/// The rest of [`check_env`] for an Ollama model, once `/api/tags` has been
/// read: a model listed as running elsewhere is not local, whatever its name.
pub fn check_env_listed(
    c: &AssistantConfig,
    env: Option<Option<&str>>,
    model: &str,
    listed: &[ollama::OllamaModel],
) -> Result<(), String> {
    let Some(e) = env else {
        return Ok(());
    };
    if c.env_rules.for_env(e) != EnvRule::LocalOnly {
        return Ok(());
    }
    match listed.iter().find(|m| m.name == model && m.cloud) {
        Some(m) => Err(local_only_refusal(
            &env_words(e),
            &format!(
                "{model} is an Ollama cloud model and runs on {}",
                m.cloud_host()
            ),
        )),
        None => Ok(()),
    }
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
            env_rules: EnvRules::default(),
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
    pub env_rules: EnvRules,
}

impl From<&AssistantConfig> for AssistantSettingsOut {
    fn from(c: &AssistantConfig) -> Self {
        Self {
            env_rules: c.env_rules,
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
    /// Rules by environment. Missing keeps what is stored, as above.
    #[serde(default)]
    pub env_rules: Option<EnvRules>,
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
    if let Some(v) = input.env_rules {
        c.env_rules = v;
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
    fn env_rules_default_to_any_provider_everywhere_even_for_an_old_row() {
        let d = AssistantConfig::default();
        assert_eq!(d.env_rules, EnvRules::default());
        for e in [
            Some("prod"),
            Some("staging"),
            Some("test"),
            Some("dev"),
            None,
        ] {
            assert_eq!(d.env_rules.for_env(e), EnvRule::Any, "{e:?}");
        }
        // A 0.2.0 row, without the field, loads unchanged and with the default.
        let s = store();
        let row = serde_json::json!({
            "anthropicKeyRef": "tn-secret-x", "ollamaEnabled": true,
            "ollamaUrl": "http://localhost:11434", "ollamaAllowRemote": false,
            "ollamaAllowCloud": true, "claudeCodeEnabled": true,
            "claudeCodePath": null, "defaultProvider": "ollama",
            "defaultModel": "llama3.2", "schemaDetails": true,
            "allowPlans": false, "allowResultShape": true
        });
        s.lock().unwrap().setting_set(SETTINGS_KEY, &row).unwrap();
        let old = load(&s).unwrap();
        assert!(old.ollama_allow_cloud && old.claude_code_enabled && old.schema_details);
        assert!(!old.allow_plans);
        assert_eq!(old.env_rules, EnvRules::default());
        // A row with only some environments set fills in the rest.
        let part: AssistantConfig =
            serde_json::from_str(r#"{"envRules":{"prod":"localOnly"}}"#).unwrap();
        assert_eq!(part.env_rules.prod, EnvRule::LocalOnly);
        assert_eq!(part.env_rules.staging, EnvRule::Any);
        let out = serde_json::to_string(&AssistantSettingsOut::from(&part)).unwrap();
        assert!(
            out.contains(r#""envRules":{"prod":"localOnly","staging":"any""#),
            "{out}"
        );
    }

    #[test]
    fn env_rules_are_kept_when_not_sent_and_saved_when_sent() {
        let s = store();
        let set = AssistantSettingsIn {
            ollama_url: ollama::DEFAULT_URL.into(),
            env_rules: Some(EnvRules {
                prod: EnvRule::Off,
                staging: EnvRule::LocalOnly,
                ..Default::default()
            }),
            ..Default::default()
        };
        assert_eq!(update(&s, set).unwrap().env_rules.prod, EnvRule::Off);
        let silent = AssistantSettingsIn {
            ollama_url: ollama::DEFAULT_URL.into(),
            ..Default::default()
        };
        let c = update(&s, silent).unwrap();
        assert_eq!(c.env_rules.prod, EnvRule::Off);
        assert_eq!(c.env_rules.staging, EnvRule::LocalOnly);
        // From an older WebView's JSON, without the field: kept too.
        let old: AssistantSettingsIn = serde_json::from_str(
            r#"{"ollamaEnabled":false,"ollamaUrl":"http://localhost:11434","ollamaAllowRemote":false,"defaultProvider":null,"defaultModel":null}"#,
        )
        .unwrap();
        assert!(old.env_rules.is_none());
    }

    fn ruled(rule: EnvRule, url: &str) -> AssistantConfig {
        AssistantConfig {
            ollama_url: url.into(),
            ollama_allow_remote: true,
            ollama_allow_cloud: true,
            env_rules: EnvRules {
                prod: rule,
                staging: rule,
                test: rule,
                dev: rule,
                untagged: rule,
            },
            ..Default::default()
        }
    }

    #[test]
    fn each_rule_refuses_what_it_names_for_every_provider() {
        let local = "http://localhost:11434";
        let remote = "http://gpu-box.lan:11434";
        let envs = [
            Some("prod"),
            Some("staging"),
            Some("test"),
            Some("dev"),
            None,
        ];
        for e in envs {
            let env = Some(e);
            // Any: everything goes, cloud and remote included.
            let any = ruled(EnvRule::Any, remote);
            for p in [Provider::Anthropic, Provider::ClaudeCode, Provider::Ollama] {
                assert!(check_env(&any, env, p, Some("glm-5.2:cloud")).is_ok());
            }
            // Off: nothing goes, whatever the provider.
            let off = ruled(EnvRule::Off, local);
            for p in [Provider::Anthropic, Provider::ClaudeCode, Provider::Ollama] {
                let err = check_env(&off, env, p, Some("llama3.2")).unwrap_err();
                assert!(err.contains("The assistant is off"), "{err}");
                assert!(err.contains("Rules by environment"), "{err}");
                assert!(err.contains(&env_words(e)), "{err}");
            }
            // Local models only.
            let lo = ruled(EnvRule::LocalOnly, local);
            let err =
                check_env(&lo, env, Provider::Anthropic, Some("claude-sonnet-5-5")).unwrap_err();
            assert!(
                err.contains("api.anthropic.com") && err.contains("Rules by environment"),
                "{err}"
            );
            let err = check_env(&lo, env, Provider::ClaudeCode, Some("sonnet")).unwrap_err();
            assert!(err.contains("Claude Code"), "{err}");
            for cloud in ["glm-5.2:cloud", "gpt-oss:120b-cloud"] {
                let err = check_env(&lo, env, Provider::Ollama, Some(cloud)).unwrap_err();
                assert!(
                    err.contains("cloud model") && err.contains("ollama.com"),
                    "{err}"
                );
            }
            assert!(check_env(&lo, env, Provider::Ollama, Some("llama3.2")).is_ok());
            assert!(check_env(&lo, env, Provider::Ollama, None).is_ok());
            // Ollama on another computer, even with remote servers allowed.
            let lo_remote = ruled(EnvRule::LocalOnly, remote);
            let err = check_env(&lo_remote, env, Provider::Ollama, Some("llama3.2")).unwrap_err();
            assert!(err.contains("gpu-box.lan is not on this computer"), "{err}");
            assert!(check_env(&lo_remote, env, Provider::Ollama, None).is_err());
        }
    }

    #[test]
    fn a_cloud_model_listed_without_a_cloud_name_is_refused_under_local_only() {
        let listed = ollama::parse_tags(
            r#"{"models":[{"name":"kimi:latest","remote_host":"https://ollama.com:443"},{"name":"llama3.2:latest"}]}"#,
        )
        .unwrap();
        let lo = ruled(EnvRule::LocalOnly, "http://localhost:11434");
        let env = Some(Some("prod"));
        assert!(check_env(&lo, env, Provider::Ollama, Some("kimi:latest")).is_ok());
        let err = check_env_listed(&lo, env, "kimi:latest", &listed).unwrap_err();
        assert!(
            err.contains("kimi:latest is an Ollama cloud model"),
            "{err}"
        );
        assert!(check_env_listed(&lo, env, "llama3.2:latest", &listed).is_ok());
        let any = ruled(EnvRule::Any, "http://localhost:11434");
        assert!(check_env_listed(&any, env, "kimi:latest", &listed).is_ok());
    }

    #[test]
    fn rules_follow_the_tag_and_nothing_applies_without_a_session() {
        let c = AssistantConfig {
            env_rules: EnvRules {
                prod: EnvRule::Off,
                staging: EnvRule::LocalOnly,
                ..Default::default()
            },
            ..Default::default()
        };
        assert!(check_env(&c, Some(Some("prod")), Provider::Ollama, None).is_err());
        assert!(check_env(&c, Some(Some("staging")), Provider::Anthropic, None).is_err());
        assert!(check_env(
            &c,
            Some(Some("staging")),
            Provider::Ollama,
            Some("llama3.2")
        )
        .is_ok());
        assert!(check_env(&c, Some(Some("dev")), Provider::Anthropic, None).is_ok());
        assert!(check_env(&c, Some(None), Provider::Anthropic, None).is_ok());
        // No live session: no database is in the request, so no rule.
        assert!(check_env(&c, None, Provider::Anthropic, None).is_ok());
        assert_eq!(env_rule(&c, None), EnvRule::Any);
        // An unknown tag is untagged.
        let u = AssistantConfig {
            env_rules: EnvRules {
                untagged: EnvRule::Off,
                ..Default::default()
            },
            ..Default::default()
        };
        assert!(check_env(&u, Some(Some("qa")), Provider::Ollama, None).is_err());
        assert!(check_env(&u, Some(None), Provider::Ollama, None)
            .unwrap_err()
            .contains("no environment tag"));
        assert!(check_env(&u, Some(Some("prod")), Provider::Ollama, None).is_ok());
    }

    #[test]
    fn defaults_point_at_local_ollama_and_nothing_configured() {
        let c = load(&store()).unwrap();
        assert_eq!(c, AssistantConfig::default());
        assert_eq!(c.ollama_url, "http://localhost:11434");
        assert!(!c.ollama_allow_remote);
    }
}
