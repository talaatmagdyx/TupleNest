//! Saving a query tab to a `.sql` file, and opening one into a tab.
//!
//! The same rule as `export_save` (security review TAURI-01): the WebView
//! never names a path. The native panels run here, and the path the user
//! chose stays here, in [`SqlFiles`], under an opaque random handle. The tab
//! holds only that handle and the file's name.
//!
//! - **Save with a handle** writes to the path remembered for it and nowhere
//!   else. There is no command that takes a path, so a handle cannot be
//!   turned into another file: an unknown or made-up one is refused.
//! - **Handles live in memory.** They are not persisted, so after a restart
//!   no handle is known and Save asks for a place again. A stored path the
//!   WebView supplied is never written to, because there is no way to supply
//!   one.
//! - **Writes are atomic:** a temporary file in the same folder, then a
//!   rename over the target. A reader never sees half a file, and a failure
//!   leaves the old file as it was. A target that is a symbolic link is
//!   refused rather than replaced or written through, and an existing file
//!   keeps its permissions.
//! - **Sizes are capped** both ways at [`MAX_BYTES`], and a file that is not
//!   UTF-8 is refused with a message rather than opened as mojibake.

use std::collections::HashMap;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// The largest file read or written: 10 MB. A query file is text someone
/// types; anything bigger is a dump, and belongs in a restore, not a tab.
pub const MAX_BYTES: u64 = 10 * 1024 * 1024;

/// The error for a handle this session does not know. The frontend matches
/// on it to fall back to the save panel (a tab from before a restart).
pub const UNKNOWN_HANDLE: &str = "This file is not known to TupleNest any more";

/// Paths the user chose this session, by handle.
#[derive(Default)]
pub struct SqlFiles(Mutex<HashMap<String, PathBuf>>);

/// What the tab is told about a file: its handle and its name, never the path.
#[derive(Debug, Clone, serde::Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SavedFile {
    pub handle: String,
    pub name: String,
}

/// A file read into a new tab.
#[derive(Debug, Clone, serde::Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct OpenedFile {
    pub handle: String,
    pub name: String,
    pub text: String,
}

impl SqlFiles {
    /// Remember `path` and return its handle. The same file gets the same
    /// handle, which is how the frontend knows a file is already open.
    pub fn register(&self, path: PathBuf) -> Result<String, String> {
        let mut map = self.0.lock().map_err(|_| "file lock poisoned")?;
        if let Some((h, _)) = map.iter().find(|(_, p)| **p == path) {
            return Ok(h.clone());
        }
        // 122 random bits from the OS generator: not guessable, and carrying
        // nothing about the path.
        let handle = uuid::Uuid::new_v4().simple().to_string();
        map.insert(handle.clone(), path);
        Ok(handle)
    }

    /// The path behind `handle`, or the refusal for one that is unknown.
    pub fn path(&self, handle: &str) -> Result<PathBuf, String> {
        self.0
            .lock()
            .map_err(|_| "file lock poisoned")?
            .get(handle)
            .cloned()
            .ok_or_else(|| UNKNOWN_HANDLE.to_string())
    }
}

fn file_name(path: &Path) -> String {
    path.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "query.sql".into())
}

fn too_big(len: u64) -> String {
    format!(
        "The file is {:.1} MB; TupleNest opens and saves query files up to {} MB.",
        len as f64 / (1024.0 * 1024.0),
        MAX_BYTES / (1024 * 1024)
    )
}

/// Write `contents` to `path` atomically, refusing a link.
pub fn write_atomic(path: &Path, contents: &str) -> Result<(), String> {
    if contents.len() as u64 > MAX_BYTES {
        return Err(too_big(contents.len() as u64));
    }
    let keep = match std::fs::symlink_metadata(path) {
        Ok(m) if m.file_type().is_symlink() => {
            return Err(format!(
                "{} is a link; TupleNest does not save through links.",
                file_name(path)
            ))
        }
        Ok(m) if !m.is_file() => return Err(format!("{} is not a file.", file_name(path))),
        Ok(m) => Some(m.permissions()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => return Err(e.to_string()),
    };
    let dir = path
        .parent()
        .filter(|d| !d.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let tmp = dir.join(format!(
        ".{}.tuplenest-{}.tmp",
        file_name(path),
        uuid::Uuid::new_v4().simple()
    ));
    let result = (|| -> std::io::Result<()> {
        // create_new: fails on anything already there, even a dangling link.
        let mut f = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp)?;
        f.write_all(contents.as_bytes())?;
        if let Some(perms) = &keep {
            f.set_permissions(perms.clone())?;
        }
        f.sync_all()?;
        drop(f);
        // rename replaces the name; it never writes through a link.
        std::fs::rename(&tmp, path)
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    result.map_err(|e| e.to_string())
}

/// Read a query file: capped, and UTF-8 or refused.
pub fn read_text(path: &Path) -> Result<String, String> {
    let file = std::fs::File::open(path).map_err(|e| e.to_string())?;
    let meta = file.metadata().map_err(|e| e.to_string())?;
    if !meta.is_file() {
        return Err(format!("{} is not a file.", file_name(path)));
    }
    if meta.len() > MAX_BYTES {
        return Err(too_big(meta.len()));
    }
    // Read one byte past the cap, in case the file grew since the stat.
    let mut bytes = Vec::with_capacity(meta.len() as usize);
    file.take(MAX_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| e.to_string())?;
    if bytes.len() as u64 > MAX_BYTES {
        return Err(too_big(bytes.len() as u64));
    }
    String::from_utf8(bytes).map_err(|_| {
        format!(
            "{} is not UTF-8 text. Convert it to UTF-8 and open it again.",
            file_name(path)
        )
    })
}

/// Save to the file behind `handle`, and only there.
pub fn save_to_handle(files: &SqlFiles, handle: &str, contents: &str) -> Result<SavedFile, String> {
    let path = files.path(handle)?;
    write_atomic(&path, contents)?;
    Ok(SavedFile {
        handle: handle.to_string(),
        name: file_name(&path),
    })
}

/// Save to a path the native panel returned, and remember it.
pub fn save_to_new(files: &SqlFiles, path: PathBuf, contents: &str) -> Result<SavedFile, String> {
    write_atomic(&path, contents)?;
    let name = file_name(&path);
    // Canonical, as `open_path` registers it, so the same file saved here and
    // later opened is one handle. The target itself is no link (refused
    // above), so this only resolves the folders above it.
    let path = std::fs::canonicalize(&path).unwrap_or(path);
    Ok(SavedFile {
        handle: files.register(path)?,
        name,
    })
}

/// Read a file the user chose (in the open panel, or by dropping it on the
/// window) and remember it.
pub fn open_path(files: &SqlFiles, path: &Path) -> Result<OpenedFile, String> {
    // The real file, so a link chosen in the panel saves back to what it
    // points at rather than being refused on the first Save, and so the same
    // file reached two ways is recognised as already open.
    let real = std::fs::canonicalize(path).map_err(|e| e.to_string())?;
    let text = read_text(&real)?;
    let name = file_name(&real);
    Ok(OpenedFile {
        handle: files.register(real)?,
        name,
        text,
    })
}

/// Is this a file the drop handler should open?
pub fn is_sql(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("sql"))
}

/// The name the save panel suggests: the tab's, as a bare file name.
fn suggested(default_name: &str) -> String {
    let base: String = default_name
        .chars()
        .filter(|c| !c.is_control() && *c != '/' && *c != '\\')
        .take(120)
        .collect();
    let base = base.trim();
    if base.is_empty() {
        "query.sql".into()
    } else if base.to_ascii_lowercase().ends_with(".sql") {
        base.to_string()
    } else {
        format!("{base}.sql")
    }
}

/// Save to the tab's file. Never shows a panel: a tab with no handle, or one
/// from before a restart, goes through `sql_file_save_as`.
#[tauri::command]
pub fn sql_file_save(
    state: tauri::State<'_, SqlFiles>,
    handle: String,
    contents: String,
) -> Result<SavedFile, String> {
    save_to_handle(&state, &handle, &contents)
}

/// Show the save panel, write there, and return the new file's handle.
/// `None` when the user cancelled.
#[tauri::command]
pub fn sql_file_save_as(
    app: tauri::AppHandle,
    state: tauri::State<'_, SqlFiles>,
    default_name: String,
    contents: String,
) -> Result<Option<SavedFile>, String> {
    use tauri_plugin_dialog::DialogExt;
    // Before the panel: there is no point choosing a place for a file that
    // will be refused.
    if contents.len() as u64 > MAX_BYTES {
        return Err(too_big(contents.len() as u64));
    }
    // blocking_* must run off the main thread; sync command handlers do.
    let picked = app
        .dialog()
        .file()
        .set_file_name(suggested(&default_name))
        .add_filter("SQL", &["sql"])
        .blocking_save_file();
    let Some(fp) = picked else {
        return Ok(None); // cancelled — not an error
    };
    let path = fp.into_path().map_err(|e| e.to_string())?;
    save_to_new(&state, path, &contents).map(Some)
}

/// Show the open panel and read the file chosen. `None` when cancelled.
#[tauri::command]
pub fn sql_file_open(
    app: tauri::AppHandle,
    state: tauri::State<'_, SqlFiles>,
) -> Result<Option<OpenedFile>, String> {
    use tauri_plugin_dialog::DialogExt;
    let picked = app
        .dialog()
        .file()
        .add_filter("SQL", &["sql"])
        .add_filter("Text", &["txt"])
        .blocking_pick_file();
    let Some(fp) = picked else {
        return Ok(None);
    };
    let path = fp.into_path().map_err(|e| e.to_string())?;
    open_path(&state, &path).map(Some)
}

/// The event a dropped file arrives in, read and registered Rust-side.
pub const DROPPED_EVENT: &str = "sql-file:dropped";
/// The event a dropped file that could not be opened reports on.
pub const DROP_ERROR_EVENT: &str = "sql-file:drop-error";

/// Files dropped on the window. The paths come from the operating system to
/// this process in the window event; the WebView chooses nothing. Only
/// `.sql` files are opened; anything else is ignored.
pub fn on_drop<R: tauri::Runtime>(app: &tauri::AppHandle<R>, paths: Vec<PathBuf>) {
    use tauri::{Emitter, Manager};
    let paths: Vec<PathBuf> = paths.into_iter().filter(|p| is_sql(p)).collect();
    if paths.is_empty() {
        return;
    }
    let app = app.clone();
    // Off the event loop: reading up to 10 MB is not for the UI thread.
    std::thread::spawn(move || {
        let files = app.state::<SqlFiles>();
        for path in paths {
            let _ = match open_path(&files, &path) {
                Ok(opened) => app.emit(DROPPED_EVENT, opened),
                Err(e) => app.emit(DROP_ERROR_EVENT, format!("{}: {e}", file_name(&path))),
            };
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir() -> tempfile::TempDir {
        tempfile::tempdir().expect("temp dir")
    }

    #[test]
    fn a_handle_writes_only_to_its_own_path() {
        let d = dir();
        let a = d.path().join("a.sql");
        let b = d.path().join("b.sql");
        std::fs::write(&b, "untouched").unwrap();
        let files = SqlFiles::default();
        let saved = save_to_new(&files, a.clone(), "select 1").unwrap();
        assert_eq!(saved.name, "a.sql");

        let again = save_to_handle(&files, &saved.handle, "select 2").unwrap();
        assert_eq!(again.handle, saved.handle);
        assert_eq!(std::fs::read_to_string(&a).unwrap(), "select 2");
        assert_eq!(std::fs::read_to_string(&b).unwrap(), "untouched");
        // Nothing else appeared in the folder: no stray temporary file.
        assert_eq!(std::fs::read_dir(d.path()).unwrap().count(), 2);
    }

    #[test]
    fn unknown_and_forged_handles_are_refused() {
        let d = dir();
        let files = SqlFiles::default();
        let saved = save_to_new(&files, d.path().join("a.sql"), "x").unwrap();
        let target = d.path().join("victim.sql");
        for forged in [
            "",
            "nope",
            target.to_str().unwrap(),
            "../victim.sql",
            &saved.handle.to_uppercase(),
            &format!("{}x", saved.handle),
        ] {
            assert_eq!(
                save_to_handle(&files, forged, "pwned"),
                Err(UNKNOWN_HANDLE.to_string()),
                "{forged:?}"
            );
        }
        assert!(!target.exists());
        // A fresh registry — the state after a restart — knows no handle.
        assert_eq!(
            save_to_handle(&SqlFiles::default(), &saved.handle, "x"),
            Err(UNKNOWN_HANDLE.to_string())
        );
    }

    #[test]
    fn handles_are_opaque_and_the_same_file_keeps_its_handle() {
        let d = dir();
        let p = d.path().join("q.sql");
        let files = SqlFiles::default();
        let h1 = files.register(p.clone()).unwrap();
        let h2 = files.register(p.clone()).unwrap();
        let other = files.register(d.path().join("r.sql")).unwrap();
        assert_eq!(h1, h2);
        assert_ne!(h1, other);
        assert_eq!(h1.len(), 32);
        assert!(!h1.contains("q.sql"));
    }

    #[test]
    fn the_write_is_atomic_and_replaces_the_whole_file() {
        let d = dir();
        let p = d.path().join("q.sql");
        std::fs::write(&p, "a much longer original body that must not survive").unwrap();
        write_atomic(&p, "short").unwrap();
        assert_eq!(std::fs::read_to_string(&p).unwrap(), "short");
        let names: Vec<_> = std::fs::read_dir(d.path())
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(names, vec![std::ffi::OsString::from("q.sql")]);
    }

    #[test]
    fn a_failed_write_leaves_the_old_file_and_no_temporary() {
        let d = dir();
        let p = d.path().join("q.sql");
        std::fs::write(&p, "old").unwrap();
        let big = "x".repeat(MAX_BYTES as usize + 1);
        assert!(write_atomic(&p, &big).is_err());
        assert_eq!(std::fs::read_to_string(&p).unwrap(), "old");
        assert_eq!(std::fs::read_dir(d.path()).unwrap().count(), 1);
    }

    #[cfg(unix)]
    #[test]
    fn a_symlink_target_is_refused_and_not_written_through() {
        let d = dir();
        let real = d.path().join("real.txt");
        std::fs::write(&real, "keep").unwrap();
        let link = d.path().join("link.sql");
        std::os::unix::fs::symlink(&real, &link).unwrap();
        let files = SqlFiles::default();
        let h = files.register(link.clone()).unwrap();
        let err = save_to_handle(&files, &h, "pwned").unwrap_err();
        assert!(err.contains("link"), "{err}");
        assert_eq!(std::fs::read_to_string(&real).unwrap(), "keep");
        assert!(std::fs::symlink_metadata(&link)
            .unwrap()
            .file_type()
            .is_symlink());
    }

    #[cfg(unix)]
    #[test]
    fn overwriting_keeps_the_files_permissions() {
        use std::os::unix::fs::PermissionsExt;
        let d = dir();
        let p = d.path().join("q.sql");
        std::fs::write(&p, "old").unwrap();
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o640)).unwrap();
        write_atomic(&p, "new").unwrap();
        let mode = std::fs::metadata(&p).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o640);
    }

    #[test]
    fn sizes_are_capped_both_ways() {
        let d = dir();
        let p = d.path().join("big.sql");
        let at_cap = "x".repeat(MAX_BYTES as usize);
        write_atomic(&p, &at_cap).unwrap();
        assert_eq!(read_text(&p).unwrap().len(), MAX_BYTES as usize);

        let over = "x".repeat(MAX_BYTES as usize + 1);
        assert!(write_atomic(&p, &over).unwrap_err().contains("10 MB"));
        std::fs::write(&p, &over).unwrap();
        assert!(read_text(&p).unwrap_err().contains("10 MB"));
    }

    #[test]
    fn non_utf8_is_refused_with_a_clear_message() {
        let d = dir();
        let p = d.path().join("latin1.sql");
        // Latin-1 "é" (0xE9) on its own is not valid UTF-8.
        std::fs::write(&p, b"select 'r\xe9sum\xe9'").unwrap();
        let err = open_path(&SqlFiles::default(), &p).unwrap_err();
        assert!(err.contains("not UTF-8"), "{err}");
    }

    #[test]
    fn opening_returns_the_text_and_a_handle_that_saves_back() {
        let d = dir();
        let p = d.path().join("report.sql");
        std::fs::write(&p, "select 42;\n").unwrap();
        let files = SqlFiles::default();
        let opened = open_path(&files, &p).unwrap();
        assert_eq!(opened.text, "select 42;\n");
        assert_eq!(opened.name, "report.sql");
        // Opening it again is recognised: the same handle.
        assert_eq!(open_path(&files, &p).unwrap().handle, opened.handle);
        save_to_handle(&files, &opened.handle, "select 43;\n").unwrap();
        assert_eq!(std::fs::read_to_string(&p).unwrap(), "select 43;\n");
    }

    #[test]
    fn a_file_saved_then_opened_is_one_handle() {
        let d = dir();
        let files = SqlFiles::default();
        let saved = save_to_new(&files, d.path().join("s.sql"), "select 1").unwrap();
        let opened = open_path(&files, &d.path().join("s.sql")).unwrap();
        assert_eq!(saved.handle, opened.handle);
    }

    #[test]
    fn a_folder_is_neither_opened_nor_overwritten() {
        let d = dir();
        assert!(read_text(d.path()).is_err());
        assert!(write_atomic(d.path(), "x").is_err());
    }

    #[test]
    fn only_sql_files_are_taken_from_a_drop() {
        assert!(is_sql(Path::new("/x/a.sql")));
        assert!(is_sql(Path::new("/x/A.SQL")));
        assert!(!is_sql(Path::new("/x/a.txt")));
        assert!(!is_sql(Path::new("/x/sql")));
    }

    #[test]
    fn the_suggested_name_is_a_bare_sql_file_name() {
        assert_eq!(suggested("report"), "report.sql");
        assert_eq!(suggested("report.SQL"), "report.SQL");
        assert_eq!(suggested("../../etc/x"), "....etcx.sql");
        assert_eq!(suggested("  "), "query.sql");
        assert_eq!(suggested("a\u{0}b"), "ab.sql");
    }
}
