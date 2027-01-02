# Vice City Save Vault 0.9.2 Preview

## Synchronization and recovery

- Fix false VODKA Continued verification failures when the core is in the documented `bin` directory, the launcher config contains UTF-8 BOMs, or the only launch override is a recognized non-routing graphics option.
- Explain the specific verification failure in Russian and English. The app does not require reconnecting Yandex Disk just because a local runner profile is blocked.
- Show the newest verified recovery copy on the main screen. Older copies remain accessible in the separate history dialog; nothing is deleted.

## Runner layouts

- Review VODKA Continued 1.1.5 Stable and 1.1.6 Beta 2, Americas Launcher 3.7.5, Tequila 2.0.0, Suspect 3.3.1 and MERLIN 0.0.7 against their published source layouts.
- Respect Americas `RunnerInstallFolders` before legacy fields; do not promote stale, conflicting or unverified locations. Distinguish Tequila's Native managed directory from the legacy copy and exclude benchmark profiles. CNF v2 uses a different save format and is not authorized for direct writes.
- Preserve the existing save/build verification rules. New launcher versions do not establish a new game-build fingerprint or authorize arbitrary cross-profile writes.

## Before updating

Close the game and old Save Vault, keep an independent backup, then open the new executable. If Yandex is already connected on the same PC, check the selected profile before reconnecting. Use **Check versions** and inspect any specific verification message. No cloud or local saves are modified merely by opening the app or refreshing status.

This preview was tested on synthetic fixtures. A live Yandex transfer and an in-game load/resave on your PC are not verified. Google sign-in is not configured in the public preview. The [0.9.1 Preview](https://github.com/FreemoV/gta-vi-save-vault/releases/tag/0.9.1-preview) remains available for rollback.

See the [runner compatibility guide](runner-migration.md) for limitations and upstream sources.
