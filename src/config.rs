use crate::server::ApiError;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs::{self, OpenOptions};
use std::io::{Read, Write};
use std::path::{Component, Path, PathBuf};
use tempfile::NamedTempFile;

const MAX_CONFIG: usize = 16_384;
pub const MAX_PATH: usize = 4000;
fn is_false(value:&bool)->bool{!*value}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Review {
    pub provider: String,
    pub binding: String,
    pub save_dir: String,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct Config {
    pub save_dir: String,
    pub vault_dir: String,
    pub provider: String,
    pub watch_enabled: bool,
    pub history_enabled: bool,
    pub process_name: String,
    pub setup_complete: bool,
    // Internal onboarding latch. An empty native target cannot learn an
    // automatic upload before the owner explicitly verifies a sync direction.
    // Omit false to preserve compatibility with existing older settings.
    #[serde(skip_serializing_if = "is_false")]
    pub restore_pending: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub export_path: Option<String>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub portraits: BTreeMap<String, String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sync_hash: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sync_revision: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sync_binding: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub sync_reviews: Vec<Review>,
    // Previous Python candidate's compatibility latch. Migrate into ledger.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sync_review_required: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub review_binding: Option<String>,
}
impl Default for Config {
    fn default() -> Self {
        Self {
            save_dir: String::new(),
            vault_dir: String::new(),
            provider: "google".into(),
            watch_enabled: false,
            history_enabled: false,
            process_name: String::new(),
            setup_complete: false,
            restore_pending: false,
            export_path: None,
            portraits: BTreeMap::new(),
            sync_hash: None,
            sync_revision: None,
            sync_binding: None,
            sync_reviews: vec![],
            sync_review_required: None,
            review_binding: None,
        }
    }
}
#[derive(Debug, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct PublicConfig {
    pub save_dir: String,
    pub vault_dir: String,
    pub provider: Option<String>,
    pub watch_enabled: bool,
    pub history_enabled: bool,
    pub process_name: String,
    pub setup_complete: Option<bool>,
}
impl Default for PublicConfig {
    fn default() -> Self {
        Self {
            save_dir: String::new(),
            vault_dir: String::new(),
            provider: None,
            watch_enabled: false,
            history_enabled: false,
            process_name: String::new(),
            setup_complete: None,
        }
    }
}
impl From<PublicConfig> for Config {
    fn from(p: PublicConfig) -> Self {
        let provider = p.provider.unwrap_or_else(|| {
            if p.vault_dir.is_empty() {
                "google"
            } else {
                "local"
            }
            .into()
        });
        Self {
            save_dir: p.save_dir,
            vault_dir: p.vault_dir,
            provider,
            watch_enabled: p.watch_enabled,
            history_enabled: p.history_enabled,
            process_name: p.process_name,
            setup_complete: p.setup_complete.unwrap_or(false),
            ..Self::default()
        }
    }
}
pub fn hash(s: &str) -> bool {
    s.len() == 64
        && s.bytes()
            .all(|c| c.is_ascii_digit() || matches!(c, b'a'..=b'f'))
}
pub fn binding(s: &str) -> bool {
    s.len() == 32
        && s.bytes()
            .all(|c| c.is_ascii_digit() || matches!(c, b'a'..=b'f'))
}
pub fn remote(p: &str) -> bool {
    matches!(p, "google" | "yandex")
}
pub fn same_path(a: &str, b: &str) -> bool {
    #[cfg(windows)]
    {
        a.replace('/', "\\").trim_end_matches('\\').to_lowercase()
            == b.replace('/', "\\").trim_end_matches('\\').to_lowercase()
    }
    #[cfg(not(windows))]
    {
        Path::new(a) == Path::new(b)
    }
}
pub fn clean_path(value: &str, required: bool) -> Result<String, ApiError> {
    let s = value.trim();
    if s.is_empty() && !required {
        return Ok(String::new());
    }
    if s.is_empty()
        || s.len() > MAX_PATH
        || s.chars().any(|c| c.is_control())
        || s.starts_with("\\\\")
        || s.starts_with("//")
    {
        return Err(ApiError::bad("Choose an absolute ordinary local path."));
    }
    let p = Path::new(s);
    if !p.is_absolute()
        || p.components().any(|c| matches!(c, Component::ParentDir))
        || p.parent().is_none()
    {
        return Err(ApiError::bad(
            "Choose an absolute ordinary local path, not a drive root.",
        ));
    }
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        use std::path::Prefix;
        use windows_sys::Win32::Storage::FileSystem::GetDriveTypeW;
        if !matches!(p.components().next(),Some(Component::Prefix(x)) if matches!(x.kind(),Prefix::Disk(_)))
            || s.get(2..).is_none_or(|x| x.contains(':'))
        {
            return Err(ApiError::bad("Choose a local disk path."));
        }
        let root = p
            .ancestors()
            .find(|x| x.has_root() && x.parent().is_none())
            .unwrap_or(p);
        let mut wide: Vec<u16> = root.as_os_str().encode_wide().collect();
        wide.push(0);
        // SAFETY: null-terminated UTF16 local disk root.
        let drive = unsafe { GetDriveTypeW(wide.as_ptr()) };
        if drive == 4 || drive == 0 || drive == 1 {
            return Err(ApiError::bad(
                "Network or unavailable drives are not supported.",
            ));
        }
    }
    Ok(s.to_owned())
}
pub fn ordinary(meta: &fs::Metadata) -> bool {
    if meta.file_type().is_symlink() {
        return false;
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if meta.file_attributes() & 0x400 != 0 {
            return false;
        }
    }
    true
}
pub fn check_dir(path: &Path) -> Result<(), ApiError> {
    for ancestor in path.ancestors() {
        // Do not probe a relative empty path.
        if ancestor.as_os_str().is_empty() {
            continue;
        }
        let meta = fs::symlink_metadata(ancestor)
            .map_err(|_| ApiError::bad("Choose an existing ordinary local folder."))?;
        if !meta.is_dir() || !ordinary(&meta) {
            return Err(ApiError::bad(
                "Choose a real local folder, not a link or reparse point.",
            ));
        }
    }
    Ok(())
}
fn create_safe_dir(path: &Path) -> Result<(), ApiError> {
    // Check existing ancestors before any mkdir; never create through a
    // junction/symlink chosen as a local settings destination.
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            create_safe_dir(parent)?;
        }
    }
    match fs::symlink_metadata(path) {
        Ok(meta) if ordinary(&meta) && meta.is_dir() => Ok(()),
        Ok(_) => Err(ApiError::bad(
            "Settings location is not an ordinary local folder.",
        )),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            match fs::create_dir(path) {
                Ok(_) => {}
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(_) => return Err(ApiError::bad("Could not create settings folder.")),
            }
            check_dir(path)
        }
        Err(_) => Err(ApiError::bad("Could not inspect settings folder.")),
    }
}
pub fn check_file(path: &Path, max: u64) -> Result<(), ApiError> {
    check_dir(
        path.parent()
            .ok_or_else(|| ApiError::bad("Invalid local file path."))?,
    )?;
    let m = fs::symlink_metadata(path)
        .map_err(|_| ApiError::bad("Choose an existing ordinary local file."))?;
    if !m.is_file() || !ordinary(&m) || m.len() == 0 || m.len() > max {
        return Err(ApiError::bad(
            "Choose an ordinary local file within the size limit.",
        ));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if m.nlink() != 1 {
            return Err(ApiError::bad("Hard-linked files are not supported."));
        }
    }
    Ok(())
}
fn nested(a: &str, b: &str) -> bool {
    #[cfg(windows)]
    {
        let lower = |s: &str| s.replace('/', "\\").trim_end_matches('\\').to_lowercase();
        let (a, b) = (lower(a), lower(b));
        a == b || a.starts_with(&(b.clone() + "\\")) || b.starts_with(&(a + "\\"))
    }
    #[cfg(not(windows))]
    {
        let (a, b) = (Path::new(a), Path::new(b));
        a.starts_with(b) || b.starts_with(a)
    }
}
impl Config {
    pub fn validate(mut self) -> Result<Self, ApiError> {
        if !matches!(self.provider.as_str(), "google" | "yandex" | "local") {
            return Err(ApiError::bad("Choose a supported cloud provider."));
        }
        self.save_dir = clean_path(&self.save_dir, false)?;
        self.vault_dir = if self.provider == "local" {
            clean_path(&self.vault_dir, false)?
        } else {
            String::new()
        };
        if !self.process_name.is_empty() {
            let n = &self.process_name;
            if n.len() > 120
                || !n.to_ascii_lowercase().ends_with(".exe")
                || !n.as_bytes()[0].is_ascii_alphanumeric()
                || !n.bytes().all(|b| {
                    b.is_ascii_alphanumeric()
                        || matches!(b, b' ' | b'_' | b'(' | b')' | b'.' | b'-')
                })
            {
                return Err(ApiError::bad(
                    "Enter the exact executable filename, without a path.",
                ));
            }
        }
        if self.restore_pending && (self.save_dir.is_empty() || self.watch_enabled || !self.setup_complete) {
            return Err(ApiError::bad("An unresolved restore target requires completed manual setup."));
        }
        // A compatible source can be configured for after-exit learning
        // before any host executable has actually been observed.
        if self.watch_enabled
            && (self.save_dir.is_empty()
                || self.provider == "local" && self.vault_dir.is_empty())
        {
            return Err(ApiError::bad(
                "Choose save and archive folders before enabling automatic sync.",
            ));
        }
        if self.provider == "local"
            && !self.save_dir.is_empty()
            && !self.vault_dir.is_empty()
            && nested(&self.save_dir, &self.vault_dir)
        {
            return Err(ApiError::bad(
                "Save and archive folders must be separate, non-nested folders.",
            ));
        }
        if let Some(h) = &self.sync_hash {
            if !hash(h) || self.save_dir.is_empty() {
                return Err(ApiError::bad("Invalid synchronization baseline."));
            }
            if remote(&self.provider)
                && (!self.sync_revision.as_deref().is_some_and(hash)
                    || !self.sync_binding.as_deref().is_some_and(binding))
            {
                return Err(ApiError::bad("Invalid remote revision/account baseline."));
            }
            if self.provider == "local"
                && (self.vault_dir.is_empty()
                    || self.sync_revision.is_some()
                    || self.sync_binding.is_some())
            {
                return Err(ApiError::bad("Invalid local synchronization baseline."));
            }
        } else if self.sync_revision.is_some() || self.sync_binding.is_some() {
            return Err(ApiError::bad("Invalid synchronization baseline."));
        }
        if self.sync_review_required.is_some() || self.review_binding.is_some() {
            if self.sync_review_required != Some(true)
                || !remote(&self.provider)
                || self.save_dir.is_empty()
                || !self.review_binding.as_deref().is_some_and(binding)
            {
                return Err(ApiError::bad("Invalid pending review state."));
            }
            let row = Review {
                provider: self.provider.clone(),
                binding: self.review_binding.take().unwrap(),
                save_dir: self.save_dir.clone(),
            };
            if !self.sync_reviews.contains(&row) {
                self.sync_reviews.push(row);
            }
            self.sync_review_required = None;
        }
        if self.sync_reviews.len() > 32 {
            return Err(ApiError::bad("Too many unresolved cloud reviews."));
        }
        for row in &mut self.sync_reviews {
            if !remote(&row.provider) || !binding(&row.binding) {
                return Err(ApiError::bad("Invalid pending review record."));
            }
            row.save_dir = clean_path(&row.save_dir, true)?;
        }
        if let Some(path) = &mut self.export_path {
            *path = clean_path(path, false)?;
            if self.save_dir.is_empty() && !path.is_empty() {
                return Err(ApiError::bad("Choose a save folder first."));
            }
        }
        if self.export_path.as_deref() == Some("") {
            self.export_path = None
        }
        if self.portraits.len() > 2
            || self
                .portraits
                .keys()
                .any(|k| !matches!(k.as_str(), "jason" | "lucia"))
            || self
                .portraits
                .values()
                .any(|v| !crate::stats::is_photo_id(v))
            || (!self.portraits.is_empty() && self.save_dir.is_empty())
        {
            return Err(ApiError::bad("Invalid local portrait selection."));
        }
        Ok(self)
    }
    pub fn public_json(&self) -> serde_json::Value {
        let mut doc = serde_json::to_value(self).unwrap_or_default();
        if let Some(o) = doc.as_object_mut() {
            for name in [
                "syncHash",
                "syncRevision",
                "syncBinding",
                "syncReviews",
                "syncReviewRequired",
                "reviewBinding",
            ] {
                o.remove(name);
            }
        }
        doc
    }
    pub fn clear_baseline(&mut self) {
        self.sync_hash = None;
        self.sync_revision = None;
        self.sync_binding = None;
        self.watch_enabled = false;
    }
    pub fn pending(&self) -> bool {
        remote(&self.provider)
            && self
                .sync_reviews
                .iter()
                .any(|r| r.provider == self.provider)
    }
    pub fn clear_reviews_for_selected_source(&mut self) {
        self.sync_reviews.retain(|row| {
            row.provider != self.provider || !same_path(&row.save_dir, &self.save_dir)
        });
    }
}
pub fn load(path: &Path) -> Result<Config, ApiError> {
    match fs::symlink_metadata(path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Config::default()),
        Err(_) => Err(ApiError::bad("Could not read local settings.")),
        Ok(meta) => {
            if !ordinary(&meta) || !meta.is_file() || meta.len() > MAX_CONFIG as u64 {
                return Err(ApiError::bad(
                    "Local settings are not an ordinary bounded file.",
                ));
            }
            let mut raw = vec![];
            fs::File::open(path)
                .map_err(|_| ApiError::bad("Could not read local settings."))?
                .take((MAX_CONFIG + 1) as u64)
                .read_to_end(&mut raw)
                .map_err(|_| ApiError::bad("Could not read local settings."))?;
            if raw.len() > MAX_CONFIG {
                return Err(ApiError::bad("Local settings exceed size limit."));
            }
            let mut value: serde_json::Value = crate::server::strict_json(&raw).map_err(|_| {
                ApiError::bad("Local settings are invalid. Existing data was preserved.")
            })?;
            if value.get("provider").is_none() {
                let provider = if value["vaultDir"].as_str().is_some_and(|s| !s.is_empty()) {
                    "local"
                } else {
                    "google"
                };
                value["provider"] = provider.into();
            }
            let legacy = value.get("setupComplete").is_none();
            let mut cfg: Config = serde_json::from_value(value).map_err(|_| {
                ApiError::bad("Local settings are invalid. Existing data was preserved.")
            })?;
            cfg = cfg.validate()?;
            if legacy {
                // Older valid settings skip the wizard; preserve provider,
                // paths, review ledger, watcher and user choices verbatim.
                cfg.setup_complete = !cfg.save_dir.is_empty()
                    && check_dir(Path::new(&cfg.save_dir)).is_ok()
                    && (cfg.provider != "local"
                        || (!cfg.vault_dir.is_empty()
                            && check_dir(Path::new(&cfg.vault_dir)).is_ok()));
            }
            Ok(cfg)
        }
    }
}
pub fn save(path: &Path, cfg: &Config) -> Result<(), ApiError> {
    let bytes = serde_json::to_vec(cfg).map_err(|_| ApiError::bad("Invalid local settings."))?;
    if bytes.len() > MAX_CONFIG {
        return Err(ApiError::bad("Local settings exceed safe size limit."));
    }
    let parent = path
        .parent()
        .ok_or_else(|| ApiError::bad("Invalid settings location."))?;
    check_dir(parent)?;
    let mut tmp = NamedTempFile::new_in(parent)
        .map_err(|_| ApiError::bad("Could not store local settings."))?;
    tmp.write_all(&bytes)
        .and_then(|_| tmp.as_file().sync_all())
        .map_err(|_| ApiError::bad("Could not store local settings."))?;
    tmp.persist(path)
        .map_err(|_| ApiError::bad("Could not replace local settings safely."))?;
    Ok(())
}
/// Return the only application-owned local default. Discovery never creates it.
pub fn default_vault_dir(config_path: &Path) -> Result<PathBuf, ApiError> {
    let parent = config_path
        .parent()
        .ok_or_else(|| ApiError::bad("Invalid settings location."))?;
    check_dir(parent)?;
    let path = parent.join("backups");
    let _ = clean_path(
        path.to_str()
            .ok_or_else(|| ApiError::bad("Invalid default backup path."))?,
        true,
    )?;
    match fs::symlink_metadata(&path) {
        Ok(m) if m.is_dir() && ordinary(&m) => {}
        Ok(_) => {
            return Err(ApiError::bad(
                "The default backup folder is not an ordinary local directory.",
            ));
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(_) => {
            return Err(ApiError::bad(
                "Could not inspect the default backup folder.",
            ));
        }
    }
    Ok(path)
}
/// Create only the validated app-owned backup directory, after explicit local
/// provider selection or migrating an existing blank local configuration.
pub fn prepare_default_vault(config_path: &Path) -> Result<PathBuf, ApiError> {
    let path = default_vault_dir(config_path)?;
    create_safe_dir(&path)?;
    check_dir(&path)?;
    Ok(path)
}
pub fn config_location() -> PathBuf {
    #[cfg(windows)]
    {
        if let Some(p) = crate::stats::local_data()
            .or_else(|| std::env::var_os("LOCALAPPDATA").map(PathBuf::from))
        {
            return PathBuf::from(p)
                .join("Vice City Save Vault")
                .join("config.json");
        }
        return PathBuf::from(std::env::var_os("USERPROFILE").unwrap_or_default())
            .join("AppData/Local/Vice City Save Vault/config.json");
    }
    #[cfg(not(windows))]
    {
        let base = std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))
            .unwrap_or_else(std::env::temp_dir);
        base.join("vice-city-save-vault").join("config.json")
    }
}
pub fn acquire_lock(path: &Path) -> Result<fs::File, ApiError> {
    use fs2::FileExt;
    let parent = path
        .parent()
        .ok_or_else(|| ApiError::bad("Invalid configuration location."))?;
    create_safe_dir(parent)?;
    check_dir(parent)?;
    let lock = path.with_file_name(format!(
        "{}.lock",
        path.file_name().unwrap_or_default().to_string_lossy()
    ));
    if let Ok(meta) = fs::symlink_metadata(&lock) {
        if !meta.is_file() || !ordinary(&meta) {
            return Err(ApiError::bad("Invalid local instance lock."));
        }
    }
    let file = OpenOptions::new()
        .create(true)
        .read(true)
        .write(true)
        .truncate(false)
        .open(lock)
        .map_err(|_| ApiError::bad("Could not open local instance lock."))?;
    FileExt::try_lock_exclusive(&file)
        .map_err(|_| ApiError::conflict("Save Vault is already running."))?;
    Ok(file)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn pending_review_is_provider_wide_and_clears_only_source() {
        let d = tempfile::tempdir().unwrap();
        let a = d.path().join("a").to_string_lossy().into_owned();
        let b = d.path().join("b").to_string_lossy().into_owned();
        let mut cfg = Config {
            save_dir: a.clone(),
            provider: "google".into(),
            sync_reviews: vec![
                Review {
                    provider: "google".into(),
                    binding: "a".repeat(32),
                    save_dir: a.clone(),
                },
                Review {
                    provider: "google".into(),
                    binding: "b".repeat(32),
                    save_dir: b.clone(),
                },
                Review {
                    provider: "yandex".into(),
                    binding: "a".repeat(32),
                    save_dir: a.clone(),
                },
            ],
            ..Config::default()
        };
        cfg = cfg.validate().unwrap();
        assert!(cfg.pending());
        cfg.save_dir = b;
        cfg.clear_reviews_for_selected_source();
        assert!(cfg.pending());
        assert_eq!(cfg.sync_reviews.len(), 2);
        let path = d.path().join("settings.json");
        save(&path, &cfg).unwrap();
        let mut cfg = load(&path).unwrap();
        assert!(cfg.pending());
        cfg.save_dir = a;
        cfg.clear_reviews_for_selected_source();
        assert!(!cfg.pending());
        cfg.provider = "yandex".into();
        assert!(cfg.pending());
    }
    #[test]
    fn legacy_pending_latch_migrates_and_internal_keys_are_never_public() {
        let d = tempfile::tempdir().unwrap();
        let path = d.path().join("settings.json");
        fs::write(&path,serde_json::to_vec(&serde_json::json!({"provider":"google",
            "saveDir":d.path().join("saves"),"syncReviewRequired":true,"reviewBinding":"a".repeat(32)})).unwrap()).unwrap();
        let cfg = load(&path).unwrap();
        assert!(cfg.pending());
        assert_eq!(cfg.sync_reviews.len(), 1);
        assert!(cfg.public_json().get("syncReviews").is_none());
        assert!(cfg.public_json().get("reviewBinding").is_none());
    }
    #[test]
    fn corrupt_and_unknown_settings_fail_closed() {
        let d = tempfile::tempdir().unwrap();
        let path = d.path().join("settings.json");
        for raw in [
            br#"{"watchEnabled":true,"watchEnabled":false}"#.as_slice(),
            br#"{"unknownSetting":1}"#.as_slice(),
            br#"{}junk"#.as_slice(),
        ] {
            fs::write(&path, raw).unwrap();
            assert!(load(&path).is_err());
            assert_eq!(fs::read(&path).unwrap(), raw);
        }
    }
}
