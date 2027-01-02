# Runner migration

> 0.9.2 Preview compatibility guide. Conditional structural support is not a real in-game load/resave guarantee. The previous 0.9.0 Preview remains available.

## 0.9.2 runner review

- VODKA Continued 1.1.5 Stable and 1.1.6 Beta 2 use the same documented save root and launcher-counter schema as 1.1.4. Portable configuration takes precedence over the existing legacy F: configuration, then Roaming. The Windows launcher can put its core in `bin/`; that does not make `bin` the save root. Only explicitly verified paths and narrowly recognized non-routing graphics options are accepted.
- Americas Launcher 3.7.5 gives `RunnerInstallFolders` precedence over legacy fields. Conflicting or unsafe registrations remain blocked; never silently use an old installation. The current Original default is `LocalAppData/cnf`, not `CNF-Larp`. The latter can only be promoted with an explicit matching registration; CNF v2 `GameSave` is a different, unsupported write format.
- Tequila 2.0.0 is Native-only; player profiles are still separate from benchmark data. Americas-managed `tequila-n/data` is distinct from the old `tequila/runner/data` migration source.
- Suspect 3.3.1 still separates Classic and Native live data. MERLIN 0.0.7 retains the same live `saves` route. Backup libraries and caches are not live saves.
- Runner version is not a game-build fingerprint. No new game-build or arbitrary cross-profile write support is implied.

Sources: [VODKA saves](https://git.gtahub.st/ClemEsBot1/vodka-continued/src/tag/vodka-continued-1.1.5/launcher/src-tauri/SAVES.md), [Americas install paths](https://github.com/isaac-btw/AmericasLauncher/blob/v3.7.5/src/AmericasLauncher/Services/RunnerInstallPaths.cs), [Americas CNF storage resolver](https://github.com/isaac-btw/AmericasLauncher/blob/v3.7.5/src/AmericasLauncher/Services/RunnerStorage/RunnerStorageResolver.cs), [CNF v2 save format](https://github.com/isaac-btw/AmericasLauncher/blob/v3.7.5/src/AmericasLauncher/MainWindow.CnfV2Saves.cs), [Americas Tequila](https://github.com/isaac-btw/AmericasLauncher/blob/v3.7.5/src/AmericasLauncher/Services/TequilaService.cs), [Tequila 2.0.0](https://github.com/recompdev/tequila/releases/tag/v2.0.0), [Suspect 3.3.1](https://github.com/DKSus17/Suspect/releases/tag/v3.3.1), [MERLIN 0.0.7](https://github.com/neon-agi/merlin/blob/v0.0.7/crates/merlin-hle/src/runtime.rs).

## 0.9.1 local verification hotfix

A manually selected standalone VODKA Continued data folder outside the default catalog is accepted only when its exact ordinary launcher/core pair, declared data folder and title image independently match, with a complete verified native profile or initialized empty matching profile. A configured relocation can qualify only with a single matching VODKA registration and no conflicting or shared routing. Arbitrary similarly named folders, stale installs, conflicting registrations, alternate unverified formats, aliases and uninitialized profiles remain blocked. A blocked runner verification now provides a reason and a retry button that reads current state without uploading or restoring. Close the game before retrying. Do not reconnect the provider merely because a local profile was rejected. Existing fixed-root adapters retain their prior rules. The explicit standalone adapter does not extend the detailed game-statistics build/decoder allowlist; basic local and launcher metadata remain available when independently attributed.

## December runner update (0.9.0)

- **VODKA Continued 1.1.4 Stable:** Native and Legacy use the same configured data directory. Do not select or create another native save or import shader/cache data. While `vodka-native.exe` is running, restore is blocked. Where an exact standalone host, config and data root are bound, a valid v1 `playtime.json` in that launcher's config directory supplies a separately labelled local launcher time. It is not a story counter and is never added to another clock or written into saves.
- **Americas Launcher 3.6.9:** bounded discovery reads `VodkaContinuedDir`, `LmbDir` and `CnfCommunityFolder` in its normal LocalAppData config. A moved root requires an ordinary absolute installation, its expected executable marker and a matching title save tree; it is not automatically writable. Old, inaccessible, shared/junction and overlapping registrations are not promoted to current destinations. A portable Americas Launcher on an arbitrary disk is not located by a drive-wide scan. Backup ZIPs with same-second suffixes such as `-2.zip` are considered; their names never determine story progress.
- **recompdev/Tequila 0.8.2:** on supported registered roots, main shares the classic save, and up to eight registered players are distinguished by a bounded ID, not their nickname. Only actual registered `profiles/<id>/saves` appear as separate archival candidates. Benchmark, missing and unregistered profiles are not offered. Custom portable roots are not searched automatically.
- **Suspect 3.1.1:** standalone Classic uses `%LOCALAPPDATA%/Suspect/data/7952987A/saves`; standalone Native uses `%LOCALAPPDATA%/Suspect/native/home/data/7952987A/saves`. Americas-managed `suspect-classic`, `suspect-native`, `Suspect/classic` and `Suspect/native` data roots are examined separately. These are preservation candidates, not verified cross-renderer destinations. The launcher's local copy libraries are not live saves.
- **MERLIN 0.0.1:** recognize the default `C:/Games/MERLIN/runner/data/7952987A/saves` only with the ordinary `runner/bin/merlin.exe` marker. The benchmark fixture is not a save source. Other installation paths are not automatically discovered. MERLIN and the two earlier Tequila families are distinct.
- **No new direct-write formats:** freshly recognized families or player slots are available for inspection/archival backup only when their physical format is accepted. Self-contained cloud restore, profile matching, rollback and opt-in sync still use the existing checks. No live game or provider is needed for the synthetic verification suite.

[Tagged primary sources and release notes](release-notes-v0.9.0-preview.md).

## Automatic recovery and cloud restore on a fresh or reset PC

- Connect to the same cloud account, select the current runner's save root, and close the game and runner. The old runner is not required.
- The Recovery panel scans up to 24 fixed Americas Launcher backup ZIPs and orders valid copies by actual latest SARC story timestamp/revision, not by ZIP creation date. A user-selected ZIP can also be inspected. Direct provider downloads of verified older three-member or raw launcher archives are normalized in a private temporary copy; the original remote bytes remain unchanged on download.
- A compatible three-member source is automatically converted to the four-member layout by deriving only the existing manifest's two-blob count. The current supported runner, profile IDs and encrypted payload still have to pass preflight; restoring into an unverified three-member target or converting title build/profile identities is not implemented. No automatic push occurs.
- If the runner has already created exactly one ordinary account/GUID directory pair with no save files, the matching cloud archive can be restored directly, without creating a dummy story save. The profile IDs must match; unsafe directories, partial containers and unsupported builds are rejected.
- An empty profile cannot be uploaded as a backup. Pull never replaces the cloud copy. Check the last independent backup if local saves disappeared after a cleanup; shader cache is not game progress.
- This is a local-file restore verification, not a guarantee of game loading. Never overwrite another profile or delete existing progress to work around a blocked restore.

## How to use
1. Keep the original runner and saves in place. Start the new runner once and create its own save profile if needed. Close all game runners and launchers.
2. In **Sync → Move between runners**, scan, choose the original and the destination, then check compatibility.
3. If all checks pass, explicitly confirm the copy. A verified source archive and a destination recovery snapshot are retained locally where applicable. The original source is not modified.
4. Test loading the new runner. Only after the copy, select the new profile in Settings for future manual synchronization.

| Adapter | Discovery | Migration / normal sync |
| --- | --- | --- |
| Vodka standard | Existing support, improved root evidence | Verified dedicated supported profile |
| Vodka Continued (AmericasLauncher) | Documented LocalAppData/vodka-continued root | Exact continued core, configured default data and supported complete profile; manual sync only |
| Vodka Continued (standalone) | Existing Vodka or local Continued directory, or declared app.skuza.vodka roaming root | Exact core and launcher, explicit matching config and supported complete profile; manual sync only |
| Project Kovak family | Documented app.kovak roaming data | Read-only discovery; ordinary complete native archive may be preserved locally. No direct migration or cloud restore |
| Vodka RDNA | Documented registered roaming data root | Exact installed/configured runner + supported complete profile |
| LarpCity Community | Documented CNF-Larp-Community root | Exact installed/configured runner + supported complete profile |
| Vodka legacy / shared LARP | Identified separately | Backup only when path/layout supported; no shared-root migration |
| VIctory / Suspect family | Documented shared default root | Strict three-member preservation-only ZIP; direct migration blocked |

The current configured title image is not evidence of an original historical game version. Compatibility requires the supported local title build, exact save-container and profile identity, complete four-file native manifests, every SARC story payload authenticated under the supported title, and stable file/hash checks. An initialized destination with the same profile identity is required; runner storage is not copied, profile IDs are never rewritten, and version revisions are never renumbered. A newer overlapping revision blocks transfer.

Three-file VIctory-family containers can be preserved in a distinct verified local ZIP without adding or removing blob metadata. The preservation archive is not directly accepted by standard Vault import or cloud restore. The offline converter below provides a separately verified four-file archive. Unknown/mismatched builds, ambiguous profiles, linked/custom data roots, missing target folders, and unproven storage/profile compatibility fail closed. For an exact verified Continued, RDNA or LarpCity profile, normal manual cloud/history restoration checks the encrypted staged archive and current destination under the supported title before applying; supported local statistics remain on-demand. Automatic game-exit watch stays limited to independently verified dedicated Vodka bindings. No universal cross-version conversion or actual game-load guarantee is claimed.

This preview recognizes the renamed Continued game process and launcher as closed-game safety blockers. An in-place upgrade must never present the same progress as two independent profiles. An ordinary standalone Continued core outside LocalAppData is recognized only when the explicit roaming launcher configuration names it by the exact basename, a matching sibling Continued launcher exists, and the declared data directory is one of the known dedicated paths. A portable config takes precedence; missing or unsafe evidence never enables direct writes or the old watcher. Custom/linked roots, ambiguous configurations, different profile IDs, unsupported title hashes, and missing blob members remain blocked. If the launcher changed the runner executable in place, choose manual synchronization in setup; do not reuse the original Vodka automatic watcher.

Evidence (configuration/path facts independently implemented, not copied):
- [AmericasLauncher runner definitions](https://github.com/isaac-btw/AmericasLauncher/blob/main/src/AmericasLauncher/Data/runners.json) and [RunnerService](https://github.com/isaac-btw/AmericasLauncher/blob/main/src/AmericasLauncher/Services/RunnerService.cs) document Continued and Kovak roots.
- [Vodka Continued 1.1.1 documentation](https://git.gtahub.st/ClemEsBot1/vodka-continued) describes the renamed core/launcher and in-place updating with existing saves.
- [Standalone save locations](https://git.gtahub.st/ClemEsBot1/vodka-continued/src/branch/main/launcher/src-tauri/SAVES.md) and [launcher path configuration](https://git.gtahub.st/ClemEsBot1/vodka-continued/src/branch/main/launcher/src-tauri/src/config.rs) establish the explicit data/core/game fields. The application does not execute or download runners.

Previous releases 0.8.7 Preview and 0.8.6 Preview remain available for rollback.

## Expanded catalog and offline archive conversion (0.8.8 Preview)

Discovery checks fixed local paths and the explicitly bound Continued executable only; names are hints, not proof of a compatible runner. The additional roots include:

| Evidence class | Runners / paths | Permitted operation |
| --- | --- | --- |
| AmericasLauncher defaults | Darner, VIctory Bogdy, LMB, ReVIctory, CNF original/AMD, Gimzzy, MiniXS, TEQUILA, Coroq | Structural inspection and verified backup; only exact configured CNF original/AMD candidates may enter guarded direct restore |
| XSEmu declared runner directories | LARP, Gimzzy, Community, Community AMD, LARP AMD, Clancy, Vodka, RDNA, Continued, JAXE, LMB, SandBar, Darner, VIctory Lite, former XSEmu core | Structural inspection and verified backup only |
| Additional public catalog paths | JAXE, Clancy, JustCity, Leila, Kestrel Next, Mandy/Leonida, ReVive/VictoryX, Kelvaroq, DarlingLucia, Palmline, TEQUILA alternate, Vice-Tay, VILauncher | Reported candidates: detected only when supported profile layout is present, no authorization for direct writes |
| XSEmu standalone path references | Gimzzy roaming data, JAXE | Same conservative inspection |

The ZIP converter takes a previously verified Save Vault ZIP, even if the old runner and its local files no longer exist. It does not accept arbitrary ZIPs. Every file name, hash, size, manifest and paired payload must meet the existing native-format validation rules.

* 3 → 4 files: add only the manifest-derived little-endian count file `blobs` (two entries where the supported native manifest has exactly Save Game Data and Save Game Header). Save Vault records a separate verified archive in local history; explicitly publish to an empty selected cloud/local vault and restore to a compatible initialized four-file profile from another PC. Existing different cloud archives are not overwritten.
* 4 → 3 files: remove only the independently verified redundant count file, then export a separate verified preservation ZIP. Standard restore does **not** write this legacy archive to a live three-file runner.
* Game payload bytes, profile identity, revisions and original ZIP remain unchanged. No title-build conversion, rebinding, reconstruction or compatibility promise across different builds. The destination must create its matching profile once; direct restored content requires exact title, profile and staged-payload verification and closed game/runner process checks. Back up independently; real in-game loading is not verified by synthetic tests.

Primary evidence: [Vodka Continued layout implementation](https://git.gtahub.st/ClemEsBot1/vodka-continued/src/branch/main/crates/larp-hle/src/modules/xgamesave/layout.rs), [LMB native manifest layout](https://github.com/larp-more-better/larp-more-better/blob/main/crates/larp-hle/src/modules/xgamesave.rs), [AmericasLauncher save-source table](https://github.com/isaac-btw/AmericasLauncher/blob/main/src/AmericasLauncher/MainWindow.SaveBackup.cs) and service definitions. Supplementary reported-only evidence: [public save manager](https://github.com/derek114514/gta6-save-manager), [public format reference](https://github.com/Noamb15/gta6-save-to-anything). No external runner code or game resources are embedded.

### Two different Tequila projects

* **recompdev/tequila (0.7.x)**: the current Windows launcher uses app identifier `app.tequila.launcher`. Discover the fixed default roaming data location and the documented secondary `F:/UserData/tequila-launcher/data` route. The Classic and experimental Native renderers share the same save location. The author's launcher can also choose a configured path, a packaged game data directory, or a portable root; arbitrary overrides are not followed.
* **neon-agi/tequila (3.4.0, also 3.1.x)**: the author's installer defaults to `C:/Games/TEQUILA`; its runner's data lives under `runner/data`. Both projects' own runtime definitions place XGameSave data in `saves` beside `storage`; the latter is not copied. The known Americas managed path remains supported. The standalone default is inspected only when the expected `runner/bin/tequila.exe` exists. Custom install locations registered in HKCU's TEQUILA uninstall record and arbitrary portable folders are not yet discovered automatically.
* All three new routes are preservation candidates only. Validate complete profile layout and archived bytes; no direct restore, automatic watcher, or actual game-load guarantee for either Tequila branch. Close the Tequila runner and its launch/setup/benchmark tools before transfer. No benchmark or cache directory is scanned.

Evidence: [recompdev launcher app identifier](https://git.gtahub.st/github/recompdev--tequila/src/branch/main/launcher/src-tauri/tauri.conf.json), [launcher default selection](https://git.gtahub.st/github/recompdev--tequila/src/branch/main/launcher/src-tauri/src/main.rs), [data-directory precedence](https://git.gtahub.st/github/recompdev--tequila/src/branch/main/launcher/src-tauri/src/config.rs), [recompdev runtime save path](https://github.com/recompdev/tequila/blob/main/crates/larp-hle/src/runtime.rs), [neon-agi installer default](https://git.gtahub.st/github/neon-agi--tequila/src/branch/main/installer/main.rs), [neon-agi runtime save path](https://git.gtahub.st/github/neon-agi--tequila/src/branch/main/crates/tequila-hle/src/runtime.rs).
