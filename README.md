# Vice City Save Vault

**Your saves. Your cloud. Your progress.**

A lightweight Windows utility for syncing compatible GTA VI save files and browsing local game statistics.

[**Download 0.9.2 Preview for Windows (.exe)**](https://github.com/FreemoV/gta-vi-save-vault/releases/download/0.9.2-preview/Vice-City-Save-Vault.exe) · [Release notes](https://github.com/FreemoV/gta-vi-save-vault/releases/tag/0.9.2-preview) · [0.9.1 Preview (previous build)](https://github.com/FreemoV/gta-vi-save-vault/releases/tag/0.9.1-preview) · [Русский](#по-русски)

![Cloud synchronization](docs/screenshots/sync.png)

## Features

- **Cloud sync:** Yandex Disk or local storage; Google Drive support is retained, but this 0.9.2 public preview does not bundle a fresh Google Desktop registration.
- **Restore on another PC:** explicit import into a compatible save folder, with conflict checks and recovery.
- **Runner migration:** discover registered runner save roots, verify compatible profiles and preserve original progress. The ZIP converter creates self-contained, validated archives without the old runner. [Compatibility guide](docs/runner-migration.md).
- **New runner layouts:** VODKA Continued 1.1.5 Native and Legacy share one save tree. Recognizes registered moved installations, separate Suspect Classic/Native saves, Tequila player profiles and MERLIN's default install. Discovery alone does not permit direct restore. [What's new](docs/release-notes-v0.9.2-preview.md).
- **Sync verification:** recognizes the documented `bin` core and safe graphics-only options in standalone VODKA Continued; stale/shared roots remain blocked. If local verification fails temporarily, retry without disconnecting the cloud provider or transferring anything. [Details](docs/release-notes-v0.9.2-preview.md).
- **Compact recovery:** only the latest found copy appears on the main screen; older copies remain available in a separate history dialog. No saves are deleted.
- **Game statistics:** 333 mapped metrics, progress, activities, character profiles, cash/stash/shared bank, relationship and fitness.
- **Portable:** one native Windows x64 EXE, Rust, automatic profile detection and optional after-exit sync.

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

## Compatibility and offline transfer

- Guarded direct migration / restore: dedicated Vodka, Vodka Continued (including a verified standalone launcher retaining existing data), Vodka-RDNA, LarpCity Community and CNF original/AMD. Every destination is conditional on a supported title build and matching profile plus verified payload. Not every installation of those runners qualifies.
- Discovery and verified archival backup only: additional Darner, VIctory-family, LMB, ReVIctory, Gimzzy, MiniXS, both Tequila families, Kovak, JAXE and other registered catalog roots. See [the full guide](docs/runner-migration.md). Detected does not mean direct restore is supported.
- ZIP converter: 3 → 4 container members adds only the verified manifest-derived count. Create a separate archive and explicitly publish to an empty selected vault. The source runner is not needed. 4 → 3 exports a separate preservation ZIP, not a direct live import.
- This public preview supports Yandex Disk and local storage. Google code remains present, but fresh Google sign-in is not configured in the downloadable EXE. Keep an independent backup; no real in-game cross-runner load/resave or cross-title-version compatibility guarantee.

## По-русски

**Vice City Save Vault** — нативная Windows x64 утилита для облачного переноса совместимых сохранений и просмотра локальной статистики.

[**Скачать 0.9.2 Preview (.exe)**](https://github.com/FreemoV/gta-vi-save-vault/releases/download/0.9.2-preview/Vice-City-Save-Vault.exe) · [0.9.1 для отката](https://github.com/FreemoV/gta-vi-save-vault/releases/tag/0.9.1-preview)

- Яндекс Диск и локальное хранилище. Код Google Drive сохранён, но новый вход Google в публичном EXE не настроен.
- Старый раннер не нужен для конвертации ранее сохранённого проверенного ZIP. 3 → 4 файла: только подтверждённый счётчик, без изменения игрового содержимого или профиля. Публикация отдельного архива в пустое хранилище; отличающийся облачный архив не заменяется.
- 4 → 3 файла: отдельный legacy ZIP, не автоматический импорт в раннер.
- Проверяемое прямое восстановление: выделенные Vodka, Vodka Continued, Vodka-RDNA, LarpCity Community, CNF original/AMD — только при совпадении профиля и поддерживаемой сборки и проверенном содержимом. На новом ПК один раз создайте соответствующий профиль в целевом раннере.
- На основном экране отображается только самая свежая найденная копия. Старые доступны отдельно и не удаляются.
- VODKA Continued 1.1.5: Native и Legacy используют один прогресс. Переехавшая установка не превращает старую папку в цель восстановления. Время лаунчера выводится отдельно от времени сюжета. Различаются профили Tequila, Classic/Native у Suspect и обычная установка MERLIN.
- Остальные обнаруженные раннеры (Darner, VIctory, LMB, Tequila и другие) — обнаружение и архивирование только при подтверждённой структуре. Не заявляется универсальная совместимость. [Полный список и ограничения](docs/runner-migration.md).

Перед переносом закройте игру и сохраните независимую резервную копию. Реальная загрузка и пересохранение в игре не подтверждены.

## Project

[Feedback & feature requests](https://github.com/FreemoV/gta-vi-save-vault/issues) · [Privacy](https://freemov.github.io/gta-vi-save-vault/privacy.html) · [Security](SECURITY.md) · [Build guide](docs/build.md) · [Verification](docs/release-notes-v0.9.2-preview.md)

Independent project. Not affiliated with Rockstar Games or Take-Two Interactive. Does not provide game downloads, game binaries or official GTA VI PC compatibility. Supported archive layout changes do not convert game builds or account identities.
