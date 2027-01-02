//! Archive discovery hints for the two *different* AmericasLauncher Tequila
//! roots. These helpers neither establish ownership nor authorize any writes.
//! Sources: AmericasLauncher v3.7.5, Services/TequilaService.cs (Dir, DataDir,
//! PrepareFolder, PathEnvironment); recompdev/tequila v2.0.0, launcher/src-tauri/
//! src/saves.rs and native/crates/tequila-pc/src/player/profiles.rs.
use std::path::Path;

pub(crate) struct ManagedPath {
    /// Relative to LOCALAPPDATA, never relative to the current directory.
    pub(crate) relative: &'static str,
    pub(crate) id: &'static str,
    pub(crate) label: &'static str,
    pub(crate) evidence: &'static str,
}

// <root>/data/7952987A/saves is the main player's tree for both layouts.
// The launcher may be installed elsewhere. A path alone never proves that
// the default is the active installation, even when it contains real saves.
pub(crate) const NATIVE: ManagedPath = ManagedPath {
    relative: "tequila-n",
    id: "tequila-americas-native",
    label: "Tequila Native (AmericasLauncher)",
    evidence: "tequila_native_default",
};

// Keep the pre-existing adapter ID: a valid historical archive does not stop
// being a valid source. Americas copies this data on first migration; it does
// not move/delete it. Never fold two distinct trees together by label or age.
pub(crate) const LEGACY: ManagedPath = ManagedPath {
    relative: "tequila/runner",
    id: "tequila-americas",
    label: "Tequila (AmericasLauncher, legacy layout)",
    evidence: "tequila_legacy_layout",
};

/// Two ordinary-file checks at most, exclusively as a descriptive hint.
/// The legacy source may remain even when the native installation is absent;
/// it is not evidence that a migration actually ran or that a copy is stale.
pub(crate) fn managed_evidence(
    id: &str,
    root: &Path,
    ordinary_file: impl Fn(&Path) -> bool,
) -> Option<&'static str> {
    if id == LEGACY.id {
        return Some(LEGACY.evidence);
    }
    if id != NATIVE.id {
        return None;
    }
    Some(if ordinary_file(&root.join("tequila.exe"))
        && ordinary_file(&root.join("tequila-portable.txt"))
    {
        "tequila_native_portable_markers"
    } else {
        NATIVE.evidence
    })
}

pub(crate) const MAX_REGISTRY_BYTES: usize = 16 * 1024;
const MAX_REGISTRY_ROWS: usize = 8; // number of *valid unique* entries upstream accepts

/// Only explicitly registered player IDs, in registry order. Never guess a
/// folder, glob the disk, use a display name as a path or include "benchmark".
/// The caller checks ordinary ancestors and uses a bounded read of profiles.txt.
/// The implicit main player belongs to its own main row, not profiles/main.
pub(crate) fn registered_extra_players(bytes: &[u8]) -> Vec<String> {
    if bytes.len() > MAX_REGISTRY_BYTES {
        return Vec::new();
    }
    let Ok(registry) = std::str::from_utf8(bytes) else {
        return Vec::new();
    };
    let mut ids = Vec::new();
    for line in registry.lines() {
        let mut fields = line.splitn(3, '\t');
        let (Some(raw), Some(_colour), Some(name)) = (fields.next(), fields.next(), fields.next()) else {
            continue;
        };
        let id = raw.trim();
        let extra = id.strip_prefix('p').is_some_and(|tail| {
            (1..=3).contains(&tail.len()) && tail.bytes().all(|b| b.is_ascii_digit())
        });
        if (id == "main" || extra)
            && name.chars().any(|c| !c.is_control() && !c.is_whitespace())
            && !ids.contains(&id)
        {
            ids.push(id);
            if ids.len() == MAX_REGISTRY_ROWS {
                break;
            }
        }
    }
    ids.into_iter().filter(|id| *id != "main").map(str::to_owned).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    #[test]
    fn old_source_and_new_native_are_distinct_not_aliases() {
        let local = Path::new("synthetic-local");
        let title = "data/7952987A/saves";
        assert_ne!(local.join(NATIVE.relative).join(title), local.join(LEGACY.relative).join(title));
        assert_eq!(NATIVE.relative, "tequila-n");
        assert_eq!(LEGACY.id, "tequila-americas"); // existing archives keep the same ID
        assert_ne!(NATIVE.id, LEGACY.id);
        assert_ne!(NATIVE.label, LEGACY.label);
        assert_ne!(NATIVE.evidence, LEGACY.evidence);
        assert_eq!(managed_evidence(LEGACY.id, local, |_| panic!("no probe")), Some(LEGACY.evidence));
        assert_eq!(managed_evidence("merlin-default", local, |_| panic!("no probe")), None);
    }

    #[test]
    fn both_local_markers_are_only_install_hints() {
        let root = Path::new("synthetic-install");
        let exe = root.join("tequila.exe");
        let marker = root.join("tequila-portable.txt");
        for (engine, portable, expected) in [
            (false, false, NATIVE.evidence),
            (false, true, NATIVE.evidence),
            (true, false, NATIVE.evidence),
            (true, true, "tequila_native_portable_markers"),
        ] {
            let calls = Cell::new(0);
            let result = managed_evidence(NATIVE.id, root, |path| {
                calls.set(calls.get() + 1);
                assert!(path == exe || path == marker);
                (path == exe && engine) || (path == marker && portable)
            });
            assert_eq!(result, Some(expected));
            assert!(calls.get() <= 2);
        }
    }

    #[test]
    fn registry_is_positive_not_folder_enumeration() {
        let r = concat!(
            "main\t0\tPlayer 1\r\n",
            "benchmark\t1\tBench\n",
            "p2\\saves\t1\tX\np3/../z\t1\tY\nP2\t1\tZ\np٢\t1\tZ\n",
            "p4\t1\t \r\np5\tmissing-field\np1000\t1\tOther\n",
            "p2\t1\t../a display name, not a path\np2\t2\tDuplicate\n",
            "p999\t0\tИгрок\r\n"
        );
        assert_eq!(registered_extra_players(r.as_bytes()), ["p2", "p999"]);
    }

    #[test]
    fn bad_or_oversized_registry_returns_no_secondary_locations() {
        assert!(registered_extra_players(b"p2\t1\tX\n\xff").is_empty());
        let mut bytes = b"p2\t1\tX\n".to_vec();
        bytes.resize(MAX_REGISTRY_BYTES, b' ');
        assert_eq!(registered_extra_players(&bytes), ["p2"]);
        bytes.push(b' ');
        assert!(registered_extra_players(&bytes).is_empty());
        assert!(registered_extra_players(b"").is_empty());
    }

    #[test]
    fn bound_counts_main_but_not_invalid_or_duplicate_entries() {
        let players: String = (2..=11).map(|p| format!("p{p}\t0\tPlayer {p}\n")).collect();
        let input = format!("main\t0\tOne\nmain\t0\tDuplicate\nbenchmark\t2\tBench\n{players}");
        assert_eq!(registered_extra_players(input.as_bytes()), ["p2", "p3", "p4", "p5", "p6", "p7", "p8"]);
        // An imported list without "main" can have eight registered players.
        // We still do not add a separate profiles/main directory.
        assert_eq!(registered_extra_players(players.as_bytes()).len(), 8);
    }
}
