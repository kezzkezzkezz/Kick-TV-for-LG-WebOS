//! tvcontrol-kick-data.json: schema shared with service.js, unknown keys preserved, atomic fsync'd saves.
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::{Map, Value};
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};

fn default_src() -> String {
    "manual".into()
}
fn default_redirect() -> String {
    "lan".into()
}
fn lenient_string<'de, D: Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    Ok(match Value::deserialize(d)? {
        Value::String(s) => s,
        Value::Null => String::new(),
        Value::Number(n) => n.to_string(),
        Value::Bool(b) => b.to_string(),
        _ => String::new(),
    })
}
fn lenient_bool<'de, D: Deserializer<'de>>(d: D) -> Result<bool, D::Error> {
    let v = Value::deserialize(d)?;
    Ok(crate::util::truthy(Some(&v)))
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Channel {
    pub slug: String,
    #[serde(default, deserialize_with = "lenient_string")]
    pub name: String,
    #[serde(default, deserialize_with = "lenient_bool")]
    pub pinned: bool,
    #[serde(default = "default_src", deserialize_with = "lenient_string")]
    pub src: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub added: Option<Value>,
    /// Keys a future version (or another tool) added; written back untouched.
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// Field names and order match service.js so Node and Rust can read each other's file during rollback.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Data {
    #[serde(default, deserialize_with = "lenient_string")]
    pub client_id: String,
    #[serde(default, deserialize_with = "lenient_string")]
    pub client_secret: String,
    #[serde(default = "default_redirect", deserialize_with = "lenient_string")]
    pub redirect_mode: String,
    /// null or {access_token, refresh_token, expires_at, scope, token_type}; typed in Phase 2.
    #[serde(default)]
    pub oauth: Value,
    #[serde(default)]
    pub user: Value,
    #[serde(default, deserialize_with = "lenient_string")]
    pub session_token: String,
    #[serde(default)]
    pub channels: Vec<Channel>,
    #[serde(default)]
    pub follow_sync: Value,
    #[serde(default)]
    pub pending: Map<String, Value>,
    /// Unknown top-level keys are preserved (service.js would drop them; we never lose data).
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

impl Default for Data {
    fn default() -> Self {
        Data {
            client_id: String::new(),
            client_secret: String::new(),
            redirect_mode: default_redirect(),
            oauth: Value::Null,
            user: Value::Null,
            session_token: String::new(),
            channels: Vec::new(),
            follow_sync: Value::Null,
            pending: Map::new(),
            extra: Map::new(),
        }
    }
}

/// Parse a data file. Tolerates the same damage service.js mergeData() tolerates
/// (channels not an array, pending not an object). Returns the data and the number of
/// channel entries dropped because they had no string slug.
pub fn parse_data(bytes: &[u8]) -> Result<(Data, usize), String> {
    let mut v: Value = serde_json::from_slice(bytes).map_err(|e| format!("invalid JSON: {e}"))?;
    let obj = v.as_object_mut().ok_or("data file is not a JSON object")?;
    let chans = match obj.remove("channels") {
        Some(Value::Array(a)) => a,
        _ => Vec::new(),
    };
    if !matches!(obj.get("pending"), Some(Value::Object(_))) {
        obj.insert("pending".into(), Value::Object(Map::new()));
    }
    let mut data: Data = serde_json::from_value(v).map_err(|e| format!("schema: {e}"))?;
    let mut dropped = 0;
    for c in chans {
        match serde_json::from_value::<Channel>(c) {
            Ok(ch) => data.channels.push(ch),
            Err(_) => dropped += 1,
        }
    }
    Ok((data, dropped))
}

/// Load the data file. Missing -> empty defaults. Corrupt -> copied aside to <path>.corrupt-<ms>
/// before we start from defaults, so a later save can never destroy the only copy.
pub fn load(path: &Path) -> (Data, String) {
    let (d, msg) = load_inner(path);
    // Something on webOS (seen after a reboot) can leave /media/developer files 0777; the data file
    // holds secrets, so put it back to 0600 on every start.
    match fs::metadata(path) {
        Ok(m) if m.permissions().mode() & 0o077 != 0 => {
            let was = m.permissions().mode() & 0o777;
            match fs::set_permissions(path, fs::Permissions::from_mode(0o600)) {
                Ok(()) => (d, format!("{msg}; mode {was:o} -> 600")),
                Err(e) => (d, format!("{msg}; WARNING mode {was:o}, chmod 600 failed: {e}")),
            }
        }
        _ => (d, msg),
    }
}

fn load_inner(path: &Path) -> (Data, String) {
    match fs::read(path) {
        Ok(bytes) => match parse_data(&bytes) {
            Ok((d, 0)) => {
                let n = d.channels.len();
                (d, format!("loaded, {n} channels"))
            }
            Ok((d, dropped)) => {
                let n = d.channels.len();
                (d, format!("loaded, {n} channels, {dropped} malformed entries skipped"))
            }
            Err(e) => {
                let mut bak = path.as_os_str().to_os_string();
                bak.push(format!(".corrupt-{}", crate::util::now_ms()));
                let bak = PathBuf::from(bak);
                let saved = fs::copy(path, &bak).is_ok();
                (Data::default(), format!("unreadable ({e}); {} starting empty", if saved { format!("backed up to {};", bak.display()) } else { "backup FAILED;".into() }))
            }
        },
        Err(e) if e.kind() == io::ErrorKind::NotFound => (Data::default(), "no data file yet, starting empty".into()),
        Err(e) => (Data::default(), format!("read failed ({e}), starting empty")),
    }
}

/// Serialize compactly (like JSON.stringify) and replace the file atomically.
pub fn save_atomic(path: &Path, data: &Data) -> io::Result<()> {
    let bytes = serde_json::to_vec(data).map_err(io::Error::other)?;
    write_atomic(path, &bytes)
}

/// tmp file in the same directory (mode 0600) -> write -> fsync -> rename over target -> fsync dir.
pub fn write_atomic(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let dir = match path.parent() {
        Some(p) if !p.as_os_str().is_empty() => p.to_path_buf(),
        _ => PathBuf::from("."),
    };
    let name = path
        .file_name()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "data path has no file name"))?;
    let mut tmp_name = name.to_os_string();
    tmp_name.push(".kd-tmp");
    let tmp = dir.join(tmp_name);
    let res = (|| {
        let mut f = OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(&tmp)?;
        f.set_permissions(fs::Permissions::from_mode(0o600))?;
        f.write_all(bytes)?;
        f.sync_all()?;
        drop(f);
        fs::rename(&tmp, path)?;
        File::open(&dir)?.sync_all()
    })();
    if res.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    res
}

pub fn is_valid_slug(s: &str) -> bool {
    (1..=40).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

/// service.js addCh() normalisation: lowercase, strip a kick.com URL prefix and any path/query.
pub fn normalize_slug(input: &str) -> Option<String> {
    let mut s = input.trim().to_lowercase();
    for p in ["https://www.kick.com/", "http://www.kick.com/", "https://kick.com/", "http://kick.com/"] {
        if let Some(rest) = s.strip_prefix(p) {
            s = rest.to_string();
            break;
        }
    }
    if let Some(i) = s.find(['/', '?', '#']) {
        s.truncate(i);
    }
    if is_valid_slug(&s) { Some(s) } else { None }
}

/// service.js cleanToken(): strip "Authorization:", "Bearer ", "session_token=" and anything after ';'.
pub fn clean_token(t: &str) -> String {
    fn strip_ci<'a>(s: &'a str, prefix: &str) -> Option<&'a str> {
        if s.len() >= prefix.len() && s.is_char_boundary(prefix.len()) && s[..prefix.len()].eq_ignore_ascii_case(prefix) {
            Some(&s[prefix.len()..])
        } else {
            None
        }
    }
    let mut s = t.trim();
    if let Some(r) = strip_ci(s, "authorization:") {
        s = r.trim_start();
    }
    if let Some(r) = strip_ci(s, "bearer") {
        if r.starts_with(char::is_whitespace) {
            s = r.trim_start();
        }
    }
    if let Some(r) = strip_ci(s, "session_token=") {
        s = r;
    }
    if let Some(i) = s.find(';') {
        s = &s[..i];
    }
    s.trim().to_string()
}

impl Data {
    pub fn find_channel(&self, slug: &str) -> Option<usize> {
        let s = slug.to_lowercase();
        self.channels.iter().position(|c| c.slug == s)
    }

    /// Returns false if the slug is invalid (service.js addCh semantics otherwise).
    pub fn add_channel(&mut self, raw: &str, src: &str, name: Option<&str>, now_ms: i64) -> bool {
        let Some(slug) = normalize_slug(raw) else { return false };
        let name = name.filter(|n| !n.is_empty());
        match self.find_channel(&slug) {
            None => self.channels.push(Channel {
                name: name.unwrap_or(&slug).to_string(),
                slug,
                pinned: false,
                src: src.to_string(),
                added: Some(Value::from(now_ms)),
                extra: Map::new(),
            }),
            Some(i) => {
                if src == "manual" {
                    self.channels[i].src = "manual".into();
                }
                if let Some(n) = name {
                    self.channels[i].name = n.to_string();
                }
            }
        }
        true
    }

    pub fn remove_channel(&mut self, slug: &str) -> bool {
        match self.find_channel(slug) {
            Some(i) => {
                self.channels.remove(i);
                true
            }
            None => false,
        }
    }

    pub fn toggle_pin(&mut self, slug: &str) -> bool {
        match self.find_channel(slug) {
            Some(i) => {
                self.channels[i].pinned = !self.channels[i].pinned;
                true
            }
            None => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn load_tightens_world_readable_data_file() {
        let dir = std::env::temp_dir().join(format!("kd-perm-{}", crate::util::now_ms()));
        fs::create_dir_all(&dir).unwrap();
        let p = dir.join("d.json");
        fs::write(&p, b"{}").unwrap();
        fs::set_permissions(&p, fs::Permissions::from_mode(0o777)).unwrap();
        let (_, msg) = load(&p);
        assert!(msg.contains("777 -> 600"), "{msg}");
        assert_eq!(fs::metadata(&p).unwrap().permissions().mode() & 0o777, 0o600);
        fs::remove_dir_all(&dir).unwrap();
    }

    /// A file exactly as service.js JSON.stringify(data) writes it.
    const NODE_FILE: &str = r#"{"clientId":"abc","clientSecret":"s3cr3t","redirectMode":"lan","oauth":{"access_token":"AT","refresh_token":"RT","expires_at":1765584000000,"scope":"user:read channel:read chat:write","token_type":"Bearer"},"user":{"id":123,"name":"kezz","pic":""},"sessionToken":"tok123456789","channels":[{"slug":"xqc","name":"xQc","pinned":true,"src":"kick","added":1765584000000},{"slug":"adinross","name":"adinross","pinned":false,"src":"manual","added":1765584000001}],"followSync":{"at":1765584000002,"ok":true,"count":2},"pending":{}}"#;

    pub fn tmpdir(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("kd-store-{tag}-{}-{}", std::process::id(), crate::util::now_ms()));
        fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn node_file_round_trips_byte_for_byte() {
        let (d, dropped) = parse_data(NODE_FILE.as_bytes()).unwrap();
        assert_eq!(dropped, 0);
        assert_eq!(d.channels.len(), 2);
        assert!(d.channels[0].pinned);
        assert_eq!(serde_json::to_string(&d).unwrap(), NODE_FILE);
    }

    #[test]
    fn default_matches_node_initial_data() {
        assert_eq!(
            serde_json::to_string(&Data::default()).unwrap(),
            r#"{"clientId":"","clientSecret":"","redirectMode":"lan","oauth":null,"user":null,"sessionToken":"","channels":[],"followSync":null,"pending":{}}"#
        );
    }

    #[test]
    fn unknown_fields_are_preserved() {
        let mut v: Value = serde_json::from_str(NODE_FILE).unwrap();
        v["futureFeature"] = json!({"enabled": true, "list": [1, 2]});
        v["channels"][0]["color"] = json!("green");
        v["oauth"]["id_token"] = json!("x");
        let (mut d, _) = parse_data(v.to_string().as_bytes()).unwrap();
        d.add_channel("newone", "manual", None, 1);
        let out: Value = serde_json::from_slice(&serde_json::to_vec(&d).unwrap()).unwrap();
        assert_eq!(out["futureFeature"], json!({"enabled": true, "list": [1, 2]}));
        assert_eq!(out["channels"][0]["color"], json!("green"));
        assert_eq!(out["oauth"]["id_token"], json!("x"));
        assert_eq!(out["channels"][2]["slug"], json!("newone"));
    }

    #[test]
    fn tolerates_the_damage_node_tolerates() {
        let (d, dropped) = parse_data(br#"{"channels":{"bad":1},"pending":"x","clientId":5}"#).unwrap();
        assert!(d.channels.is_empty());
        assert!(d.pending.is_empty());
        assert_eq!(d.client_id, "5");
        assert_eq!(dropped, 0);
        let (d, dropped) = parse_data(br#"{"channels":[{"slug":"ok"},{"name":"noslug"},7]}"#).unwrap();
        assert_eq!(d.channels.len(), 1);
        assert_eq!(d.channels[0].src, "manual");
        assert_eq!(dropped, 2);
        assert!(parse_data(b"[1,2]").is_err());
        assert!(parse_data(b"{not json").is_err());
    }

    #[test]
    fn atomic_write_replaces_file_with_0600_and_leaves_no_tmp() {
        let dir = tmpdir("atomic");
        let p = dir.join("data.json");
        fs::write(&p, "old contents").unwrap();
        let (d, _) = parse_data(NODE_FILE.as_bytes()).unwrap();
        save_atomic(&p, &d).unwrap();
        assert_eq!(fs::read_to_string(&p).unwrap(), NODE_FILE);
        let mode = fs::metadata(&p).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
        let leftovers: Vec<_> = fs::read_dir(&dir).unwrap().filter_map(|e| e.ok()).filter(|e| e.file_name().to_string_lossy().contains("kd-tmp")).collect();
        assert!(leftovers.is_empty());
        let (back, _) = load(&p);
        assert_eq!(back, d);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn failed_write_keeps_original() {
        let dir = tmpdir("fail");
        let p = dir.join("missing-subdir").join("data.json");
        assert!(save_atomic(&p, &Data::default()).is_err());
        let ok = dir.join("data.json");
        fs::write(&ok, NODE_FILE).unwrap();
        // Make the directory read-only so the tmp file cannot be created; the original must survive.
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o500)).unwrap();
        let res = save_atomic(&ok, &Data::default());
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o700)).unwrap();
        if res.is_err() {
            assert_eq!(fs::read_to_string(&ok).unwrap(), NODE_FILE);
        }
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn corrupt_file_is_backed_up_not_lost() {
        let dir = tmpdir("corrupt");
        let p = dir.join("data.json");
        fs::write(&p, "{truncated").unwrap();
        let (d, report) = load(&p);
        assert_eq!(d, Data::default());
        assert!(report.contains("backed up"), "{report}");
        let backups = fs::read_dir(&dir).unwrap().filter_map(|e| e.ok()).filter(|e| e.file_name().to_string_lossy().contains(".corrupt-")).count();
        assert_eq!(backups, 1);
        let (_, report) = load(&dir.join("nope.json"));
        assert!(report.contains("no data file"));
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn slugs_tokens_and_channel_ops() {
        assert_eq!(normalize_slug("https://kick.com/XQC?x=1").as_deref(), Some("xqc"));
        assert_eq!(normalize_slug("https://www.kick.com/adin_ross/videos").as_deref(), Some("adin_ross"));
        assert_eq!(normalize_slug("bad slug"), None);
        assert_eq!(normalize_slug(&"a".repeat(41)), None);
        assert_eq!(clean_token("Authorization: Bearer abc.def; Path=/"), "abc.def");
        assert_eq!(clean_token("session_token=xyz%7C123;"), "xyz%7C123");
        assert_eq!(clean_token("  plain  "), "plain");
        let mut d = Data::default();
        assert!(d.add_channel("XQC", "kick", Some("xQc"), 5));
        assert!(!d.add_channel("no way", "manual", None, 5));
        assert!(d.add_channel("xqc", "manual", None, 6));
        assert_eq!(d.channels.len(), 1);
        assert_eq!(d.channels[0].src, "manual");
        assert_eq!(d.channels[0].name, "xQc");
        assert!(d.toggle_pin("XQC") && d.channels[0].pinned);
        assert!(d.remove_channel("xqc") && d.channels.is_empty());
    }
}
