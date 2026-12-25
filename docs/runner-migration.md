# Runner migration (0.8.7 candidate)

## How to use
1. Keep the original runner and saves in place. Start the new runner once and create its own save profile if needed. Close all game runners and launchers.
2. In **Sync → Move between runners**, scan, choose the original and the destination, then check compatibility.
3. If all checks pass, explicitly confirm the copy. A verified source archive and a destination recovery snapshot are retained locally where applicable. The original source is not modified.
4. Test loading the new runner. Only after the copy, select the new profile in Settings for future manual synchronization.

| Adapter | Discovery | Migration / normal sync |
| --- | --- | --- |
| Vodka standard | Existing support, improved root evidence | Verified dedicated supported profile |
| Vodka RDNA | Documented registered roaming data root | Exact installed/configured runner + supported complete profile |
| LarpCity Community | Documented CNF-Larp-Community root | Exact installed/configured runner + supported complete profile |
| Vodka legacy / shared LARP | Identified separately | Backup only when path/layout supported; no shared-root migration |
| VIctory / Suspect family | Documented shared default root | Strict three-member preservation-only ZIP; direct migration blocked |

The current configured title image is not evidence of an original historical game version. Compatibility requires the supported local title build, exact save-container and profile identity, complete four-file native manifests, every SARC story payload authenticated under the supported title, and stable file/hash checks. An initialized destination with the same profile identity is required; runner storage is not copied, profile IDs are never rewritten, and version revisions are never renumbered. A newer overlapping revision blocks transfer.

Three-file VIctory-family containers can be preserved in a distinct verified local ZIP without adding or removing blob metadata. The preservation archive is intentionally not accepted by standard Vault import or cloud restore. Unknown/mismatched builds, ambiguous profiles, linked/custom data roots, missing target folders, and unproven storage/profile compatibility fail closed. For an exact verified RDNA or LarpCity profile, normal manual cloud/history restoration checks the encrypted staged archive and current destination under the supported title before applying; supported local statistics remain on-demand. Automatic game-exit watch stays limited to independently verified dedicated Vodka bindings. No universal cross-version conversion or actual game-load guarantee is claimed.

This guide describes 0.8.7 Preview. The previous 0.8.6 release remains available.
