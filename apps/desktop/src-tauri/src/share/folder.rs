//! Saved queries and notebooks as plain files in a folder the user chose.
//!
//! One way, app to folder, on save: `<folder>/queries/<slug>.sql` and
//! `<folder>/notebooks/<slug>.md`. A notebook's file holds its text and SQL
//! and nothing else: a SQL cell's kept result rows are never written (nor
//! its error, column names or run time). Rules for the files:
//!
//! - Names are slugs of the title: letters, digits and `-`, nothing that
//!   can name a directory, a parent or a device.
//! - Only files this app wrote are ever overwritten: the manifest (kept in
//!   the app's own settings, not in the folder) must say this item wrote it,
//!   and the file must still start with the app's header line. Anything else
//!   at that name is left alone and the item gets `<slug>-2`.
//! - No symlink is followed: a `queries` or `notebooks` that is a link, or
//!   a file that is a link, is refused, and every write lands in a directory
//!   checked to be inside the chosen folder.
//! - Nothing is ever deleted. Deleting a saved query leaves its file; a
//!   rename moves the app's own file to the new name.
//! - Files are size-limited both ways.
//!
//! Import reads `.sql` and `.md` files back as new items (see `scan`),
//! never executing anything.

use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tuplenest_workspace_store::{NotebookRecord, SnippetRecord};

/// Settings key of the folder setting. Reserved: only the
/// `workspace_folder_*` commands write it, from the native folder panel.
pub const SETTING: &str = "workspace_folder";
/// Settings key of the manifest: which file each item wrote.
pub const MANIFEST_SETTING: &str = "workspace_folder_manifest";

pub const QUERY_MARK: &str = "-- tuplenest:query v1";
pub const NOTEBOOK_MARK: &str = "<!-- tuplenest:notebook v1 -->";
const CHART_PREFIX: &str = "<!-- tuplenest:chart ";

/// A file larger than this is neither written nor read.
pub const MAX_FILE_BYTES: u64 = 512 * 1024;
/// Files one import reads at most.
pub const MAX_IMPORT_FILES: usize = 500;
/// Characters of a slug at most (before `-N` and the extension).
const MAX_SLUG: usize = 80;

#[derive(Serialize, Deserialize, Debug, Default, Clone, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct FolderSetting {
    pub enabled: bool,
    pub path: Option<String>,
}

/// Which file each item last wrote, for the folder it wrote into.
#[derive(Serialize, Deserialize, Debug, Default, Clone, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Manifest {
    pub folder: String,
    #[serde(default)]
    pub queries: BTreeMap<String, String>,
    #[serde(default)]
    pub notebooks: BTreeMap<String, String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Query,
    Notebook,
}

impl Kind {
    pub fn dir(self) -> &'static str {
        match self {
            Self::Query => "queries",
            Self::Notebook => "notebooks",
        }
    }
    fn ext(self) -> &'static str {
        match self {
            Self::Query => "sql",
            Self::Notebook => "md",
        }
    }
    fn mark(self) -> &'static str {
        match self {
            Self::Query => QUERY_MARK,
            Self::Notebook => NOTEBOOK_MARK,
        }
    }
}

impl Manifest {
    fn map(&mut self, kind: Kind) -> &mut BTreeMap<String, String> {
        match kind {
            Kind::Query => &mut self.queries,
            Kind::Notebook => &mut self.notebooks,
        }
    }
}

/// A title as a file name stem: lowercase letters and digits, runs of
/// anything else as one `-`. Never empty, never `.`/`..`, never a Windows
/// device name.
pub fn slug(title: &str) -> String {
    let mut out = String::new();
    for c in title.chars().flat_map(char::to_lowercase) {
        if c.is_alphanumeric() {
            out.push(c);
        } else if !out.ends_with('-') {
            out.push('-');
        }
    }
    let mut out: String = out.trim_matches('-').chars().take(MAX_SLUG).collect();
    while out.ends_with('-') {
        out.pop();
    }
    if out.is_empty() {
        return "untitled".into();
    }
    const DEVICES: [&str; 22] = [
        "con", "prn", "aux", "nul", "com1", "com2", "com3", "com4", "com5", "com6", "com7", "com8",
        "com9", "lpt1", "lpt2", "lpt3", "lpt4", "lpt5", "lpt6", "lpt7", "lpt8", "lpt9",
    ];
    if DEVICES.contains(&out.as_str()) {
        out.push_str("-file");
    }
    out
}

/// A name that is one plain file name inside a directory, or an error.
/// Refuses separators, `.`/`..`, absolute paths and anything not a slug.
pub fn safe_file_name(name: &str) -> Result<&str, String> {
    let ok = !name.is_empty()
        && name.len() <= 255
        && !name.starts_with('.')
        && name
            .chars()
            .all(|c| c.is_alphanumeric() || c == '-' || c == '.' || c == '_')
        && Path::new(name).components().count() == 1
        && matches!(
            Path::new(name).components().next(),
            Some(std::path::Component::Normal(_))
        );
    if ok {
        Ok(name)
    } else {
        Err(format!(
            "`{name}` is not a plain file name inside the folder."
        ))
    }
}

/// One line for a header: no line breaks, and nothing that closes a
/// Markdown comment.
fn header_value(s: &str) -> String {
    s.chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect::<String>()
        .replace("--", "- -")
        .trim()
        .to_string()
}

/// A saved query as a `.sql` file: the header, then the SQL as saved.
pub fn render_query(s: &SnippetRecord) -> String {
    let mut out = format!("{QUERY_MARK}\n-- title: {}\n", header_value(&s.name));
    if let Some(tags) = s
        .tags
        .as_deref()
        .map(header_value)
        .filter(|t| !t.is_empty())
    {
        out.push_str(&format!("-- tags: {tags}\n"));
    }
    out.push_str(&s.body);
    if !s.body.ends_with('\n') {
        out.push('\n');
    }
    out
}

/// A fence longer than any run of backticks in `sql`.
fn fence_for(sql: &str) -> String {
    let mut longest = 0;
    let mut run = 0;
    for c in sql.chars() {
        if c == '`' {
            run += 1;
            longest = longest.max(run);
        } else {
            run = 0;
        }
    }
    "`".repeat((longest + 1).max(3))
}

/// A notebook as Markdown: text cells as written, SQL cells in `sql`
/// fences, a chart as a one-line marker. Only `kind`, `text`, `sql` and
/// `chart` are read from a cell: a SQL cell's `result` (its rows, columns
/// and error) is never touched, so it cannot be written.
pub fn render_notebook(nb: &NotebookRecord, connection: Option<&str>) -> String {
    let mut parts = vec![NOTEBOOK_MARK.to_string()];
    if let Some(c) = connection.map(header_value).filter(|c| !c.is_empty()) {
        parts[0].push_str(&format!("\n<!-- connection: {c} -->"));
    }
    parts.push(format!("# {}", header_value(&nb.name)));
    for cell in nb.cells.as_array().into_iter().flatten() {
        let str_of = |k: &str| cell.get(k).and_then(Value::as_str).unwrap_or("");
        match str_of("kind") {
            "text" => {
                let t = str_of("text").trim_end();
                if !t.is_empty() {
                    parts.push(t.to_string());
                }
            }
            "sql" => {
                let sql = str_of("sql").trim_end_matches('\n');
                let fence = fence_for(sql);
                parts.push(format!("{fence}sql\n{sql}\n{fence}"));
            }
            "chart" => {
                let kind = match str_of("chart") {
                    k @ ("bar" | "line" | "number") => k,
                    _ => "bar",
                };
                parts.push(format!("{CHART_PREFIX}{kind} -->"));
            }
            _ => {}
        }
    }
    parts.join("\n\n") + "\n"
}

/// A query read back from a file.
#[derive(Debug, Clone, PartialEq)]
pub struct ParsedQuery {
    pub name: String,
    pub tags: Option<String>,
    pub body: String,
}

/// Read a `.sql` file: the app's header if it has one, else the whole file
/// is the SQL and the file name is the title.
pub fn parse_query(stem: &str, text: &str) -> ParsedQuery {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut name = None;
    let mut tags = None;
    let mut body = text;
    if let Some(rest) = text
        .strip_prefix(QUERY_MARK)
        .and_then(|r| r.strip_prefix("\r\n").or_else(|| r.strip_prefix('\n')))
    {
        body = rest;
        loop {
            let (line, next) = match body.find('\n') {
                Some(i) => (&body[..i], &body[i + 1..]),
                None => (body, ""),
            };
            let line = line.trim_end_matches('\r');
            if let (Some(v), None) = (line.strip_prefix("-- title: "), &name) {
                name = Some(v.trim().to_string());
            } else if let (Some(v), None) = (line.strip_prefix("-- tags: "), &tags) {
                tags = Some(v.trim().to_string());
            } else if line.starts_with("-- connection: ") {
                // Written by other tools or older files; a query has none.
            } else {
                break;
            }
            body = next;
        }
    }
    ParsedQuery {
        name: name
            .filter(|n| !n.is_empty())
            .unwrap_or_else(|| stem.to_string()),
        tags: tags.filter(|t| !t.is_empty()),
        body: body.to_string(),
    }
}

/// A notebook read back from a file.
#[derive(Debug, Clone, PartialEq)]
pub struct ParsedNotebook {
    pub name: String,
    pub connection: Option<String>,
    pub cells: Value,
}

fn new_cell_id() -> String {
    format!("c{}", uuid::Uuid::new_v4().simple())
}

/// Read a `.md` file into cells: ```` ```sql ```` fences are SQL cells, the
/// chart marker a chart on the SQL cell above it, the rest text cells.
pub fn parse_notebook(stem: &str, text: &str) -> ParsedNotebook {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut lines = text.lines().map(|l| l.trim_end_matches('\r')).peekable();
    let mut connection = None;
    // Header comments, then blank lines, then an optional `# title`.
    while let Some(&line) = lines.peek() {
        if line == NOTEBOOK_MARK {
            lines.next();
        } else if let Some(c) = line
            .strip_prefix("<!-- connection: ")
            .and_then(|r| r.strip_suffix(" -->"))
        {
            connection = Some(c.trim().to_string()).filter(|c| !c.is_empty());
            lines.next();
        } else if line.trim().is_empty() {
            lines.next();
        } else {
            break;
        }
    }
    let mut name = stem.to_string();
    if let Some(title) = lines.peek().copied().and_then(|l| l.strip_prefix("# ")) {
        name = title.trim().to_string();
        lines.next();
    }

    let mut cells: Vec<Value> = Vec::new();
    let mut text_buf: Vec<&str> = Vec::new();
    let mut last_sql: Option<String> = None;
    let flush = |buf: &mut Vec<&str>, cells: &mut Vec<Value>| {
        let t = buf.join("\n").trim().to_string();
        if !t.is_empty() {
            cells.push(json!({"id": new_cell_id(), "kind": "text", "text": t}));
        }
        buf.clear();
    };
    while let Some(line) = lines.next() {
        let trimmed = line.trim_start();
        let ticks = trimmed.chars().take_while(|c| *c == '`').count();
        if ticks >= 3 && trimmed[ticks..].trim().eq_ignore_ascii_case("sql") {
            flush(&mut text_buf, &mut cells);
            let mut sql = Vec::new();
            for l in lines.by_ref() {
                let t = l.trim();
                if t.len() >= ticks && t.chars().all(|c| c == '`') {
                    break;
                }
                sql.push(l);
            }
            let id = new_cell_id();
            cells.push(json!({"id": id, "kind": "sql", "sql": sql.join("\n")}));
            last_sql = Some(id);
        } else if let Some(kind) = trimmed
            .strip_prefix(CHART_PREFIX)
            .and_then(|r| r.strip_suffix(" -->"))
        {
            flush(&mut text_buf, &mut cells);
            let chart = match kind.trim() {
                k @ ("bar" | "line" | "number") => k,
                _ => "bar",
            };
            cells.push(
                json!({"id": new_cell_id(), "kind": "chart", "source": last_sql, "chart": chart}),
            );
        } else {
            text_buf.push(line);
        }
    }
    flush(&mut text_buf, &mut cells);
    ParsedNotebook {
        name,
        connection,
        cells: Value::Array(cells),
    }
}

/// The chosen folder, canonical, and checked to be a directory.
pub fn root_of(path: &Path) -> Result<PathBuf, String> {
    let root = std::fs::canonicalize(path)
        .map_err(|e| format!("The folder {} cannot be opened: {e}", path.display()))?;
    if !root.is_dir() {
        return Err(format!("{} is not a folder.", root.display()));
    }
    Ok(root)
}

/// `root/<kind dir>`, created if missing, refused if it is a link or not a
/// directory, and checked to resolve inside `root`.
pub fn kind_dir(root: &Path, kind: Kind, create: bool) -> Result<Option<PathBuf>, String> {
    let dir = root.join(kind.dir());
    match std::fs::symlink_metadata(&dir) {
        Ok(m) if m.file_type().is_symlink() => {
            return Err(format!(
                "{} is a link; TupleNest does not follow links out of the folder.",
                dir.display()
            ))
        }
        Ok(m) if !m.is_dir() => return Err(format!("{} is not a folder.", dir.display())),
        Ok(_) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            if !create {
                return Ok(None);
            }
            std::fs::create_dir(&dir).map_err(|e| e.to_string())?;
        }
        Err(e) => return Err(e.to_string()),
    }
    ensure_inside(root, &dir)?;
    Ok(Some(dir))
}

/// Refuse a path that does not resolve to somewhere inside `root`.
pub fn ensure_inside(root: &Path, path: &Path) -> Result<(), String> {
    let real = std::fs::canonicalize(path).map_err(|e| e.to_string())?;
    if real.starts_with(root) && real != root {
        Ok(())
    } else {
        Err(format!("{} is outside the folder.", path.display()))
    }
}

/// Does the file at `path` start with the app's header for `kind`? A link
/// or a non-file never does.
fn has_mark(path: &Path, kind: Kind) -> bool {
    let Ok(m) = std::fs::symlink_metadata(path) else {
        return false;
    };
    if !m.is_file() || m.len() > MAX_FILE_BYTES {
        return false;
    }
    let mut head = vec![0u8; kind.mark().len()];
    open_no_follow(path)
        .and_then(|mut f| f.read_exact(&mut head))
        .is_ok()
        && head == kind.mark().as_bytes()
}

fn open_no_follow(path: &Path) -> std::io::Result<std::fs::File> {
    let mut o = std::fs::OpenOptions::new();
    o.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        o.custom_flags(libc::O_NOFOLLOW);
    }
    o.open(path)
}

/// Write a new file; fails if anything (even a dangling link) is there.
fn write_new(path: &Path, contents: &str) -> std::io::Result<()> {
    let mut f = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)?;
    f.write_all(contents.as_bytes())?;
    f.sync_all()
}

/// Replace a file the app wrote: a temporary file beside it, then a rename
/// over it, which replaces the name and never writes through a link.
fn write_over(dir: &Path, path: &Path, contents: &str) -> std::io::Result<()> {
    let tmp = dir.join(format!(".tuplenest-{}.tmp", uuid::Uuid::new_v4().simple()));
    let result = write_new(&tmp, contents).and_then(|_| std::fs::rename(&tmp, path));
    if result.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    result
}

/// Is `name` one of the names `base` gives: `base.ext` or `base-N.ext`?
fn is_name_of(name: &str, base: &str, ext: &str) -> bool {
    let Some(stem) = name.strip_suffix(&format!(".{ext}")) else {
        return false;
    };
    stem == base
        || stem
            .strip_prefix(base)
            .and_then(|r| r.strip_prefix('-'))
            .is_some_and(|n| !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()))
}

/// Write one item's file into the folder, by the rules at the top. Returns
/// the file name used, also recorded in the manifest.
pub fn mirror(
    root: &Path,
    kind: Kind,
    id: &str,
    title: &str,
    contents: &str,
    manifest: &mut Manifest,
) -> Result<String, String> {
    if contents.len() as u64 > MAX_FILE_BYTES {
        return Err(format!(
            "`{title}` is larger than 512 KB; its file was not written."
        ));
    }
    let root = root_of(root)?;
    let root_text = root.to_string_lossy().into_owned();
    if manifest.folder != root_text {
        *manifest = Manifest {
            folder: root_text,
            ..Manifest::default()
        };
    }
    let dir = kind_dir(&root, kind, true)?.expect("created");
    let base = slug(title);
    let ext = kind.ext();
    let map = manifest.map(kind);
    let previous = map.get(id).cloned();
    let owned_by_other =
        |name: &str, map: &BTreeMap<String, String>| map.iter().any(|(k, v)| k != id && v == name);
    // Our own file, still with its header, at the name we recorded.
    let ours = previous
        .as_deref()
        .filter(|p| safe_file_name(p).is_ok() && has_mark(&dir.join(p), kind))
        .map(str::to_owned);

    // The same name as last time, if it still fits the title.
    if let Some(p) = ours.as_deref().filter(|p| is_name_of(p, &base, ext)) {
        let path = dir.join(p);
        write_over(&dir, &path, contents).map_err(|e| e.to_string())?;
        return Ok(p.to_string());
    }
    for n in 1..=1000 {
        let name = if n == 1 {
            format!("{base}.{ext}")
        } else {
            format!("{base}-{n}.{ext}")
        };
        safe_file_name(&name)?;
        if owned_by_other(&name, map) {
            continue;
        }
        let path = dir.join(&name);
        match std::fs::symlink_metadata(&path) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            // Something is there that this item did not write: leave it.
            _ => continue,
        }
        match ours.as_deref() {
            // Renamed: move our own file rather than leave it behind.
            Some(old) => {
                std::fs::rename(dir.join(old), &path).map_err(|e| e.to_string())?;
                write_over(&dir, &path, contents).map_err(|e| e.to_string())?;
            }
            None => match write_new(&path, contents) {
                Ok(()) => {}
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(e.to_string()),
            },
        }
        map.insert(id.to_string(), name.clone());
        return Ok(name);
    }
    Err(format!("No free file name for `{title}`."))
}

/// One file found by an import.
#[derive(Debug, Clone, PartialEq)]
pub enum Found {
    Query(ParsedQuery),
    Notebook(ParsedNotebook),
}

/// One row of an import: the file (relative to the folder) and what it
/// holds, or why it cannot be read.
#[derive(Debug, Clone, PartialEq)]
pub struct ScanItem {
    pub kind: Kind,
    pub file: String,
    pub found: Result<Found, String>,
}

/// Read a file at most `MAX_FILE_BYTES` long, without following a link.
fn read_limited(path: &Path) -> Result<String, String> {
    let f = open_no_follow(path).map_err(|_| "This file could not be opened.".to_string())?;
    let mut buf = Vec::new();
    f.take(MAX_FILE_BYTES + 1)
        .read_to_end(&mut buf)
        .map_err(|e| e.to_string())?;
    if buf.len() as u64 > MAX_FILE_BYTES {
        return Err("This file is larger than 512 KB.".into());
    }
    String::from_utf8(buf).map_err(|_| "This file is not UTF-8 text.".into())
}

/// The `.sql` files in `<folder>/queries` and the `.md` files in
/// `<folder>/notebooks`, read and parsed. Links are listed as refused, not
/// followed; a missing directory is no files.
pub fn scan(folder: &Path) -> Result<Vec<ScanItem>, String> {
    let root = root_of(folder)?;
    let mut items = Vec::new();
    for kind in [Kind::Query, Kind::Notebook] {
        let dir = match kind_dir(&root, kind, false) {
            Ok(Some(d)) => d,
            Ok(None) => continue,
            Err(e) => {
                items.push(ScanItem {
                    kind,
                    file: kind.dir().into(),
                    found: Err(e),
                });
                continue;
            }
        };
        let mut entries: Vec<_> = std::fs::read_dir(&dir)
            .map_err(|e| e.to_string())?
            .filter_map(Result::ok)
            .collect();
        entries.sort_by_key(|e| e.file_name());
        for entry in entries {
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.starts_with('.') || !name.to_lowercase().ends_with(&format!(".{}", kind.ext()))
            {
                continue;
            }
            if items.len() >= MAX_IMPORT_FILES {
                return Ok(items);
            }
            let file = format!("{}/{name}", kind.dir());
            let path = entry.path();
            let found = match std::fs::symlink_metadata(&path) {
                Ok(m) if m.file_type().is_symlink() => {
                    Err("A link: TupleNest does not follow links.".to_string())
                }
                Ok(m) if !m.is_file() => continue,
                Ok(m) if m.len() > MAX_FILE_BYTES => Err("This file is larger than 512 KB.".into()),
                Ok(_) => read_limited(&path).map(|text| {
                    let stem = name.rsplit_once('.').map_or(name.as_str(), |(s, _)| s);
                    match kind {
                        Kind::Query => Found::Query(parse_query(stem, &text)),
                        Kind::Notebook => Found::Notebook(parse_notebook(stem, &text)),
                    }
                }),
                Err(e) => Err(e.to_string()),
            };
            items.push(ScanItem { kind, file, found });
        }
    }
    Ok(items)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn snippet(id: &str, name: &str, body: &str) -> SnippetRecord {
        SnippetRecord {
            id: id.into(),
            name: name.into(),
            body: body.into(),
            tags: Some("weekly, sales".into()),
        }
    }

    fn notebook() -> NotebookRecord {
        NotebookRecord {
            id: "n1".into(),
            name: "Refunds review".into(),
            connection_id: Some("c1".into()),
            cells: json!([
                {"id": "a", "kind": "text", "text": "Why refunds rose in **May**."},
                {"id": "b", "kind": "sql", "sql": "select email, total from refunds",
                 "result": {"columns": [{"name": "email", "dbType": "text"}],
                            "rows": [["ROW-SECRET-alice@example.com", 120]],
                            "error": "ERR-SECRET", "ranAt": "2026-05-01"}},
                {"id": "c", "kind": "chart", "source": "b", "chart": "line"}
            ]),
        }
    }

    #[test]
    fn slugs_are_plain_file_names() {
        assert_eq!(slug("Recent users"), "recent-users");
        assert_eq!(slug("../../etc/passwd"), "etc-passwd");
        assert_eq!(slug("a/b\\c:d*e?f\"g<h>i|j"), "a-b-c-d-e-f-g-h-i-j");
        assert_eq!(slug("..."), "untitled");
        assert_eq!(slug(""), "untitled");
        assert_eq!(slug("CON"), "con-file");
        assert_eq!(slug("Café · Größe"), "café-größe");
        assert_eq!(slug(&"x".repeat(300)).len(), MAX_SLUG);
        assert_eq!(slug("tab\there\nnewline"), "tab-here-newline");
        for s in ["recent-users", "etc-passwd", "untitled", "café-größe"] {
            assert!(safe_file_name(&format!("{s}.sql")).is_ok());
        }
    }

    #[test]
    fn a_name_that_leaves_the_folder_is_refused() {
        for bad in [
            "../x.sql",
            "/etc/passwd",
            "a/b.sql",
            "..",
            ".",
            "",
            ".hidden.sql",
            "a\\b.sql",
        ] {
            assert!(safe_file_name(bad).is_err(), "{bad:?}");
        }
        let root = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let r = root_of(root.path()).unwrap();
        assert!(ensure_inside(&r, outside.path()).is_err());
        assert!(ensure_inside(&r, &r).is_err());
        std::fs::create_dir(r.join("queries")).unwrap();
        assert!(ensure_inside(&r, &r.join("queries")).is_ok());
    }

    #[test]
    fn a_query_round_trips_through_its_file() {
        let s = snippet("s1", "Recent users\n-- injected", "select *\nfrom users\n");
        let text = render_query(&s);
        assert!(text.starts_with(&format!(
            "{QUERY_MARK}\n-- title: Recent users - - injected\n-- tags: weekly, sales\n"
        )));
        let back = parse_query("recent-users", &text);
        assert_eq!(back.name, "Recent users - - injected");
        assert_eq!(back.tags.as_deref(), Some("weekly, sales"));
        assert_eq!(back.body, "select *\nfrom users\n");
        // A file someone wrote by hand: the name is the file's.
        let plain = parse_query("monthly", "-- just a comment\nselect 1;\n");
        assert_eq!(plain.name, "monthly");
        assert_eq!(plain.body, "-- just a comment\nselect 1;\n");
    }

    #[test]
    fn a_notebook_file_never_holds_result_rows() {
        let text = render_notebook(&notebook(), Some("Sales prod"));
        for banned in [
            "ROW-SECRET",
            "alice@example.com",
            "ERR-SECRET",
            "dbType",
            "2026-05-01",
            "120",
        ] {
            assert!(!text.contains(banned), "{banned:?} in\n{text}");
        }
        assert_eq!(
            text,
            "<!-- tuplenest:notebook v1 -->\n<!-- connection: Sales prod -->\n\n# Refunds review\n\n\
             Why refunds rose in **May**.\n\n```sql\nselect email, total from refunds\n```\n\n\
             <!-- tuplenest:chart line -->\n"
        );
        let back = parse_notebook("refunds-review", &text);
        assert_eq!(back.name, "Refunds review");
        assert_eq!(back.connection.as_deref(), Some("Sales prod"));
        let cells = back.cells.as_array().unwrap();
        assert_eq!(cells.len(), 3);
        assert_eq!(cells[0]["text"], "Why refunds rose in **May**.");
        assert_eq!(cells[1]["sql"], "select email, total from refunds");
        assert!(cells[1].get("result").is_none());
        assert_eq!(cells[2]["chart"], "line");
        assert_eq!(cells[2]["source"], cells[1]["id"]);
    }

    #[test]
    fn sql_holding_backticks_gets_a_longer_fence() {
        let mut nb = notebook();
        nb.cells = json!([{"id": "b", "kind": "sql", "sql": "select '```' as x"}]);
        let text = render_notebook(&nb, None);
        assert!(text.contains("````sql\nselect '```' as x\n````"));
        let back = parse_notebook("x", &text);
        assert_eq!(back.cells[0]["sql"], "select '```' as x");
        assert_eq!(back.connection, None);
    }

    fn read(p: &Path) -> String {
        std::fs::read_to_string(p).unwrap()
    }

    #[test]
    fn mirroring_writes_and_rewrites_only_its_own_files() {
        let dir = tempfile::tempdir().unwrap();
        let root = root_of(dir.path()).unwrap();
        let mut m = Manifest::default();
        let s = snippet("s1", "Recent users", "select 1");
        let name = mirror(&root, Kind::Query, "s1", &s.name, &render_query(&s), &mut m).unwrap();
        assert_eq!(name, "recent-users.sql");
        let path = root.join("queries/recent-users.sql");
        assert!(read(&path).contains("select 1"));

        // Saved again: the same file, rewritten.
        let s = snippet("s1", "Recent users", "select 2");
        mirror(&root, Kind::Query, "s1", &s.name, &render_query(&s), &mut m).unwrap();
        assert!(read(&path).contains("select 2"));

        // Another query with the same title does not take that file.
        let t = snippet("s2", "Recent users", "select 3");
        let name = mirror(&root, Kind::Query, "s2", &t.name, &render_query(&t), &mut m).unwrap();
        assert_eq!(name, "recent-users-2.sql");
        assert!(read(&path).contains("select 2"));

        // A file the user wrote at the name is never overwritten.
        std::fs::write(root.join("queries/weekly.sql"), "my own notes").unwrap();
        let w = snippet("s3", "Weekly", "select 4");
        let name = mirror(&root, Kind::Query, "s3", &w.name, &render_query(&w), &mut m).unwrap();
        assert_eq!(name, "weekly-2.sql");
        assert_eq!(read(&root.join("queries/weekly.sql")), "my own notes");

        // The user replaced our file with their own: it is theirs now.
        std::fs::write(&path, "hand edited, no header").unwrap();
        let s = snippet("s1", "Recent users", "select 5");
        let name = mirror(&root, Kind::Query, "s1", &s.name, &render_query(&s), &mut m).unwrap();
        assert_eq!(read(&path), "hand edited, no header");
        assert_eq!(name, "recent-users-3.sql");
    }

    #[test]
    fn a_rename_moves_the_apps_own_file_and_deletes_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let root = root_of(dir.path()).unwrap();
        let mut m = Manifest::default();
        let s = snippet("s1", "Old name", "select 1");
        mirror(&root, Kind::Query, "s1", &s.name, &render_query(&s), &mut m).unwrap();
        let s = snippet("s1", "New name", "select 1");
        let name = mirror(&root, Kind::Query, "s1", &s.name, &render_query(&s), &mut m).unwrap();
        assert_eq!(name, "new-name.sql");
        assert!(!root.join("queries/old-name.sql").exists());
        assert!(read(&root.join("queries/new-name.sql")).contains("New name"));
        let files = std::fs::read_dir(root.join("queries")).unwrap().count();
        assert_eq!(files, 1, "no temporary file is left behind");
    }

    #[cfg(unix)]
    #[test]
    fn links_out_of_the_folder_are_never_followed() {
        let dir = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let root = root_of(dir.path()).unwrap();
        let mut m = Manifest::default();

        // `queries` itself a link to somewhere else: refused outright.
        std::os::unix::fs::symlink(outside.path(), root.join("queries")).unwrap();
        let s = snippet("s1", "Recent users", "select 1");
        let err = mirror(&root, Kind::Query, "s1", &s.name, &render_query(&s), &mut m).unwrap_err();
        assert!(err.contains("link"), "{err}");
        assert_eq!(std::fs::read_dir(outside.path()).unwrap().count(), 0);
        assert!(scan(&root).unwrap()[0]
            .found
            .as_ref()
            .unwrap_err()
            .contains("link"));

        // A file inside that is a link: not written through, not read.
        std::fs::create_dir(root.join("notebooks")).unwrap();
        let target = outside.path().join("victim.md");
        std::fs::write(&target, "precious").unwrap();
        std::os::unix::fs::symlink(&target, root.join("notebooks/refunds-review.md")).unwrap();
        let nb = notebook();
        let name = mirror(
            &root,
            Kind::Notebook,
            "n1",
            &nb.name,
            &render_notebook(&nb, None),
            &mut m,
        )
        .unwrap();
        assert_eq!(name, "refunds-review-2.md");
        assert_eq!(read(&target), "precious");
        let rows = scan(&root).unwrap();
        let linked = rows
            .iter()
            .find(|r| r.file == "notebooks/refunds-review.md")
            .unwrap();
        assert!(linked.found.as_ref().unwrap_err().contains("link"));

        // A manifest entry naming a link is not "ours" either.
        m.notebooks.insert("n9".into(), "refunds-review.md".into());
        mirror(
            &root,
            Kind::Notebook,
            "n9",
            &nb.name,
            &render_notebook(&nb, None),
            &mut m,
        )
        .unwrap();
        assert_eq!(read(&target), "precious");
    }

    #[test]
    fn a_new_folder_starts_a_new_manifest() {
        let a = tempfile::tempdir().unwrap();
        let b = tempfile::tempdir().unwrap();
        let mut m = Manifest::default();
        let s = snippet("s1", "Q", "select 1");
        mirror(
            a.path(),
            Kind::Query,
            "s1",
            &s.name,
            &render_query(&s),
            &mut m,
        )
        .unwrap();
        mirror(
            b.path(),
            Kind::Query,
            "s1",
            &s.name,
            &render_query(&s),
            &mut m,
        )
        .unwrap();
        assert_eq!(m.folder, root_of(b.path()).unwrap().to_string_lossy());
        assert_eq!(m.queries.len(), 1);
    }

    #[test]
    fn oversized_files_are_neither_written_nor_read() {
        let dir = tempfile::tempdir().unwrap();
        let root = root_of(dir.path()).unwrap();
        let mut m = Manifest::default();
        let big = "x".repeat(MAX_FILE_BYTES as usize + 1);
        assert!(mirror(&root, Kind::Query, "s1", "Big", &big, &mut m).is_err());
        std::fs::create_dir(root.join("queries")).unwrap();
        std::fs::write(root.join("queries/big.sql"), &big).unwrap();
        std::fs::write(root.join("queries/ok.sql"), "select 1").unwrap();
        std::fs::write(root.join("queries/notes.txt"), "ignored").unwrap();
        std::fs::write(root.join("queries/bad.sql"), [0xff, 0xfe]).unwrap();
        let rows = scan(&root).unwrap();
        let files: Vec<_> = rows.iter().map(|r| r.file.as_str()).collect();
        assert_eq!(
            files,
            ["queries/bad.sql", "queries/big.sql", "queries/ok.sql"]
        );
        assert!(rows[0].found.as_ref().unwrap_err().contains("UTF-8"));
        assert!(rows[1].found.as_ref().unwrap_err().contains("512 KB"));
        assert_eq!(
            rows[2].found,
            Ok(Found::Query(ParsedQuery {
                name: "ok".into(),
                tags: None,
                body: "select 1".into()
            }))
        );
    }

    #[test]
    fn a_folder_written_by_the_app_scans_back() {
        let dir = tempfile::tempdir().unwrap();
        let root = root_of(dir.path()).unwrap();
        let mut m = Manifest::default();
        let s = snippet("s1", "Recent users", "select 1");
        mirror(&root, Kind::Query, "s1", &s.name, &render_query(&s), &mut m).unwrap();
        let nb = notebook();
        mirror(
            &root,
            Kind::Notebook,
            "n1",
            &nb.name,
            &render_notebook(&nb, Some("Sales")),
            &mut m,
        )
        .unwrap();
        let rows = scan(&root).unwrap();
        assert_eq!(rows.len(), 2);
        match &rows[1].found {
            Ok(Found::Notebook(n)) => {
                assert_eq!(n.name, "Refunds review");
                assert_eq!(n.connection.as_deref(), Some("Sales"));
            }
            other => panic!("{other:?}"),
        }
        // The manifest lives in the app's settings: nothing but the files is
        // in the folder, and no id is in them.
        let all = format!(
            "{}{}",
            read(&root.join("queries/recent-users.sql")),
            read(&root.join("notebooks/refunds-review.md"))
        );
        assert!(!all.contains("s1") && !all.contains("\"n1\"") && !all.contains("c1"));
    }
}
