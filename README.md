# Vice City Save Vault

**Back up your own saves. Keep your progress yours.**

> **Rust 0.8.6-preview — public preview.** One native Windows x64 EXE, original game-inspired profile and relationship graphics, meaningful level indicators and redesigned personal finance panel with avatar rows. Retains verified statistics, separate cash/stash/shared bank and safe fresh-PC restore. Google brand verification is still pending; availability for new Google accounts is not guaranteed. Yandex Disk and local mode are alternatives.

[Project homepage](https://freemov.github.io/gta-vi-save-vault/) · [Privacy policy](https://freemov.github.io/gta-vi-save-vault/privacy.html) · [Feedback](https://github.com/FreemoV/gta-vi-save-vault/issues)

Vice City Save Vault is an independent utility for moving user-selected, compatible local save files between computers. It is not a game, game download, Rockstar service, or official GTA VI PC release. Rockstar lists PS5 and Xbox Series X|S on its [game page](https://www.rockstargames.com/VI/out-now). No game binaries, console-save conversion, proprietary keys, save writer, or game assets are included.

## Windows preview

- One portable Windows x64 executable, written in Rust. Assets are embedded, without Python, .NET bindings, an installer, a separately distributed renderer, or a background service.
- A native desktop window through Windows' existing Evergreen WebView2 Runtime; an optional system-browser fallback only after explicit user confirmation if the runtime is missing or fails. Normal launches use the Windows GUI subsystem without a console. Standard Windows 11 installations and most Windows 10 systems already have WebView2. The app does not download or install it. To restore native display, see the [Microsoft download page](https://developer.microsoft.com/en-us/microsoft-edge/webview2/).
- Official provider authorization opens the system browser rather than an embedded sign-in page. Google Drive requests application data only (`drive.appdata`), Yandex Disk requests the application folder only (`cloud_api:disk.app_folder`). Ordinary users should not need a developer registration.
- One verified current ZIP, local history optional and off by default, explicit pull with independent pre-pull recovery for changed existing saves, manual push by default. After-exit push is opt-in and may only run while the utility is open. Unknown or changed data must be reviewed.
- Local statistics are shown only on request, using recognized metadata and for an exactly supported local ASAV v2 save, a bounded authenticated read-only Rust decoder. Optional compatible user-selected JSON remains available under advanced Data Sources. Unknown quantities stay unknown; no external AI or cloud statistics processing.

### First run and existing configuration

1. Confirm the detected compatible profile or choose one manually; several incompatible profiles are never merged automatically.
2. Choose Google Drive, Yandex Disk, or the private local backup folder. Browser sign-in happens only when requested. Local storage needs no sign-in.
3. Choose manual synchronization or the verified after-exit option for an eligible single game profile, then Finish. In after-exit mode the utility waits for a verified running host when the game is not yet open; it does not launch the game, create a startup task or upload while setup is unfinished. Settings and the default local backup directory are committed only after Finish. Existing valid configurations should skip setup; explicitly reopening and cancelling setup retains committed settings. This update is designed to preserve an already-authorized provider, archive destination, synchronization baseline and review records instead of demanding a new login.

**Restoring on a new PC.** Install and prepare the compatible game/launcher first; the app must verify its installed host and existing documented title directory. An ordinary genuinely empty save root (or its missing final `saves` directory under the verified existing title parent) is offered separately as a restore-only target. Finish may create that sole missing leaf after a second verification and a closed-game check. No save files are written, no parent tree is created, and no progress is uploaded merely by staging or completing setup. Sign in to the same cloud provider/account on the new PC; review the verified cloud-only version and explicitly confirm restoring it while the game is closed. The new-target restore latch survives restart and prevents enabling automatic synchronization before an explicit verified transfer. Download retains original native profile/container identity and bytes; it does not rebind progress to a different account. Unknown contents, mixed/incompatible profiles and newer destination container versions are blocked, not automatically deleted or merged. If the launcher/title directory cannot be verified, prepare the game path and refresh setup instead of guessing a destination.

See the [current 0.8.6 verification](docs/release-notes-v0.8.6-preview.md) and [historical 0.8.5 verification](docs/release-notes-v0.8.5-preview.md), [finance provenance](docs/finance-provenance.md), [criminal profile provenance](docs/profile-provenance.md) and [metric provenance and bounds](docs/metric-provenance.md). The [0.8.4 checkpoint](docs/release-notes-v0.8.4-preview.md) is historical.

The first interface paint uses a lightweight local state snapshot. Full save and cloud verification happens separately on the synchronization screen or refresh; every upload/import still validates the current versions.

### Historical 0.8.3-preview checkpoint

The native desktop interface retains one compact, consistent shell for statistics, synchronization and settings, with an original Vice City-inspired visual concept and restrained transitions. The final statistics navigation provides a combined overview and two separate visible character avatars: a corroborated saved-active character is selectable, while an unverified-access character remains visible, disabled and explained by a tooltip. Official provider authorization remains an explicitly requested external browser flow; a missing native runtime uses the existing confirmed fallback rather than silently opening a browser.

When a recognized single game save profile is eligible, after-exit mode may wait and learn the verified host process before it starts a transfer. The host must be corroborated by the detected source and an ordinary canonical executable path. The app must observe a real running process, see two consecutive reliable absent observations, and re-check immediately before a transfer. An ambiguous observation, query failure, unknown host, or conflicted save is not permission to upload: the app waits or reports an error, and does not automatically retry uncertain cloud mutations. Manual mode remains available. No game process is launched by the utility.

Statistics are read locally on request. Authenticated detailed reading requires deliberate setup Finish; staged setup only permits the selected shallow observation. For the exactly supported ASAV v2 format and user-local v1.0.2.1 title build (exact cryptographic hash gate, not a version-name guess), the new Rust reader validates authenticated save integrity and bounded structure before returning normalized supported statistics. It derives any required temporary decoding state from that exact local title image in memory, does not execute game code, does not ship a proprietary key/table/title image, and provides no save writer. Unsupported build, inconsistent/authentication-failed data or exceeded resource limits leave detail unavailable instead of guessed. The local source save is not modified; owned sensitive buffers are cleared on best-effort drop, without a guarantee that every transient allocator copy is scrubbed.

Recorded per-character metrics do not establish that a character is playable, unlocked or that its recorded time reflects a user's direct session. Saved active-character status must be corroborated by supported fields; access to another character and current outfit remain unknown unless independently verified. Original project illustration or a deliberately selected local image is not represented as the current outfit. Launcher observations, overall header stats, authenticated local detail and optional compatible export are distinct data sources. A user-selected already-decoded JSON remains an optional advanced fallback under Data Sources. Reports must never be guessed from filename/title/date. No raw image, save body, decoder state, decoded report, separately extracted statistics or gallery content is sent by the reader. A deliberately authorized save-transfer operation still transfers the original saved archive to the chosen provider, not a new decoded report.

See the [exact private configured 0.8.3-preview verification](docs/release-notes-v0.8.3-preview.md), the [historical 0.8.2 checkpoint](docs/release-notes-v0.8.2-preview.md), and [0.8.1 verification](docs/release-notes-v0.8.1-preview.md).

### Previous verified 0.8.0 testing status

The exact configured Rust Windows x64 release candidate (9,181,696 bytes, SHA-256 `bda163ccc36e51263c1fc18bb839ad28db7dc1a615fe5c424bb70af64c753ded`) passed 74 Linux and 69 Windows integrated tests, old archive compatibility, distribution smoke, 18 declared system-DLL imports, and native Microsoft WebView2 159.0.4402.78 on 1280×720, 1920×1080 and 3440×1440 without horizontal overflow. Stats fetched only on explicit click (one request); browser verification across six viewport widths observed 33 loopback requests and zero JavaScript errors.

Actual built-in Google and Yandex sign-ins and verified transfer of disposable synthetic fixtures passed with this exact executable: both remote application stores were empty before testing; push and pull matched the expected save SHA-256, exact test-only objects were cleaned up, and the active stores were empty afterward, and both test grants were revoked. The tests used authorized owner accounts, not ordinary third-party accounts or live game saves. The Google project is configured for production with only its non-sensitive app-data scope, and site ownership is verified; separate brand verification remains pending. New-account Google sign-in is not guaranteed at public preview publication. Yandex is scoped to its application folder only. Actual compatible local save metadata recognition was verified read-only without changing the save files. Real game-save transfer and broader user availability have not been verified.

The open Rust source contains the public application identifiers, but not the raw Google installed-app registration parameter. A production build is configured by the authorized owner at build time; a binary can contain the public installed-app parameter, which is not an end-user password or token and must not be treated as an unextractable secret. Development builds without it do not offer a working built-in Google connection. Users of the verified configured release should only sign in to their own provider accounts; the developer is not a storage or authorization intermediary. Quota abuse remains a risk for public desktop application registrations.

## Quick start

1. Download the single portable Windows x64 EXE from [Releases](https://github.com/FreemoV/gta-vi-save-vault/releases).
2. Open it; select a folder containing a copy of your compatible save files. Never select your entire home folder, launcher installation, or full game directory.
3. Choose a provider and follow its official authorization flow, or choose the local folder mode. Keep the game and launcher closed for transfer.
4. Push current progress and check the verification result. On the second PC use the same registered application, account and provider, and explicitly pull into a matching compatible save folder or a genuinely empty inspection folder. Check the result before opening your game.
5. Keep important independent backups. Do not perform concurrent transfers from two PCs or approve an unexpected conflict blindly. A success message does not establish a distributed lock. Direct providers accept a maximum compressed ZIP of 5 MiB (an application limit, not a provider quota). For larger bundles use an existing local folder separate from the save root; an external official sync client must finish upload/download itself. Google uses hidden app-data storage; Yandex uses its visible application folder and moves verified replaced files to Trash. A manual pull never converts profiles or deletes unrelated extras.

Read [Security](SECURITY.md) and [the privacy policy](https://freemov.github.io/gta-vi-save-vault/privacy.html). The app itself does not collect analytics or telemetry. System WebView2 may send necessary and optional diagnostic information to Microsoft and uses Microsoft Defender SmartScreen; see [WebView2 Data and privacy](https://learn.microsoft.com/en-us/microsoft-edge/webview2/concepts/data-privacy).

## По-русски

**Rust 0.8.6-preview — публичная предварительная версия.** Один переносимый EXE Windows x64, 10 470 400 байт (9,99 МиБ), нативное окно WebView2 без CMD. Браузер открывается явно при входе или согласованном резервном режиме.

Сохранены 333 точных скалярных показателя и поиск, подтверждённые характеристики и отдельно проверенные деньги: личные кошельки, заначка Джейсона и общий банк. Портреты, четыре состояния отношений и тематические значки уровней получили оригинальную векторную графику по игровому референсу. Уровни хранят точные значения сейва; неизвестные состояния не подменяются нулём или выдуманным рангом.

Личный финансовый блок показывает крупные суммы кошелька и заначки, подтверждённый итог только при согласованных компонентах. В общей сводке есть мини-портреты обоих героев. Подтверждённая недоступность персонажа не меняется. Подробнее: [финансы](docs/finance-provenance.md), [профили](docs/profile-provenance.md), [метрики](docs/metric-provenance.md).

169/169 интеграционных тестов Windows прошли на первоначальной 0.8.6. Итоговая правка 0.8.6 только визуальная: весь Rust-код, включая статистику, синхронизацию, OAuth и нативное окно, байт-в-байт совпадает с 0.8.5. [Проверка 0.8.6-preview](docs/release-notes-v0.8.6-preview.md). Реальные игровые значения и данные аккаунта не входят в исходники.

Владелец одобрил публикацию сборки как preview. В этой версии реальный вход в облако и запись реального сейва не повторялись. Верификация бренда Google ещё не завершена: вход новых пользователей не гарантирован; доступны альтернативы Яндекс Диск и локальный режим.

[Сайт проекта](https://freemov.github.io/gta-vi-save-vault/) · [Конфиденциальность](https://freemov.github.io/gta-vi-save-vault/privacy.html) · [Обратная связь](https://github.com/FreemoV/gta-vi-save-vault/issues)


## Development

See [build and release checks](docs/build.md), [security](SECURITY.md), and [third-party notices](THIRD-PARTY-NOTICES.md). Do not include registration files, OAuth secrets/tokens, save archives, local configuration or real account data in Git.

GTA VI and Rockstar Games are names of their respective owners; this independent project is not affiliated with or endorsed by Rockstar Games or Take-Two Interactive.
