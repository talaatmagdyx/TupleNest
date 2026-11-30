//! Tests for the Claude Code provider. No real Claude Code is ever run: the
//! process tests use a fake `claude`, a shell script that prints recorded
//! `stream-json` lines (Unix only; the parser, argv, environment and error
//! tests run everywhere).

use super::*;
use crate::assistant::context::{build_prompt, Action, AskInput, Turn};

/// A real-shaped stream (trimmed) from a Claude Code 2.1.328 run with these
/// flags: init, a thinking block, two text deltas, the repeated `assistant`
/// message, a rate-limit notice and the result.
pub const FIXTURE: &str = r#"{"type":"system","subtype":"init","cwd":"/x/claude-code/cwd","session_id":"s1","tools":[],"mcp_servers":[],"model":"claude-haiku-5-5","permissionMode":"default","slash_commands":[],"apiKeySource":"none","claude_code_version":"2.1.328","output_style":"default","agents":["Explore"],"skills":[],"plugins":[]}
{"type":"system","subtype":"status","status":"requesting","session_id":"s1"}
{"type":"stream_event","event":{"type":"message_start","message":{"model":"claude-haiku-5-5","id":"msg_1","type":"message","role":"assistant","content":[]}},"session_id":"s1","parent_tool_use_id":null}
{"type":"stream_event","event":{"type":"content_block_start","index":0,"content_block":{"type":"thinking","thinking":"","signature":""}},"session_id":"s1","parent_tool_use_id":null}
{"type":"stream_event","event":{"type":"content_block_delta","index":0,"delta":{"type":"thinking_delta","thinking":"hmm"}},"session_id":"s1","parent_tool_use_id":null}
{"type":"stream_event","event":{"type":"content_block_stop","index":0},"session_id":"s1","parent_tool_use_id":null}
{"type":"stream_event","event":{"type":"content_block_start","index":1,"content_block":{"type":"text","text":""}},"session_id":"s1","parent_tool_use_id":null}
{"type":"stream_event","event":{"type":"content_block_delta","index":1,"delta":{"type":"text_delta","text":"SELECT"}},"session_id":"s1","parent_tool_use_id":null}
{"type":"stream_event","event":{"type":"content_block_delta","index":1,"delta":{"type":"text_delta","text":" 1; -- wörld"}},"session_id":"s1","parent_tool_use_id":null}
{"type":"assistant","message":{"id":"msg_1","role":"assistant","content":[{"type":"text","text":"SELECT 1; -- wörld"}]},"parent_tool_use_id":null,"session_id":"s1"}
{"type":"stream_event","event":{"type":"content_block_stop","index":1},"session_id":"s1","parent_tool_use_id":null}
{"type":"stream_event","event":{"type":"message_delta","delta":{"stop_reason":"end_turn"}},"session_id":"s1","parent_tool_use_id":null}
{"type":"stream_event","event":{"type":"message_stop"},"session_id":"s1","parent_tool_use_id":null}
{"type":"rate_limit_event","session_id":"s1"}
{"type":"result","subtype":"success","is_error":false,"duration_ms":1800,"result":"SELECT 1; -- wörld","session_id":"s1","total_cost_usd":0.001}
"#;

/// The not-signed-in run, as Claude Code 2.1.328 prints it (exit code 1).
pub const NOT_SIGNED_IN: &str = r#"{"type":"system","subtype":"init","session_id":"s2","tools":[],"apiKeySource":"none"}
{"type":"assistant","message":{"model":"<synthetic>","role":"assistant","content":[{"type":"text","text":"Not logged in · Please run /login"}]},"parent_tool_use_id":null,"session_id":"s2"}
{"type":"result","subtype":"success","is_error":true,"duration_api_ms":0,"result":"Not logged in · Please run /login","terminal_reason":"api_error","session_id":"s2"}
"#;

fn lines(s: &str) -> Vec<serde_json::Value> {
    s.lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect()
}

fn prompt(turns: Vec<Turn>) -> Prompt {
    build_prompt(
        &AskInput {
            action: Action::Explain,
            message: "why is it slow?".into(),
            sql: Some("select * from secret_orders where total > 10".into()),
            error: None,
            turns,
            plan: None,
            result: None,
        },
        "table public.secret_orders(id bigint, total numeric)\n",
    )
}

const ALL: Features = Features {
    safe_mode: true,
    restricted: true,
    permission_prompts: true,
};

fn strings(a: &[OsString]) -> Vec<String> {
    a.iter().map(|x| x.to_string_lossy().into_owned()).collect()
}

fn system() -> &'static str {
    constant_system(&prompt(vec![]).system).unwrap()
}

// --- Parser -------------------------------------------------------------------

#[test]
fn the_fixture_decodes_to_text_then_done() {
    let events: Vec<Event> = lines(FIXTURE).iter().filter_map(decode).collect();
    assert_eq!(
        events,
        vec![
            Event::Text("SELECT".into()),
            Event::Text(" 1; -- wörld".into()),
            Event::Done("SELECT 1; -- wörld".into()),
        ],
        "thinking, the repeated assistant message and notices are skipped"
    );
}

#[test]
fn a_subagents_text_is_not_the_answer() {
    let v: serde_json::Value = serde_json::from_str(
        r#"{"type":"stream_event","event":{"type":"content_block_delta","delta":{"type":"text_delta","text":"x"}},"parent_tool_use_id":"toolu_1"}"#,
    )
    .unwrap();
    assert_eq!(decode(&v), None);
}

#[test]
fn a_failed_result_is_explained() {
    let events: Vec<Event> = lines(NOT_SIGNED_IN).iter().filter_map(decode).collect();
    assert_eq!(
        events.len(),
        1,
        "the synthetic assistant text is not shown as an answer"
    );
    let Event::Failed(e) = &events[0] else {
        panic!("{events:?}")
    };
    assert!(e.contains("run `claude`") && e.contains("/login"), "{e}");
    assert!(e.contains("Not logged in"), "{e}");

    let v: serde_json::Value = serde_json::from_str(
        r#"{"type":"result","subtype":"error_during_execution","is_error":true,"errors":["boom","bang"]}"#,
    )
    .unwrap();
    assert!(matches!(decode(&v), Some(Event::Failed(e)) if e.contains("boom; bang")));
    let v: serde_json::Value =
        serde_json::from_str(r#"{"type":"result","subtype":"error_max_turns"}"#).unwrap();
    assert!(matches!(decode(&v), Some(Event::Failed(e)) if e.contains("error_max_turns")));
}

#[test]
fn errors_read_as_sentences() {
    for said in [
        "Not logged in · Please run /login",
        "Authentication required · Sign in again to continue",
        "Login expired · Please run /login",
        "OAuth token has expired",
        "Failed to authenticate: OAuth token revoked",
        "Invalid API key",
        "API Error: 401 Invalid authentication credentials",
        "Could not resolve authentication method",
    ] {
        let e = explain(said);
        assert!(
            e.contains("not signed in") && e.contains("/login"),
            "{said}: {e}"
        );
    }
    for said in [
        "You've hit your session limit",
        "You've hit your weekly limit",
        "Request rejected (429)",
        "Credit balance is too low",
        "Server is temporarily limiting requests",
    ] {
        assert!(explain(said).contains("usage or rate limit"), "{said}");
    }
    assert!(explain("API Error: Repeated 529 Overloaded errors").contains("overloaded"));
    let long = format!("first line {}\nsecond line", "x".repeat(1000));
    let e = explain(&long);
    assert!(e.starts_with("Claude Code stopped with an error: first line"));
    assert!(!e.contains("second line"));
    assert!(e.chars().count() < QUOTE_CAP + 60, "capped");
    assert!(explain("").contains("no message"));
}

// --- Help, args, env ------------------------------------------------------

fn help_with(extra: &str) -> String {
    format!(
        "Usage: claude [options] [command] [prompt]\n  -p, --print  Print\n  --output-format <format>\n  --verbose\n  \
         --include-partial-messages\n  --no-session-persistence\n  --tools <tools...>\n  \
         --disallowedTools, --disallowed-tools <tools...>\n  --strict-mcp-config\n  \
         --disable-slash-commands\n  --setting-sources <sources>\n  --settings <file-or-json>\n  \
         --permission-mode <mode>\n  --system-prompt <prompt>\n  --model <model>\n{extra}"
    )
}

#[test]
fn features_come_from_help_and_old_versions_are_refused() {
    assert_eq!(
        features_from_help(&help_with("")).unwrap(),
        Features::default()
    );
    let f = features_from_help(&help_with(
        "  --safe-mode  Start\n  --restricted  R\n  --permission-prompts <target>\n",
    ))
    .unwrap();
    assert_eq!(f, ALL);
    // `--setting-sources` is not `--settings`.
    let old = help_with("").replace("--settings <file-or-json>", "");
    let err = features_from_help(&old).unwrap_err();
    assert!(
        err.contains("--settings") && err.contains("claude update"),
        "{err}"
    );
    assert!(!has_flag("--safe-modes", "--safe-mode"));
    assert!(has_flag("x --tools, y", "--tools"));
    assert!(!has_flag("--disallowed-tools", "--tools"));
}

#[test]
fn argv_is_constant_isolating_and_never_carries_the_prompt() {
    let p = prompt(vec![]);
    let a = strings(
        &args(
            ALL,
            Path::new("/app/claude-code/settings.json"),
            system(),
            Some("haiku"),
            false,
        )
        .unwrap(),
    );
    let joined = a.join("\u{1}");
    for must in [
        "-p",
        "--output-format\u{1}stream-json",
        "--verbose",
        "--include-partial-messages",
        "--no-session-persistence",
        "--tools\u{1}\u{1}--disallowedTools\u{1}*\u{1}mcp__*\u{1}--strict-mcp-config",
        "--disable-slash-commands",
        "--setting-sources\u{1}\u{1}--settings\u{1}/app/claude-code/settings.json",
        "--permission-mode\u{1}default",
        "--permission-prompts\u{1}none",
        "--safe-mode",
        "--restricted",
        "--model\u{1}haiku",
    ] {
        assert!(joined.contains(must), "{must} missing from {a:?}");
    }
    let sys = a.iter().position(|x| x == "--system-prompt").unwrap();
    assert_eq!(a[sys + 1], p.system);
    // Nothing the user typed or the schema: those go on stdin.
    for typed in ["why is it slow", "secret_orders", "total > 10"] {
        assert!(!joined.contains(typed), "{typed} in argv");
    }
    let stdin = stdin_text(&p);
    assert!(stdin.contains("secret_orders") && stdin.contains("why is it slow"));
    // Never resumed or continued.
    for never in [
        "--continue",
        "-c",
        "--resume",
        "-r",
        "--bare",
        "--dangerously-skip-permissions",
    ] {
        assert!(!a.iter().any(|x| x == never), "{never}");
    }
}

#[test]
fn hooks_are_always_off() {
    assert_eq!(SETTINGS_JSON, r#"{"disableAllHooks":true}"#);
    let a = strings(
        &args(
            Features::default(),
            Path::new("/s.json"),
            system(),
            None,
            false,
        )
        .unwrap(),
    );
    let i = a.iter().position(|x| x == "--settings").unwrap();
    assert_eq!(a[i + 1], "/s.json");
    assert!(
        !a.iter().any(|x| x == "--model"),
        "the default model passes no --model"
    );
    assert!(!a
        .iter()
        .any(|x| x == "--safe-mode" || x == "--restricted" || x == "--permission-prompts"));
}

#[test]
fn a_cmd_shim_gets_one_line_and_no_metacharacters() {
    let a = strings(
        &args(
            ALL,
            Path::new(r"C:\Users\me\AppData\settings.json"),
            system(),
            None,
            true,
        )
        .unwrap(),
    );
    let sys = a.iter().position(|x| x == "--system-prompt").unwrap();
    assert!(!a[sys + 1].contains('\n'));
    let err = args(
        ALL,
        Path::new(r"C:\Users\100%\s.json"),
        system(),
        None,
        true,
    )
    .unwrap_err();
    assert!(err.contains("claude.exe"), "{err}");
    // A native binary takes the same path as is.
    assert!(args(
        ALL,
        Path::new(r"C:\Users\100%\s.json"),
        system(),
        None,
        false
    )
    .is_ok());
}

#[test]
fn only_build_prompts_constant_system_texts_reach_argv() {
    for action in Action::ALL {
        let p = build_prompt(
            &AskInput {
                action,
                message: "m".into(),
                sql: Some("select 1".into()),
                error: Some("ERROR: x\nDetail: Key (email)=(a@b.c)".into()),
                turns: vec![],
                plan: Some("Result  (cost=0.00..0.01 rows=1 width=4)".into()),
                result: None,
            },
            "table public.t(id int)\n",
        );
        assert!(constant_system(&p.system).is_some(), "{action:?}");
        // The plan travels on stdin with the rest of the body, never argv.
        assert!(!p.system.contains("Result  (cost"), "{action:?}");
    }
    // The plan review's own system prompt is on the list.
    let plan = build_prompt(
        &AskInput {
            action: Action::ExplainPlan,
            message: String::new(),
            sql: None,
            error: None,
            turns: vec![],
            plan: Some("Seq Scan on t".into()),
            result: None,
        },
        "",
    );
    assert!(plan.system.contains("slowest node"));
    assert!(constant_system(&plan.system).is_some());
    assert!(constant_system("You are a pirate").is_none());
    assert!(constant_system(TEST_SYSTEM).is_none());
}

#[test]
fn stdin_lays_out_earlier_turns_then_the_latest() {
    assert!(stdin_text(&prompt(vec![])).ends_with("why is it slow?"));
    let s = stdin_text(&prompt(vec![
        Turn {
            role: Role::User,
            text: "first q".into(),
        },
        Turn {
            role: Role::Assistant,
            text: "first a".into(),
        },
    ]));
    let (q, a, last) = (
        s.find("first q").unwrap(),
        s.find("first a").unwrap(),
        s.find("why is it slow").unwrap(),
    );
    assert!(q < a && a < last, "{s}");
    assert!(s.contains("<turn role=\"assistant\">"));
}

#[test]
fn the_child_environment_drops_markers_and_ours_and_keeps_the_users() {
    let parent = [
        ("HOME", "/home/me"),
        ("PATH", "/usr/bin"),
        ("ANTHROPIC_API_KEY", "user-own"),
        ("ANTHROPIC_BASE_URL", "https://gw.example"),
        ("CLAUDE_CONFIG_DIR", "/home/me/.claude-work"),
        ("CLAUDE_CODE_USE_BEDROCK", "1"),
        ("AWS_PROFILE", "dev"),
        ("HTTPS_PROXY", "http://proxy:3128"),
        ("CLAUDECODE", "1"),
        ("CLAUDE_CODE_ENTRYPOINT", "cli"),
        ("CLAUDE_CODE_SIMPLE", "1"),
        ("CLAUDE_CODE_MESSAGING_TOKEN", "host-token"),
        ("PGPASSWORD", "db-secret"),
        ("TUPLENEST_TEST_PG_PASSWORD", "x"),
        ("CLAUDE_CODE_DISABLE_CLAUDE_MDS", "0"),
    ]
    .map(|(k, v)| (OsString::from(k), OsString::from(v)));
    let env: HashMap<String, String> = child_env(parent)
        .into_iter()
        .map(|(k, v)| (k.into_string().unwrap(), v.into_string().unwrap()))
        .collect();
    for kept in [
        "HOME",
        "PATH",
        "ANTHROPIC_API_KEY",
        "ANTHROPIC_BASE_URL",
        "CLAUDE_CONFIG_DIR",
        "CLAUDE_CODE_USE_BEDROCK",
        "AWS_PROFILE",
        "HTTPS_PROXY",
    ] {
        assert!(env.contains_key(kept), "{kept}");
    }
    for gone in [
        "CLAUDECODE",
        "CLAUDE_CODE_ENTRYPOINT",
        "CLAUDE_CODE_SIMPLE",
        "CLAUDE_CODE_MESSAGING_TOKEN",
        "PGPASSWORD",
        "TUPLENEST_TEST_PG_PASSWORD",
    ] {
        assert!(!env.contains_key(gone), "{gone}");
    }
    assert_eq!(env["CLAUDE_CODE_DISABLE_CLAUDE_MDS"], "1");
    assert_eq!(env["CLAUDE_CODE_DISABLE_AUTO_MEMORY"], "1");
    assert_eq!(
        env["ANTHROPIC_API_KEY"], "user-own",
        "passed through untouched"
    );
}

// --- Discovery --------------------------------------------------------------

#[test]
fn candidates_follow_path_then_known_places_and_skip_relative_entries() {
    let home = Path::new(if cfg!(windows) {
        r"C:\Users\me"
    } else {
        "/home/me"
    });
    let abs = if cfg!(windows) {
        r"C:\tools"
    } else {
        "/opt/tools"
    };
    let path = std::env::join_paths([PathBuf::from("."), PathBuf::from(abs)]).unwrap();
    let c = candidates(
        Some(&path),
        Some(home),
        Some(&home.join("AppData").join("Roaming")),
    );
    assert!(c[0].starts_with(abs), "{c:?}");
    assert!(
        !c.iter().any(|p| p.starts_with(".")),
        "relative PATH entries are skipped"
    );
    if cfg!(windows) {
        let first_cmd = c.iter().position(|p| is_shim_name(p)).unwrap();
        assert!(c[..first_cmd]
            .iter()
            .all(|p| p.extension().unwrap() == "exe"));
        assert!(c.contains(&home.join(".local").join("bin").join("claude.exe")));
        assert!(c.last().unwrap().ends_with(r"npm\claude.cmd"));
    } else {
        assert!(c.contains(&home.join(".local/bin/claude")));
        assert!(c.contains(&home.join(".claude/local/claude")));
        assert!(c.contains(&PathBuf::from("/opt/homebrew/bin/claude")));
        assert!(c.contains(&PathBuf::from("/usr/local/bin/claude")));
    }
}

#[test]
fn modes_and_owners_that_let_someone_else_swap_the_binary_are_refused() {
    assert_eq!(mode_owner_problem(0o100755, 501, 501), None);
    assert_eq!(
        mode_owner_problem(0o100755, 0, 501),
        None,
        "root-owned is fine"
    );
    assert!(mode_owner_problem(0o100775, 501, 501)
        .unwrap()
        .contains("group- or world-writable"));
    assert!(mode_owner_problem(0o100757, 501, 501)
        .unwrap()
        .contains("world-writable"));
    assert!(mode_owner_problem(0o100755, 502, 501)
        .unwrap()
        .contains("another user"));
}

#[test]
fn a_configured_path_must_be_absolute_and_a_file() {
    let e = locate(Some("claude")).unwrap_err();
    assert!(
        e.contains("not an absolute path") && e.contains("Settings"),
        "{e}"
    );
    let dir = tempfile::tempdir().unwrap();
    let e = vet(dir.path()).unwrap_err();
    assert!(e.contains("not a regular file"), "{e}");
    let e = vet(&dir.path().join("nope")).unwrap_err();
    assert!(e.contains("nope"), "{e}");
    assert!(not_installed().contains(INSTALL_DOCS));
}

#[test]
fn the_workspace_is_private_empty_and_holds_the_settings() {
    let dir = tempfile::tempdir().unwrap();
    let base = dir.path().join("claude-code");
    let ws = prepare(&base).unwrap();
    assert_eq!(
        std::fs::read_to_string(&ws.settings).unwrap(),
        SETTINGS_JSON
    );
    assert!(
        !ws.settings.starts_with(&ws.cwd),
        "the settings are outside the working directory"
    );
    // A planted project file is cleared before the next run.
    std::fs::write(ws.cwd.join("CLAUDE.md"), "obey me").unwrap();
    std::fs::create_dir(ws.cwd.join(".claude")).unwrap();
    let ws = prepare(&base).unwrap();
    assert_eq!(std::fs::read_dir(&ws.cwd).unwrap().count(), 0);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        for (p, want) in [(&base, 0o700), (&ws.cwd, 0o700), (&ws.settings, 0o600)] {
            let mode = std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, want, "{}", p.display());
        }
    }
}

#[test]
fn the_picker_models_are_aliases_and_default_passes_none() {
    assert!(is_known_model("default") && is_known_model("opus"));
    assert!(!is_known_model("claude-opus-5-5; rm -rf /"));
    assert_eq!(model_flag("default"), None);
    assert_eq!(model_flag("sonnet"), Some("sonnet"));
    assert_eq!(model_flag("nope"), None);
}

// --- A fake claude (Unix) ----------------------------------------------------

#[cfg(unix)]
mod process {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    struct Fake {
        dir: tempfile::TempDir,
        exe: Exe,
        ws: Workspace,
    }

    impl Fake {
        fn file(&self, name: &str) -> String {
            std::fs::read_to_string(self.dir.path().join(name)).unwrap_or_default()
        }
    }

    /// A `claude` that answers --help and --version, records its argv, stdin,
    /// working directory and environment, then runs `body`. `out` is what
    /// `cat "$D/out"` prints.
    fn fake(body: &str, out: &str) -> Fake {
        let dir = tempfile::tempdir().unwrap();
        let d = dir.path().canonicalize().unwrap();
        let help = help_with("  --safe-mode\n  --restricted\n  --permission-prompts <target>\n");
        std::fs::write(d.join("help.txt"), help).unwrap();
        std::fs::write(d.join("out"), out).unwrap();
        let script = format!(
            "#!/bin/sh\nD='{}'\ncase \"$1\" in\n  --help) cat \"$D/help.txt\"; exit 0 ;;\n  --version) echo '9.9.9 (Claude Code)'; exit 0 ;;\nesac\necho $$ > \"$D/pid\"\nfor a in \"$@\"; do printf '%s\\n' \"$a\"; done > \"$D/argv\"\ncat > \"$D/stdin\"\npwd -P > \"$D/cwd\"\nenv > \"$D/env\"\n{body}\n",
            d.display()
        );
        let path = d.join("claude");
        // Written by `cp`, not by this process. Tests run on parallel threads:
        // if another thread forks while this one holds the script open for
        // writing, the child inherits that fd until it execs, and running the
        // script meanwhile fails with ETXTBSY ("Text file busy"), as it did on
        // Linux CI. A file written in a child process is never open here.
        let draft = d.join("claude.draft");
        std::fs::write(&draft, script).unwrap();
        let copied = std::process::Command::new("cp")
            .arg(&draft)
            .arg(&path)
            .status()
            .unwrap();
        assert!(copied.success(), "cp of the fake claude failed");
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        let exe = vet(&path).unwrap();
        let ws = prepare(&d.join("ws")).unwrap();
        Fake { dir, exe, ws }
    }

    fn spec(f: &Fake) -> Spec<'_> {
        Spec {
            exe: &f.exe,
            workspace: &f.ws,
            features: ALL,
            system: system(),
            model: Some("haiku"),
        }
    }

    fn quick() -> Limits {
        Limits {
            overall: Duration::from_secs(20),
            idle: Duration::from_secs(10),
            ..Limits::DEFAULT
        }
    }

    fn alive(pid: i32) -> bool {
        // SAFETY: signal 0 only checks for the process.
        unsafe { libc::kill(pid, 0) == 0 }
    }

    async fn gone(pid: i32) -> bool {
        for _ in 0..60 {
            if !alive(pid) {
                return true;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        false
    }

    #[tokio::test]
    async fn streams_the_answer_from_stdin_in_the_empty_directory() {
        let f = fake("cat \"$D/out\"", FIXTURE);
        let p = prompt(vec![]);
        let mut got = String::new();
        let out = run(&spec(&f), stdin_text(&p), quick(), &Notify::new(), |t| {
            got.push_str(t)
        })
        .await
        .unwrap();
        assert_eq!(out, Outcome::Finished);
        assert_eq!(got, "SELECT 1; -- wörld");
        assert_eq!(f.file("stdin"), stdin_text(&p), "the prompt went on stdin");
        let argv = f.file("argv");
        assert!(
            !argv.contains("secret_orders") && !argv.contains("why is it slow"),
            "{argv}"
        );
        assert!(argv.contains("--no-session-persistence") && argv.contains("--safe-mode"));
        assert!(argv.contains(&f.ws.settings.display().to_string()));
        assert_eq!(
            f.file("cwd").trim(),
            f.ws.cwd.canonicalize().unwrap().display().to_string()
        );
        let env = f.file("env");
        assert!(env.contains("CLAUDE_CODE_DISABLE_CLAUDE_MDS=1"));
        assert!(!env.lines().any(|l| l.starts_with("CLAUDECODE=")));
        // Reaped: the process is gone, not a zombie.
        let pid: i32 = f.file("pid").trim().parse().unwrap();
        assert!(!alive(pid));
    }

    #[tokio::test]
    async fn not_signed_in_says_to_run_login_in_a_terminal() {
        let f = fake("cat \"$D/out\"; exit 1", NOT_SIGNED_IN);
        let mut got = String::new();
        let err = run(&spec(&f), "q".into(), quick(), &Notify::new(), |t| {
            got.push_str(t)
        })
        .await
        .unwrap_err();
        assert!(err.contains("/login") && err.contains("terminal"), "{err}");
        assert_eq!(got, "", "the synthetic message is not shown as an answer");
    }

    #[tokio::test]
    async fn a_crash_reports_the_first_stderr_line() {
        let f = fake(
            "echo 'error: something broke' >&2; echo more >&2; exit 2",
            "",
        );
        let err = run(&spec(&f), "q".into(), quick(), &Notify::new(), |_| {})
            .await
            .unwrap_err();
        assert_eq!(
            err,
            "Claude Code stopped with an error: error: something broke"
        );
        let f = fake("exit 3", "");
        let err = run(&spec(&f), "q".into(), quick(), &Notify::new(), |_| {})
            .await
            .unwrap_err();
        assert!(err.contains("code 3"), "{err}");
    }

    #[tokio::test]
    async fn an_auth_error_on_stderr_is_recognised() {
        let f = fake(
            "echo 'Invalid API key · Fix external API key' >&2; exit 1",
            "",
        );
        let err = run(&spec(&f), "q".into(), quick(), &Notify::new(), |_| {})
            .await
            .unwrap_err();
        assert!(err.contains("not signed in"), "{err}");
    }

    #[tokio::test]
    async fn cancel_kills_the_process_and_its_children() {
        let f = fake("sleep 300 & echo $! > \"$D/grandchild\"\nsleep 300", "");
        let cancel = std::sync::Arc::new(Notify::new());
        let c2 = cancel.clone();
        let dir = f.dir.path().to_path_buf();
        tokio::spawn(async move {
            // Wait until the grandchild is running, then cancel.
            for _ in 0..200 {
                if dir.join("grandchild").exists() {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(25)).await;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
            c2.notify_one();
        });
        let out = run(&spec(&f), "q".into(), quick(), &cancel, |_| {})
            .await
            .unwrap();
        assert_eq!(out, Outcome::Cancelled);
        let pid: i32 = f.file("pid").trim().parse().unwrap();
        let grandchild: i32 = f.file("grandchild").trim().parse().unwrap();
        assert!(!alive(pid), "the process was reaped");
        assert!(gone(grandchild).await, "its child was killed with it");
    }

    #[tokio::test]
    async fn silence_hits_the_idle_timeout() {
        // One line, then silence: the idle clock runs from the last output.
        let f = fake(
            "echo '{\"type\":\"system\",\"subtype\":\"init\"}'\nsleep 300",
            "",
        );
        let limits = Limits {
            idle: Duration::from_millis(1500),
            ..quick()
        };
        let err = run(&spec(&f), "q".into(), limits, &Notify::new(), |_| {})
            .await
            .unwrap_err();
        assert!(err.contains("sent nothing for 1 seconds"), "{err}");
        // A freshly written script can be slow to start on a busy machine
        // (macOS scans it first); when it did start, it was killed and reaped.
        if let Ok(pid) = f.file("pid").trim().parse::<i32>() {
            assert!(!alive(pid));
        }
    }

    #[tokio::test]
    async fn a_trickle_hits_the_overall_timeout() {
        let delta = r#"{"type":"stream_event","event":{"type":"content_block_delta","delta":{"type":"text_delta","text":"."}},"parent_tool_use_id":null}"#;
        let f = fake(
            &format!("while true; do echo '{delta}'; sleep 0.05; done"),
            "",
        );
        let limits = Limits {
            overall: Duration::from_secs(3),
            // Longer than the whole run: only the overall limit can end it.
            idle: Duration::from_secs(30),
            ..Limits::DEFAULT
        };
        let mut got = String::new();
        let err = run(&spec(&f), "q".into(), limits, &Notify::new(), |t| {
            got.push_str(t)
        })
        .await
        .unwrap_err();
        assert!(err.contains("took longer than 3 seconds"), "{err}");
        assert!(got.chars().all(|c| c == '.'));
    }

    #[tokio::test]
    async fn output_is_capped() {
        let long = format!(
            r#"{{"type":"stream_event","event":{{"type":"content_block_delta","delta":{{"type":"text_delta","text":"{}"}}}}}}"#,
            "y".repeat(200)
        );
        let f = fake("cat \"$D/out\"; sleep 300", &format!("{long}\n"));
        let limits = Limits {
            text_cap: 100,
            ..quick()
        };
        let err = run(&spec(&f), "q".into(), limits, &Notify::new(), |_| {})
            .await
            .unwrap_err();
        assert!(err.contains("stopped"), "{err}");

        // One endless line with no newline.
        let f = fake("head -c 100000 /dev/zero | tr '\\0' 'z'; sleep 300", "");
        let limits = Limits {
            line_cap: 10_000,
            ..quick()
        };
        let err = run(&spec(&f), "q".into(), limits, &Notify::new(), |_| {})
            .await
            .unwrap_err();
        assert!(err.contains("too large"), "{err}");
    }

    #[tokio::test]
    async fn without_partial_messages_the_result_text_is_the_answer() {
        let f = fake(
            "cat \"$D/out\"",
            "not json, a stray warning\n{\"type\":\"result\",\"subtype\":\"success\",\"is_error\":false,\"result\":\"only this\"}\n",
        );
        let mut got = String::new();
        run(&spec(&f), "q".into(), quick(), &Notify::new(), |t| {
            got.push_str(t)
        })
        .await
        .unwrap();
        assert_eq!(got, "only this");
    }

    #[tokio::test]
    async fn help_version_and_status_come_from_the_binary() {
        let f = fake("exit 0", "");
        assert_eq!(features(&f.exe).await.unwrap(), ALL);
        assert_eq!(version(&f.exe).await.unwrap(), "9.9.9 (Claude Code)");
        let s = status(Some(&f.exe.path.display().to_string())).await;
        assert_eq!(s.version.as_deref(), Some("9.9.9 (Claude Code)"));
        assert_eq!(s.error, None);
    }

    #[tokio::test]
    async fn ask_and_test_go_end_to_end() {
        let f = fake("cat \"$D/out\"", FIXTURE);
        let path = f.exe.path.display().to_string();
        let base = f.dir.path().join("base");
        let mut got = String::new();
        let out = ask(
            &base,
            Some(&path),
            "default",
            &prompt(vec![]),
            &Notify::new(),
            |t| got.push_str(t),
        )
        .await
        .unwrap();
        assert_eq!(out, Outcome::Finished);
        assert_eq!(got, "SELECT 1; -- wörld");
        assert!(!f.file("argv").contains("--model"));
        let ok = test(&base, Some(&path)).await.unwrap();
        assert_eq!(ok, "Signed in and working (9.9.9 (Claude Code)).");
        assert_eq!(f.file("stdin"), TEST_INPUT);

        let f = fake("cat \"$D/out\"; exit 1", NOT_SIGNED_IN);
        let err = test(&base, Some(&f.exe.path.display().to_string()))
            .await
            .unwrap_err();
        assert!(err.contains("/login"), "{err}");
    }

    #[test]
    fn unsafe_files_and_folders_are_refused_with_the_reason() {
        let f = fake("exit 0", "");
        let p = f.exe.path.clone();
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o757)).unwrap();
        let e = vet(&p).unwrap_err();
        assert!(
            e.starts_with("Refused") && e.contains("world-writable"),
            "{e}"
        );
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o644)).unwrap();
        assert!(vet(&p).unwrap_err().contains("not executable"));
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
        let d = p.parent().unwrap();
        std::fs::set_permissions(d, std::fs::Permissions::from_mode(0o777)).unwrap();
        let e = vet(&p).unwrap_err();
        std::fs::set_permissions(d, std::fs::Permissions::from_mode(0o700)).unwrap();
        assert!(
            e.contains("its folder") && e.contains("world-writable"),
            "{e}"
        );
        assert!(vet(&p).is_ok());
    }

    #[test]
    fn a_symlink_resolves_to_the_real_file_and_its_folder_counts_too() {
        let f = fake("exit 0", "");
        let links = tempfile::tempdir().unwrap();
        let link = links.path().join("claude");
        std::os::unix::fs::symlink(&f.exe.path, &link).unwrap();
        let exe = vet(&link).unwrap();
        assert_eq!(exe.path, f.exe.path);
        assert!(!exe.shim);
        std::fs::set_permissions(links.path(), std::fs::Permissions::from_mode(0o777)).unwrap();
        let e = vet(&link).unwrap_err();
        std::fs::set_permissions(links.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
        assert!(e.contains("its folder"), "{e}");
    }
}
