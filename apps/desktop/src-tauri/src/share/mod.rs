//! A shareable workspace: connection profiles exported to a file (never a
//! secret), and saved queries and notebooks kept as plain files in a folder.
//!
//! Nothing here goes over the network. As for `export_save` (security review
//! TAURI-01), the WebView never names a path: every file and folder is chosen
//! in a native panel run here, and an import is held here between its
//! preview and its apply, so what is stored is what was previewed.

pub mod folder;
pub mod profiles;

use std::collections::HashSet;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use serde::Serialize;
use tuplenest_workspace_store::{ConnectionRecord, NotebookRecord, SnippetRecord, Store};

use folder::{FolderSetting, Found, Kind, Manifest};

/// An import read and previewed, waiting for the user's choices.
struct Pending<T> {
    token: String,
    items: Vec<T>,
}

#[derive(Default)]
pub struct ShareState {
    profiles: Mutex<Option<Pending<profiles::SharedProfile>>>,
    folder: Mutex<Option<Pending<folder::ScanItem>>>,
}

fn store(state: &crate::AppState) -> Result<std::sync::MutexGuard<'_, Store>, String> {
    state
        .store
        .lock()
        .map_err(|_| "store lock poisoned".to_string())
}

fn new_token() -> String {
    uuid::Uuid::new_v4().to_string()
}

/// Take the pending import if `token` is the one previewed.
fn take<T>(slot: &Mutex<Option<Pending<T>>>, token: &str) -> Result<Vec<T>, String> {
    let mut slot = slot.lock().map_err(|_| "import lock poisoned")?;
    match slot.take() {
        Some(p) if p.token == token => Ok(p.items),
        other => {
            *slot = other;
            Err("That import is no longer open; choose the file again.".into())
        }
    }
}

// ---------------------------------------------------------------- profiles

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Exported {
    pub path: String,
    pub count: usize,
}

/// Write the chosen profiles to a file picked in the save panel. None when
/// the panel was cancelled. The file holds no password, keychain ref, SSH
/// passphrase or id (see `profiles`).
#[tauri::command]
pub fn profiles_export(
    app: tauri::AppHandle,
    state: tauri::State<'_, crate::AppState>,
    ids: Vec<String>,
) -> Result<Option<Exported>, String> {
    use tauri_plugin_dialog::DialogExt;
    if ids.is_empty() {
        return Err("Choose at least one connection to export.".into());
    }
    let records = {
        let store = store(&state)?;
        let mut out = Vec::new();
        for id in &ids {
            out.push(
                store
                    .connection_get(id)
                    .map_err(|e| e.to_string())?
                    .ok_or("A chosen connection no longer exists.")?,
            );
        }
        out
    };
    let text = profiles::export_json(&records);
    let Some(fp) = app
        .dialog()
        .file()
        .set_file_name("tuplenest-profiles.json")
        .add_filter("TupleNest profiles", &["json"])
        .blocking_save_file()
    else {
        return Ok(None);
    };
    let path = fp.into_path().map_err(|e| e.to_string())?;
    std::fs::write(&path, text).map_err(|e| e.to_string())?;
    tracing::info!(
        component = "share",
        count = records.len(),
        "profiles exported"
    );
    Ok(Some(Exported {
        path: path.to_string_lossy().into_owned(),
        count: records.len(),
    }))
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProfilesPreview {
    pub token: String,
    pub file: String,
    pub rows: Vec<profiles::ProfilePreview>,
}

/// Read a file at most `max` bytes long.
fn read_capped(path: &Path, max: u64, what: &str) -> Result<Vec<u8>, String> {
    let meta = std::fs::metadata(path).map_err(|e| e.to_string())?;
    if !meta.is_file() {
        return Err(format!("{} is not a file.", path.display()));
    }
    if meta.len() > max {
        return Err(format!("This file is too large to be {what}."));
    }
    let mut buf = Vec::new();
    std::fs::File::open(path)
        .map_err(|e| e.to_string())?
        .take(max + 1)
        .read_to_end(&mut buf)
        .map_err(|e| e.to_string())?;
    Ok(buf)
}

/// Pick a profiles file and preview it. Nothing is stored yet.
#[tauri::command]
pub fn profiles_import_preview(
    app: tauri::AppHandle,
    state: tauri::State<'_, crate::AppState>,
    share: tauri::State<'_, ShareState>,
) -> Result<Option<ProfilesPreview>, String> {
    use tauri_plugin_dialog::DialogExt;
    let Some(fp) = app
        .dialog()
        .file()
        .add_filter("TupleNest profiles", &["json"])
        .blocking_pick_file()
    else {
        return Ok(None);
    };
    let path = fp.into_path().map_err(|e| e.to_string())?;
    let bytes = read_capped(&path, profiles::MAX_FILE_BYTES, "a profiles file")?;
    let parsed = profiles::parse_file(&bytes)?;
    let existing = store(&state)?
        .connection_list()
        .map_err(|e| e.to_string())?;
    let rows = profiles::preview(&parsed, &existing);
    let token = new_token();
    *share.profiles.lock().map_err(|_| "import lock poisoned")? = Some(Pending {
        token: token.clone(),
        items: parsed,
    });
    Ok(Some(ProfilesPreview {
        token,
        file: file_label(&path),
        rows,
    }))
}

/// The file's name, for the preview's heading.
fn file_label(path: &Path) -> String {
    path.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// Store the chosen rows of the previewed file as new profiles, without
/// passwords. `chosen` are row indexes; a taken name keeps both.
#[tauri::command]
pub fn profiles_import_apply(
    state: tauri::State<'_, crate::AppState>,
    share: tauri::State<'_, ShareState>,
    token: String,
    chosen: Vec<usize>,
) -> Result<Vec<ConnectionRecord>, String> {
    let items = take(&share.profiles, &token)?;
    let store = store(&state)?;
    let existing = store.connection_list().map_err(|e| e.to_string())?;
    let records = profiles::plan(&items, &chosen, &existing, || {
        uuid::Uuid::new_v4().to_string()
    })?;
    for r in &records {
        store.connection_upsert(r).map_err(|e| e.to_string())?;
    }
    tracing::info!(
        component = "share",
        count = records.len(),
        "profiles imported"
    );
    Ok(records)
}

// ------------------------------------------------------------------ folder

fn folder_setting(store: &Store) -> FolderSetting {
    store
        .setting_get::<FolderSetting>(folder::SETTING)
        .ok()
        .flatten()
        .unwrap_or_default()
}

fn manifest_of(store: &Store) -> Manifest {
    store
        .setting_get::<Manifest>(folder::MANIFEST_SETTING)
        .ok()
        .flatten()
        .unwrap_or_default()
}

/// The folder to write into, when mirroring is on.
fn active_folder(store: &Store) -> Option<PathBuf> {
    let s = folder_setting(store);
    s.path.filter(|_| s.enabled).map(PathBuf::from)
}

fn connection_name(store: &Store, id: Option<&str>) -> Option<String> {
    store.connection_get(id?).ok().flatten().map(|c| c.name)
}

fn mirror_one_query(root: &Path, m: &mut Manifest, s: &SnippetRecord) -> Result<String, String> {
    folder::mirror(
        root,
        Kind::Query,
        &s.id,
        &s.name,
        &folder::render_query(s),
        m,
    )
}

fn mirror_one_notebook(
    store: &Store,
    root: &Path,
    m: &mut Manifest,
    nb: &NotebookRecord,
) -> Result<String, String> {
    let conn = connection_name(store, nb.connection_id.as_deref());
    folder::mirror(
        root,
        Kind::Notebook,
        &nb.id,
        &nb.name,
        &folder::render_notebook(nb, conn.as_deref()),
        m,
    )
}

/// After a saved query is saved: write its file, when the folder is on. A
/// failure is logged, never a failed save.
pub fn mirror_snippet(store: &Store, s: &SnippetRecord) {
    let Some(root) = active_folder(store) else {
        return;
    };
    let mut m = manifest_of(store);
    match mirror_one_query(&root, &mut m, s) {
        Ok(_) => {
            let _ = store.setting_set(folder::MANIFEST_SETTING, &m);
        }
        Err(e) => {
            tracing::warn!(component = "share", error = %e, "saved query not written to the folder")
        }
    }
}

/// After a notebook is saved: write its file (text and SQL only).
pub fn mirror_notebook(store: &Store, nb: &NotebookRecord) {
    let Some(root) = active_folder(store) else {
        return;
    };
    let mut m = manifest_of(store);
    match mirror_one_notebook(store, &root, &mut m, nb) {
        Ok(_) => {
            let _ = store.setting_set(folder::MANIFEST_SETTING, &m);
        }
        Err(e) => {
            tracing::warn!(component = "share", error = %e, "notebook not written to the folder")
        }
    }
}

#[derive(Serialize, Debug, Default)]
#[serde(rename_all = "camelCase")]
pub struct FolderStatus {
    pub setting: FolderSetting,
    pub written: usize,
    pub errors: Vec<String>,
}

/// Write every saved query and notebook into the folder.
fn mirror_all(store: &Store, root: &Path) -> Result<FolderStatus, String> {
    let mut m = manifest_of(store);
    let mut status = FolderStatus::default();
    for s in store.snippet_list().map_err(|e| e.to_string())? {
        match mirror_one_query(root, &mut m, &s) {
            Ok(_) => status.written += 1,
            Err(e) => status.errors.push(format!("{}: {e}", s.name)),
        }
    }
    for summary in store.notebook_list().map_err(|e| e.to_string())? {
        let Some(nb) = store.notebook_get(&summary.id).map_err(|e| e.to_string())? else {
            continue;
        };
        match mirror_one_notebook(store, root, &mut m, &nb) {
            Ok(_) => status.written += 1,
            Err(e) => status.errors.push(format!("{}: {e}", nb.name)),
        }
    }
    store
        .setting_set(folder::MANIFEST_SETTING, &m)
        .map_err(|e| e.to_string())?;
    Ok(status)
}

#[tauri::command]
pub fn workspace_folder_get(
    state: tauri::State<'_, crate::AppState>,
) -> Result<FolderSetting, String> {
    let store = store(&state)?;
    Ok(folder_setting(&store))
}

/// Choose the folder in the native panel and turn mirroring on, writing
/// every saved query and notebook. None when the panel was cancelled.
#[tauri::command]
pub fn workspace_folder_choose(
    app: tauri::AppHandle,
    state: tauri::State<'_, crate::AppState>,
) -> Result<Option<FolderStatus>, String> {
    use tauri_plugin_dialog::DialogExt;
    let Some(fp) = app.dialog().file().blocking_pick_folder() else {
        return Ok(None);
    };
    let root = folder::root_of(&fp.into_path().map_err(|e| e.to_string())?)?;
    let store = store(&state)?;
    let setting = FolderSetting {
        enabled: true,
        path: Some(root.to_string_lossy().into_owned()),
    };
    store
        .setting_set(folder::SETTING, &setting)
        .map_err(|e| e.to_string())?;
    let mut status = mirror_all(&store, &root)?;
    status.setting = setting;
    Ok(Some(status))
}

/// Turn mirroring off (the folder and its files stay), or back on for the
/// folder chosen before.
#[tauri::command]
pub fn workspace_folder_set_enabled(
    state: tauri::State<'_, crate::AppState>,
    enabled: bool,
) -> Result<FolderStatus, String> {
    let store = store(&state)?;
    let mut setting = folder_setting(&store);
    if enabled && setting.path.is_none() {
        return Err("Choose a folder first.".into());
    }
    setting.enabled = enabled;
    store
        .setting_set(folder::SETTING, &setting)
        .map_err(|e| e.to_string())?;
    let mut status = match (enabled, setting.path.as_deref()) {
        (true, Some(p)) => mirror_all(&store, &folder::root_of(Path::new(p))?)?,
        _ => FolderStatus::default(),
    };
    status.setting = setting;
    Ok(status)
}

#[derive(Serialize, Debug, Clone, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct FolderPreviewRow {
    pub index: usize,
    pub kind: Kind,
    pub file: String,
    pub name: String,
    pub detail: String,
    /// `new`, `exists` (an item of that kind has this name) or `invalid`.
    pub status: &'static str,
    pub error: Option<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FolderPreview {
    pub token: String,
    pub folder: String,
    pub rows: Vec<FolderPreviewRow>,
}

fn first_line(s: &str) -> String {
    let line = s
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .unwrap_or("");
    let mut out: String = line.chars().take(80).collect();
    if line.chars().count() > 80 {
        out.push('…');
    }
    out
}

/// The preview of a scanned folder against the saved items.
pub fn folder_preview(
    items: &[folder::ScanItem],
    queries: &[String],
    notebooks: &[String],
) -> Vec<FolderPreviewRow> {
    let q: HashSet<String> = queries.iter().map(|n| profiles::key(n)).collect();
    let n: HashSet<String> = notebooks.iter().map(|n| profiles::key(n)).collect();
    items
        .iter()
        .enumerate()
        .map(|(index, it)| {
            let (name, detail, taken) = match &it.found {
                Ok(Found::Query(p)) => (p.name.clone(), first_line(&p.body), &q),
                Ok(Found::Notebook(p)) => {
                    let cells = p.cells.as_array().map_or(0, Vec::len);
                    let mut d = format!("{cells} cells");
                    if let Some(c) = &p.connection {
                        d.push_str(&format!(" · {c}"));
                    }
                    (p.name.clone(), d, &n)
                }
                Err(_) => (it.file.clone(), String::new(), &q),
            };
            let error = match &it.found {
                Err(e) => Some(e.clone()),
                Ok(Found::Notebook(p))
                    if p.cells.as_array().map_or(0, Vec::len)
                        > tuplenest_workspace_store::MAX_CELLS =>
                {
                    Some(format!(
                        "More than {} cells.",
                        tuplenest_workspace_store::MAX_CELLS
                    ))
                }
                Ok(_) if name.trim().is_empty() => Some("No name.".into()),
                Ok(_) => None,
            };
            let status = if error.is_some() {
                "invalid"
            } else if taken.contains(&profiles::key(&name)) {
                "exists"
            } else {
                "new"
            };
            FolderPreviewRow {
                index,
                kind: it.kind,
                file: it.file.clone(),
                name,
                detail,
                status,
                error,
            }
        })
        .collect()
}

/// Pick a folder (a teammate's, say) and preview what it holds. Nothing is
/// stored yet.
#[tauri::command]
pub fn workspace_folder_import_preview(
    app: tauri::AppHandle,
    state: tauri::State<'_, crate::AppState>,
    share: tauri::State<'_, ShareState>,
) -> Result<Option<FolderPreview>, String> {
    use tauri_plugin_dialog::DialogExt;
    let Some(fp) = app.dialog().file().blocking_pick_folder() else {
        return Ok(None);
    };
    let path = fp.into_path().map_err(|e| e.to_string())?;
    let items = folder::scan(&path)?;
    let (queries, notebooks) = {
        let store = store(&state)?;
        saved_names(&store)?
    };
    let rows = folder_preview(&items, &queries, &notebooks);
    let token = new_token();
    *share.folder.lock().map_err(|_| "import lock poisoned")? = Some(Pending {
        token: token.clone(),
        items,
    });
    Ok(Some(FolderPreview {
        token,
        folder: file_label(&path),
        rows,
    }))
}

fn saved_names(store: &Store) -> Result<(Vec<String>, Vec<String>), String> {
    let q = store
        .snippet_list()
        .map_err(|e| e.to_string())?
        .into_iter()
        .map(|s| s.name)
        .collect();
    let n = store
        .notebook_list()
        .map_err(|e| e.to_string())?
        .into_iter()
        .map(|s| s.name)
        .collect();
    Ok((q, n))
}

#[derive(Serialize, Debug, Default, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct FolderImported {
    pub queries: usize,
    pub notebooks: usize,
    pub errors: Vec<String>,
}

/// Store the chosen rows as new saved queries and notebooks. A name that is
/// taken keeps both, with ` (imported)` after it; nothing is replaced.
pub fn folder_import(
    store: &Store,
    items: &[folder::ScanItem],
    chosen: &[usize],
) -> Result<FolderImported, String> {
    let (queries, notebooks) = saved_names(store)?;
    let rows = folder_preview(items, &queries, &notebooks);
    let mut q: HashSet<String> = queries.iter().map(|n| profiles::key(n)).collect();
    let mut n: HashSet<String> = notebooks.iter().map(|n| profiles::key(n)).collect();
    let connections = store.connection_list().map_err(|e| e.to_string())?;
    let mut out = FolderImported::default();
    let mut seen = HashSet::new();
    for &i in chosen {
        if !seen.insert(i) {
            continue;
        }
        let (Some(item), Some(row)) = (items.get(i), rows.get(i)) else {
            return Err("That file is not in the folder's preview.".into());
        };
        if row.status == "invalid" {
            continue;
        }
        match &item.found {
            Ok(Found::Query(p)) => {
                let rec = SnippetRecord {
                    id: uuid::Uuid::new_v4().to_string(),
                    name: profiles::unique_name(&p.name, &mut q),
                    body: p.body.clone(),
                    tags: p.tags.clone(),
                };
                store.snippet_upsert(&rec).map_err(|e| e.to_string())?;
                mirror_snippet(store, &rec);
                out.queries += 1;
            }
            Ok(Found::Notebook(p)) => {
                let connection_id = p.connection.as_deref().and_then(|name| {
                    connections
                        .iter()
                        .find(|c| c.name == name)
                        .map(|c| c.id.clone())
                });
                let rec = NotebookRecord {
                    id: uuid::Uuid::new_v4().to_string(),
                    name: profiles::unique_name(&p.name, &mut n),
                    connection_id,
                    cells: p.cells.clone(),
                };
                match store.notebook_save(&rec) {
                    Ok(saved) => {
                        mirror_notebook(store, &saved);
                        out.notebooks += 1;
                    }
                    Err(e) => out.errors.push(format!("{}: {e}", item.file)),
                }
            }
            Err(_) => {}
        }
    }
    Ok(out)
}

#[tauri::command]
pub fn workspace_folder_import_apply(
    state: tauri::State<'_, crate::AppState>,
    share: tauri::State<'_, ShareState>,
    token: String,
    chosen: Vec<usize>,
) -> Result<FolderImported, String> {
    let items = take(&share.folder, &token)?;
    let store = store(&state)?;
    let out = folder_import(&store, &items, &chosen)?;
    tracing::info!(
        component = "share",
        queries = out.queries,
        notebooks = out.notebooks,
        "folder imported"
    );
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_folder_imports_as_new_items_and_keeps_both_on_a_collision() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("queries")).unwrap();
        std::fs::create_dir_all(dir.path().join("notebooks")).unwrap();
        std::fs::write(
            dir.path().join("queries/recent.sql"),
            "-- tuplenest:query v1\n-- title: Recent users\nselect 1\n",
        )
        .unwrap();
        std::fs::write(dir.path().join("queries/other.sql"), "select 2\n").unwrap();
        std::fs::write(
            dir.path().join("notebooks/refunds.md"),
            "<!-- tuplenest:notebook v1 -->\n<!-- connection: local dev -->\n\n# Refunds\n\nNotes\n\n```sql\nselect 3\n```\n",
        )
        .unwrap();

        let store = Store::open_in_memory().unwrap();
        store
            .snippet_upsert(&SnippetRecord {
                id: "mine".into(),
                name: "recent USERS".into(),
                body: "select 0".into(),
                tags: None,
            })
            .unwrap();
        let mut conn = profiles::SharedProfile::from_record(&ConnectionRecord {
            id: "c1".into(),
            name: "local dev".into(),
            engine: "postgres".into(),
            environment: None,
            color: None,
            read_only: false,
            host: "localhost".into(),
            port: 5432,
            database: "app".into(),
            username: "u".into(),
            secret_ref: None,
            tls_mode: "prefer".into(),
            tls_ca_path: None,
            ssh_json: None,
            options_json: None,
            statement_timeout_ms: 0,
        })
        .to_record("c1".into());
        conn.options_json = None;
        store.connection_upsert(&conn).unwrap();

        let items = folder::scan(dir.path()).unwrap();
        let rows = folder_preview(&items, &["recent USERS".into()], &[]);
        let summary: Vec<_> = rows
            .iter()
            .map(|r| (r.file.as_str(), r.name.as_str(), r.status))
            .collect();
        assert_eq!(
            summary,
            [
                ("queries/other.sql", "other", "new"),
                ("queries/recent.sql", "Recent users", "exists"),
                ("notebooks/refunds.md", "Refunds", "new"),
            ]
        );
        assert_eq!(rows[2].detail, "2 cells · local dev");

        // Skip `other`; import the rest.
        let out = folder_import(&store, &items, &[1, 2]).unwrap();
        assert_eq!(
            out,
            FolderImported {
                queries: 1,
                notebooks: 1,
                errors: vec![]
            }
        );
        let mut names: Vec<_> = store
            .snippet_list()
            .unwrap()
            .into_iter()
            .map(|s| s.name)
            .collect();
        names.sort();
        assert_eq!(names, ["Recent users (imported)", "recent USERS"]);
        // The existing query is untouched.
        let mine = store
            .snippet_list()
            .unwrap()
            .into_iter()
            .find(|s| s.id == "mine")
            .unwrap();
        assert_eq!(mine.body, "select 0");
        let nb = store.notebook_list().unwrap();
        assert_eq!(nb[0].connection_id.as_deref(), Some("c1"));
        let full = store.notebook_get(&nb[0].id).unwrap().unwrap();
        assert_eq!(full.cells.as_array().unwrap().len(), 2);
        assert_eq!(full.cells[1]["sql"], json!("select 3"));
    }

    #[test]
    fn mirroring_follows_the_setting() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open_in_memory().unwrap();
        let s = SnippetRecord {
            id: "s1".into(),
            name: "Q".into(),
            body: "select 1".into(),
            tags: None,
        };
        // Off by default: nothing is written.
        mirror_snippet(&store, &s);
        assert!(!dir.path().join("queries").exists());
        let on = FolderSetting {
            enabled: true,
            path: Some(dir.path().to_string_lossy().into_owned()),
        };
        store.setting_set(folder::SETTING, &on).unwrap();
        mirror_snippet(&store, &s);
        assert!(dir.path().join("queries/q.sql").is_file());
        assert_eq!(
            manifest_of(&store).queries.get("s1").map(String::as_str),
            Some("q.sql")
        );
        let nb = NotebookRecord {
            id: "n1".into(),
            name: "N".into(),
            connection_id: None,
            cells: json!([{"id": "a", "kind": "sql", "sql": "select 1",
                           "result": {"columns": [], "rows": [["ROW-VALUE"]]}}]),
        };
        mirror_notebook(&store, &nb);
        let text = std::fs::read_to_string(dir.path().join("notebooks/n.md")).unwrap();
        assert!(!text.contains("ROW-VALUE"));
    }

    #[test]
    fn a_stale_token_is_refused() {
        let slot: Mutex<Option<Pending<u8>>> = Mutex::new(Some(Pending {
            token: "t1".into(),
            items: vec![1],
        }));
        assert!(take(&slot, "t0").is_err());
        assert_eq!(take(&slot, "t1").unwrap(), vec![1]);
        assert!(take(&slot, "t1").is_err());
    }
}
