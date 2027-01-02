//! Read-only interpretation of Americas Launcher 3.7.5 location registrations.
//! Sources: the v3.7.5 tag, RunnerInstallPaths, RunnerService,
//! RunnerLocationCatalog, and RunnerStorageResolver. No upstream code is used.
//! These are *installation* hints, not save folders, game identities, or write grants.
//! Do not enumerate paths taken from this map. The caller must independently verify a
//! known adapter, local volume, ordinary ancestors, executable and actual save tree.

use serde_json::{Map, Value};
use std::borrow::Cow;
use std::path::Path;

#[derive(Debug, Copy, Clone, PartialEq, Eq)]
pub(crate) enum InstallKind {
    Managed,
    Source,
    Release,
}

#[derive(Debug, Copy, Clone, PartialEq, Eq)]
pub(crate) enum InstallHint<'a> {
    /// There is no override for this key, nor a shared-root override.
    Default,
    /// A specific directory was named. Its existence and ownership are unverified.
    Folder(&'a Path),
    /// Malformed, ambiguous, unsupported, or outside this adapter's scope.
    /// Never fall back to the previous install or authorize a write in this state.
    Blocked,
}

impl InstallHint<'_> {
    /// A negative guard only. `false` does not prove a runner or allow synchronization.
    pub(crate) fn blocks_expected(self, expected: &Path) -> bool {
        match self {
            Self::Blocked => true,
            Self::Folder(p) => !crate::stats::same_path(p, expected),
            Self::Default => false,
        }
    }
}

// Bound work even for a hand-edited launcher config. Callers also cap config.json bytes.
const MAP_LIMIT: usize = 256;

fn lookup<'a>(map: &'a Map<String, Value>, key: &str) -> Result<Option<&'a Value>, ()> {
    let mut matching = map.iter().filter(|(k, _)| k.eq_ignore_ascii_case(key));
    let first = matching.next().map(|(_, v)| v);
    if matching.next().is_some() { Err(()) } else { Ok(first) }
}

// AppConfig property names are PascalCase (ConfigService uses default JSON options);
// only the inner install dictionary is OrdinalIgnoreCase. Do not silently adopt a
// misspelled or duplicated outer setting as an authoritative path.
fn property<'a>(cfg: &'a Value, key: &str) -> Result<Option<&'a Value>, ()> {
    let map = cfg.as_object().ok_or(())?;
    let unique = lookup(map, key)?;
    if unique.is_some() && !map.contains_key(key) { Err(()) } else { Ok(unique) }
}

fn registrations(cfg: &Value) -> Result<Option<&Map<String, Value>>, ()> {
    match property(cfg, "RunnerInstallFolders")? {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Object(m)) if m.len() <= MAP_LIMIT => Ok(Some(m)),
        _ => Err(()),
    }
}

fn folder(value: Option<&Value>) -> Result<Option<&Path>, ()> {
    let raw = match value {
        None | Some(Value::Null) => return Ok(None),
        Some(Value::String(s)) if s.trim().is_empty() => return Ok(None),
        Some(Value::String(s)) => s.as_str(),
        _ => return Err(()),
    };
    let path = Path::new(raw);
    if raw.len() > 4096 || raw.trim() != raw || !path.is_absolute() || path.parent().is_none()
        || raw.starts_with("//") || raw.starts_with(r"\\") || raw.contains(['%', '{', '}'])
        || raw.chars().any(|c| c.is_control() || matches!(c, '<' | '>' | '"' | '|' | '?' | '*'))
    {
        return Err(());
    }
    #[cfg(windows)]
    {
        use std::path::{Component, Prefix};
        if !matches!(path.components().next(), Some(Component::Prefix(p)) if matches!(p.kind(), Prefix::Disk(_))) {
            return Err(());
        }
    }
    #[cfg(not(windows))]
    if raw.contains(['\\', ':']) { return Err(()); }
    // Components() normalizes internal "."; look at raw segments to reject disguised
    // paths without resolving them. Drive prefix is the sole permitted colon.
    #[cfg(windows)]
    let segments = &raw[2..];
    #[cfg(not(windows))]
    let segments = raw;
    for seg in segments.split(['/', '\\']).filter(|s| !s.is_empty()) {
        if seg == "." || seg == ".." || seg.ends_with(['.', ' ']) || seg.contains(':')
            || device_name(seg)
        {
            return Err(());
        }
    }
    Ok(Some(path))
}

fn device_name(segment: &str) -> bool {
    let name = segment.split('.').next().unwrap_or("").trim_end().to_ascii_uppercase();
    matches!(name.as_str(), "CON" | "NUL" | "AUX" | "PRN" | "CONIN$" | "CONOUT$")
        || ["COM", "LPT"].iter().any(|p| name.strip_prefix(p).is_some_and(|n|
            matches!(n, "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³")))
}

fn valid_id(id: &str) -> bool {
    let b = id.as_bytes();
    !b.is_empty() && b.len() <= 64 && b[0].is_ascii_alphanumeric()
        && b.iter().all(|c| c.is_ascii_alphanumeric() || matches!(*c, b'_' | b'-'))
        && !id.eq_ignore_ascii_case("quickplay")
}

// The generic mode-specific registrations belong to a profile ID, while the managed
// variants use the unadorned runner/variant key. Vodka has an ordinary source build
// but a dedicated release; Continued has one dedicated directory for BOTH methods.
fn location_key(id: &str, kind: InstallKind) -> Option<(Cow<'_, str>, Option<&'static str>)> {
    use InstallKind::*;
    if !valid_id(id) { return None; }
    let low = id.to_ascii_lowercase();
    let package_only = matches!(low.as_str(), "lmb" | "cnf-community" | "cnf-original" | "cnf-amd"
        | "cnf-gimzzy" | "minixs" | "foxhound" | "darner" | "revictory" | "victory-bogdy"
        | "victory-bogdy-nvidia" | "suspect" | "coroq" | "wingvin" | "tequila");
    if kind != Managed && package_only { return None; }
    let managed = matches!(kind, Managed) || id.eq_ignore_ascii_case("vodka-continued")
        || (kind == Release && id.eq_ignore_ascii_case("vodka"));
    if !managed {
        let suffix = if kind == Source { "source" } else { "release" };
        return Some((Cow::Owned(format!("{id}:{suffix}")), None));
    }
    let legacy = match low.as_str() {
        "vodka-continued" => Some("VodkaContinuedDir"),
        "vodka" => Some("VodkaInstallDir"), // not VodkaRoot (separate data/cache location)
        "lmb" => Some("LmbDir"),
        "cnf-community" => Some("CnfCommunityFolder"),
        "cnf-original" => Some("CnfFolder"),
        "cnf-amd" => Some("CnfAmdFolder"),
        "foxhound" => Some("FoxHoundFolder"),
        "darner" => Some("DarnerFolder"),
        "revictory" => Some("ReVIctoryFolder"),
        "cnf-gimzzy" | "victory-bogdy" | "victory-bogdy-nvidia" | "suspect" | "coroq"
        | "wingvin" | "tequila" | "minixs" => None,
        _ => return None,
    };
    Some((Cow::Borrowed(id), legacy))
}

/// Interpret exactly one adapter-selected ID/method, without statting any path.
/// A valid explicit registration overrides a stale legacy field. A non-empty but
/// unsafe registration may be ignored by the GUI; the vault must instead fail closed.
pub(crate) fn install_folder<'a>(cfg: Option<&'a Value>, id: &str, kind: InstallKind) -> InstallHint<'a> {
    let Some((key, legacy)) = location_key(id, kind) else { return InstallHint::Blocked };
    let Some(cfg) = cfg else { return InstallHint::Default };
    let resolve = || -> Result<InstallHint<'a>, ()> {
        // MiniXS can run a linked directory instead of the configured package.
        if id.eq_ignore_ascii_case("minixs") && kind == InstallKind::Managed {
            match property(cfg, "MiniXsLinkedDir")? {
                None => {}
                Some(Value::String(s)) if s.is_empty() => {}
                _ => return Err(()),
            }
        }
        if let Some(map) = registrations(cfg)? {
            if let Some(path) = folder(lookup(map, &key)?)? { return Ok(InstallHint::Folder(path)); }
        }
        if let Some(field) = legacy {
            if let Some(path) = folder(property(cfg, field)?)? { return Ok(InstallHint::Folder(path)); }
        }
        // The legacy MiniXsFolder is a *parent*, not the install path. Never misidentify
        // it as the root or silently treat an overridden package as the local default.
        if id.eq_ignore_ascii_case("minixs") && kind == InstallKind::Managed
            && folder(property(cfg, "MiniXsFolder")?)?.is_some() { return Err(()); }
        // Shared roots can have a preferred layout *or* a pre-existing legacy layout.
        // Don't manufacture an active install by appending an ID to CustomRunnersDir.
        if folder(property(cfg, "CustomRunnersDir")?)?.is_some() { return Err(()); }
        Ok(InstallHint::Default)
    };
    resolve().unwrap_or(InstallHint::Blocked)
}

/// Detect another key claiming a known install directory, including a generic custom
/// source/release sharing a managed location. Refuse nonempty but malformed or
/// noncanonical foreign registrations as unresolved conflicts: the launcher
/// may normalize them to the same folder (e.g. an explicit trailing `/.`).
/// Only compare strings; never probe untrusted folders to resolve a conflict.
/// Does not replace physical identity/alias checks on corroborated roots.
pub(crate) fn conflicting_registration(cfg: Option<&Value>, id: &str, kind: InstallKind, expected: &Path) -> bool {
    let Some((own, _)) = location_key(id, kind) else { return true };
    let Some(cfg) = cfg else { return false };
    match registrations(cfg) {
        Ok(Some(map)) => lookup(map, &own).is_err() || map.iter().any(|(key, value)| {
            if key.eq_ignore_ascii_case(&own) { return false; }
            match folder(Some(value)) {
                Ok(Some(p)) => crate::stats::same_path(p, expected),
                Ok(None) => false,
                Err(()) => true,
            }
        }),
        Ok(None) => false,
        Err(()) => true,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use InstallHint::*;
    use InstallKind::*;

    fn base() -> &'static Path {
        #[cfg(windows)] { Path::new(r"C:\AmericasFixture") }
        #[cfg(not(windows))] { Path::new("/AmericasFixture") }
    }

    #[test]
    fn new_registration_wins_before_legacy_or_shared_even_if_they_are_stale() {
        let new = base().join("new");
        let old = base().join("old");
        let shared = base().join("shared");
        for (id, field) in [("vodka-continued", "VodkaContinuedDir"), ("vodka", "VodkaInstallDir"),
            ("lmb", "LmbDir"), ("cnf-original", "CnfFolder"), ("cnf-amd", "CnfAmdFolder"),
            ("cnf-community", "CnfCommunityFolder")] {
            let mut cfg = json!({"CustomRunnersDir":shared});
            cfg[field] = json!(old);
            assert_eq!(install_folder(Some(&cfg), id, Managed), Folder(&old));
            cfg["RunnerInstallFolders"] = json!({id.to_ascii_uppercase():new});
            assert_eq!(install_folder(Some(&cfg), id, Managed), Folder(&new));
            assert!(install_folder(Some(&cfg), id, Managed).blocks_expected(&old));
            assert!(!install_folder(Some(&cfg), id, Managed).blocks_expected(&new));
        }
    }

    #[test]
    fn source_and_release_are_distinct_except_for_continued() {
        let a = base().join("a"); let b = base().join("b"); let c = base().join("c");
        let cfg = json!({"RunnerInstallFolders":{
            "CUSTOM42:SOURCE":a, "custom42:Release":b, "custom42":c,
            "vodka":a, "vodka:source":b, "vodka:release":c,
            "vodka-continued":c, "vodka-continued:release":a, "vodka-continued:source":b
        }});
        assert_eq!(install_folder(Some(&cfg), "Custom42", Source), Folder(&a));
        assert_eq!(install_folder(Some(&cfg), "custom42", Release), Folder(&b));
        assert_eq!(install_folder(Some(&cfg), "custom42", Managed), Blocked);
        assert_eq!(install_folder(Some(&cfg), "lmb", Release), Blocked);
        assert_eq!(install_folder(Some(&cfg), "vodka", Release), Folder(&a));
        assert_eq!(install_folder(Some(&cfg), "vodka", Source), Folder(&b));
        for method in [Managed, Release, Source] {
            assert_eq!(install_folder(Some(&cfg), "VODKA-CONTINUED", method), Folder(&c));
        }
        assert_eq!(install_folder(Some(&cfg), "absent", Source), Default);
    }

    #[test]
    fn invalid_explicit_or_case_collisions_do_not_resurrect_stale_destinations() {
        let fallback = base().join("old");
        for raw in [json!("relative/path"), json!(42), json!([]), json!(base().join("..").join("elsewhere")),
            json!(format!("{}/./else",base().display())), json!(format!("{}/CON.txt",base().display())),
            json!(format!("{}/reserved.",base().display())), json!(format!("{}/x:ads",base().display())),
            json!(format!("{}/%HOME%/x",base().display())), json!("//server/share/x"),
            json!(r"\\?\C:\device"), json!("/"), json!(r"C:\")] {
            let cfg = json!({"RunnerInstallFolders":{"VoDkA":raw},"VodkaInstallDir":fallback});
            assert_eq!(install_folder(Some(&cfg), "vodka", Release), Blocked, "{raw}");
        }
        for cfg in [json!({"RunnerInstallFolders":{"LMB":fallback,"lmb":fallback}}),
            json!({"RunnerInstallFolders":[]}), json!({"runnerinstallfolders":{"lmb":fallback}}),
            json!({"RunnerInstallFolders":{}, "runnerInstallFolders":{}}), json!({"LmbDir":{}})] {
            assert_eq!(install_folder(Some(&cfg), "lmb", Managed), Blocked);
        }
    }

    #[test]
    fn no_follow_for_unknown_or_shared_locations_or_linked_minixs() {
        let path = base().join("registered-but-never-created");
        let cfg = json!({"RunnerInstallFolders":{"minixs":path}, "MiniXsLinkedDir":base().join("linked"),
            "CustomRunnersDir":base().join("shared")});
        assert_eq!(install_folder(Some(&cfg), "minixs", Managed), Blocked);
        let parent = json!({"MiniXsFolder":path});
        assert_eq!(install_folder(Some(&parent), "minixs", Managed), Blocked);
        let broken_link = json!({"RunnerInstallFolders":{"minixs":path}, "MiniXsLinkedDir":" "});
        assert_eq!(install_folder(Some(&broken_link), "minixs", Managed), Blocked);
        assert_eq!(install_folder(Some(&cfg), "coroq", Managed), Blocked);
        assert_eq!(install_folder(Some(&cfg), "custom3", Source), Blocked);
        for id in ["../other", "x:source", "asdf/release", "", "_hidden", "quickplay"] {
            assert_eq!(install_folder(Some(&cfg), id, Source), Blocked);
        }
        let unconfigured = json!({"RunnerInstallFolders":{"LMB":""}, "LmbDir":"  "});
        assert_eq!(install_folder(Some(&unconfigured), "lmb", Managed), Default);
        let uncreated = json!({"RunnerInstallFolders":{"LMB":path}});
        assert_eq!(install_folder(Some(&uncreated), "lmb", Managed), Folder(&path));
    }

    #[test]
    fn generic_foreign_claim_never_corroborates_managed_root() {
        let a = base().join("a"); let b = base().join("b");
        let cfg = json!({"RunnerInstallFolders":{"vodka-continued":a, "other:release":b}});
        assert!(!conflicting_registration(Some(&cfg), "vodka-continued", Managed, &a));
        assert!(conflicting_registration(Some(&cfg), "vodka-continued", Managed, &b));
        let same = json!({"RunnerInstallFolders":{"VODKA-CONTINUED":a,"other:source":a}});
        assert!(conflicting_registration(Some(&same), "vodka-continued", Source, &a));
    }

    #[test]
    fn unresolved_foreign_registration_never_permits_a_write_candidate() {
        let a = base().join("a");
        for raw in [json!(format!("{}/.", a.display())),
            json!(format!("{}/b/../a", base().display())),
            json!(format!("{} ", a.display())), json!("relative/path"),
            json!("//server/share/x"), json!(r"\\?\C:\device"),
            json!(true), json!(42), json!([]), json!({})] {
            let cfg = json!({"RunnerInstallFolders":{"vodka-continued":a,"Other:Release":raw}});
            assert!(conflicting_registration(Some(&cfg), "vodka-continued", Managed, &a),
                "unresolved foreign registration: {raw}");
            let explicit_only = json!({"RunnerInstallFolders":{"Other:Release":raw}});
            assert!(conflicting_registration(Some(&explicit_only), "vodka-continued", Managed, &a),
                "unresolved foreign registration without own declaration: {raw}");
        }
        for raw in [Value::Null, json!(""), json!("  "), json!(base().join("b"))] {
            let cfg = json!({"RunnerInstallFolders":{"vodka-continued":a,"Other:Release":raw}});
            assert!(!conflicting_registration(Some(&cfg), "vodka-continued", Managed, &a),
                "unconfigured or distinct foreign registration: {raw}");
        }
    }

    #[test]
    fn excessive_map_is_never_searched_or_truncated_to_a_partial_answer() {
        let mut map = Map::new();
        for n in 0..=MAP_LIMIT { map.insert(format!("slot{n}:source"), json!(base())); }
        let cfg = json!({"RunnerInstallFolders":map});
        assert_eq!(install_folder(Some(&cfg),"vodka",Managed),Blocked);
        assert!(conflicting_registration(Some(&cfg),"vodka",Managed,base()));
    }
}
