//! Native OAuth for the app-data-only Google Drive and Yandex Disk providers.
//! No URLs, codes, tokens or local paths leave this module via public status/error.
//! Google uses its registered desktop client and PKCE on a private loopback listener;
//! Yandex uses its official screen-code PKCE flow. Both use the system browser.
//! References: https://developers.google.com/identity/protocols/oauth2/native-app
//! https://yandex.ru/dev/id/doc/ru/codes/screen-code

use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use rand::{RngCore, rngs::OsRng};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::net::{Ipv4Addr, TcpListener, TcpStream};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use subtle::ConstantTimeEq;
use url::Url;
use zeroize::{Zeroize, Zeroizing};

pub const GOOGLE_ID: &str =
    "142937700528-df0gohof2le7ei66tefqlhuulgjkjie6.apps.googleusercontent.com";
pub const YANDEX_ID: &str = "7a96ff84dfe24cb9b96b49cd69bcc65d";
const GOOGLE_SCOPE: &str = "https://www.googleapis.com/auth/drive.appdata";
const YANDEX_SCOPE: &str = "cloud_api:disk.app_folder";
const GOOGLE_AUTH: &str = "https://accounts.google.com/o/oauth2/v2/auth";
const GOOGLE_TOKEN: &str = "https://oauth2.googleapis.com/token";
const GOOGLE_REVOKE: &str = "https://oauth2.googleapis.com/revoke";
const YANDEX_AUTH: &str = "https://oauth.yandex.ru/authorize";
const YANDEX_TOKEN: &str = "https://oauth.yandex.ru/token";
const YANDEX_REDIRECT: &str = "https://oauth.yandex.ru/verification_code";
const CALLBACK: &str = "/oauth2/callback";
const MAX_REPLY: usize = 64 * 1024;
const MAX_BLOB: usize = 128 * 1024;
const YANDEX_MAX_TTL: u64 = 10 * 366 * 24 * 60 * 60;
const GOOGLE_LINK_ERROR: &str = "Google linking did not complete. Check the browser and configured registration, then try again.";
const YANDEX_LINK_ERROR: &str =
    "Yandex linking did not complete. Request a new confirmation code in the browser.";

#[derive(Clone, Copy, Debug, thiserror::Error)]
#[error("{0}")]
pub struct OAuthError(&'static str);
type Result<T> = std::result::Result<T, OAuthError>;
fn fail<T>(message: &'static str) -> Result<T> {
    Err(OAuthError(message))
}
fn printable(value: &str, max: usize) -> bool {
    !value.is_empty() && value.len() <= max && value.bytes().all(|b| (33..=126).contains(&b))
}
fn google_id(value: &str) -> bool {
    value
        .strip_suffix(".apps.googleusercontent.com")
        .is_some_and(|p| {
            !p.is_empty()
                && p.len() <= 200
                && p.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
        })
}
fn yandex_id(value: &str) -> bool {
    value.len() == 32 && value.bytes().all(|b| b.is_ascii_hexdigit())
}
fn yandex_access(value: &str) -> bool {
    let v = value.trim_end_matches('=');
    !v.is_empty()
        && value.len() <= 8192
        && v.bytes().all(|b| {
            b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'~' | b'+' | b'/' | b'-')
        })
}
fn yandex_code(code: &str) -> bool {
    (code.len() == 7 && code.bytes().all(|b| b.is_ascii_digit()))
        || (code.len() == 16 && code.bytes().all(|b| b.is_ascii_alphanumeric()))
}
fn binding_ok(value: &str) -> bool {
    value.len() == 32
        && value
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}
fn random_bytes<const N: usize>() -> Result<[u8; N]> {
    let mut bytes = [0u8; N];
    OsRng
        .try_fill_bytes(&mut bytes)
        .map_err(|_| OAuthError("Secure random generator unavailable."))?;
    Ok(bytes)
}
fn random_binding() -> Result<String> {
    Ok(random_bytes::<16>()?
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect())
}
fn verifier() -> Result<Zeroizing<String>> {
    Ok(Zeroizing::new(
        URL_SAFE_NO_PAD.encode(random_bytes::<64>()?),
    ))
}
fn challenge(verifier: &str) -> String {
    URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()))
}
fn now_seconds() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}
fn expiry_iso(value: u64) -> Option<String> {
    chrono::DateTime::<chrono::Utc>::from_timestamp(i64::try_from(value).ok()?, 0)
        .map(|x| x.to_rfc3339_opts(chrono::SecondsFormat::Secs, true))
}
fn auth_url(base: &str, params: &[(&str, &str)]) -> Result<String> {
    Url::parse_with_params(base, params)
        .map(|p| p.into())
        .map_err(|_| OAuthError("Invalid OAuth registration."))
}
fn provider_valid(p: &str) -> bool {
    matches!(p, "google" | "yandex")
}

/// A shipped installed-app registration parameter is not a user's secret/token.
/// Official binary obtains it at build time; a normal source build has no value.
/// Google actually rejects this public Desktop client's exchange without the parameter.
/// Never print, commit, persist build logs of it or embed it in JS.
fn builtin_google() -> Option<GoogleRecord> {
    let secret = option_env!("VAULT_GOOGLE_DESKTOP_CLIENT_SECRET")?;
    if !printable(secret, 512) {
        return None;
    }
    Some(GoogleRecord {
        client_id: GOOGLE_ID.into(),
        client_secret: secret.into(),
        refresh_token: None,
        binding: None,
    })
}
fn builtin_yandex() -> YandexRecord {
    YandexRecord {
        client_id: YANDEX_ID.into(),
        access_token: None,
        issued: None,
        expires: None,
        binding: None,
    }
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct GoogleRecord {
    client_id: String,
    #[serde(default)]
    client_secret: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    refresh_token: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    binding: Option<String>,
}
impl Drop for GoogleRecord {
    fn drop(&mut self) {
        self.client_secret.zeroize();
        if let Some(t) = &mut self.refresh_token {
            t.zeroize();
        }
    }
}
impl GoogleRecord {
    fn registration_ok(&self) -> bool {
        google_id(&self.client_id) && printable(&self.client_secret, 512)
    }
    fn valid(&self) -> bool {
        self.registration_ok()
            && match (&self.refresh_token, &self.binding) {
                (None, None) => true,
                (Some(t), Some(b)) => printable(t, 4096) && binding_ok(b),
                _ => false,
            }
    }
    fn connected(&self) -> bool {
        self.valid() && self.refresh_token.is_some()
    }
    fn disconnected(&self) -> Self {
        Self {
            client_id: self.client_id.clone(),
            client_secret: self.client_secret.clone(),
            refresh_token: None,
            binding: None,
        }
    }
    fn builtin(&self) -> bool {
        builtin_google().is_some_and(|d| {
            d.client_id == self.client_id
                && bool::from(
                    d.client_secret
                        .as_bytes()
                        .ct_eq(self.client_secret.as_bytes()),
                )
        })
    }
    fn fields(&self) -> Vec<(&str, &str)> {
        vec![
            ("client_id", &self.client_id),
            ("client_secret", &self.client_secret),
        ]
    }
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct YandexRecord {
    client_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    access_token: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    issued: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    expires: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    binding: Option<String>,
}
impl Drop for YandexRecord {
    fn drop(&mut self) {
        if let Some(t) = &mut self.access_token {
            t.zeroize();
        }
    }
}
impl YandexRecord {
    fn valid(&self) -> bool {
        yandex_id(&self.client_id)
            && match (&self.access_token, self.issued, self.expires, &self.binding) {
                (None, None, None, None) => true,
                (Some(t), Some(i), Some(e), Some(b)) => {
                    yandex_access(t)
                        && binding_ok(b)
                        && e.checked_sub(i)
                            .is_some_and(|ttl| (1..=YANDEX_MAX_TTL).contains(&ttl))
                        && expiry_iso(e).is_some()
                }
                _ => false,
            }
    }
    fn disconnected(&self) -> Self {
        Self {
            client_id: self.client_id.clone(),
            access_token: None,
            issued: None,
            expires: None,
            binding: None,
        }
    }
}

#[derive(Deserialize)]
struct DesktopInstalled {
    client_id: String,
    client_secret: String,
    #[serde(default)]
    token_uri: Option<String>,
    #[serde(default)]
    auth_uri: Option<String>,
}
impl Drop for DesktopInstalled {
    fn drop(&mut self) {
        self.client_secret.zeroize();
    }
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DesktopJson {
    installed: DesktopInstalled,
}

fn desktop_registration(path: &Path) -> Result<GoogleRecord> {
    if path
        .extension()
        .and_then(|x| x.to_str())
        .is_none_or(|x| !x.eq_ignore_ascii_case("json"))
    {
        return fail("Choose the downloaded Desktop OAuth JSON file.");
    }
    let raw = Zeroizing::new(read_local(path, MAX_REPLY)?.ok_or(OAuthError(
        "Could not read the selected Desktop OAuth JSON.",
    ))?);
    let bytes = raw.strip_prefix(&[0xef, 0xbb, 0xbf]).unwrap_or(&raw);
    let parsed: DesktopJson = serde_json::from_slice(bytes).map_err(|_| {
        OAuthError("Choose Google OAuth client type Desktop app, not Web application.")
    })?;
    let i = &parsed.installed;
    if i.token_uri.as_deref().is_some_and(|x| x != GOOGLE_TOKEN)
        || i.auth_uri
            .as_deref()
            .is_some_and(|x| x != GOOGLE_AUTH && x != "https://accounts.google.com/o/oauth2/auth")
    {
        return fail("Registration does not identify official Google OAuth endpoints.");
    }
    let record = GoogleRecord {
        client_id: i.client_id.clone(),
        client_secret: i.client_secret.clone(),
        refresh_token: None,
        binding: None,
    };
    if !record.registration_ok() {
        return fail(
            "Choose a valid Google Desktop registration including the required client parameter.",
        );
    }
    Ok(record)
}

// Strict local paths. Reject UNC, device paths, traversal, junctions and links.
// Every existing ancestor must be an ordinary local directory. Windows opens
// reparse points without following and denies other processes delete/write access
// during the read; identity and link count are obtained from the opened handle.
fn local_path(path: &Path) -> bool {
    if !path.is_absolute()
        || path
            .components()
            .any(|c| matches!(c, Component::ParentDir | Component::CurDir))
    {
        return false;
    }
    #[cfg(windows)]
    {
        use std::path::Prefix;
        matches!(path.components().next(), Some(Component::Prefix(p)) if matches!(p.kind(), Prefix::Disk(_)))
    }
    #[cfg(not(windows))]
    {
        true
    }
}
fn is_reparse(meta: &fs::Metadata) -> bool {
    if meta.file_type().is_symlink() {
        return true;
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        meta.file_attributes() & 0x400 != 0
    }
    #[cfg(not(windows))]
    {
        false
    }
}
fn parents_ok(parent: &Path, create: bool) -> Result<bool> {
    if !local_path(parent) {
        return fail("The secure settings folder must be an ordinary local folder.");
    }
    let list: Vec<_> = parent.ancestors().collect();
    for p in list.into_iter().rev() {
        match fs::symlink_metadata(p) {
            Ok(m) if m.is_dir() && !is_reparse(&m) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound && !create => return Ok(false),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound && create => {
                match fs::create_dir(p) {
                    Ok(()) => {}
                    Err(x) if x.kind() == std::io::ErrorKind::AlreadyExists => {}
                    Err(_) => return fail("Could not create the protected settings folder."),
                }
                let m = fs::symlink_metadata(p)
                    .map_err(|_| OAuthError("Could not verify the protected settings folder."))?;
                if !m.is_dir() || is_reparse(&m) {
                    return fail("The secure settings folder must be an ordinary local folder.");
                }
            }
            _ => return fail("The secure settings folder must be an ordinary local folder."),
        }
    }
    Ok(true)
}
#[cfg(windows)]
fn unique_opened(file: &File, meta: &fs::Metadata) -> bool {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Storage::FileSystem::{
        BY_HANDLE_FILE_INFORMATION, GetFileInformationByHandle,
    };
    // SAFETY: this Windows POD contains only scalar fields; an all-zero instance is valid.
    let mut info: BY_HANDLE_FILE_INFORMATION = unsafe { std::mem::zeroed() };
    // SAFETY: file owns a live HANDLE and info is an initialized writable output struct.
    let result = unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) };
    result != 0
        && info.nNumberOfLinks == 1
        && info.dwFileAttributes & 0x400 == 0
        && (((u64::from(info.nFileSizeHigh)) << 32) | u64::from(info.nFileSizeLow)) == meta.len()
}
#[cfg(unix)]
fn unique_opened(_file: &File, meta: &fs::Metadata) -> bool {
    use std::os::unix::fs::MetadataExt;
    meta.nlink() == 1
}
#[cfg(not(any(windows, unix)))]
fn unique_opened(_file: &File, _meta: &fs::Metadata) -> bool {
    false
}

#[cfg(unix)]
fn same_identity(a: &fs::Metadata, b: &fs::Metadata) -> bool {
    use std::os::unix::fs::MetadataExt;
    a.ino() == b.ino() && a.dev() == b.dev()
}
#[cfg(not(unix))]
fn same_identity(a: &fs::Metadata, b: &fs::Metadata) -> bool {
    // Windows open handle also denies writes and deletion; verify reparse/link
    // count against handle and repeat parent/size/mtime checks.
    a.len() == b.len()
        && a.modified().ok() == b.modified().ok()
        && a.created().ok() == b.created().ok()
}
fn read_local(path: &Path, cap: usize) -> Result<Option<Vec<u8>>> {
    if !local_path(path) {
        return fail("Invalid protected local file.");
    }
    let parent = path
        .parent()
        .ok_or(OAuthError("Invalid protected local file."))?;
    if !parents_ok(parent, false)? {
        return Ok(None);
    }
    let before = match fs::symlink_metadata(path) {
        Ok(m) => m,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(_) => return fail("Could not open protected local file."),
    };
    if !before.is_file() || is_reparse(&before) || !(1..=cap as u64).contains(&before.len()) {
        return fail("Invalid protected local file.");
    }
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        // FILE_FLAG_OPEN_REPARSE_POINT, FILE_SHARE_READ only.
        options.custom_flags(0x00200000).share_mode(1);
    }
    let mut file = options
        .open(path)
        .map_err(|_| OAuthError("Could not open protected local file."))?;
    let opened = file
        .metadata()
        .map_err(|_| OAuthError("Could not verify protected local file."))?;
    if !opened.is_file()
        || is_reparse(&opened)
        || !unique_opened(&file, &opened)
        || !same_identity(&before, &opened)
        || opened.len() != before.len()
    {
        return fail("Protected local file changed during read.");
    }
    let mut raw = Vec::new();
    (&mut file)
        .take(cap as u64 + 1)
        .read_to_end(&mut raw)
        .map_err(|_| OAuthError("Could not read protected local file."))?;
    let final_meta = file
        .metadata()
        .map_err(|_| OAuthError("Could not verify protected local file."))?;
    let named = fs::symlink_metadata(path)
        .map_err(|_| OAuthError("Could not verify protected local file."))?;
    if !parents_ok(parent, false)?
        || is_reparse(&named)
        || !same_identity(&opened, &named)
        || !same_identity(&opened, &final_meta)
        || raw.len() != before.len() as usize
        || final_meta.len() != opened.len()
        || final_meta.modified().ok() != opened.modified().ok()
        || !unique_opened(&file, &final_meta)
    {
        raw.zeroize();
        return fail("Protected local file changed during read.");
    }
    Ok(Some(raw))
}
fn erase_local(path: &Path) -> Result<()> {
    // Refuse to remove special files or hardlinks; do not remove unrelated data.
    if read_local(path, MAX_BLOB)?.is_some() {
        fs::remove_file(path).map_err(|_| OAuthError("Could not erase protected credentials."))?;
    }
    Ok(())
}
fn atomic_local(path: &Path, bytes: &[u8]) -> Result<()> {
    if !local_path(path) || !(1..=MAX_BLOB).contains(&bytes.len()) {
        return fail("Invalid protected credential data.");
    }
    let parent = path
        .parent()
        .ok_or(OAuthError("Invalid protected local file."))?;
    parents_ok(parent, true)?;
    let _ = read_local(path, MAX_BLOB)?; // reject existing reparse/hardlink or oversized file
    let mut file = tempfile::Builder::new()
        .prefix(".oauth-")
        .tempfile_in(parent)
        .map_err(|_| OAuthError("Could not create a protected credential file."))?;
    file.write_all(bytes)
        .and_then(|_| file.as_file().sync_all())
        .map_err(|_| OAuthError("Could not write protected credentials."))?;
    if !parents_ok(parent, false)? {
        return fail("Protected settings folder disappeared.");
    }
    file.persist(path)
        .map_err(|_| OAuthError("Could not replace protected credential file."))?;
    Ok(())
}

/// In real builds encryption is Windows CurrentUser DPAPI, never machine scope.
trait Protector: Send + Sync {
    fn protect(&self, raw: &[u8]) -> Result<Vec<u8>>;
    fn unprotect(&self, raw: &[u8]) -> Result<Vec<u8>>;
}
struct Dpapi;
#[cfg(windows)]
fn dpapi(raw: &[u8], decrypt: bool) -> Result<Vec<u8>> {
    use windows_sys::Win32::Foundation::LocalFree;
    use windows_sys::Win32::Security::Cryptography::{
        CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData, CryptUnprotectData,
    };
    if !(1..=MAX_BLOB).contains(&raw.len()) {
        return fail("Invalid protected credential data.");
    }
    let mut input = Zeroizing::new(raw.to_vec());
    let source = CRYPT_INTEGER_BLOB {
        cbData: input.len() as u32,
        pbData: input.as_mut_ptr(),
    };
    let mut target = CRYPT_INTEGER_BLOB::default();
    // SAFETY: source references input's live bounded mutable allocation; target is
    // writable, optional arguments are null, and Win32 owns/allocates the result.
    let ok = unsafe {
        if decrypt {
            CryptUnprotectData(
                &source,
                std::ptr::null_mut(),
                std::ptr::null(),
                std::ptr::null(),
                std::ptr::null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut target,
            )
        } else {
            CryptProtectData(
                &source,
                std::ptr::null(),
                std::ptr::null(),
                std::ptr::null(),
                std::ptr::null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut target,
            )
        }
    };
    let output = if ok != 0
        && !target.pbData.is_null()
        && (1..=MAX_BLOB as u32).contains(&target.cbData)
    {
        // SAFETY: successful DPAPI returns a LocalAlloc buffer of cbData bytes.
        // Nonnull and size were checked above, and LocalFree happens after copying.
        Ok(unsafe { std::slice::from_raw_parts(target.pbData, target.cbData as usize) }.to_vec())
    } else {
        fail("Windows could not protect or unlock credentials.")
    };
    if ok != 0 && !target.pbData.is_null() {
        if (1..=MAX_BLOB as u32).contains(&target.cbData) {
            // SAFETY: the successful result buffer is still owned and writable.
            unsafe { std::slice::from_raw_parts_mut(target.pbData, target.cbData as usize) }
                .zeroize();
        }
        // SAFETY: this is the successful DPAPI result, allocated by LocalAlloc,
        // with no outstanding borrowed slices. Free it exactly once.
        unsafe {
            LocalFree(target.pbData.cast());
        }
    }
    output
}
#[cfg(not(windows))]
fn dpapi(_raw: &[u8], _decrypt: bool) -> Result<Vec<u8>> {
    fail("Secure cloud credential storage requires Windows.")
}
impl Protector for Dpapi {
    fn protect(&self, raw: &[u8]) -> Result<Vec<u8>> {
        dpapi(raw, false)
    }
    fn unprotect(&self, raw: &[u8]) -> Result<Vec<u8>> {
        dpapi(raw, true)
    }
}

struct Store {
    path: PathBuf,
    protector: Arc<dyn Protector>,
}
impl Store {
    fn load<T: serde::de::DeserializeOwned>(&self) -> Result<Option<T>> {
        let Some(raw) = read_local(&self.path, MAX_BLOB)? else {
            return Ok(None);
        };
        let plain = Zeroizing::new(self.protector.unprotect(&raw)?);
        if !(1..=MAX_BLOB).contains(&plain.len()) {
            return fail("Invalid protected credential data.");
        }
        serde_json::from_slice(&plain)
            .map(Some)
            .map_err(|_| OAuthError("Invalid protected credential data."))
    }
    fn save<T: Serialize>(&self, data: &T) -> Result<()> {
        let plain = Zeroizing::new(
            serde_json::to_vec(data)
                .map_err(|_| OAuthError("Invalid protected credential data."))?,
        );
        if !(1..=MAX_BLOB).contains(&plain.len()) {
            return fail("Invalid protected credential data.");
        }
        let bytes = self.protector.protect(&plain)?;
        atomic_local(&self.path, &bytes)
    }
    fn erase(&self) -> Result<()> {
        erase_local(&self.path)
    }
}

trait Transport: Send + Sync {
    fn post(&self, endpoint: &str, values: &[(&str, &str)]) -> Result<Value>;
}
struct HttpTransport;
impl Transport for HttpTransport {
    fn post(&self, endpoint: &str, values: &[(&str, &str)]) -> Result<Value> {
        if !matches!(endpoint, GOOGLE_TOKEN | GOOGLE_REVOKE | YANDEX_TOKEN) {
            return fail("Unexpected OAuth endpoint.");
        }
        // No proxies, redirects, or TLS downgrade; no network before an explicit
        // operation because construction itself does not connect to a provider.
        let client = reqwest::blocking::Client::builder()
            .https_only(true)
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(20))
            .build()
            .map_err(|_| OAuthError("OAuth transport unavailable."))?;
        let body = Zeroizing::new(
            url::form_urlencoded::Serializer::new(String::new())
                .extend_pairs(values.iter().copied())
                .finish(),
        );
        let res = client
            .post(endpoint)
            .header("Content-Type", "application/x-www-form-urlencoded")
            .header("Accept", "application/json")
            .body(body.as_str().to_owned())
            .send()
            .map_err(|_| {
                OAuthError("Authorization request failed. Check connectivity and registration.")
            })?;
        if !res.status().is_success() {
            return fail(
                "Authorization request was rejected. Check connectivity and registration.",
            );
        }
        let mut raw = Zeroizing::new(Vec::new());
        res.take(MAX_REPLY as u64 + 1)
            .read_to_end(&mut raw)
            .map_err(|_| OAuthError("Authorization response could not be read."))?;
        if raw.len() > MAX_REPLY {
            return fail("Authorization response too large.");
        }
        if endpoint == GOOGLE_REVOKE {
            return Ok(json!({}));
        }
        let doc: Value = serde_json::from_slice(&raw)
            .map_err(|_| OAuthError("Invalid authorization response."))?;
        if !doc.is_object() {
            return fail("Invalid authorization response.");
        }
        Ok(doc)
    }
}
// OAuth response strings may contain tokens or provider identifiers.
// Drop them without retaining plaintext in their owned String capacity.
fn clear_response(doc: &mut Value) {
    match doc {
        Value::String(s) => s.zeroize(),
        Value::Array(values) => values.iter_mut().for_each(clear_response),
        Value::Object(values) => values.values_mut().for_each(clear_response),
        _ => {}
    }
}
fn checked_scope(doc: &Value, scope: &str) -> bool {
    doc.get("scope").is_none_or(|s| {
        s.as_str().is_some_and(|s| {
            let set: std::collections::BTreeSet<_> = s.split_whitespace().collect();
            set.len() == 1 && set.contains(scope)
        })
    })
}
fn bearer(doc: &Value) -> bool {
    doc.get("token_type")
        .and_then(Value::as_str)
        .is_some_and(|t| t.eq_ignore_ascii_case("bearer"))
}
fn google_token_response(
    doc: &Value,
    link: bool,
) -> Result<(Zeroizing<String>, u64, Option<String>)> {
    if !bearer(doc) || !checked_scope(doc, GOOGLE_SCOPE) {
        return fail("Google granted an invalid token type or scope.");
    }
    let token = doc
        .get("access_token")
        .and_then(Value::as_str)
        .filter(|s| printable(s, 8192))
        .ok_or(OAuthError("Invalid Google access token."))?;
    let ttl = doc
        .get("expires_in")
        .and_then(Value::as_u64)
        .filter(|t| (1..=86400).contains(t))
        .ok_or(OAuthError("Invalid Google authorization lifetime."))?;
    let refresh = if link || doc.get("refresh_token").is_some() {
        Some(
            doc.get("refresh_token")
                .and_then(Value::as_str)
                .filter(|s| printable(s, 4096))
                .ok_or(OAuthError("Invalid Google refresh token."))?
                .to_owned(),
        )
    } else {
        None
    };
    Ok((Zeroizing::new(token.to_owned()), ttl, refresh))
}
fn yandex_token_response(doc: &Value) -> Result<(String, u64)> {
    if !bearer(doc) || !checked_scope(doc, YANDEX_SCOPE) {
        return fail("Yandex granted an invalid token type or scope.");
    }
    let token = doc
        .get("access_token")
        .and_then(Value::as_str)
        .filter(|s| yandex_access(s))
        .ok_or(OAuthError("Invalid Yandex access token."))?;
    let ttl = doc
        .get("expires_in")
        .and_then(Value::as_u64)
        .filter(|t| (1..=YANDEX_MAX_TTL).contains(t))
        .ok_or(OAuthError("Invalid Yandex authorization lifetime."))?;
    Ok((token.to_owned(), ttl))
}

struct GooglePending {
    cancel: Arc<AtomicBool>,
    generation: String,
}
struct YandexPending {
    verifier: Zeroizing<String>,
    deadline: Instant,
    generation: String,
}
struct State {
    google: Option<GoogleRecord>,
    google_pending: Option<GooglePending>,
    google_token: Option<Zeroizing<String>>,
    google_expiry: Option<Instant>,
    google_error: Option<&'static str>,
    yandex: Option<YandexRecord>,
    yandex_pending: Option<YandexPending>,
    yandex_expiry: Option<Instant>,
    yandex_error: Option<&'static str>,
}
impl State {
    fn expire_pending(&mut self) {
        if self
            .yandex_pending
            .as_ref()
            .is_some_and(|p| Instant::now() >= p.deadline)
        {
            self.yandex_pending = None;
            self.yandex_error =
                Some("The Yandex confirmation code expired. Start browser authorization again.");
        }
    }
    fn yandex_active(&self) -> bool {
        self.yandex.as_ref().is_some_and(|y| {
            y.valid() && y.access_token.is_some() && {
                let now = now_seconds();
                let i = y.issued.unwrap_or(u64::MAX);
                let e = y.expires.unwrap_or(0);
                i.saturating_sub(120) <= now
                    && now < e.saturating_sub(5)
                    && self.yandex_expiry.is_some_and(|t| {
                        t.saturating_duration_since(Instant::now()) > Duration::from_secs(5)
                    })
            }
        })
    }
    fn status(&mut self, p: &str) -> Value {
        match p {
            "google" => {
                let configured = self
                    .google
                    .as_ref()
                    .is_some_and(GoogleRecord::registration_ok);
                let registration = self
                    .google
                    .as_ref()
                    .filter(|x| x.registration_ok())
                    .map(|x| if x.builtin() { "builtin" } else { "custom" });
                json!({"provider":"google","configured":configured,"registration":registration,
                    "defaultAvailable":builtin_google().is_some(),
                    "connected":self.google.as_ref().is_some_and(GoogleRecord::connected),
                    "pending":self.google_pending.is_some(),"error":self.google_error})
            }
            "yandex" => {
                self.expire_pending();
                let active = self.yandex_active();
                let registration = self.yandex.as_ref().map(|x| {
                    if x.client_id == YANDEX_ID {
                        "builtin"
                    } else {
                        "custom"
                    }
                });
                json!({"provider":"yandex","configured":self.yandex.as_ref().is_some_and(|x|yandex_id(&x.client_id)),
                    "registration":registration,"defaultAvailable":true,"connected":active,
                    "pending":self.yandex_pending.is_some(),"needsCode":self.yandex_pending.is_some(),
                    "reauthRequired":self.yandex.as_ref().is_some_and(|y|y.access_token.is_some()) && !active,
                    "expiresAt":self.yandex.as_ref().and_then(|y|y.expires).and_then(expiry_iso),
                    "remoteRevocationSupported":false,"error":self.yandex_error})
            }
            _ => json!({"provider":"local","configured":false,"connected":false,"pending":false}),
        }
    }
    fn cancel(&mut self, p: &str) {
        if p == "google" {
            if let Some(g) = self.google_pending.take() {
                g.cancel.store(true, Ordering::Release);
            }
        } else if p == "yandex" {
            self.yandex_pending = None;
        }
    }
}

type BrowserOpener = Arc<dyn Fn(&str) -> bool + Send + Sync>;
struct Services {
    google_store: Store,
    yandex_store: Store,
    transport: Arc<dyn Transport>,
    open: BrowserOpener,
    google_timeout: Duration,
    yandex_timeout: Duration,
}
#[derive(Clone)]
pub struct OAuthManager {
    state: Arc<Mutex<State>>,
    services: Arc<Services>,
}
impl OAuthManager {
    pub fn new(parent: &Path) -> Self {
        Self::with_services(
            parent,
            Arc::new(Dpapi),
            Arc::new(HttpTransport),
            Arc::new(|uri| open::that(uri).is_ok()),
            Duration::from_secs(300),
            Duration::from_secs(600),
        )
    }
    fn with_services(
        parent: &Path,
        protector: Arc<dyn Protector>,
        transport: Arc<dyn Transport>,
        open: BrowserOpener,
        google_timeout: Duration,
        yandex_timeout: Duration,
    ) -> Self {
        let google_store = Store {
            path: parent.join("google-oauth.dat"),
            protector: protector.clone(),
        };
        let yandex_store = Store {
            path: parent.join("yandex-oauth.dat"),
            protector,
        };
        let (google, google_error) = match google_store.load::<GoogleRecord>() {
            Ok(Some(x)) if x.valid() => (Some(x), None),
            Ok(None) => (builtin_google(), None),
            _ => (
                None,
                Some(
                    "Could not unlock stored Google credentials. Configure the registration again if necessary.",
                ),
            ),
        };
        let (yandex, yandex_error) = match yandex_store.load::<YandexRecord>() {
            Ok(Some(x)) if x.valid() => (Some(x), None),
            Ok(None) => (Some(builtin_yandex()), None),
            _ => (
                None,
                Some(
                    "Could not unlock stored Yandex credentials. Reconfigure the public application ID.",
                ),
            ),
        };
        let yandex_expiry = yandex.as_ref().and_then(|x| x.expires).and_then(|t| {
            Instant::now().checked_add(Duration::from_secs(
                t.saturating_sub(now_seconds()).min(YANDEX_MAX_TTL),
            ))
        });
        let state = State {
            google,
            google_pending: None,
            google_token: None,
            google_expiry: None,
            google_error,
            yandex,
            yandex_pending: None,
            yandex_expiry,
            yandex_error,
        };
        Self {
            state: Arc::new(Mutex::new(state)),
            services: Arc::new(Services {
                google_store,
                yandex_store,
                transport,
                open,
                google_timeout,
                yandex_timeout,
            }),
        }
    }
    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|p| p.into_inner())
    }
    pub fn status(&self, provider: &str) -> Value {
        self.lock().status(provider)
    }
    pub fn binding(&self, provider: &str) -> Option<String> {
        let state = self.lock();
        match provider {
            "google" => state
                .google
                .as_ref()
                .filter(|x| x.connected())
                .and_then(|x| x.binding.clone()),
            "yandex" if state.yandex_active() => {
                state.yandex.as_ref().and_then(|x| x.binding.clone())
            }
            _ => None,
        }
    }
    fn set_google(&self, data: GoogleRecord) -> Result<Value> {
        let mut state = self.lock();
        if !data.registration_ok() {
            return fail("Invalid Google Desktop registration.");
        }
        if state.google_pending.is_some()
            || state.google.as_ref().is_some_and(GoogleRecord::connected)
        {
            return fail("Disconnect Google authorization before changing registration.");
        }
        self.services.google_store.save(&data)?;
        state.google = Some(data);
        state.google_error = None;
        Ok(state.status("google"))
    }
    pub fn configure_google(&self, path: &Path) -> Result<Value> {
        self.set_google(desktop_registration(path)?)
    }
    pub fn configure_yandex(&self, id: &str) -> Result<Value> {
        if !yandex_id(id) {
            return fail(
                "Enter the public Yandex application Client ID, not a token, secret or password.",
            );
        }
        let mut state = self.lock();
        state.expire_pending();
        if state.yandex_pending.is_some() || state.yandex_active() {
            return fail("Disconnect Yandex authorization before changing registration.");
        }
        let data = YandexRecord {
            client_id: id.to_ascii_lowercase(),
            access_token: None,
            issued: None,
            expires: None,
            binding: None,
        };
        self.services.yandex_store.save(&data)?;
        state.yandex = Some(data);
        state.yandex_expiry = None;
        state.yandex_error = None;
        Ok(state.status("yandex"))
    }
    pub fn use_default(&self, p: &str) -> Result<Value> {
        match p {
            "google" => self.set_google(builtin_google().ok_or(OAuthError(
                "No built-in Google registration is available in this build.",
            ))?),
            "yandex" => self.configure_yandex(YANDEX_ID),
            _ => fail("Unknown cloud provider."),
        }
    }
    pub fn start(&self, p: &str) -> Result<Value> {
        match p {
            "google" => self.start_google(),
            "yandex" => self.start_yandex(),
            _ => fail("Unknown cloud provider."),
        }
    }
    fn start_google(&self) -> Result<Value> {
        let (listener, record, verifier, state_token, redirect, generation, cancel, url) = {
            let mut s = self.lock();
            if s.google_pending.is_some() {
                return fail("Google authorization is already awaiting a browser response.");
            }
            let record = s
                .google
                .as_ref()
                .filter(|g| g.registration_ok())
                .ok_or(OAuthError(
                    "Configure Google Desktop OAuth application registration first.",
                ))?
                .clone();
            if record.connected() {
                return fail("Google Drive is already linked. Disconnect it first.");
            }
            let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).map_err(|_| {
                OAuthError("Could not open Google authorization loopback listener.")
            })?;
            listener
                .set_nonblocking(true)
                .map_err(|_| OAuthError("Could not configure Google authorization listener."))?;
            let port = listener
                .local_addr()
                .map_err(|_| OAuthError("Could not verify Google authorization listener."))?
                .port();
            let redirect = format!("http://127.0.0.1:{port}{CALLBACK}");
            let verifier = verifier()?;
            let state_token = Zeroizing::new(URL_SAFE_NO_PAD.encode(random_bytes::<32>()?));
            let proof = challenge(&verifier);
            let url = auth_url(
                GOOGLE_AUTH,
                &[
                    ("client_id", &record.client_id),
                    ("redirect_uri", &redirect),
                    ("response_type", "code"),
                    ("scope", GOOGLE_SCOPE),
                    ("state", &state_token),
                    ("code_challenge", &proof),
                    ("code_challenge_method", "S256"),
                    ("access_type", "offline"),
                    ("prompt", "consent"),
                    ("include_granted_scopes", "false"),
                ],
            )?;
            let generation = random_binding()?;
            let cancel = Arc::new(AtomicBool::new(false));
            s.google_pending = Some(GooglePending {
                generation: generation.clone(),
                cancel: cancel.clone(),
            });
            s.google_error = None;
            (
                listener,
                record,
                verifier,
                state_token,
                redirect,
                generation,
                cancel,
                url,
            )
        };
        let owned = self.clone();
        let generation_clone = generation.clone();
        let cancel_clone = cancel.clone();
        if thread::Builder::new()
            .name("vault-google-oauth".into())
            .spawn(move || {
                owned.serve_google(
                    listener,
                    record,
                    verifier,
                    state_token,
                    redirect,
                    generation_clone,
                    cancel_clone,
                );
            })
            .is_err()
        {
            let mut s = self.lock();
            s.cancel("google");
            s.google_error = Some("Could not start Google browser authorization.");
            return fail("Could not start Google browser authorization.");
        }
        if !(self.services.open)(&url) {
            let mut s = self.lock();
            if s.google_pending
                .as_ref()
                .is_some_and(|p| p.generation == generation)
            {
                s.cancel("google");
                s.google_error = Some("Couldn't open the system browser. Try linking again.");
            }
        }
        Ok(self.status("google"))
    }
    #[allow(clippy::too_many_arguments)]
    fn serve_google(
        &self,
        listener: TcpListener,
        record: GoogleRecord,
        verifier: Zeroizing<String>,
        state_token: Zeroizing<String>,
        redirect: String,
        generation: String,
        cancel: Arc<AtomicBool>,
    ) {
        let exchange = (|| -> Result<(GoogleRecord, Zeroizing<String>, u64)> {
            let code = await_callback(
                listener,
                &state_token,
                &cancel,
                self.services.google_timeout,
            )?;
            if cancel.load(Ordering::Acquire) {
                return fail("Google authorization was canceled.");
            }
            let mut fields = record.fields();
            fields.extend([
                ("grant_type", "authorization_code"),
                ("code", &code),
                ("code_verifier", &verifier),
                ("redirect_uri", &redirect),
            ]);
            let mut doc = self.services.transport.post(GOOGLE_TOKEN, &fields)?;
            let parsed = google_token_response(&doc, true);
            clear_response(&mut doc);
            let (token, ttl, refresh) = parsed?;
            let mut data = record.clone();
            data.refresh_token = refresh;
            data.binding = Some(random_binding()?);
            Ok((data, token, ttl))
        })();
        let mut s = self.lock();
        let current = s
            .google_pending
            .as_ref()
            .is_some_and(|p| p.generation == generation)
            && !cancel.load(Ordering::Acquire);
        if !current {
            return;
        }
        s.google_pending = None;
        match exchange {
            Ok((record, token, ttl)) => {
                if self.services.google_store.save(&record).is_ok() {
                    s.google = Some(record);
                    s.google_token = Some(token);
                    s.google_expiry =
                        Instant::now().checked_add(Duration::from_secs(ttl.saturating_sub(60)));
                    s.google_error = None;
                } else {
                    s.google_error = Some(GOOGLE_LINK_ERROR);
                }
            }
            Err(_) => s.google_error = Some(GOOGLE_LINK_ERROR),
        }
    }
    fn start_yandex(&self) -> Result<Value> {
        let (url, generation) = {
            let mut s = self.lock();
            s.expire_pending();
            if s.yandex_pending.is_some() {
                return fail("Finish the current browser confirmation before starting again.");
            }
            if s.yandex_active() {
                return fail("Yandex Disk is already linked. Disconnect it first.");
            }
            let record = s
                .yandex
                .as_ref()
                .filter(|x| yandex_id(&x.client_id))
                .ok_or(OAuthError(
                    "Configure a registered public Yandex application ID first.",
                ))?
                .clone();
            if record.access_token.is_some() {
                let clear = record.disconnected();
                self.services.yandex_store.save(&clear)?;
                s.yandex = Some(clear);
                s.yandex_expiry = None;
            }
            let verifier = verifier()?;
            let proof = challenge(&verifier);
            let url = auth_url(
                YANDEX_AUTH,
                &[
                    ("client_id", &record.client_id),
                    ("redirect_uri", YANDEX_REDIRECT),
                    ("response_type", "code"),
                    ("scope", YANDEX_SCOPE),
                    ("force_confirm", "yes"),
                    ("code_challenge", &proof),
                    ("code_challenge_method", "S256"),
                ],
            )?;
            let generation = random_binding()?;
            s.yandex_pending = Some(YandexPending {
                verifier,
                deadline: Instant::now() + self.services.yandex_timeout,
                generation: generation.clone(),
            });
            s.yandex_error = None;
            (url, generation)
        };
        if !(self.services.open)(&url) {
            let mut s = self.lock();
            if s.yandex_pending
                .as_ref()
                .is_some_and(|p| p.generation == generation)
            {
                s.yandex_pending = None;
                s.yandex_error = Some("Couldn't open the system browser. Try linking again.");
            }
        }
        Ok(self.status("yandex"))
    }
    pub fn finish_yandex(&self, code: &str) -> Result<Value> {
        if !yandex_code(code) {
            return fail(
                "Enter only the short confirmation code displayed by Yandex in the browser, never a token or password.",
            );
        }
        let mut s = self.lock();
        s.expire_pending();
        let pending = s
            .yandex_pending
            .take()
            .ok_or(OAuthError("Start Yandex browser authorization first."))?;
        let outcome = (|| -> Result<(YandexRecord, u64)> {
            let record = s
                .yandex
                .as_ref()
                .ok_or(OAuthError("Configure Yandex app registration first."))?;
            let mut doc = self.services.transport.post(
                YANDEX_TOKEN,
                &[
                    ("grant_type", "authorization_code"),
                    ("client_id", &record.client_id),
                    ("code", code),
                    ("code_verifier", &pending.verifier),
                ],
            )?;
            let parsed = yandex_token_response(&doc);
            clear_response(&mut doc);
            let (token, ttl) = parsed?;
            let now = now_seconds();
            let mut data = record.disconnected();
            data.issued = Some(now);
            data.expires = Some(
                now.checked_add(ttl)
                    .ok_or(OAuthError("Invalid Yandex authorization lifetime."))?,
            );
            data.binding = Some(random_binding()?);
            data.access_token = Some(token);
            self.services.yandex_store.save(&data)?;
            Ok((data, ttl))
        })();
        match outcome {
            Ok((data, ttl)) => {
                s.yandex = Some(data);
                s.yandex_expiry = Instant::now().checked_add(Duration::from_secs(ttl));
                s.yandex_error = None;
                Ok(s.status("yandex"))
            }
            Err(_) => {
                s.yandex_error = Some(YANDEX_LINK_ERROR);
                fail(YANDEX_LINK_ERROR)
            }
        }
    }
    /// Backend-only. Never forward this value through an HTTP endpoint.
    pub fn access_token(&self, p: &str) -> Result<String> {
        let mut s = self.lock();
        match p {
            "yandex" => {
                if s.yandex_active() {
                    return Ok(s
                        .yandex
                        .as_ref()
                        .and_then(|record| record.access_token.clone())
                        .ok_or(OAuthError("Yandex authorization expired or is missing."))?);
                }
                s.yandex_error =
                    Some("Yandex authorization expired or is missing. Link again in the browser.");
                fail(
                    s.yandex_error
                        .unwrap_or("Yandex authorization unavailable."),
                )
            }
            "google" => {
                if !s.google.as_ref().is_some_and(GoogleRecord::connected) {
                    return fail("Link Google Drive in the browser first.");
                }
                if s.google_expiry.is_some_and(|t| Instant::now() < t) {
                    if let Some(token) = &s.google_token {
                        return Ok(token.as_str().to_owned());
                    }
                }
                let outcome = (|| -> Result<(Zeroizing<String>, u64, Option<GoogleRecord>)> {
                    let original = s
                        .google
                        .as_ref()
                        .ok_or(OAuthError("Link Google Drive in the browser first."))?;
                    let mut fields = original.fields();
                    fields.extend([
                        ("grant_type", "refresh_token"),
                        (
                            "refresh_token",
                            original
                                .refresh_token
                                .as_deref()
                                .ok_or(OAuthError("Google refresh authorization is missing."))?,
                        ),
                    ]);
                    let mut doc = self.services.transport.post(GOOGLE_TOKEN, &fields)?;
                    let parsed = google_token_response(&doc, false);
                    clear_response(&mut doc);
                    let (token, ttl, refresh) = parsed?;
                    let updated = if let Some(refresh) = refresh {
                        if original.refresh_token.as_deref() != Some(refresh.as_str()) {
                            let mut updated = original.clone();
                            updated.refresh_token = Some(refresh);
                            self.services.google_store.save(&updated)?;
                            Some(updated)
                        } else {
                            None
                        }
                    } else {
                        None
                    };
                    Ok((token, ttl, updated))
                })();
                match outcome {
                    Ok((token, ttl, updated)) => {
                        let ret = token.as_str().to_owned();
                        s.google_token = Some(token);
                        s.google_expiry =
                            Instant::now().checked_add(Duration::from_secs(ttl.saturating_sub(60)));
                        if let Some(u) = updated {
                            s.google = Some(u)
                        }
                        s.google_error = None;
                        Ok(ret)
                    }
                    Err(_) => {
                        s.google_token = None;
                        s.google_expiry = None;
                        s.google_error = Some(
                            "Couldn't refresh Google access. Check connectivity or disconnect and link again.",
                        );
                        fail(
                            s.google_error
                                .unwrap_or("Google authorization unavailable."),
                        )
                    }
                }
            }
            _ => fail("Unknown cloud provider."),
        }
    }
    pub fn disconnect(&self, p: &str) -> Result<Value> {
        if !provider_valid(p) {
            return fail("Unknown cloud provider.");
        }
        let mut s = self.lock();
        s.cancel(p);
        match p {
            "google" => {
                let mut warning = None;
                if let Some(refresh) = s.google.as_ref().and_then(|d| d.refresh_token.as_deref()) {
                    if self
                        .services
                        .transport
                        .post(GOOGLE_REVOKE, &[("token", refresh)])
                        .is_err()
                    {
                        warning = Some(
                            "Local Google authorization removed; provider revocation could not be verified. Review account access in Google.",
                        );
                    }
                }
                s.google_token = None;
                s.google_expiry = None;
                if let Some(clear) = s.google.as_ref().map(GoogleRecord::disconnected) {
                    s.google = Some(clear.clone());
                    if self.services.google_store.save(&clear).is_err() {
                        if self.services.google_store.erase().is_err() {
                            s.google_error = Some(
                                "Disconnected in this session, but Windows would not erase the protected credential file. Review local permissions and Google account access.",
                            );
                            return fail(
                                s.google_error
                                    .unwrap_or("Google authorization unavailable."),
                            );
                        }
                        s.google = builtin_google();
                    }
                } else if self.services.google_store.erase().is_err() {
                    return fail("Could not erase protected Google credentials.");
                }
                s.google_error = warning;
            }
            "yandex" => {
                s.yandex_expiry = None;
                if let Some(clear) = s.yandex.as_ref().map(YandexRecord::disconnected) {
                    s.yandex = Some(clear.clone());
                    if self.services.yandex_store.save(&clear).is_err() {
                        if self.services.yandex_store.erase().is_err() {
                            s.yandex_error = Some(
                                "Disconnected in this session, but Windows would not erase the protected file. Review local permissions and Yandex ID account access.",
                            );
                            return fail(
                                s.yandex_error
                                    .unwrap_or("Yandex authorization unavailable."),
                            );
                        }
                        s.yandex = Some(builtin_yandex());
                    }
                } else if self.services.yandex_store.erase().is_err() {
                    return fail("Could not erase protected Yandex credentials.");
                }
                s.yandex_error = Some(
                    "Disconnected on this PC. To revoke account access completely, use Yandex ID data access settings.",
                );
            }
            _ => return fail("Unknown cloud provider."),
        }
        Ok(s.status(p))
    }
    pub fn cancel_pending(&self, p: &str) {
        self.lock().cancel(p);
    }
    /// Exit clears only in-memory authorization and pending state. No revocation
    /// on exit, startup, or ordinary provider switching.
    pub fn close(&self) {
        let mut s = self.lock();
        s.cancel("google");
        s.cancel("yandex");
        s.google_token = None;
        s.google_expiry = None;
    }
}

enum CallbackResult {
    Code(Zeroizing<String>),
    Denied,
}
fn parse_callback(
    head: &str,
    authority: &str,
    state: &str,
) -> std::result::Result<CallbackResult, u16> {
    let mut lines = head.split("\r\n");
    let parts: Vec<_> = lines.next().unwrap_or_default().split(' ').collect();
    if parts.len() != 3 || parts[0] != "GET" || !matches!(parts[2], "HTTP/1.1" | "HTTP/1.0") {
        return Err(400);
    }
    let target = parts[1];
    if target.len() > 8192
        || !target.starts_with('/')
        || target.starts_with("//")
        || target.contains('#')
    {
        return Err(400);
    }
    let mut host = None;
    for line in lines.take_while(|x| !x.is_empty()) {
        let Some((name, value)) = line.split_once(':') else {
            return Err(400);
        };
        if name.eq_ignore_ascii_case("Host") {
            if host.is_some() {
                return Err(403);
            }
            host = Some(value.trim());
        }
    }
    if host != Some(authority) {
        return Err(403);
    }
    let (path, query) = target.split_once('?').ok_or(404u16)?;
    if path != CALLBACK {
        return Err(404);
    }
    if query.is_empty()
        || query.split('&').count() > 12
        || query.split('&').any(|p| !p.contains('='))
    {
        return Err(400);
    }
    // Strict percent encoding: malformed escapes must not normalize into accepted fields.
    let bytes = query.as_bytes();
    for (i, &b) in bytes.iter().enumerate() {
        if b == b'%'
            && (i + 2 >= bytes.len()
                || !bytes[i + 1].is_ascii_hexdigit()
                || !bytes[i + 2].is_ascii_hexdigit())
        {
            return Err(400);
        }
    }
    let mut fields = std::collections::BTreeMap::new();
    for (k, v) in url::form_urlencoded::parse(bytes) {
        if fields.insert(k.into_owned(), v.into_owned()).is_some() {
            return Err(400);
        }
    }
    let s = fields.get("state").ok_or(403u16)?;
    if s.len() != state.len() || !bool::from(s.as_bytes().ct_eq(state.as_bytes())) {
        return Err(403);
    }
    match (fields.get("code"), fields.get("error")) {
        (Some(c), None) if printable(c, 4096) => {
            Ok(CallbackResult::Code(Zeroizing::new(c.clone())))
        }
        (None, Some(e)) if printable(e, 256) => Ok(CallbackResult::Denied),
        _ => Err(400),
    }
}
fn respond(stream: &mut TcpStream, status: u16) {
    let body = if status == 200 {
        "Return to Save Vault to finish linking. You may close this tab."
    } else {
        "This is not a valid Save Vault authorization response."
    };
    let reason = match status {
        200 => "OK",
        403 => "Forbidden",
        404 => "Not Found",
        _ => "Bad Request",
    };
    let reply = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Type: text/plain; charset=utf-8\r\nContent-Length: {}\r\nCache-Control: no-store\r\nReferrer-Policy: no-referrer\r\nContent-Security-Policy: default-src 'none'; frame-ancestors 'none'\r\nX-Frame-Options: DENY\r\nX-Content-Type-Options: nosniff\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    let _ = stream.write_all(reply.as_bytes());
}
fn await_callback(
    listener: TcpListener,
    state: &str,
    cancel: &AtomicBool,
    duration: Duration,
) -> Result<Zeroizing<String>> {
    let authority = format!(
        "127.0.0.1:{}",
        listener
            .local_addr()
            .map_err(|_| OAuthError("Invalid Google listener."))?
            .port()
    );
    let deadline = Instant::now() + duration;
    while !cancel.load(Ordering::Acquire) && Instant::now() < deadline {
        let (mut stream, peer) = match listener.accept() {
            Ok(v) => v,
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                thread::sleep(Duration::from_millis(50));
                continue;
            }
            Err(_) => return fail("Google browser callback unavailable."),
        };
        if peer.ip() != std::net::IpAddr::V4(Ipv4Addr::LOCALHOST) {
            continue;
        }
        let _ = stream.set_nonblocking(false);
        let _ = stream.set_read_timeout(Some(Duration::from_millis(500)));
        let _ = stream.set_write_timeout(Some(Duration::from_secs(1)));
        let mut raw = Zeroizing::new(Vec::new());
        let mut buf = Zeroizing::new([0u8; 1024]);
        let request_deadline = (Instant::now() + Duration::from_secs(3)).min(deadline);
        while raw.len() < 16384
            && Instant::now() < request_deadline
            && !cancel.load(Ordering::Acquire)
        {
            match stream.read(&mut buf[..]) {
                Ok(0) => break,
                Ok(n) => {
                    raw.extend_from_slice(&buf[..n]);
                    if raw.windows(4).any(|s| s == b"\r\n\r\n") {
                        break;
                    }
                }
                Err(e)
                    if matches!(
                        e.kind(),
                        std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                    ) =>
                {
                    continue;
                }
                Err(_) => break,
            }
        }
        let Some(end) = raw.windows(4).position(|s| s == b"\r\n\r\n") else {
            respond(&mut stream, 400);
            continue;
        };
        if raw.len() > 16384 {
            respond(&mut stream, 400);
            continue;
        }
        let result = std::str::from_utf8(&raw[..end])
            .map_err(|_| 400u16)
            .and_then(|head| parse_callback(head, &authority, state));
        if cancel.load(Ordering::Acquire) {
            return fail("Google authorization was canceled.");
        }
        match result {
            Ok(CallbackResult::Code(c)) => {
                respond(&mut stream, 200);
                return Ok(c);
            }
            Ok(CallbackResult::Denied) => {
                respond(&mut stream, 200);
                return fail("Google authorization was declined or interrupted.");
            }
            Err(s) => respond(&mut stream, s),
        }
    }
    fail("Google authorization timed out or was canceled. Start linking again.")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::VecDeque;

    // Never use this protector outside #[cfg(test)]. Production requires DPAPI.
    struct MemoryProtector;
    impl Protector for MemoryProtector {
        fn protect(&self, raw: &[u8]) -> Result<Vec<u8>> {
            let mut out = b"synthetic-protected-test:".to_vec();
            out.extend(raw.iter().map(|b| b ^ 0xA7));
            Ok(out)
        }
        fn unprotect(&self, raw: &[u8]) -> Result<Vec<u8>> {
            let raw = raw
                .strip_prefix(b"synthetic-protected-test:")
                .ok_or(OAuthError("Invalid test protection."))?;
            Ok(raw.iter().map(|b| b ^ 0xA7).collect())
        }
    }
    struct Fake {
        replies: Mutex<VecDeque<Result<Value>>>,
        calls: Mutex<Vec<(String, Vec<(String, String)>)>>,
    }
    impl Fake {
        fn new(replies: Vec<Result<Value>>) -> Arc<Self> {
            Arc::new(Self {
                replies: Mutex::new(replies.into()),
                calls: Mutex::new(Vec::new()),
            })
        }
    }
    impl Transport for Fake {
        fn post(&self, endpoint: &str, values: &[(&str, &str)]) -> Result<Value> {
            self.calls.lock().unwrap().push((
                endpoint.into(),
                values
                    .iter()
                    .map(|(k, v)| (k.to_string(), v.to_string()))
                    .collect(),
            ));
            self.replies
                .lock()
                .unwrap()
                .pop_front()
                .unwrap_or(Err(OAuthError("Unexpected synthetic request.")))
        }
    }
    fn google_response() -> Value {
        json!({"access_token":"synthetic-google-bearer", "refresh_token":"synthetic-refresh",
            "token_type":"Bearer","expires_in":3600,"scope":GOOGLE_SCOPE})
    }
    fn yandex_response() -> Value {
        json!({"access_token":"synthetic-yandex-access", "refresh_token":"DO-NOT-STORE",
            "token_type":"Bearer","expires_in":36200,"scope":YANDEX_SCOPE})
    }
    fn setup(
        replies: Vec<Result<Value>>,
    ) -> (
        tempfile::TempDir,
        OAuthManager,
        Arc<Fake>,
        Arc<Mutex<Vec<String>>>,
    ) {
        let dir = tempfile::tempdir().unwrap();
        let urls = Arc::new(Mutex::new(Vec::new()));
        let sink = urls.clone();
        let transport = Fake::new(replies);
        let auth = OAuthManager::with_services(
            dir.path(),
            Arc::new(MemoryProtector),
            transport.clone(),
            Arc::new(move |u| {
                sink.lock().unwrap().push(u.to_owned());
                true
            }),
            Duration::from_secs(3),
            Duration::from_secs(3),
        );
        (dir, auth, transport, urls)
    }
    fn desktop(dir: &Path) -> PathBuf {
        let file = dir.join("desktop.json");
        fs::write(&file,serde_json::to_vec(&json!({"installed":{"client_id":"test-app.apps.googleusercontent.com",
            "client_secret":"synthetic-app-parameter","token_uri":GOOGLE_TOKEN,"auth_uri":GOOGLE_AUTH}})).unwrap()).unwrap();
        file
    }
    fn params(uri: &str) -> std::collections::BTreeMap<String, String> {
        Url::parse(uri)
            .unwrap()
            .query_pairs()
            .into_owned()
            .collect()
    }
    fn callback(
        url: &str,
        state_override: Option<&str>,
        code: &str,
        host_override: Option<&str>,
        path_override: Option<&str>,
    ) -> String {
        let p = params(url);
        let redir = Url::parse(&p["redirect_uri"]).unwrap();
        let port = redir.port().unwrap();
        let host = format!("127.0.0.1:{port}");
        let mut stream = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        let request = format!(
            "GET {}?{} HTTP/1.1\r\nHost: {}\r\n\r\n",
            path_override.unwrap_or(CALLBACK),
            url::form_urlencoded::Serializer::new(String::new())
                .append_pair("state", state_override.unwrap_or(&p["state"]))
                .append_pair("code", code)
                .finish(),
            host_override.unwrap_or(&host)
        );
        stream.write_all(request.as_bytes()).unwrap();
        let mut response = String::new();
        stream.read_to_string(&mut response).unwrap();
        response
    }
    fn await_pending(auth: &OAuthManager, p: &str) {
        let limit = Instant::now() + Duration::from_secs(4);
        while auth.status(p)["pending"] == true && Instant::now() < limit {
            thread::sleep(Duration::from_millis(20))
        }
        assert_eq!(auth.status(p)["pending"], false);
    }
    #[test]
    fn fresh_state_no_files_no_network_no_secret() {
        let (_dir, auth, transport, urls) = setup(vec![]);
        assert!(transport.calls.lock().unwrap().is_empty());
        assert!(urls.lock().unwrap().is_empty());
        assert!(!auth.services.google_store.path.exists());
        assert!(!auth.services.yandex_store.path.exists());
        assert_eq!(auth.status("yandex")["registration"], "builtin");
        assert_eq!(
            auth.status("google")["configured"],
            builtin_google().is_some()
        );
        assert_eq!(auth.status("google")["connected"], false);
        assert!(auth.access_token("google").is_err());
        assert!(transport.calls.lock().unwrap().is_empty());
        auth.close();
    }
    #[test]
    fn google_pkce_callback_ignores_invalid_then_links_refreshes_and_revokes() {
        let refresh = json!({"access_token":"fresh-token","token_type":"Bearer","expires_in":3600,"scope":GOOGLE_SCOPE});
        let (dir, auth, transport, urls) =
            setup(vec![Ok(google_response()), Ok(refresh), Ok(json!({}))]);
        auth.configure_google(&desktop(dir.path())).unwrap();
        assert_eq!(auth.status("google")["registration"], "custom");
        auth.start("google").unwrap();
        let url = urls.lock().unwrap()[0].clone();
        let parsed = Url::parse(&url).unwrap();
        assert_eq!(parsed.host_str(), Some("accounts.google.com"));
        let p = params(&url);
        assert_eq!(p["scope"], GOOGLE_SCOPE);
        assert_eq!(p["code_challenge_method"], "S256");
        assert_eq!(p["include_granted_scopes"], "false");
        assert!(!url.contains("synthetic-app-parameter"));
        assert!(callback(&url, Some("incorrect"), "fake", None, None).starts_with("HTTP/1.1 403"));
        assert!(callback(&url, None, "fake", Some("localhost"), None).starts_with("HTTP/1.1 403"));
        assert!(callback(&url, None, "fake", None, Some("/other")).starts_with("HTTP/1.1 404"));
        assert!(transport.calls.lock().unwrap().is_empty());
        let reply = callback(&url, None, "synthetic-code", None, None);
        assert!(reply.starts_with("HTTP/1.1 200"));
        assert!(reply.contains("no-store"));
        assert!(!reply.contains("synthetic-code"));
        await_pending(&auth, "google");
        assert_eq!(auth.status("google")["connected"], true);
        let binding = auth.binding("google").unwrap();
        let status = auth.status("google").to_string();
        assert!(!status.contains("synthetic"));
        assert!(!status.contains(&binding));
        assert_eq!(
            auth.access_token("google").unwrap(),
            "synthetic-google-bearer"
        );
        {
            let calls = transport.calls.lock().unwrap();
            assert_eq!(calls.len(), 1);
            assert_eq!(calls[0].0, GOOGLE_TOKEN);
            let f: std::collections::BTreeMap<_, _> = calls[0].1.iter().cloned().collect();
            assert_eq!(f["client_secret"], "synthetic-app-parameter");
            assert_eq!(f["grant_type"], "authorization_code");
            assert_eq!(challenge(&f["code_verifier"]), p["code_challenge"]);
            assert_eq!(f["redirect_uri"], p["redirect_uri"]);
        }
        let bytes = fs::read(&auth.services.google_store.path).unwrap();
        assert!(!String::from_utf8_lossy(&bytes).contains("synthetic-refresh"));
        auth.close(); // don't revoke merely quitting
        assert_eq!(transport.calls.lock().unwrap().len(), 1);
        let reload = OAuthManager::with_services(
            dir.path(),
            Arc::new(MemoryProtector),
            transport.clone(),
            Arc::new(|_| true),
            Duration::from_secs(1),
            Duration::from_secs(1),
        );
        assert_eq!(reload.status("google")["connected"], true);
        assert_eq!(reload.binding("google").as_deref(), Some(binding.as_str()));
        assert_eq!(transport.calls.lock().unwrap().len(), 1); // no startup refresh
        assert_eq!(reload.access_token("google").unwrap(), "fresh-token");
        reload.disconnect("google").unwrap();
        assert_eq!(reload.status("google")["connected"], false);
        assert_eq!(reload.binding("google"), None);
        let calls = transport.calls.lock().unwrap();
        assert_eq!(calls.len(), 3);
        assert_eq!(calls[2].0, GOOGLE_REVOKE);
        let store: GoogleRecord = reload.services.google_store.load().unwrap().unwrap();
        assert!(store.refresh_token.is_none());
    }
    #[test]
    fn google_broader_scope_rejected_and_cancel_no_exchange() {
        let mut broad = google_response();
        broad["scope"] = json!(format!(
            "{GOOGLE_SCOPE} https://www.googleapis.com/auth/drive"
        ));
        let (dir, auth, transport, urls) = setup(vec![Ok(broad)]);
        auth.configure_google(&desktop(dir.path())).unwrap();
        auth.start("google").unwrap();
        let url = urls.lock().unwrap()[0].clone();
        let _ = callback(&url, None, "fake", None, None);
        await_pending(&auth, "google");
        assert_eq!(auth.status("google")["connected"], false);
        assert!(auth.status("google")["error"].as_str().is_some());
        auth.start("google").unwrap();
        auth.cancel_pending("google");
        assert_eq!(auth.status("google")["pending"], false);
        thread::sleep(Duration::from_millis(100));
        assert_eq!(transport.calls.lock().unwrap().len(), 1);
    }
    #[test]
    fn yandex_screen_code_and_expiry_and_local_disconnect() {
        let (dir, auth, transport, urls) = setup(vec![Ok(yandex_response())]);
        auth.start("yandex").unwrap();
        let opened = urls.lock().unwrap()[0].clone();
        let p = params(&opened);
        assert_eq!(p["scope"], YANDEX_SCOPE);
        assert_eq!(p["redirect_uri"], YANDEX_REDIRECT);
        assert_eq!(p["code_challenge_method"], "S256");
        assert_eq!(auth.status("yandex")["needsCode"], true);
        assert!(auth.finish_yandex("not_a_code_or_password").is_err());
        assert!(transport.calls.lock().unwrap().is_empty());
        auth.finish_yandex("1234567").unwrap();
        assert_eq!(auth.status("yandex")["connected"], true);
        assert_eq!(
            auth.access_token("yandex").unwrap(),
            "synthetic-yandex-access"
        );
        {
            let calls = transport.calls.lock().unwrap();
            assert_eq!(calls.len(), 1);
            assert_eq!(calls[0].0, YANDEX_TOKEN);
            let f: std::collections::BTreeMap<_, _> = calls[0].1.iter().cloned().collect();
            assert_eq!(challenge(&f["code_verifier"]), p["code_challenge"]);
            assert!(!f.contains_key("client_secret"));
        }
        assert!(
            !serde_json::to_string(&auth.status("yandex"))
                .unwrap()
                .contains("synthetic")
        );
        let binding = auth.binding("yandex").unwrap();
        let raw = fs::read(&auth.services.yandex_store.path).unwrap();
        let plain = MemoryProtector.unprotect(&raw).unwrap();
        assert!(!String::from_utf8_lossy(&plain).contains("DO-NOT-STORE"));
        let reload = OAuthManager::with_services(
            dir.path(),
            Arc::new(MemoryProtector),
            transport.clone(),
            Arc::new(|_| true),
            Duration::from_secs(1),
            Duration::from_secs(1),
        );
        assert_eq!(reload.binding("yandex"), Some(binding));
        reload.lock().yandex_expiry = Some(Instant::now());
        assert_eq!(reload.status("yandex")["reauthRequired"], true);
        assert!(reload.access_token("yandex").is_err());
        reload.disconnect("yandex").unwrap();
        assert_eq!(reload.status("yandex")["connected"], false);
        assert_eq!(reload.status("yandex")["remoteRevocationSupported"], false);
        assert_eq!(transport.calls.lock().unwrap().len(), 1);
    }
    #[test]
    fn yandex_code_single_use_and_scope_rejection() {
        let mut broad = yandex_response();
        broad["scope"] = json!("cloud_api:disk.app_folder cloud_api:disk.read");
        let (_dir, auth, transport, _urls) = setup(vec![Ok(broad)]);
        auth.start("yandex").unwrap();
        assert!(auth.finish_yandex("Abcdef1234567890").is_err());
        assert_eq!(auth.status("yandex")["pending"], false);
        assert!(auth.finish_yandex("Abcdef1234567890").is_err());
        assert_eq!(transport.calls.lock().unwrap().len(), 1);
        assert_eq!(auth.status("yandex")["connected"], false);
    }
    #[test]
    fn callback_rejects_duplicate_wrong_path_wrong_host_bad_escape_and_errors() {
        let state = "example-state";
        let authority = "127.0.0.1:1234";
        let req = |target: &str, extra: &str| {
            format!("GET {target} HTTP/1.1\r\nHost: {authority}\r\n{extra}")
        };
        assert!(
            parse_callback(
                &req("/oauth2/callback?state=example-state&code=a", ""),
                authority,
                state
            )
            .is_ok()
        );
        assert!(matches!(
            parse_callback(
                &req(
                    "/oauth2/callback?state=example-state&error=access_denied",
                    ""
                ),
                authority,
                state
            ),
            Ok(CallbackResult::Denied)
        ));
        for target in [
            "/oauth2/callback?state=example-state&state=example-state&code=a",
            "/oauth2/callback?state=example-state&code=a&error=denied",
            "/oauth2/callback?state=example-state&code=a&code=b",
            "/oauth2/callback?state=example-state&code=%XY",
            "//oauth2/callback?state=example-state&code=a",
            "/oauth2/callback/?state=example-state&code=a",
            "/oauth2/callback?state=example-state&code=",
            "/oauth2/callback?state=wrong&code=a",
        ] {
            assert!(parse_callback(&req(target, ""), authority, state).is_err());
        }
        assert!(
            parse_callback(
                &req(
                    "/oauth2/callback?state=example-state&code=a",
                    "Host: attacker"
                ),
                authority,
                state
            )
            .is_err()
        );
    }
    #[test]
    fn invalid_config_and_hardlink_rejected() {
        let (dir, auth, _, _) = setup(vec![]);
        let p = dir.path().join("bad.json");
        fs::write(&p,r#"{"installed":{"client_id":"test.apps.googleusercontent.com","client_secret":"x","token_uri":"https://attacker.invalid/"}}"#).unwrap();
        assert!(auth.configure_google(&p).is_err());
        fs::write(&p,r#"{"installed":{"client_id":"test.apps.googleusercontent.com","client_id":"other.apps.googleusercontent.com","client_secret":"x"}}"#).unwrap();
        assert!(auth.configure_google(&p).is_err());
        fs::write(
            &p,
            r#"{"web":{"client_id":"test.apps.googleusercontent.com","client_secret":"x"}}"#,
        )
        .unwrap();
        assert!(auth.configure_google(&p).is_err());
        let original = desktop(dir.path());
        let link = dir.path().join("hard.json");
        if fs::hard_link(&original, &link).is_ok() {
            assert!(auth.configure_google(&link).is_err());
        }
        assert!(auth.configure_yandex("not-a-public-id").is_err());
    }
    #[cfg(unix)]
    #[test]
    fn symbolic_links_rejected() {
        let (dir, auth, _, _) = setup(vec![]);
        let p = desktop(dir.path());
        let link = dir.path().join("link.json");
        std::os::unix::fs::symlink(&p, &link).unwrap();
        assert!(auth.configure_google(&link).is_err());
        let other = dir.path().join("other");
        fs::create_dir(&other).unwrap();
        let parent = dir.path().join("linked");
        std::os::unix::fs::symlink(&other, &parent).unwrap();
        assert!(read_local(&parent.join("absent.json"), MAX_REPLY).is_err());
    }
    #[test]
    fn strict_token_responses() {
        for ttl in [json!(0), json!(-1), json!(86401), json!("3600"), json!(1.5)] {
            let mut doc = google_response();
            doc["expires_in"] = ttl;
            assert!(google_token_response(&doc, true).is_err());
        }
        let mut doc = google_response();
        doc.as_object_mut().unwrap().remove("refresh_token");
        assert!(google_token_response(&doc, true).is_err());
        assert!(google_token_response(&doc, false).is_ok());
        let mut doc = yandex_response();
        doc["token_type"] = json!("wrong");
        assert!(yandex_token_response(&doc).is_err());
    }
    #[cfg(windows)]
    #[test]
    fn actual_dpapi_current_user_roundtrip() {
        let data = b"synthetic only DPAPI test";
        let p = Dpapi.protect(data).unwrap();
        assert_ne!(p, data);
        assert_eq!(Dpapi.unprotect(&p).unwrap(), data);
    }
}
