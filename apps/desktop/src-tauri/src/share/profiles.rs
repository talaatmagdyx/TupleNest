//! Connection profiles to and from a JSON file, never a secret.
//!
//! The file is built from [`SharedProfile`], an explicit allowlist of
//! fields copied one by one from the stored record. The record itself is
//! never serialised, so a field added to `ConnectionRecord` later (or the
//! `secret_ref` it has now) cannot reach a file by accident. Nothing here
//! takes a credential store: there is no path from the keychain to the file.
//!
//! Reading is as strict: a fixed tag and version, a size ceiling, unknown
//! fields refused (a `secretRef` in a file is an error, not ignored), and
//! every profile put through [`crate::connections::validate_profile`], the
//! same checks the connection form's save runs. Imported profiles get new
//! ids, no password, and a mark that asks for one on first connect.

use std::collections::HashSet;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use tuplenest_workspace_store::ConnectionRecord;

use crate::engine::Engine;
use crate::pg::SshParams;

/// `"tuplenest": "profiles"` names what the file is.
pub const FORMAT_TAG: &str = "profiles";
/// The only version this build reads or writes.
pub const VERSION: u64 = 1;
/// A profiles file is a few KiB; anything past this is not one.
pub const MAX_FILE_BYTES: u64 = 1024 * 1024;
/// Profiles one file holds at most.
pub const MAX_PROFILES: usize = 500;
/// The key in a profile's `options_json` that marks an imported profile
/// whose password has not been entered yet. Never exported.
pub const ASK_PASSWORD: &str = "askPassword";

/// SSH settings as shared: where the tunnel goes and which key file opens
/// it. Never the passphrase or the keychain ref that holds it.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SharedSsh {
    pub host: String,
    pub port: u16,
    pub username: String,
    pub key_path: String,
    /// The pinned host key fingerprint, if any: public, and a safety setting.
    #[serde(default)]
    pub fingerprint: String,
}

/// One profile as it appears in the file. This struct is the allowlist.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SharedProfile {
    pub name: String,
    pub engine: String,
    #[serde(default)]
    pub environment: Option<String>,
    #[serde(default)]
    pub color: Option<String>,
    #[serde(default)]
    pub read_only: bool,
    #[serde(default)]
    pub host: String,
    #[serde(default)]
    pub port: u16,
    pub database: String,
    #[serde(default)]
    pub username: String,
    #[serde(default = "verify_full")]
    pub tls_mode: String,
    #[serde(default)]
    pub tls_ca_path: Option<String>,
    #[serde(default)]
    pub ssh: Option<SharedSsh>,
    #[serde(default)]
    pub statement_timeout_ms: u64,
    #[serde(default)]
    pub options: Option<Map<String, Value>>,
}

fn verify_full() -> String {
    "verify-full".into()
}

/// The whole file.
#[derive(Serialize, Deserialize, Debug)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProfilesFile {
    pub tuplenest: String,
    pub version: u64,
    pub profiles: Vec<SharedProfile>,
}

impl SharedProfile {
    /// Copy the allowlisted fields of a stored profile, one by one.
    pub fn from_record(r: &ConnectionRecord) -> Self {
        let ssh = crate::pg::saved_ssh(r).map(|s| SharedSsh {
            host: s.host,
            port: s.port,
            username: s.username,
            key_path: s.key_path,
            fingerprint: s.fingerprint,
            // `s.passphrase_ref` is dropped here, on purpose.
        });
        let options = r
            .options_json
            .as_deref()
            .and_then(|o| serde_json::from_str::<Value>(o).ok())
            .and_then(|v| match v {
                Value::Object(mut m) => {
                    m.remove(ASK_PASSWORD);
                    (!m.is_empty()).then_some(m)
                }
                _ => None,
            });
        Self {
            name: r.name.clone(),
            engine: r.engine.clone(),
            environment: r.environment.clone(),
            color: r.color.clone(),
            read_only: r.read_only,
            host: r.host.clone(),
            port: r.port,
            database: r.database.clone(),
            username: r.username.clone(),
            tls_mode: r.tls_mode.clone(),
            tls_ca_path: r.tls_ca_path.clone(),
            ssh,
            statement_timeout_ms: r.statement_timeout_ms,
            options,
        }
    }

    /// A new stored profile: a new id, no password, no passphrase, and (for a
    /// server) the mark that asks for the password on first connect.
    pub fn to_record(&self, id: String) -> ConnectionRecord {
        // An unknown engine is kept as written, so `validate_profile` refuses
        // it rather than it quietly becoming PostgreSQL.
        let parsed = Engine::parse(Some(&self.engine));
        let engine = parsed.clone().unwrap_or_default();
        let engine_name = parsed
            .map(|e| e.as_str().to_string())
            .unwrap_or_else(|_| self.engine.clone());
        let ssh_json = self.ssh.as_ref().map(|s| {
            serde_json::to_string(&SshParams {
                host: s.host.clone(),
                port: s.port,
                username: s.username.clone(),
                key_path: s.key_path.clone(),
                fingerprint: s.fingerprint.clone(),
                passphrase_ref: None,
            })
            .expect("SSH settings serialise")
        });
        let mut options = self.options.clone().unwrap_or_default();
        options.remove(ASK_PASSWORD);
        if engine == Engine::Postgres {
            options.insert(ASK_PASSWORD.into(), Value::Bool(true));
        }
        ConnectionRecord {
            id,
            name: self.name.trim().to_string(),
            engine: engine_name,
            environment: self.environment.clone(),
            color: self.color.clone(),
            read_only: self.read_only,
            host: self.host.clone(),
            port: self.port,
            database: self.database.clone(),
            username: self.username.clone(),
            secret_ref: None,
            tls_mode: self.tls_mode.clone(),
            tls_ca_path: self.tls_ca_path.clone().filter(|c| !c.trim().is_empty()),
            ssh_json,
            options_json: (!options.is_empty()).then(|| Value::Object(options).to_string()),
            statement_timeout_ms: self.statement_timeout_ms,
        }
    }
}

/// The export document for these profiles.
pub fn export_json(records: &[ConnectionRecord]) -> String {
    let file = ProfilesFile {
        tuplenest: FORMAT_TAG.into(),
        version: VERSION,
        profiles: records.iter().map(SharedProfile::from_record).collect(),
    };
    serde_json::to_string_pretty(&file).expect("a profiles file serialises") + "\n"
}

/// Read a profiles file, or say why it is not one this build reads.
pub fn parse_file(bytes: &[u8]) -> Result<Vec<SharedProfile>, String> {
    if bytes.len() as u64 > MAX_FILE_BYTES {
        return Err("This file is larger than 1 MB: not a TupleNest profiles file.".into());
    }
    let text = std::str::from_utf8(bytes).map_err(|_| "This file is not UTF-8 text.")?;
    let value: Value =
        serde_json::from_str(text).map_err(|_| "This file is not JSON.".to_string())?;
    if value.get("tuplenest").and_then(Value::as_str) != Some(FORMAT_TAG) {
        return Err("This is not a TupleNest profiles file.".into());
    }
    match value.get("version").and_then(Value::as_u64) {
        Some(VERSION) => {}
        Some(v) => {
            return Err(format!(
                "This profiles file is version {v}; this TupleNest reads version {VERSION}. Update TupleNest to import it."
            ))
        }
        None => return Err("This profiles file has no version.".into()),
    }
    let file: ProfilesFile = serde_json::from_value(value)
        .map_err(|e| format!("This profiles file has a field TupleNest does not read: {e}"))?;
    if file.profiles.len() > MAX_PROFILES {
        return Err(format!(
            "This file holds more than {MAX_PROFILES} profiles."
        ));
    }
    Ok(file.profiles)
}

/// What the preview says about one profile in the file.
#[derive(Serialize, Debug, Clone, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ProfilePreview {
    pub index: usize,
    pub name: String,
    pub engine: String,
    pub environment: Option<String>,
    /// `user@host:port/db`, or the file path for SQLite.
    pub target: String,
    pub ssh: bool,
    /// `new`, `exists` (a saved profile has this name) or `invalid`.
    pub status: &'static str,
    pub error: Option<String>,
}

fn target_of(p: &SharedProfile) -> String {
    if Engine::parse(Some(&p.engine)) == Ok(Engine::Sqlite) {
        p.database.clone()
    } else {
        format!("{}@{}:{}/{}", p.username, p.host, p.port, p.database)
    }
}

/// Checks one profile from the file as the form would.
pub fn check(p: &SharedProfile) -> Result<(), String> {
    crate::connections::validate_profile(&p.to_record("preview".into()))
}

/// The preview of a file against the saved profiles.
pub fn preview(profiles: &[SharedProfile], existing: &[ConnectionRecord]) -> Vec<ProfilePreview> {
    let taken: HashSet<String> = existing.iter().map(|r| key(&r.name)).collect();
    profiles
        .iter()
        .enumerate()
        .map(|(index, p)| {
            let error = check(p).err();
            let status = if error.is_some() {
                "invalid"
            } else if taken.contains(&key(&p.name)) {
                "exists"
            } else {
                "new"
            };
            ProfilePreview {
                index,
                name: p.name.clone(),
                engine: p.engine.clone(),
                environment: p.environment.clone(),
                target: target_of(p),
                ssh: p.ssh.is_some(),
                status,
                error,
            }
        })
        .collect()
}

/// Names compare without case or surrounding space.
pub fn key(name: &str) -> String {
    name.trim().to_lowercase()
}

/// `name`, or `name (imported)`, `name (imported 2)`, … — the first one no
/// saved item (or one imported just before it) has. Recorded in `taken`.
pub fn unique_name(name: &str, taken: &mut HashSet<String>) -> String {
    let base = name.trim();
    let mut candidate = base.to_string();
    let mut n = 1;
    while taken.contains(&key(&candidate)) {
        candidate = if n == 1 {
            format!("{base} (imported)")
        } else {
            format!("{base} (imported {n})")
        };
        n += 1;
    }
    taken.insert(key(&candidate));
    candidate
}

/// The records to store for the chosen rows: `chosen` lists the indexes to
/// import; a name that is taken keeps both, with a suffix. Invalid rows are
/// never imported, whatever is chosen.
pub fn plan(
    profiles: &[SharedProfile],
    chosen: &[usize],
    existing: &[ConnectionRecord],
    mut new_id: impl FnMut() -> String,
) -> Result<Vec<ConnectionRecord>, String> {
    let mut taken: HashSet<String> = existing.iter().map(|r| key(&r.name)).collect();
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    for &i in chosen {
        if !seen.insert(i) {
            continue;
        }
        let Some(p) = profiles.get(i) else {
            return Err("That profile is not in the file.".into());
        };
        if check(p).is_err() {
            continue;
        }
        let mut record = p.to_record(new_id());
        record.name = unique_name(&record.name, &mut taken);
        crate::connections::validate_profile(&record)?;
        out.push(record);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tuplenest_credential_store::{CredentialStore, MemoryStore, Secret};

    const PASSWORD: &str = "pw-hunter2-do-not-export";
    const PASSPHRASE: &str = "pp-correct-horse-do-not-export";

    fn record(id: &str, name: &str) -> ConnectionRecord {
        ConnectionRecord {
            id: id.into(),
            name: name.into(),
            engine: "postgres".into(),
            environment: Some("prod".into()),
            color: Some("#c0392b".into()),
            read_only: true,
            host: "db.internal".into(),
            port: 5432,
            database: "sales".into(),
            username: "analyst".into(),
            secret_ref: None,
            tls_mode: "verify-ca".into(),
            tls_ca_path: Some("/etc/ssl/rds.pem".into()),
            ssh_json: None,
            options_json: None,
            statement_timeout_ms: 30_000,
        }
    }

    /// A profile whose password and SSH passphrase are in a (memory) keychain.
    fn with_secrets(keychain: &MemoryStore) -> ConnectionRecord {
        let pw = keychain.set(Secret::new(PASSWORD)).unwrap();
        let pp = keychain.set(Secret::new(PASSPHRASE)).unwrap();
        let mut r = record("3f1c9a3e-internal-id", "Sales prod");
        r.secret_ref = Some(pw.key().to_string());
        r.ssh_json = Some(
            serde_json::to_string(&SshParams {
                host: "bastion.internal".into(),
                port: 22,
                username: "jump".into(),
                key_path: "~/.ssh/id_ed25519".into(),
                fingerprint: "SHA256:abc".into(),
                passphrase_ref: Some(pp.key().to_string()),
            })
            .unwrap(),
        );
        r.options_json = Some(r#"{"askPassword":true,"note":"kept"}"#.into());
        r
    }

    #[test]
    fn the_export_holds_only_allowlisted_fields_and_no_secret() {
        let keychain = MemoryStore::new();
        let r = with_secrets(&keychain);
        let out = export_json(std::slice::from_ref(&r));

        let doc: Value = serde_json::from_str(&out).unwrap();
        assert_eq!(doc["tuplenest"], "profiles");
        assert_eq!(doc["version"], 1);
        let top: Vec<&str> = doc
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect();
        assert_eq!(top, ["profiles", "tuplenest", "version"]);
        let profile = doc["profiles"][0].as_object().unwrap();
        let mut keys: Vec<&str> = profile.keys().map(String::as_str).collect();
        keys.sort_unstable();
        assert_eq!(
            keys,
            [
                "color",
                "database",
                "engine",
                "environment",
                "host",
                "name",
                "options",
                "port",
                "readOnly",
                "ssh",
                "statementTimeoutMs",
                "tlsCaPath",
                "tlsMode",
                "username"
            ]
        );
        let mut ssh: Vec<&str> = profile["ssh"]
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect();
        ssh.sort_unstable();
        assert_eq!(ssh, ["fingerprint", "host", "keyPath", "port", "username"]);
        assert_eq!(profile["options"], serde_json::json!({"note": "kept"}));

        // Nothing that came from the keychain, or points into it, or is ours.
        let pw_ref = r.secret_ref.clone().unwrap();
        let pp_ref = crate::pg::saved_ssh(&r).unwrap().passphrase_ref.unwrap();
        for banned in [
            PASSWORD,
            PASSPHRASE,
            pw_ref.as_str(),
            pp_ref.as_str(),
            "tn-secret-",
            "secret_ref",
            "secretRef",
            "passphrase",
            "askPassword",
            r.id.as_str(),
        ] {
            assert!(!out.contains(banned), "the export contains {banned:?}");
        }
        // The keychain still holds both: exporting reads nothing from it.
        assert_eq!(
            keychain
                .get(&tuplenest_driver_api::SecretRef::new(pw_ref))
                .unwrap()
                .expose(),
            PASSWORD
        );
    }

    #[test]
    fn an_export_reads_back_as_the_same_profile_without_its_secrets() {
        let keychain = MemoryStore::new();
        let r = with_secrets(&keychain);
        let parsed = parse_file(export_json(std::slice::from_ref(&r)).as_bytes()).unwrap();
        let back = parsed[0].to_record("new-id".into());
        assert_eq!(back.id, "new-id");
        assert_eq!(back.secret_ref, None);
        assert_eq!(crate::pg::saved_ssh(&back).unwrap().passphrase_ref, None);
        assert!(SshParams::same_hop(
            crate::pg::saved_ssh(&back).as_ref(),
            crate::pg::saved_ssh(&r).as_ref()
        ));
        assert_eq!(back.environment.as_deref(), Some("prod"));
        assert!(back.read_only);
        let opts: Value = serde_json::from_str(back.options_json.as_deref().unwrap()).unwrap();
        assert_eq!(
            opts,
            serde_json::json!({"note": "kept", "askPassword": true})
        );
        assert_eq!(
            (back.host.as_str(), back.port, back.database.as_str()),
            ("db.internal", 5432, "sales")
        );
    }

    #[test]
    fn refuses_files_it_does_not_read() {
        let ok = export_json(&[record("a", "A")]);
        assert!(parse_file(ok.as_bytes()).is_ok());
        let err = |s: &str| parse_file(s.as_bytes()).unwrap_err();
        assert!(err(&ok.replace("\"version\": 1", "\"version\": 2")).contains("version 2"));
        assert!(err(&ok.replace("\"version\": 1,", "")).contains("no version"));
        assert!(err(&ok.replace("\"profiles\",", "\"backup\",")).contains("not a TupleNest"));
        assert!(err("not json").contains("not JSON"));
        assert!(err("[1,2]").contains("not a TupleNest"));
        // A shared file is untrusted; this one aborted the app before
        // serde_json 1.0.157 (RUSTSEC-2026-0650), well under the size cap.
        let hostile = crate::nested_raw_value_json(100);
        assert!((hostile.len() as u64) < MAX_FILE_BYTES);
        assert!(err(&hostile).contains("not JSON"));
        // A secret ref in a file is refused, not quietly dropped.
        assert!(
            err(&ok.replace("\"name\":", "\"secretRef\": \"tn-secret-x\",\n \"name\":"))
                .contains("field")
        );
        let big = vec![b' '; (MAX_FILE_BYTES + 1) as usize];
        assert!(parse_file(&big).unwrap_err().contains("1 MB"));
        let many = ProfilesFile {
            tuplenest: FORMAT_TAG.into(),
            version: VERSION,
            profiles: vec![SharedProfile::from_record(&record("a", "A")); MAX_PROFILES + 1],
        };
        assert!(parse_file(serde_json::to_string(&many).unwrap().as_bytes())
            .unwrap_err()
            .contains("more than"));
        assert!(parse_file(&[0xff, 0xfe]).unwrap_err().contains("UTF-8"));
    }

    #[test]
    fn every_field_goes_through_the_forms_checks() {
        let base = SharedProfile::from_record(&record("a", "A"));
        assert!(check(&base).is_ok());
        let bad = |f: &dyn Fn(&mut SharedProfile)| {
            let mut p = base.clone();
            f(&mut p);
            check(&p).unwrap_err()
        };
        assert!(bad(&|p| p.name = "  ".into()).contains("name"));
        assert!(bad(&|p| p.name = "a\u{7}b".into()).contains("control"));
        assert!(bad(&|p| p.engine = "oracle".into()).contains("engine"));
        assert!(bad(&|p| p.environment = Some("live".into())).contains("environment"));
        assert!(bad(&|p| p.tls_mode = "sometimes".into()).contains("tls"));
        assert!(bad(&|p| p.tls_ca_path = None).contains("CA file"));
        assert!(bad(&|p| p.host = "".into()).contains("host"));
        assert!(bad(&|p| p.host = "a b".into()).contains("space"));
        assert!(bad(&|p| p.port = 0).contains("port"));
        assert!(bad(&|p| p.color = Some("red; x".into())).contains("colour"));
        assert!(bad(&|p| p.statement_timeout_ms = u64::MAX).contains("timeout"));
        assert!(bad(&|p| p.database = "x".repeat(300)).contains("longer"));
        assert!(bad(&|p| {
            p.ssh = Some(SharedSsh {
                host: "".into(),
                port: 22,
                username: "u".into(),
                key_path: "k".into(),
                fingerprint: "".into(),
            })
        })
        .contains("SSH host"));
        assert!(bad(&|p| {
            let mut m = Map::new();
            m.insert("x".into(), Value::String("y".repeat(MAX_OPTIONS + 1)));
            p.options = Some(m);
        })
        .contains("options"));
        // A SQLite profile needs its path, and nothing about a server.
        let mut lite = base.clone();
        lite.engine = "sqlite".into();
        lite.host = String::new();
        lite.port = 0;
        lite.database = "/data/app.db".into();
        assert!(check(&lite).is_ok());
        lite.database = " ".into();
        assert!(check(&lite).unwrap_err().contains("SQLite"));
    }

    const MAX_OPTIONS: usize = crate::connections::MAX_OPTIONS_BYTES;

    #[test]
    fn the_preview_marks_new_existing_and_invalid() {
        let mut broken = SharedProfile::from_record(&record("x", "Broken"));
        broken.port = 0;
        let file = vec![
            SharedProfile::from_record(&record("x", "Fresh")),
            SharedProfile::from_record(&record("x", "sales PROD ")),
            broken,
        ];
        let rows = preview(&file, &[record("a", "Sales prod")]);
        let status: Vec<_> = rows.iter().map(|r| r.status).collect();
        assert_eq!(status, ["new", "exists", "invalid"]);
        assert!(rows[2].error.as_deref().unwrap().contains("port"));
        assert_eq!(rows[0].target, "analyst@db.internal:5432/sales");
        assert_eq!(rows[0].environment.as_deref(), Some("prod"));
    }

    #[test]
    fn importing_keeps_both_on_a_name_collision_and_never_takes_an_id() {
        let file = vec![
            SharedProfile::from_record(&record("old-1", "Sales prod")),
            SharedProfile::from_record(&record("old-2", "Sales prod")),
            SharedProfile::from_record(&record("old-3", "Fresh")),
            SharedProfile::from_record(&record("old-4", "Skipped")),
        ];
        let existing = [record("a", "Sales prod")];
        let mut n = 0;
        let out = plan(&file, &[0, 1, 2, 2], &existing, || {
            n += 1;
            format!("new-{n}")
        })
        .unwrap();
        let names: Vec<_> = out.iter().map(|r| r.name.as_str()).collect();
        assert_eq!(
            names,
            ["Sales prod (imported)", "Sales prod (imported 2)", "Fresh"]
        );
        let ids: Vec<_> = out.iter().map(|r| r.id.as_str()).collect();
        assert_eq!(ids, ["new-1", "new-2", "new-3"]);
        for r in &out {
            assert_eq!(r.secret_ref, None);
            // The prod tag and read-only flag come across as they were.
            assert_eq!(r.environment.as_deref(), Some("prod"));
            assert!(r.read_only);
            assert!(r.options_json.as_deref().unwrap().contains(ASK_PASSWORD));
        }
        assert!(plan(&file, &[9], &existing, || "x".into()).is_err());
    }

    #[test]
    fn an_invalid_row_is_never_imported() {
        let mut broken = SharedProfile::from_record(&record("x", "Broken"));
        broken.environment = Some("live".into());
        let out = plan(&[broken], &[0], &[], || "id".into()).unwrap();
        assert!(out.is_empty());
    }

    #[test]
    fn a_sqlite_profile_is_not_asked_for_a_password() {
        let mut r = record("a", "Local file");
        r.engine = "sqlite".into();
        r.host = String::new();
        r.port = 0;
        r.environment = Some("staging".into());
        r.database = "/data/app.db".into();
        let back = SharedProfile::from_record(&r).to_record("n".into());
        assert_eq!(back.options_json, None);
        assert_eq!(back.environment.as_deref(), Some("staging"));
    }

    #[test]
    fn unique_names_ignore_case_and_count_up() {
        let mut taken: HashSet<String> = ["a".to_string(), "a (imported)".to_string()].into();
        assert_eq!(unique_name("A", &mut taken), "A (imported 2)");
        assert_eq!(unique_name(" b ", &mut taken), "b");
        assert_eq!(unique_name("b", &mut taken), "b (imported)");
    }
}
