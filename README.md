# Vice City Save Vault

**Your saves. Your cloud. Your progress.**

A lightweight Windows utility for syncing compatible GTA VI save files and browsing local game statistics.

[**Download 0.8.7 Preview for Windows (.exe)**](https://github.com/FreemoV/gta-vi-save-vault/releases/download/0.8.7-preview/Vice-City-Save-Vault.exe) · [Release notes](https://github.com/FreemoV/gta-vi-save-vault/releases/tag/0.8.7-preview) · [0.8.6 Preview (previous build)](https://github.com/FreemoV/gta-vi-save-vault/releases/tag/0.8.6-preview) · [Русский](#по-русски)

![Cloud synchronization](docs/screenshots/sync.png)

## Features

- **Cloud sync:** Yandex Disk or local storage; Google Drive support is retained, but this 0.8.7 build does not bundle a fresh Google Desktop registration.
- **Restore on another PC:** explicit import into a compatible save folder, with conflict checks and recovery.
- **Runner migration:** discover Vodka, Vodka-RDNA, LarpCity Community and VIctory-family profiles, verify compatibility, and preserve the original progress. [Compatibility guide](docs/runner-migration.md).
- **Game statistics:** 333 mapped metrics, progress, activities, character profiles, cash/stash/shared bank, relationship and fitness.
- **Portable:** one native Windows x64 EXE, 10.18 MiB, Rust, automatic profile detection and optional after-exit sync.

## Screenshots

| Jason | Lucia |
| --- | --- |
| [![Jason's profile](docs/screenshots/jason.png)](docs/screenshots/jason.png) | [![Lucia's profile](docs/screenshots/lucia.png)](docs/screenshots/lucia.png) |
| **Activities** | **Attributes and temperament** |
| [![Activity categories](docs/screenshots/activity.png)](docs/screenshots/activity.png) | [![Fitness and temperament indicators](docs/screenshots/attributes.png)](docs/screenshots/attributes.png) |
| **Overall finances** | **Cloud sync** |
| [![Character wallets and shared bank](docs/screenshots/overview.png)](docs/screenshots/overview.png) | [![Cloud synchronization](docs/screenshots/sync.png)](docs/screenshots/sync.png) |

![Runner migration wizard](docs/screenshots/runner-migration.png)

*Screenshots show artificial demonstration data only. Portraits are original illustrations.*

## Quick start

1. Download and run the EXE (Windows x64, Microsoft Evergreen WebView2).
2. Confirm the detected compatible profile and choose storage.
3. Close the game and synchronize. On another PC, sign into the same supported provider and choose **Download and restore**. For a runner switch, use **Move between runners**.

> **Preview:** This 0.8.7 build supports Yandex Disk and local mode; fresh Google sign-in requires a separate official Desktop registration. The previous 0.8.6 Preview remains available. Direct runner transfer is conditional on authenticating compatible save content and matching profile identities. VIctory three-file containers are preservation-only; no universal conversion or actual game-load guarantee. Detailed statistics require a supported local ASAV v2 save and matching title build. Keep an independent backup and test on a copy.

## По-русски

**Vice City Save Vault** переносит совместимые сохранения между ПК через Google Drive, Яндекс Диск или локальную папку. Автопоиск сейвов, синхронизация, восстановление, статистика прохождения и персонажей.

[**Скачать 0.8.7 Preview (.exe)**](https://github.com/FreemoV/gta-vi-save-vault/releases/download/0.8.7-preview/Vice-City-Save-Vault.exe) — один файл, 10,18 МиБ. Windows x64, WebView2. Яндекс Диск и локальный режим; новый вход Google требует отдельной регистрации. [0.8.6 для отката](https://github.com/FreemoV/gta-vi-save-vault/releases/tag/0.8.6-preview). VIctory: отдельная защитная копия, без конвертации.

## Project

[Feedback & feature requests](https://github.com/FreemoV/gta-vi-save-vault/issues) · [Privacy](https://freemov.github.io/gta-vi-save-vault/privacy.html) · [Security](SECURITY.md) · [Build guide](docs/build.md) · [Verification](docs/release-notes-v0.8.7-preview.md)

Independent project. Not affiliated with Rockstar Games or Take-Two Interactive. Does not provide a game download, game binaries, save conversion or official GTA VI PC compatibility.
