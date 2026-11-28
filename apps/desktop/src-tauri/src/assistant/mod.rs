//! The in-app assistant: Anthropic (the user's own key), a local Ollama, or
//! Claude through the user's own installed and signed-in Claude Code.
//!
//! Every request leaves from here, never from the WebView. The WebView sends
//! what the user typed and the editor text; this module adds the schema
//! digest of the live session's database, builds the prompt through
//! [`context`] — the one place the privacy rule is enforced — and streams the
//! answer back as `assistant:chunk` events. Nothing the assistant writes is
//! ever executed here: the WebView shows it, and only the user's Run sends a
//! statement to the database, through the same guard and audit paths as any
//! other.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use tauri::{Emitter, Manager};
use tokio::sync::Notify;

pub mod anthropic;
pub mod claude_code;
pub mod config;
pub mod context;
pub mod http;
pub mod ollama;
pub mod stream;

use config::{AssistantSettingsIn, AssistantSettingsOut, Provider};
use context::AskInput;

/// The event each piece of an answer arrives on.
pub const CHUNK_EVENT: &str = "assistant:chunk";

#[derive(Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct Chunk<'a> {
    id: &'a str,
    text: &'a str,
}

/// Requests in flight, by the id the WebView gave them, for Cancel.
#[derive(Default)]
pub struct AssistantState {
    running: Mutex<HashMap<String, Arc<Notify>>>,
}

impl AssistantState {
    fn start(&self, id: &str) -> Result<Arc<Notify>, String> {
        let mut map = self.running.lock().map_err(|_| "assistant lock poisoned")?;
        if map.contains_key(id) {
            return Err("That request is already running.".into());
        }
        let n = Arc::new(Notify::new());
        map.insert(id.to_string(), n.clone());
        Ok(n)
    }

    fn finish(&self, id: &str) {
        if let Ok(mut map) = self.running.lock() {
            map.remove(id);
        }
    }

    fn cancel(&self, id: &str) -> bool {
        match self.running.lock() {
            Ok(map) => map.get(id).map(|n| n.notify_one()).is_some(),
            Err(_) => false,
        }
    }
}

fn valid_id(id: &str) -> Result<(), String> {
    if id.is_empty()
        || id.len() > 64
        || !id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    {
        return Err("bad request id".into());
    }
    Ok(())
}

async fn blocking<T, F>(work: F) -> Result<T, String>
where
    T: Send + 'static,
    F: FnOnce() -> Result<T, String> + Send + 'static,
{
    tauri::async_runtime::spawn_blocking(work)
        .await
        .map_err(|e| e.to_string())?
}

fn keychain() -> tuplenest_credential_store::KeychainStore {
    tuplenest_credential_store::KeychainStore::new()
}

#[tauri::command]
pub fn assistant_settings_get(
    app: tauri::State<'_, crate::AppState>,
) -> Result<AssistantSettingsOut, String> {
    Ok((&config::load(&app.store)?).into())
}

#[tauri::command]
pub fn assistant_settings_set(
    app: tauri::State<'_, crate::AppState>,
    settings: AssistantSettingsIn,
) -> Result<AssistantSettingsOut, String> {
    Ok((&config::update(&app.store, settings)?).into())
}

/// Store the Anthropic key in the OS keychain. Besides `pg_secret_save` and
/// `connection_save`, the only command that ever receives a secret; it is not
/// logged and not returned.
#[tauri::command]
pub async fn assistant_key_save(
    app: tauri::AppHandle,
    key: String,
) -> Result<AssistantSettingsOut, String> {
    blocking(move || {
        let state = app.state::<crate::AppState>();
        Ok((&config::save_key(&state.store, &keychain(), &key)?).into())
    })
    .await
}

/// Remove the Anthropic provider: the keychain entry goes with it.
#[tauri::command]
pub async fn assistant_key_remove(app: tauri::AppHandle) -> Result<AssistantSettingsOut, String> {
    blocking(move || {
        let state = app.state::<crate::AppState>();
        Ok((&config::remove_key(&state.store, &keychain())?).into())
    })
    .await
}

/// Make a one-token request with the key typed in Settings, or the stored
/// one when nothing is typed.
#[tauri::command]
pub async fn assistant_anthropic_test(
    app: tauri::AppHandle,
    key: Option<String>,
) -> Result<String, String> {
    let secret = match key.filter(|k| !k.trim().is_empty()) {
        Some(k) => tuplenest_credential_store::Secret::new(config::check_key(&k)?),
        None => {
            blocking(move || {
                let state = app.state::<crate::AppState>();
                config::load_key(&state.store, &keychain())
            })
            .await?
        }
    };
    http::anthropic_test(&http::client()?, anthropic::BASE_URL, &secret).await?;
    Ok("The key works.".into())
}

/// List the models at an Ollama URL, checking the URL policy first.
#[tauri::command]
pub async fn assistant_ollama_test(
    url: String,
    allow_remote: bool,
) -> Result<Vec<ollama::OllamaModel>, String> {
    let base = ollama::validate_url(&url, allow_remote)?;
    http::ollama_tags(&http::client()?, &base).await
}

/// Where Claude Code's working directory and settings file live: a folder
/// of TupleNest's own (see `claude_code::prepare`).
fn claude_code_dir(app: &tauri::AppHandle) -> Result<std::path::PathBuf, String> {
    app.path()
        .app_cache_dir()
        .map(|d| d.join("claude-code"))
        .map_err(|e| format!("No cache folder for Claude Code to run in: {e}"))
}

/// Settings › Assistant: which `claude` would run, and its version. Runs
/// only `claude --version`; nothing is sent anywhere.
#[tauri::command]
pub async fn assistant_claude_code_status(
    app: tauri::State<'_, crate::AppState>,
) -> Result<claude_code::Status, String> {
    let c = config::load(&app.store)?;
    Ok(claude_code::status(c.claude_code_path.as_deref()).await)
}

/// Settings › Assistant › Test: one tiny run through the user's Claude Code,
/// with none of their data in it. Says "signed in and working", or what
/// Claude Code said (for example, to run `/login`).
#[tauri::command]
pub async fn assistant_claude_code_test(app: tauri::AppHandle) -> Result<String, String> {
    let c = {
        let state = app.state::<crate::AppState>();
        config::load(&state.store)?
    };
    let base = claude_code_dir(&app)?;
    claude_code::test(&base, c.claude_code_path.as_deref()).await
}

#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelOption {
    pub provider: Provider,
    pub model: String,
    pub label: String,
    /// Runs off this computer (an Ollama cloud model, on ollama.com).
    pub cloud: bool,
    /// False for a cloud model the user has not opted in to, or one the rule
    /// for the live session's environment does not allow: shown, marked, and
    /// refused by `assistant_ask`.
    pub available: bool,
    /// Why it is unavailable, when a rule by environment says so.
    pub unavailable_reason: Option<String>,
    /// Ollama's `details.parameter_size`, when its listing gave one. Advice
    /// only: the panel's small-model note.
    pub parameter_size: Option<String>,
}

#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelsOut {
    pub options: Vec<ModelOption>,
    pub default_provider: Option<Provider>,
    pub default_model: Option<String>,
    /// Set when Ollama is turned on but could not be listed.
    pub ollama_error: Option<String>,
    pub ollama_allow_cloud: bool,
    /// Set when Claude Code is turned on but no usable `claude` was found.
    pub claude_code_error: Option<String>,
    /// One line for the panel when the rule for the live session's
    /// environment restricts the assistant; `None` under Any provider.
    pub env_notice: Option<String>,
}

fn anthropic_options() -> Vec<ModelOption> {
    anthropic::MODELS
        .iter()
        .map(|(id, label)| ModelOption {
            provider: Provider::Anthropic,
            model: id.to_string(),
            label: format!("{label} · your key"),
            cloud: false,
            available: true,
            unavailable_reason: None,
            parameter_size: None,
        })
        .collect()
}

fn claude_code_options() -> Vec<ModelOption> {
    claude_code::MODELS
        .iter()
        .map(|(id, label)| ModelOption {
            provider: Provider::ClaudeCode,
            model: id.to_string(),
            label: format!("{label} · via your Claude Code"),
            cloud: false,
            available: true,
            unavailable_reason: None,
            parameter_size: None,
        })
        .collect()
}

fn ollama_options(models: Vec<ollama::OllamaModel>, allow_cloud: bool) -> Vec<ModelOption> {
    models
        .into_iter()
        .map(|m| ModelOption {
            provider: Provider::Ollama,
            label: m.label(),
            available: allow_cloud || !m.cloud,
            cloud: m.cloud,
            model: m.name,
            unavailable_reason: None,
            parameter_size: m.parameter_size,
        })
        .collect()
}

/// The live session's environment, from the Rust side: see
/// `pg::assistant_environment`.
fn live_env(app: &tauri::AppHandle) -> Option<Option<String>> {
    crate::pg::assistant_environment(&app.state::<crate::pg::PgState>())
}

/// How the panel and the model menu name an environment.
fn env_short(env: Option<&str>) -> String {
    env.map_or_else(|| "untagged connections".to_string(), str::to_string)
}

/// Mark the options the rule for `env` does not allow, and say so in one
/// line. The same `check_env` that `assistant_ask` applies, plus what the
/// listing knows: a cloud model is not local whatever its name.
fn apply_env_rule(
    c: &config::AssistantConfig,
    env: Option<Option<&str>>,
    options: &mut [ModelOption],
) -> Option<String> {
    let rule = config::env_rule(c, env);
    let e = env.flatten();
    let reason = match rule {
        config::EnvRule::Any => return None,
        config::EnvRule::LocalOnly => format!("local models only on {}", env_short(e)),
        config::EnvRule::Off => format!("assistant off on {}", env_short(e)),
    };
    for o in options.iter_mut() {
        let refused = config::check_env(c, env, o.provider, Some(&o.model)).is_err()
            || (rule == config::EnvRule::LocalOnly && o.cloud);
        if refused {
            o.available = false;
            o.unavailable_reason = Some(reason.clone());
        }
    }
    let place = "Settings \u{203a} Assistant \u{203a} Rules by environment";
    let words = e.map_or_else(
        || "a connection with no environment tag".to_string(),
        str::to_string,
    );
    Some(match rule {
        config::EnvRule::LocalOnly => format!(
            "Connected to {words}: only Ollama models on this computer can be used ({place})."
        ),
        _ => format!("Connected to {words}: the assistant is off and sends nothing ({place})."),
    })
}

/// The stored default, unless it names a cloud model: those are only ever
/// used when picked by hand.
fn safe_default(
    options: &[ModelOption],
    provider: Option<Provider>,
    model: Option<String>,
) -> (Option<Provider>, Option<String>) {
    let cloud = model.as_deref().is_some_and(|m| {
        provider == Some(Provider::Ollama)
            && (ollama::is_cloud_name(m)
                || options
                    .iter()
                    .any(|o| o.provider == Provider::Ollama && o.model == m && o.cloud))
    });
    if cloud {
        (provider, None)
    } else {
        (provider, model)
    }
}

/// What the panel's model picker offers: the configured providers only.
#[tauri::command]
pub async fn assistant_models(
    app: tauri::State<'_, crate::AppState>,
    pg: tauri::State<'_, crate::pg::PgState>,
) -> Result<ModelsOut, String> {
    let c = config::load(&app.store)?;
    let env = crate::pg::assistant_environment(&pg);
    let mut options = Vec::new();
    if c.anthropic_key_ref.is_some() {
        options.extend(anthropic_options());
    }
    let mut ollama_error = None;
    if c.ollama_enabled {
        let listed = match ollama::validate_url(&c.ollama_url, c.ollama_allow_remote) {
            Ok(base) => http::ollama_tags(&http::client()?, &base).await,
            Err(e) => Err(e),
        };
        match listed {
            Ok(models) => options.extend(ollama_options(models, c.ollama_allow_cloud)),
            Err(e) => ollama_error = Some(e),
        }
    }
    let mut claude_code_error = None;
    if c.claude_code_enabled {
        // A file check only; nothing runs until a question is asked.
        match claude_code::locate(c.claude_code_path.as_deref()) {
            Ok(_) => options.extend(claude_code_options()),
            Err(e) => claude_code_error = Some(e),
        }
    }
    let env_notice = apply_env_rule(&c, env.as_ref().map(Option::as_deref), &mut options);
    let (default_provider, default_model) =
        safe_default(&options, c.default_provider, c.default_model);
    Ok(ModelsOut {
        options,
        default_provider,
        default_model,
        ollama_error,
        ollama_allow_cloud: c.ollama_allow_cloud,
        claude_code_error,
        env_notice,
    })
}

#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AskOutcome {
    pub cancelled: bool,
}

/// The prompt for `input`: checked, with the live session's schema digest,
/// built by `context::build_prompt`. `assistant_ask` and `assistant_preview`
/// both come through here, so the preview cannot drift from what is sent.
fn prompt_for(
    app: &tauri::AppHandle,
    c: &config::AssistantConfig,
    input: &AskInput,
) -> Result<context::Prompt, String> {
    checked_prompt(c, input, |hint, details| {
        let pg = app.state::<crate::pg::PgState>();
        crate::pg::assistant_schema(&pg, hint, context::SCHEMA_CAP, details)
    })
}

/// The checks and the build, apart from where the schema comes from:
/// `schema(hint, details)` reads the digest. The input must fit its action,
/// the action must not be switched off, and the details switch is read from
/// the stored settings — never from the request, so nothing the WebView
/// sends turns it on.
fn checked_prompt(
    c: &config::AssistantConfig,
    input: &AskInput,
    schema: impl FnOnce(&str, bool) -> String,
) -> Result<context::Prompt, String> {
    context::validate(input)?;
    config::check_allowed(c, input.action)?;
    let hint = format!(
        "{}\n{}",
        input.sql.as_deref().unwrap_or_default(),
        input.message
    );
    let schema = schema(&hint, c.schema_details);
    Ok(context::build_prompt(input, &schema))
}

/// One message of a preview, as the provider is given it.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PreviewMessage {
    pub role: context::Role,
    pub text: String,
}

/// Exactly what a request would transmit: the system text and the messages,
/// laid out as `provider` receives them.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PromptPreview {
    pub system: String,
    pub messages: Vec<PreviewMessage>,
}

/// The prompt as `provider` gets it. Anthropic and Ollama take the messages
/// as they are; Claude Code is handed the system text as an argument and one
/// standard-input text built by `claude_code::stdin_text`.
pub fn sent_view(provider: Provider, prompt: &context::Prompt) -> PromptPreview {
    let messages = match provider {
        Provider::ClaudeCode => vec![PreviewMessage {
            role: context::Role::User,
            text: claude_code::stdin_text(prompt),
        }],
        Provider::Anthropic | Provider::Ollama => prompt
            .messages
            .iter()
            .map(|(role, text)| PreviewMessage {
                role: *role,
                text: text.clone(),
            })
            .collect(),
    };
    PromptPreview {
        system: prompt.system.clone(),
        messages,
    }
}

/// What `assistant_ask` would send for `input`, without sending it: no
/// network, no process, nothing started. The same checks and the same
/// `build_prompt`, so a request the ask would refuse is refused here too.
///
/// `model`, when given, is checked against the rule for the environment as
/// the ask would check it, short of asking Ollama what the model is.
#[tauri::command]
pub fn assistant_preview(
    app: tauri::AppHandle,
    provider: Provider,
    model: Option<String>,
    input: AskInput,
) -> Result<PromptPreview, String> {
    let c = {
        let app_state = app.state::<crate::AppState>();
        config::load(&app_state.store)?
    };
    env_gate(&c, &live_env(&app), provider, model.as_deref())?;
    Ok(sent_view(provider, &prompt_for(&app, &c, &input)?))
}

/// The rule for the live session's environment applied to a request. `env`
/// is what `live_env` read from `PgState`; nothing in the request decides it.
fn env_gate(
    c: &config::AssistantConfig,
    env: &Option<Option<String>>,
    provider: Provider,
    model: Option<&str>,
) -> Result<(), String> {
    config::check_env(c, env.as_ref().map(Option::as_deref), provider, model)
}

/// Ask the assistant. Pieces of the answer arrive as `assistant:chunk`
/// events carrying `id`; the call returns when the answer is complete, was
/// cancelled, or failed.
#[tauri::command]
pub async fn assistant_ask(
    app: tauri::AppHandle,
    state: tauri::State<'_, AssistantState>,
    id: String,
    provider: Provider,
    model: String,
    input: AskInput,
) -> Result<AskOutcome, String> {
    valid_id(&id)?;
    context::validate(&input)?;
    let c = {
        let app_state = app.state::<crate::AppState>();
        config::load(&app_state.store)?
    };
    // A switched-off action is refused before anything is read or sent.
    config::check_allowed(&c, input.action)?;
    // So is a provider the rule for the live session's environment does not
    // allow. The environment is the session's own, from PgState.
    let env = live_env(&app);
    env_gate(&c, &env, provider, Some(&model))?;
    // Checked before anything is read or sent.
    match provider {
        Provider::Anthropic if !anthropic::is_known_model(&model) => {
            return Err(format!("{model} is not one of the offered Claude models."))
        }
        Provider::Ollama if !c.ollama_enabled => {
            return Err("Ollama is turned off. Turn it on in Settings › Assistant.".into())
        }
        Provider::Ollama if !ollama::is_valid_model(&model) => {
            return Err("That is not an Ollama model name.".into())
        }
        Provider::ClaudeCode if !c.claude_code_enabled => {
            return Err(
                "Claude via your Claude Code is turned off. Turn it on in Settings › Assistant."
                    .into(),
            )
        }
        Provider::ClaudeCode if !claude_code::is_known_model(&model) => {
            return Err(format!(
                "{model} is not one of the offered Claude Code models."
            ))
        }
        Provider::Ollama => {
            // A cloud model sends the prompt to ollama.com: refused, before
            // the schema is even read, unless the user opted in.
            let base = ollama::validate_url(&c.ollama_url, c.ollama_allow_remote)?;
            let client = http::client()?;
            // Local models only: a model Ollama lists as running elsewhere is
            // refused whatever its name, and whatever the cloud opt-in says.
            let env = env.as_ref().map(Option::as_deref);
            if config::env_rule(&c, env) == config::EnvRule::LocalOnly {
                let listed = http::ollama_tags(&client, &base).await?;
                config::check_env_listed(&c, env, &model, &listed)?;
            }
            http::ollama_cloud_gate(&client, &base, &model, c.ollama_allow_cloud).await?;
        }
        _ => {}
    }

    let prompt = prompt_for(&app, &c, &input)?;

    let cancel = state.start(&id)?;
    let emit = |text: &str| {
        let _ = app.emit(CHUNK_EVENT, Chunk { id: &id, text });
    };
    let result = async {
        match provider {
            Provider::Anthropic => {
                let client = http::client()?;
                let handle = app.clone();
                let key = blocking(move || {
                    let s = handle.state::<crate::AppState>();
                    config::load_key(&s.store, &keychain())
                })
                .await?;
                http::anthropic_ask(
                    &client,
                    anthropic::BASE_URL,
                    &key,
                    &model,
                    &prompt,
                    &cancel,
                    emit,
                )
                .await
            }
            Provider::Ollama => {
                let client = http::client()?;
                let base = ollama::validate_url(&c.ollama_url, c.ollama_allow_remote)?;
                http::ollama_ask(&client, &base, &model, &prompt, &cancel, emit).await
            }
            Provider::ClaudeCode => {
                // The same prompt as the other providers, from build_prompt.
                let base = claude_code_dir(&app)?;
                claude_code::ask(
                    &base,
                    c.claude_code_path.as_deref(),
                    &model,
                    &prompt,
                    &cancel,
                    emit,
                )
                .await
            }
        }
    }
    .await;
    state.finish(&id);
    let outcome = result?;
    tracing::info!(
        component = "assistant",
        provider = ?provider,
        action = ?input.action,
        cancelled = outcome == http::Outcome::Cancelled,
        "assistant request finished"
    );
    Ok(AskOutcome {
        cancelled: outcome == http::Outcome::Cancelled,
    })
}

#[tauri::command]
pub fn assistant_cancel(state: tauri::State<'_, AssistantState>, id: String) -> bool {
    state.cancel(&id)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A prompt with everything a request can carry: schema, SQL, a plan and
    /// earlier turns.
    fn full_prompt() -> context::Prompt {
        context::build_prompt(
            &AskInput {
                action: context::Action::ExplainPlan,
                message: "why slow?".into(),
                sql: Some("select * from orders".into()),
                error: None,
                turns: vec![
                    context::Turn {
                        role: context::Role::User,
                        text: "earlier".into(),
                    },
                    context::Turn {
                        role: context::Role::Assistant,
                        text: "an answer".into(),
                    },
                ],
                plan: Some("Seq Scan on orders  (cost=0.00..1.00 rows=1 width=4)".into()),
                result: None,
            },
            "table public.orders(id bigint)\n",
        )
    }

    #[test]
    fn the_preview_is_what_anthropic_and_ollama_are_sent() {
        let p = full_prompt();
        let view = sent_view(Provider::Anthropic, &p);
        let body = anthropic::request_body("claude-sonnet-5-5", &p);
        assert_eq!(body["system"], view.system);
        let sent: Vec<(String, String)> = body["messages"]
            .as_array()
            .unwrap()
            .iter()
            .map(|m| {
                (
                    m["role"].as_str().unwrap().into(),
                    m["content"].as_str().unwrap().into(),
                )
            })
            .collect();
        let shown: Vec<(String, String)> = view
            .messages
            .iter()
            .map(|m| (format!("{:?}", m.role).to_lowercase(), m.text.clone()))
            .collect();
        assert_eq!(sent, shown);
        // The schema and the plan are in it, as sent.
        let last = &view.messages.last().unwrap().text;
        assert!(last.contains("<schema>\ntable public.orders(id bigint)"));
        assert!(last.contains("<plan>\nSeq Scan on orders"));

        let o = ollama::request_body("llama3.2", &p);
        let o = o["messages"].as_array().unwrap();
        assert_eq!(o[0]["role"], "system");
        assert_eq!(o[0]["content"], view.system);
        assert_eq!(o.len(), view.messages.len() + 1);
        for (m, v) in o[1..].iter().zip(&view.messages) {
            assert_eq!(m["content"], v.text);
        }
        assert_eq!(sent_view(Provider::Ollama, &p), view);
    }

    fn plan_request() -> AskInput {
        serde_json::from_str(
            r#"{"action":"explainPlan","sql":"select * from orders","plan":"Seq Scan on orders"}"#,
        )
        .unwrap()
    }

    fn result_request() -> AskInput {
        serde_json::from_str(
            r#"{"action":"askResult","sql":"select id from orders","result":{"columns":[{"name":"id","dbType":"int8"}],"rowCount":3}}"#,
        )
        .unwrap()
    }

    /// The digest as the cache would give it, details only when asked.
    fn digest(_hint: &str, details: bool) -> String {
        if details {
            "table public.orders(id bigint)\n  primary key (id)\n".into()
        } else {
            "table public.orders(id bigint)\n".into()
        }
    }

    #[test]
    fn a_switched_off_action_is_refused_whatever_the_webview_sends() {
        let mut c = config::AssistantConfig::default();
        assert!(checked_prompt(&c, &plan_request(), digest).is_ok());
        assert!(checked_prompt(&c, &result_request(), digest).is_ok());
        c.allow_plans = false;
        let err = checked_prompt(&c, &plan_request(), digest).unwrap_err();
        assert!(err.contains("Query plans"), "{err}");
        assert!(checked_prompt(&c, &result_request(), digest).is_ok());
        c.allow_result_shape = false;
        assert!(checked_prompt(&c, &result_request(), digest)
            .unwrap_err()
            .contains("Result shape"));
        // The schema is not even read for a refused request.
        let mut read = false;
        let _ = checked_prompt(&c, &plan_request(), |_, _| {
            read = true;
            String::new()
        });
        assert!(!read);
        // Everything else still goes.
        let chat: AskInput = serde_json::from_str(r#"{"action":"chat","message":"hi"}"#).unwrap();
        assert!(checked_prompt(&c, &chat, digest).is_ok());
    }

    #[test]
    fn the_preview_follows_the_switches() {
        let mut c = config::AssistantConfig::default();
        let chat: AskInput =
            serde_json::from_str(r#"{"action":"chat","message":"hi","sql":"select 1"}"#).unwrap();
        let shown = |c: &config::AssistantConfig| {
            checked_prompt(c, &chat, digest).map(|p| sent_view(Provider::Anthropic, &p))
        };
        assert!(!shown(&c).unwrap().messages[0].text.contains("primary key"));
        c.schema_details = true;
        assert!(shown(&c).unwrap().messages[0]
            .text
            .contains("  primary key (id)"));
        // A switched-off action has no preview either: the same refusal.
        c.allow_plans = false;
        assert!(checked_prompt(&c, &plan_request(), digest).is_err());
    }

    #[test]
    fn the_preview_is_what_claude_code_is_given() {
        let p = full_prompt();
        let view = sent_view(Provider::ClaudeCode, &p);
        assert_eq!(view.system, p.system);
        assert!(claude_code::constant_system(&view.system).is_some());
        assert_eq!(view.messages.len(), 1);
        assert_eq!(view.messages[0].text, claude_code::stdin_text(&p));
        assert!(view.messages[0]
            .text
            .contains("<turn role=\"assistant\">\nan answer"));
        let json = serde_json::to_string(&view).unwrap();
        assert!(json.contains("\"role\":\"user\""), "{json}");
    }

    #[test]
    fn ids_are_short_and_plain() {
        assert!(valid_id("a1-b_2").is_ok());
        assert!(valid_id("").is_err());
        assert!(valid_id("has space").is_err());
        assert!(valid_id(&"x".repeat(65)).is_err());
    }

    #[test]
    fn a_request_can_be_cancelled_once_started_and_not_twice_started() {
        let s = AssistantState::default();
        assert!(!s.cancel("r1"), "nothing to cancel yet");
        let n = s.start("r1").unwrap();
        assert!(s.start("r1").is_err());
        assert!(s.cancel("r1"));
        // The permit is stored, so a waiter that arrives later still sees it.
        tauri::async_runtime::block_on(async { n.notified().await });
        s.finish("r1");
        assert!(!s.cancel("r1"));
        assert!(s.start("r1").is_ok());
    }

    #[test]
    fn claude_code_options_say_where_they_run() {
        let o = claude_code_options();
        assert_eq!(o.len(), claude_code::MODELS.len());
        assert_eq!(o[0].model, claude_code::DEFAULT_MODEL);
        assert!(o
            .iter()
            .all(|m| m.provider == Provider::ClaudeCode && !m.cloud));
        assert!(o
            .iter()
            .all(|m| m.label.ends_with("· via your Claude Code")));
        let json = serde_json::to_string(&o[0]).unwrap();
        assert!(json.contains("\"provider\":\"claudecode\""), "{json}");
    }

    #[test]
    fn the_picker_offers_three_claude_models_default_first() {
        let o = anthropic_options();
        assert_eq!(o.len(), 3);
        assert_eq!(o[0].model, anthropic::DEFAULT_MODEL);
        assert!(o.iter().all(|m| m.provider == Provider::Anthropic));
    }

    fn listed() -> Vec<ollama::OllamaModel> {
        ollama::parse_tags(
            r#"{"models":[{"name":"llama3.2:latest"},{"name":"glm-5.2:cloud","remote_host":"https://ollama.com:443"},{"name":"kimi:latest","remote_host":"https://ollama.com:443"}]}"#,
        )
        .unwrap()
    }

    #[test]
    fn cloud_models_are_labelled_and_unavailable_until_opted_in() {
        let o = ollama_options(listed(), false);
        assert_eq!(o[0].label, "llama3.2:latest · Ollama");
        assert!(o[0].available && !o[0].cloud);
        assert_eq!(o[1].label, "glm-5.2:cloud · cloud via ollama.com");
        assert!(o[1].cloud && !o[1].available);
        assert!(o[2].cloud && !o[2].available);
        assert!(ollama_options(listed(), true).iter().all(|m| m.available));
    }

    fn rules(prod: config::EnvRule) -> config::AssistantConfig {
        config::AssistantConfig {
            ollama_allow_cloud: true,
            env_rules: config::EnvRules {
                prod,
                ..Default::default()
            },
            ..Default::default()
        }
    }

    fn every_option() -> Vec<ModelOption> {
        let mut o = anthropic_options();
        o.extend(claude_code_options());
        o.extend(ollama_options(listed(), true));
        o
    }

    #[test]
    fn the_model_menu_marks_what_the_rule_refuses() {
        let prod = Some(Some("prod"));
        // Any provider: nothing marked, no notice.
        let mut o = every_option();
        assert_eq!(
            apply_env_rule(&rules(config::EnvRule::Any), prod, &mut o),
            None
        );
        assert!(o
            .iter()
            .all(|m| m.available && m.unavailable_reason.is_none()));
        // Local only: just the Ollama model on this computer is left.
        let mut o = every_option();
        let notice = apply_env_rule(&rules(config::EnvRule::LocalOnly), prod, &mut o).unwrap();
        assert!(
            notice.contains("Connected to prod") && notice.contains("this computer"),
            "{notice}"
        );
        let usable: Vec<&str> = o
            .iter()
            .filter(|m| m.available)
            .map(|m| m.model.as_str())
            .collect();
        assert_eq!(usable, ["llama3.2:latest"]);
        // kimi:latest has no cloud name: the listing's remote_host decides.
        let kimi = o.iter().find(|m| m.model == "kimi:latest").unwrap();
        assert_eq!(
            kimi.unavailable_reason.as_deref(),
            Some("local models only on prod")
        );
        // Off: nothing is usable.
        let mut o = every_option();
        let notice = apply_env_rule(&rules(config::EnvRule::Off), prod, &mut o).unwrap();
        assert!(notice.contains("off and sends nothing"), "{notice}");
        assert!(o.iter().all(|m| !m.available));
        // Not connected, or connected elsewhere: the prod rule does not apply.
        for env in [None, Some(Some("dev")), Some(None)] {
            let mut o = every_option();
            assert_eq!(
                apply_env_rule(&rules(config::EnvRule::Off), env, &mut o),
                None
            );
            assert!(o.iter().all(|m| m.available));
        }
    }

    #[test]
    fn the_environment_comes_from_the_live_session_not_the_request() {
        let pg = crate::pg::PgState::new(
            tuplenest_metadata_cache::MetadataCache::open_in_memory().unwrap(),
        );
        let c = rules(config::EnvRule::Off);
        // The WebView cannot name an environment: an extra field is ignored.
        let input: AskInput =
            serde_json::from_str(r#"{"action":"chat","message":"hi","environment":"dev"}"#)
                .unwrap();
        assert!(context::validate(&input).is_ok());
        let gate = |pg: &crate::pg::PgState| {
            env_gate(
                &c,
                &crate::pg::assistant_environment(pg),
                Provider::Ollama,
                Some("llama3.2"),
            )
        };
        assert!(gate(&pg).is_ok(), "no session, no rule");
        pg.pretend_live(Some("k"), Some("prod"));
        let err = gate(&pg).unwrap_err();
        assert!(err.contains("connected to prod"), "{err}");
        pg.pretend_live(Some("k"), Some("dev"));
        assert!(gate(&pg).is_ok());
        // Disconnected: the tag the audit keeps no longer counts.
        pg.pretend_live(None, Some("prod"));
        assert!(gate(&pg).is_ok());
    }

    #[test]
    fn options_carry_the_listed_parameter_size() {
        let o = ollama_options(
            ollama::parse_tags(
                r#"{"models":[{"name":"qwen2.5:0.5b","details":{"parameter_size":"494.03M"}}]}"#,
            )
            .unwrap(),
            false,
        );
        let json = serde_json::to_string(&o[0]).unwrap();
        assert!(json.contains(r#""parameterSize":"494.03M""#), "{json}");
        assert!(json.contains(r#""unavailableReason":null"#), "{json}");
    }

    #[test]
    fn a_cloud_model_is_never_the_default() {
        let o = ollama_options(listed(), true);
        for m in ["glm-5.2:cloud", "kimi:latest"] {
            let (_, model) = safe_default(&o, Some(Provider::Ollama), Some(m.into()));
            assert_eq!(model, None, "{m}");
        }
        let (_, model) = safe_default(&o, Some(Provider::Ollama), Some("llama3.2:latest".into()));
        assert_eq!(model.as_deref(), Some("llama3.2:latest"));
    }
}
