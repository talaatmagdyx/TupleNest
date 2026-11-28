//! Claude through the user's own Claude Code: the official `claude` CLI,
//! installed and signed in by the user, run as a local subprocess.
//!
//! TupleNest does no authentication here. It never reads, stores, copies or
//! passes Claude Code's credentials (no `~/.claude/.credentials.json`, no
//! keychain item, no token in the environment), and never signs in for the
//! user: if Claude Code is not signed in, the error says to run `claude` in
//! a terminal and use `/login`. It runs the unmodified binary and reads what
//! it prints. See docs/security/README.md, "Claude via your Claude Code".
//!
//! Every request is a fresh, non-persisted session (`-p` with
//! `--no-session-persistence`, never `--continue` or `--resume`), with no
//! tools, no MCP servers, no slash commands or skills, no hooks, and no user,
//! project or local settings files, in an empty app-owned working directory.
//!
//! What it is sent is exactly what the other providers are sent: the
//! [`Prompt`] from `context::build_prompt`, the one place the privacy rule
//! (never result rows) is enforced. The system text, a compile-time
//! constant, goes in argv; everything else goes on stdin, never in argv,
//! where other local users could read it in the process list.
//!
//! - Discovery: [`locate`], [`vet`].
//! - The command line and environment: [`args`], [`child_env`].
//! - The run: [`run`], with the stream decoded by [`decode`].

use std::collections::HashMap;
use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, SystemTime};

use tokio::io::{AsyncRead, AsyncReadExt, AsyncWriteExt};
use tokio::sync::Notify;

use super::context::{self, Action, AskInput, Prompt, Role};
use super::http::Outcome;
use super::stream::NdjsonParser;

/// Where to send someone who does not have it.
pub const INSTALL_DOCS: &str = "https://code.claude.com/docs/en/setup";

/// The picker's choices: `default` passes no `--model`, so Claude Code uses
/// whatever the user set up there; the rest are the CLI's model aliases.
pub const MODELS: [(&str, &str); 4] = [
    ("default", "Your Claude Code default"),
    ("sonnet", "Claude Sonnet"),
    ("opus", "Claude Opus"),
    ("haiku", "Claude Haiku"),
];
pub const DEFAULT_MODEL: &str = "default";

pub fn is_known_model(model: &str) -> bool {
    MODELS.iter().any(|(id, _)| *id == model)
}

/// The `--model` value, if any.
pub fn model_flag(model: &str) -> Option<&'static str> {
    MODELS
        .iter()
        .find(|(id, _)| *id == model && *id != DEFAULT_MODEL)
        .map(|(id, _)| *id)
}

/// Bounds on one run.
#[derive(Debug, Clone, Copy)]
pub struct Limits {
    /// The whole run, start to finish.
    pub overall: Duration,
    /// With nothing at all on stdout.
    pub idle: Duration,
    /// Bytes of answer text handed to the WebView.
    pub text_cap: usize,
    /// Bytes of one stdout line not yet ended.
    pub line_cap: usize,
    /// Bytes read from stdout in all.
    pub stdout_cap: usize,
}

impl Limits {
    pub const DEFAULT: Limits = Limits {
        overall: Duration::from_secs(180),
        idle: Duration::from_secs(60),
        text_cap: 1 << 20,
        line_cap: 2 << 20,
        stdout_cap: 8 << 20,
    };
}

/// Most bytes of stderr kept, for the error message.
const STDERR_CAP: usize = 64 << 10;
/// Most characters of a Claude Code message quoted back to the user.
const QUOTE_CAP: usize = 300;
/// `--help` and `--version`.
const PROBE_TIMEOUT: Duration = Duration::from_secs(15);

// --- Discovery -------------------------------------------------------------

/// A vetted `claude`: an absolute path with symlinks resolved, and whether it
/// is a Windows `.cmd` shim (run through `cmd.exe`, see [`args`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Exe {
    pub path: PathBuf,
    pub shim: bool,
}

fn exe_names() -> &'static [&'static str] {
    if cfg!(windows) {
        &["claude.exe", "claude.cmd"]
    } else {
        &["claude"]
    }
}

fn is_shim_name(p: &Path) -> bool {
    p.extension()
        .and_then(OsStr::to_str)
        .is_some_and(|e| e.eq_ignore_ascii_case("cmd") || e.eq_ignore_ascii_case("bat"))
}

/// The usual install locations, after PATH. From the setup docs: the native
/// installer's `~/.local/bin/claude` (`%USERPROFILE%\.local\bin\claude.exe`
/// on Windows), Homebrew's two prefixes, the Linux packages' `/usr/bin`, and
/// npm's global shim on Windows (`%APPDATA%\npm\claude.cmd`). Also the old
/// "local" install, `~/.claude/local/claude`, which older versions created.
pub fn known_locations(home: Option<&Path>, appdata: Option<&Path>) -> Vec<PathBuf> {
    let mut v = Vec::new();
    if cfg!(windows) {
        if let Some(h) = home {
            v.push(h.join(".local").join("bin").join("claude.exe"));
        }
        if let Some(a) = appdata {
            v.push(a.join("npm").join("claude.cmd"));
        }
    } else {
        if let Some(h) = home {
            v.push(h.join(".local").join("bin").join("claude"));
            v.push(h.join(".claude").join("local").join("claude"));
        }
        for p in [
            "/opt/homebrew/bin/claude",
            "/usr/local/bin/claude",
            "/usr/bin/claude",
        ] {
            v.push(PathBuf::from(p));
        }
    }
    v
}

/// Where to look, in order: each absolute PATH entry, then the known
/// locations. A relative PATH entry (`.`) is skipped: it would make the
/// answer depend on the current directory. On Windows a native `claude.exe`
/// anywhere comes before any `.cmd` shim.
pub fn candidates(
    path_env: Option<&OsStr>,
    home: Option<&Path>,
    appdata: Option<&Path>,
) -> Vec<PathBuf> {
    let mut v = Vec::new();
    if let Some(p) = path_env {
        for dir in std::env::split_paths(p).filter(|d| d.is_absolute()) {
            for name in exe_names() {
                v.push(dir.join(name));
            }
        }
    }
    v.extend(known_locations(home, appdata));
    // Stable: the order within each kind is kept.
    v.sort_by_key(|p| is_shim_name(p));
    v
}

/// What is wrong with a file or folder's owner and mode, if anything.
/// Group- or world-writable, or owned by someone other than this user or
/// root, means another account could swap in its own program.
// Pure, so its tests run everywhere; only Unix discovery calls it.
#[cfg_attr(not(unix), allow(dead_code))]
pub fn mode_owner_problem(mode: u32, uid: u32, me: u32) -> Option<&'static str> {
    if mode & 0o022 != 0 {
        Some("other users can change it (it is group- or world-writable; `chmod go-w` fixes that)")
    } else if uid != me && uid != 0 {
        Some("it belongs to another user")
    } else {
        None
    }
}

#[cfg(unix)]
fn check_unix(given: &Path, real: &Path, meta: &std::fs::Metadata) -> Result<(), String> {
    use std::os::unix::fs::MetadataExt;
    // SAFETY: geteuid has no preconditions and cannot fail.
    let me = unsafe { libc::geteuid() };
    if meta.mode() & 0o111 == 0 {
        return Err(format!("{} is not executable.", real.display()));
    }
    if let Some(why) = mode_owner_problem(meta.mode(), meta.uid(), me) {
        return Err(format!("Refused {}: {why}.", real.display()));
    }
    // The folder of the file itself, and the folder of the link that led
    // there: either one being writable by others lets them replace it.
    let mut dirs: Vec<PathBuf> = real.parent().map(Path::to_path_buf).into_iter().collect();
    if let Some(p) = given.parent().and_then(|p| std::fs::canonicalize(p).ok()) {
        if !dirs.contains(&p) {
            dirs.push(p);
        }
    }
    for d in dirs {
        let m = std::fs::metadata(&d).map_err(|e| format!("{}: {e}", d.display()))?;
        if let Some(why) = mode_owner_problem(m.mode(), m.uid(), me) {
            return Err(format!(
                "Refused {}: its folder {} is unsafe, because {why}.",
                real.display(),
                d.display()
            ));
        }
    }
    Ok(())
}

/// `canonicalize` on Windows returns `\\?\C:\…`, which `cmd.exe` cannot
/// start a `.cmd` from. A plain drive path means the same file.
fn plain(p: PathBuf) -> PathBuf {
    let s = p.to_string_lossy();
    match s.strip_prefix(r"\\?\") {
        Some(rest) if rest.as_bytes().get(1) == Some(&b':') => PathBuf::from(rest),
        _ => p,
    }
}

/// Check one candidate: absolute, symlinks resolved, a regular executable
/// file, and on Unix neither it nor its folder writable or owned by anyone
/// else. The error says why it was refused.
pub fn vet(given: &Path) -> Result<Exe, String> {
    if !given.is_absolute() {
        return Err(format!("{} is not an absolute path.", given.display()));
    }
    let real =
        plain(std::fs::canonicalize(given).map_err(|e| format!("{}: {e}", given.display()))?);
    let meta = std::fs::metadata(&real).map_err(|e| format!("{}: {e}", real.display()))?;
    if !meta.is_file() {
        return Err(format!("{} is not a regular file.", real.display()));
    }
    #[cfg(unix)]
    check_unix(given, &real, &meta)?;
    let shim = is_shim_name(&real);
    if cfg!(windows) {
        let exe = real
            .extension()
            .and_then(OsStr::to_str)
            .is_some_and(|e| e.eq_ignore_ascii_case("exe"));
        if !exe && !shim {
            return Err(format!("{} is not a .exe or .cmd file.", real.display()));
        }
    }
    Ok(Exe { path: real, shim })
}

pub fn not_installed() -> String {
    format!(
        "Claude Code was not found on this computer. Install it (see {INSTALL_DOCS}), run `claude` \
         in a terminal once to sign in, then try again. If it is installed somewhere unusual, set \
         its path in Settings › Assistant."
    )
}

/// Find `claude`: the path set in Settings when there is one (and only
/// that), otherwise the first candidate that passes [`vet`]. When every one
/// found was refused, the first refusal is the error.
pub fn locate(configured: Option<&str>) -> Result<Exe, String> {
    if let Some(p) = configured.map(str::trim).filter(|s| !s.is_empty()) {
        return vet(Path::new(p)).map_err(|e| {
            format!("The Claude Code path set in Settings › Assistant cannot be used. {e}")
        });
    }
    let home = dirs::home_dir();
    let appdata = std::env::var_os("APPDATA").map(PathBuf::from);
    let path = std::env::var_os("PATH");
    let mut refused = None;
    for c in candidates(path.as_deref(), home.as_deref(), appdata.as_deref()) {
        if !c.exists() {
            continue;
        }
        match vet(&c) {
            Ok(exe) => return Ok(exe),
            Err(e) => {
                refused.get_or_insert(e);
            }
        }
    }
    Err(refused.unwrap_or_else(not_installed))
}

// --- Flags this version has ------------------------------------------------

/// Flags every run depends on. A Claude Code without one is too old.
pub const REQUIRED_FLAGS: [&str; 14] = [
    "--print",
    "--output-format",
    "--verbose",
    "--include-partial-messages",
    "--no-session-persistence",
    "--tools",
    "--disallowedTools",
    "--strict-mcp-config",
    "--disable-slash-commands",
    "--setting-sources",
    "--settings",
    "--permission-mode",
    "--system-prompt",
    "--model",
];

/// Extra isolation, used when this version has it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Features {
    /// `--safe-mode`: CLAUDE.md, skills, plugins, hooks, MCP servers, custom
    /// agents and output styles off, sign-in untouched.
    pub safe_mode: bool,
    /// `--restricted`: only managed settings and `--settings` load.
    pub restricted: bool,
    /// `--permission-prompts none`: anything that would prompt is denied.
    pub permission_prompts: bool,
}

/// `flag` as a whole word in `help`: `--settings` is not `--setting-sources`.
fn has_flag(help: &str, flag: &str) -> bool {
    help.match_indices(flag).any(|(at, _)| {
        let before = help[..at].chars().next_back();
        let after = help[at + flag.len()..].chars().next();
        !before.is_some_and(|c| c.is_alphanumeric() || c == '-')
            && !after.is_some_and(|c| c.is_alphanumeric() || c == '-' || c == '_')
    })
}

/// Read `claude --help`: the required flags must all be there.
pub fn features_from_help(help: &str) -> Result<Features, String> {
    let missing: Vec<&str> = REQUIRED_FLAGS
        .iter()
        .copied()
        .filter(|f| !has_flag(help, f))
        .collect();
    if !missing.is_empty() {
        return Err(format!(
            "This Claude Code is too old for TupleNest: it has no {}. Update it (`claude update`) \
             and try again.",
            missing.join(", ")
        ));
    }
    Ok(Features {
        safe_mode: has_flag(help, "--safe-mode"),
        restricted: has_flag(help, "--restricted"),
        permission_prompts: has_flag(help, "--permission-prompts"),
    })
}

type CacheKey = (PathBuf, u64, Option<SystemTime>);

fn cache_key(exe: &Exe) -> CacheKey {
    let m = std::fs::metadata(&exe.path).ok();
    (
        exe.path.clone(),
        m.as_ref().map_or(0, |m| m.len()),
        m.and_then(|m| m.modified().ok()),
    )
}

/// What this binary supports, from its `--help`, remembered until the file
/// changes (an update replaces it).
pub async fn features(exe: &Exe) -> Result<Features, String> {
    static CACHE: OnceLock<Mutex<HashMap<CacheKey, Features>>> = OnceLock::new();
    let cache = CACHE.get_or_init(Default::default);
    let key = cache_key(exe);
    if let Some(f) = cache.lock().ok().and_then(|c| c.get(&key).copied()) {
        return Ok(f);
    }
    let help = probe(exe, "--help").await?;
    let f = features_from_help(&help)?;
    if let Ok(mut c) = cache.lock() {
        c.insert(key, f);
    }
    Ok(f)
}

/// `claude --version`'s first line.
pub async fn version(exe: &Exe) -> Result<String, String> {
    let out = probe(exe, "--version").await?;
    let line = out
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .unwrap_or("");
    if line.is_empty() {
        return Err(format!("{} --version printed nothing.", exe.path.display()));
    }
    Ok(cap_chars(line, 100))
}

/// Run `claude <flag>` (a constant), stdout only, bounded in time and size.
async fn probe(exe: &Exe, flag: &'static str) -> Result<String, String> {
    let mut cmd = command(exe);
    cmd.arg(flag).stdout(Stdio::piped()).stderr(Stdio::null());
    let mut child = cmd.spawn().map_err(|e| spawn_error(exe, &e))?;
    let mut stdout = child.stdout.take().ok_or("no stdout")?;
    let read = async {
        let mut out = Vec::new();
        let _ = (&mut stdout).take(256 << 10).read_to_end(&mut out).await;
        let _ = child.wait().await;
        out
    };
    match tokio::time::timeout(PROBE_TIMEOUT, read).await {
        Ok(out) => Ok(String::from_utf8_lossy(&out).into_owned()),
        Err(_) => {
            stop(&mut child).await;
            Err(format!(
                "{} {flag} did not answer in time.",
                exe.path.display()
            ))
        }
    }
}

// --- The command line --------------------------------------------------------

/// The settings passed with `--settings`: hooks off. A user hook
/// (`SessionStart` and the like) would otherwise run a command of theirs on
/// every request and could add text to the conversation.
pub const SETTINGS_JSON: &str = r#"{"disableAllHooks":true}"#;

/// The system prompts `build_prompt` can produce, one per action: constant
/// text. Only these go in argv; anything else would be refused.
fn constant_systems() -> &'static [String] {
    static SYSTEMS: OnceLock<Vec<String>> = OnceLock::new();
    SYSTEMS.get_or_init(|| {
        Action::ALL
            .into_iter()
            .map(|action| {
                let input = AskInput {
                    action,
                    message: String::new(),
                    sql: None,
                    error: None,
                    turns: vec![],
                    plan: None,
                    result: None,
                };
                context::build_prompt(&input, "").system
            })
            .collect()
    })
}

/// The `'static` constant equal to `system`, if it is one.
pub fn constant_system(system: &str) -> Option<&'static str> {
    constant_systems()
        .iter()
        .find(|s| s.as_str() == system)
        .map(String::as_str)
}

/// The Test button's system prompt.
pub const TEST_SYSTEM: &str = "Reply with exactly the word OK and nothing else.";
const TEST_INPUT: &str = "Reply with OK.";

/// Characters `cmd.exe` gives meaning to even inside quotes, or that end a
/// command line. A `.cmd` shim is only ever handed arguments without them.
fn shim_safe(arg: &OsStr) -> bool {
    arg.to_str().is_some_and(|s| {
        !s.chars().any(|c| {
            matches!(
                c,
                '"' | '%' | '!' | '^' | '&' | '|' | '<' | '>' | '\r' | '\n'
            )
        })
    })
}

/// The arguments, all constants apart from the settings file's path (a file
/// TupleNest wrote). The question, the SQL and the schema are never here:
/// they go on stdin.
///
/// For a Windows `.cmd` shim, which only `cmd.exe` can run, the system
/// prompt's line breaks become spaces and every argument is checked for
/// `cmd.exe` metacharacters; Rust's standard library then quotes each one
/// for `cmd.exe` (and refuses any it cannot quote safely).
pub fn args(
    features: Features,
    settings_file: &Path,
    system: &'static str,
    model: Option<&'static str>,
    shim: bool,
) -> Result<Vec<OsString>, String> {
    let mut a: Vec<OsString> = [
        "-p",
        "--output-format",
        "stream-json",
        // stream-json with -p needs it.
        "--verbose",
        "--include-partial-messages",
        "--no-session-persistence",
        // No built-in tools; then deny every tool, MCP ones by name too.
        "--tools",
        "",
        "--disallowedTools",
        "*",
        "mcp__*",
        // No MCP servers: none are passed with --mcp-config.
        "--strict-mcp-config",
        "--disable-slash-commands",
        // No user, project or local settings files (sign-in is not a setting).
        "--setting-sources",
        "",
    ]
    .into_iter()
    .map(OsString::from)
    .collect();
    a.push("--settings".into());
    a.push(settings_file.as_os_str().to_owned());
    a.extend(["--permission-mode", "default"].map(OsString::from));
    if features.permission_prompts {
        a.extend(["--permission-prompts", "none"].map(OsString::from));
    }
    if features.safe_mode {
        a.push("--safe-mode".into());
    }
    if features.restricted {
        a.push("--restricted".into());
    }
    a.push("--system-prompt".into());
    if shim {
        a.push(system.replace(['\r', '\n'], " ").into());
    } else {
        a.push(system.into());
    }
    if let Some(m) = model {
        a.extend(["--model", m].map(OsString::from));
    }
    if shim {
        if let Some(bad) = a.iter().find(|x| !shim_safe(x)) {
            return Err(format!(
                "Cannot run the Claude Code .cmd shim safely: an argument ({}) has a character \
                 cmd.exe would interpret. Install the native claude.exe instead.",
                bad.to_string_lossy()
            ));
        }
    }
    Ok(a)
}

// --- The environment --------------------------------------------------------

/// Set by a Claude Code session in the processes it starts. When TupleNest
/// itself was launched from inside one, these would make the child think it
/// is nested in that session (or, for `CLAUDE_CODE_SIMPLE`, run as `--bare`,
/// which cannot use a subscription sign-in). They are removed.
pub const NESTING_MARKERS: [&str; 14] = [
    "CLAUDECODE",
    "CLAUDE_CODE_ENTRYPOINT",
    "CLAUDE_CODE_SESSION_ID",
    "CLAUDE_CODE_CHILD_SESSION",
    "CLAUDE_CODE_CHILD_NOTES_DIR",
    "CLAUDE_CODE_EXECPATH",
    "CLAUDE_CODE_HOST_SESSION_ID",
    "CLAUDE_CODE_MESSAGING_SOCKET",
    "CLAUDE_CODE_MESSAGING_TOKEN",
    "CLAUDE_CODE_SDK_HAS_HOST_AUTH_REFRESH",
    "CLAUDE_CODE_SESSION_ATTENDED",
    "CLAUDE_CODE_SIMPLE",
    "CLAUDE_AGENT_SDK_VERSION",
    "CLAUDE_PID",
];

/// TupleNest's own: database secrets it may hand to its other tools
/// (pg_dump), and anything named `TUPLENEST_*`.
pub const OURS: [&str; 4] = ["PGPASSWORD", "PGPASSFILE", "PGSERVICE", "PGSERVICEFILE"];

/// Added: no CLAUDE.md files and no auto memory, for older versions without
/// `--safe-mode`. Neither is a secret.
pub const ADDED: [(&str, &str); 2] = [
    ("CLAUDE_CODE_DISABLE_CLAUDE_MDS", "1"),
    ("CLAUDE_CODE_DISABLE_AUTO_MEMORY", "1"),
];

/// The child's environment: the parent's, minus [`NESTING_MARKERS`] and
/// [`OURS`], plus [`ADDED`]. Everything else passes through untouched —
/// HOME, PATH, proxies, and the user's own `ANTHROPIC_*`, `CLAUDE_*`,
/// Bedrock, Vertex and Foundry variables, which is how Claude Code finds its
/// own sign-in and provider. TupleNest neither reads nor adds a credential.
pub fn child_env(
    parent: impl IntoIterator<Item = (OsString, OsString)>,
) -> Vec<(OsString, OsString)> {
    let mut out: Vec<(OsString, OsString)> = parent
        .into_iter()
        .filter(|(k, _)| {
            let name = k.to_string_lossy().to_ascii_uppercase();
            let added = ADDED.iter().any(|(a, _)| *a == name);
            !(NESTING_MARKERS.contains(&name.as_str())
                || OURS.contains(&name.as_str())
                || name.starts_with("TUPLENEST_")
                || added)
        })
        .collect();
    out.extend(
        ADDED
            .iter()
            .map(|(k, v)| (OsString::from(k), OsString::from(v))),
    );
    out
}

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// The base command: our environment rule, no console window on Windows, a
/// process group of its own on Unix (so Cancel can end its children too),
/// and killed if dropped.
fn command(exe: &Exe) -> tokio::process::Command {
    let mut cmd = tokio::process::Command::new(&exe.path);
    cmd.env_clear()
        .envs(child_env(std::env::vars_os()))
        .stdin(Stdio::null())
        .kill_on_drop(true);
    #[cfg(unix)]
    cmd.process_group(0);
    #[cfg(windows)]
    cmd.creation_flags(CREATE_NO_WINDOW);
    cmd
}

fn spawn_error(exe: &Exe, e: &std::io::Error) -> String {
    format!("Could not start {}: {e}", exe.path.display())
}

/// End the process and everything it started, and reap it.
async fn stop(child: &mut tokio::process::Child) {
    if let Some(pid) = child.id() {
        #[cfg(unix)]
        // SAFETY: kill(2) on our own child's process group; no memory involved.
        unsafe {
            libc::kill(-(pid as libc::pid_t), libc::SIGKILL);
        }
        #[cfg(windows)]
        {
            let root = std::env::var_os("SystemRoot").unwrap_or_else(|| r"C:\Windows".into());
            let taskkill = PathBuf::from(root).join("System32").join("taskkill.exe");
            let _ = tokio::process::Command::new(taskkill)
                .args(["/T", "/F", "/PID", &pid.to_string()])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .creation_flags(CREATE_NO_WINDOW)
                .status()
                .await;
        }
    }
    let _ = child.start_kill();
    let _ = tokio::time::timeout(Duration::from_secs(5), child.wait()).await;
}

// --- The working directory ---------------------------------------------------

/// The app-owned place a run happens: an empty working directory (so no
/// project `CLAUDE.md`, `.claude/settings.json` or `.mcp.json` is found) and
/// the settings file, both inside a 0700 folder.
#[derive(Debug, Clone)]
pub struct Workspace {
    pub cwd: PathBuf,
    pub settings: PathBuf,
}

fn private_dir(p: &Path) -> Result<(), String> {
    let err = |e: std::io::Error| format!("{}: {e}", p.display());
    if let Ok(m) = std::fs::symlink_metadata(p) {
        if !m.is_dir() {
            // Ours to replace: a file or a link where the folder should be.
            std::fs::remove_file(p).map_err(err)?;
        }
    }
    let mut b = std::fs::DirBuilder::new();
    b.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        b.mode(0o700);
    }
    b.create(p).map_err(err)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};
        std::fs::set_permissions(p, std::fs::Permissions::from_mode(0o700)).map_err(err)?;
        let m = std::fs::symlink_metadata(p).map_err(err)?;
        // SAFETY: as above.
        if !m.is_dir() || m.uid() != unsafe { libc::geteuid() } {
            return Err(format!("{} is not a folder TupleNest owns.", p.display()));
        }
    }
    Ok(())
}

/// Make `<base>/cwd` empty and `<base>/settings.json` hold [`SETTINGS_JSON`].
pub fn prepare(base: &Path) -> Result<Workspace, String> {
    private_dir(base)?;
    let cwd = base.join("cwd");
    private_dir(&cwd)?;
    let nonempty = std::fs::read_dir(&cwd)
        .map_err(|e| format!("{}: {e}", cwd.display()))?
        .next()
        .is_some();
    if nonempty {
        // Something got in (it is ours, and must stay empty): start afresh.
        // remove_dir_all does not follow links inside it.
        std::fs::remove_dir_all(&cwd).map_err(|e| format!("{}: {e}", cwd.display()))?;
        private_dir(&cwd)?;
    }
    let settings = base.join("settings.json");
    let _ = std::fs::remove_file(&settings);
    let mut o = std::fs::OpenOptions::new();
    o.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        o.mode(0o600);
    }
    let mut f = o
        .open(&settings)
        .map_err(|e| format!("{}: {e}", settings.display()))?;
    std::io::Write::write_all(&mut f, SETTINGS_JSON.as_bytes())
        .map_err(|e| format!("{}: {e}", settings.display()))?;
    Ok(Workspace { cwd, settings })
}

// --- What goes on stdin -------------------------------------------------------

/// The conversation as one text: Claude Code's `-p` takes a single prompt.
/// Earlier turns (the user's words and the model's own replies) are laid out
/// before the latest message, which is the prompt's last user message.
pub fn stdin_text(p: &Prompt) -> String {
    let Some(((_, last), earlier)) = p.messages.split_last() else {
        return String::new();
    };
    if earlier.is_empty() {
        return last.clone();
    }
    let mut out = String::from("The conversation so far, oldest first:\n\n");
    for (role, text) in earlier {
        let r = match role {
            Role::User => "user",
            Role::Assistant => "assistant",
        };
        out.push_str(&format!("<turn role=\"{r}\">\n{text}\n</turn>\n\n"));
    }
    out.push_str("Reply to the user's latest message:\n\n");
    out.push_str(last);
    out
}

// --- The stream ------------------------------------------------------------

/// What one `stream-json` line means.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    /// A piece of the answer.
    Text(String),
    /// The run's `result`, successful; its text, used only when no piece
    /// arrived (a version that does not stream partial messages).
    Done(String),
    /// The run's `result`, failed: what Claude Code said, put in plain words.
    Failed(String),
}

/// Decode one line. Only the main conversation's `text_delta`s are text
/// (thinking deltas and subagents' messages are not); the `assistant`
/// message repeats what the deltas said and is skipped; `result` ends it.
pub fn decode(v: &serde_json::Value) -> Option<Event> {
    match v["type"].as_str()? {
        "stream_event" => {
            let main = v.get("parent_tool_use_id").is_none_or(|p| p.is_null());
            let e = &v["event"];
            if main && e["type"] == "content_block_delta" && e["delta"]["type"] == "text_delta" {
                e["delta"]["text"]
                    .as_str()
                    .map(|t| Event::Text(t.to_string()))
            } else {
                None
            }
        }
        "result" => {
            let text = v["result"].as_str().unwrap_or("").to_string();
            let failed = v["is_error"].as_bool().unwrap_or(false)
                || v["subtype"].as_str().is_some_and(|s| s != "success");
            if failed {
                let said = if !text.trim().is_empty() {
                    text
                } else if let Some(errors) = v["errors"].as_array() {
                    errors
                        .iter()
                        .filter_map(|e| e.as_str())
                        .collect::<Vec<_>>()
                        .join("; ")
                } else {
                    v["subtype"].as_str().unwrap_or("error").to_string()
                };
                Some(Event::Failed(explain(&said)))
            } else {
                Some(Event::Done(text))
            }
        }
        _ => None,
    }
}

fn cap_chars(s: &str, cap: usize) -> String {
    match s.char_indices().nth(cap) {
        None => s.to_string(),
        Some((at, _)) => format!("{}…", &s[..at]),
    }
}

fn first_line(s: &str) -> String {
    cap_chars(
        s.lines()
            .map(str::trim)
            .find(|l| !l.is_empty())
            .unwrap_or(""),
        QUOTE_CAP,
    )
}

/// The documented sign-in errors (code.claude.com/docs/en/errors).
const AUTH_SIGNS: [&str; 14] = [
    "not logged in",
    "please run /login",
    "run /login",
    "authentication required",
    "login expired",
    "oauth token",
    "invalid api key",
    "could not resolve authentication",
    "invalid authentication credentials",
    "does not have access to claude",
    "apikeyhelper",
    "invalid auth token",
    "failed to authenticate",
    "session has expired",
];

/// The documented usage and rate-limit errors.
const LIMIT_SIGNS: [&str; 10] = [
    "you've hit your",
    "rate limit",
    "usage limit",
    "spend limit",
    "credit balance is too low",
    "usage credits",
    "temporarily limiting requests",
    "request rejected (429)",
    "exceeds your group's budget",
    "shared budget",
];

/// What Claude Code said, in plain words, with what to do about it. The
/// quote is its first line, capped.
pub fn explain(said: &str) -> String {
    let quote = first_line(said);
    let lower = said.to_lowercase();
    if AUTH_SIGNS.iter().any(|s| lower.contains(s)) {
        format!(
            "Claude Code is not signed in (it said: “{quote}”). Open a terminal, run `claude`, and \
             sign in with /login. TupleNest never signs in for you."
        )
    } else if LIMIT_SIGNS.iter().any(|s| lower.contains(s)) {
        format!(
            "Claude Code hit a usage or rate limit on your Claude plan or account (it said: \
             “{quote}”). Wait, or check your plan, and try again."
        )
    } else if lower.contains("overloaded") || lower.contains("high load") || lower.contains("529") {
        format!("Anthropic is overloaded right now (Claude Code said: “{quote}”). Try again in a minute.")
    } else if quote.is_empty() {
        "Claude Code stopped with an error and no message.".into()
    } else {
        format!("Claude Code stopped with an error: {quote}")
    }
}

/// How the stream ended.
#[derive(Debug, PartialEq, Eq)]
enum End {
    Done,
    Cancelled,
    /// A failed `result`: already explained.
    Failed(String),
    /// Something on our side: a limit, a timeout.
    Stopped(String),
    /// stdout closed with no `result`.
    Eof,
}

async fn pump<R: AsyncRead + Unpin>(
    stdout: &mut R,
    limits: Limits,
    cancel: &Notify,
    emit: &mut impl FnMut(&str),
) -> End {
    let deadline = tokio::time::Instant::now() + limits.overall;
    let mut parser = NdjsonParser::default();
    let mut buf = vec![0u8; 16 << 10];
    let (mut total, mut pending, mut text) = (0usize, 0usize, 0usize);
    loop {
        let read = tokio::select! {
            biased;
            _ = cancel.notified() => return End::Cancelled,
            _ = tokio::time::sleep_until(deadline) => {
                return End::Stopped(format!(
                    "Claude Code took longer than {} seconds, so it was stopped.",
                    limits.overall.as_secs()
                ))
            }
            r = tokio::time::timeout(limits.idle, stdout.read(&mut buf)) => r,
        };
        let n = match read {
            Err(_) => {
                return End::Stopped(format!(
                    "Claude Code sent nothing for {} seconds, so it was stopped.",
                    limits.idle.as_secs()
                ))
            }
            Ok(Err(e)) => return End::Stopped(format!("Could not read Claude Code's output: {e}")),
            Ok(Ok(0)) => return End::Eof,
            Ok(Ok(n)) => n,
        };
        let chunk = &buf[..n];
        total += n;
        pending = match chunk.iter().rposition(|&b| b == b'\n') {
            Some(i) => n - i - 1,
            None => pending + n,
        };
        if total > limits.stdout_cap || pending > limits.line_cap {
            return End::Stopped("Claude Code's output was too large, so it was stopped.".into());
        }
        // A line that is not JSON (a stray warning) is skipped.
        for v in parser.push(chunk).into_iter().flatten() {
            match decode(&v) {
                Some(Event::Text(t)) => {
                    text += t.len();
                    if text > limits.text_cap {
                        return End::Stopped(format!(
                            "The answer passed {} KB, so it was stopped.",
                            limits.text_cap >> 10
                        ));
                    }
                    emit(&t);
                }
                Some(Event::Done(final_text)) => {
                    if text == 0 && !final_text.is_empty() {
                        let mut end = final_text.len().min(limits.text_cap);
                        while !final_text.is_char_boundary(end) {
                            end -= 1;
                        }
                        emit(&final_text[..end]);
                    }
                    return End::Done;
                }
                Some(Event::Failed(e)) => return End::Failed(e),
                None => {}
            }
        }
    }
}

async fn read_capped<R: AsyncRead + Unpin>(r: Option<R>, cap: usize) -> String {
    let Some(mut r) = r else { return String::new() };
    let mut kept = Vec::new();
    let mut buf = [0u8; 4096];
    // Keep reading past the cap, so a chatty child never blocks on a full pipe.
    while let Ok(n) = r.read(&mut buf).await {
        if n == 0 {
            break;
        }
        let room = cap.saturating_sub(kept.len());
        kept.extend_from_slice(&buf[..n.min(room)]);
    }
    String::from_utf8_lossy(&kept).into_owned()
}

/// What one run needs.
#[derive(Debug, Clone)]
pub struct Spec<'a> {
    pub exe: &'a Exe,
    pub workspace: &'a Workspace,
    pub features: Features,
    pub system: &'static str,
    pub model: Option<&'static str>,
}

/// Run Claude Code once: `input` on stdin, the answer's pieces to `emit`.
/// Cancel, the time limits and the size limits all end the process and its
/// children, and the process is always reaped.
pub async fn run(
    spec: &Spec<'_>,
    input: String,
    limits: Limits,
    cancel: &Notify,
    mut emit: impl FnMut(&str),
) -> Result<Outcome, String> {
    let argv = args(
        spec.features,
        &spec.workspace.settings,
        spec.system,
        spec.model,
        spec.exe.shim,
    )?;
    let mut cmd = command(spec.exe);
    cmd.args(&argv)
        .current_dir(&spec.workspace.cwd)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = cmd.spawn().map_err(|e| spawn_error(spec.exe, &e))?;
    let stdin = child.stdin.take();
    let mut stdout = child.stdout.take().ok_or("Claude Code has no stdout.")?;
    let errors = tokio::spawn(read_capped(child.stderr.take(), STDERR_CAP));
    // Written from a task, so a child that never reads cannot stall us.
    let writer = tokio::spawn(async move {
        if let Some(mut s) = stdin {
            let _ = s.write_all(input.as_bytes()).await;
            let _ = s.shutdown().await;
        }
    });

    let end = pump(&mut stdout, limits, cancel, &mut emit).await;
    writer.abort();
    let status = match end {
        End::Done | End::Eof | End::Failed(_) => {
            // It has said its last; give it a moment to exit on its own.
            match tokio::time::timeout(Duration::from_secs(10), child.wait()).await {
                Ok(Ok(s)) => Some(s),
                _ => {
                    stop(&mut child).await;
                    None
                }
            }
        }
        End::Cancelled | End::Stopped(_) => {
            stop(&mut child).await;
            None
        }
    };
    drop(stdout);
    let stderr = tokio::time::timeout(Duration::from_secs(2), errors)
        .await
        .ok()
        .and_then(Result::ok)
        .unwrap_or_default();
    let kind = match &end {
        End::Done => "finished",
        End::Cancelled => "cancelled",
        End::Failed(_) => "failed",
        End::Stopped(_) => "stopped",
        End::Eof => "ended early",
    };
    // Status only: never the prompt, the answer or what Claude Code printed.
    tracing::info!(component = "assistant", provider = "claudecode", outcome = kind, exit = ?status.and_then(|s| s.code()), "claude code run ended");
    match end {
        End::Done => Ok(Outcome::Finished),
        End::Cancelled => Ok(Outcome::Cancelled),
        End::Failed(e) | End::Stopped(e) => Err(e),
        End::Eof => {
            let said = first_line(&stderr);
            Err(if said.is_empty() {
                match status.and_then(|s| s.code()) {
                    Some(c) => format!("Claude Code exited (code {c}) without an answer."),
                    None => "Claude Code stopped without an answer.".into(),
                }
            } else {
                explain(&stderr)
            })
        }
    }
}

/// Find, check and run Claude Code for one assistant request.
pub async fn ask(
    base: &Path,
    configured: Option<&str>,
    model: &str,
    prompt: &Prompt,
    cancel: &Notify,
    emit: impl FnMut(&str),
) -> Result<Outcome, String> {
    let system = constant_system(&prompt.system)
        .ok_or("The assistant's instructions are not a known constant; refusing to put them on the command line.")?;
    let exe = locate(configured)?;
    let features = features(&exe).await?;
    let workspace = prepare(base)?;
    let spec = Spec {
        exe: &exe,
        workspace: &workspace,
        features,
        system,
        model: model_flag(model),
    };
    run(&spec, stdin_text(prompt), Limits::DEFAULT, cancel, emit).await
}

/// What Settings shows: the resolved path and `--version`, or why not.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Status {
    pub path: Option<String>,
    pub version: Option<String>,
    pub error: Option<String>,
}

pub async fn status(configured: Option<&str>) -> Status {
    let exe = match locate(configured) {
        Ok(e) => e,
        Err(e) => {
            return Status {
                path: None,
                version: None,
                error: Some(e),
            }
        }
    };
    let path = Some(exe.path.display().to_string());
    match version(&exe).await {
        Ok(v) => Status {
            path,
            version: Some(v),
            error: None,
        },
        Err(e) => Status {
            path,
            version: None,
            error: Some(e),
        },
    }
}

/// The Test button: one tiny run with no data of the user's in it.
pub async fn test(base: &Path, configured: Option<&str>) -> Result<String, String> {
    let exe = locate(configured)?;
    let version = version(&exe).await?;
    let features = features(&exe).await?;
    let workspace = prepare(base)?;
    let spec = Spec {
        exe: &exe,
        workspace: &workspace,
        features,
        system: TEST_SYSTEM,
        model: None,
    };
    let cancel = Notify::new();
    let limits = Limits {
        overall: Duration::from_secs(90),
        ..Limits::DEFAULT
    };
    run(&spec, TEST_INPUT.into(), limits, &cancel, |_| {}).await?;
    Ok(format!("Signed in and working ({version})."))
}

#[cfg(test)]
#[path = "claude_code_tests.rs"]
mod tests;
