# Vice City Save Vault 0.9.0 Preview

## Что нового

- VODKA Continued 1.1.4 Stable: профили Native и Legacy не дублируются. Открытая игра Native блокирует запись. Save Vault читает локальный счётчик только из подтверждённой конфигурации VODKA и отделяет его от времени в самом сохранении. Пересчёта и записи времени в файлы игры нет.
- Americas Launcher 3.6.9: после переноса установки старая папка не выбирается для восстановления. Распознаются указанные лаунчером каталоги VODKA Continued, LMB и LarpCity Community. Перенесённым папкам доступно только архивирование при подтверждённой структуре. Если разные регистрации указывают на одну папку, действия блокируются.
- Восстановление теперь видит резервные ZIP-копии, созданные Americas Launcher в одну секунду, например `backup-20261229-193000-2.zip`. Сортировка по настоящей дате и ревизии сейва, а не времени файла.
- Tequila 0.8.2: разные зарегистрированные игроки показаны отдельно, бенчмарк и посторонние папки исключены. Suspect 3.1.1: отдельные Classic/Native каталоги, включая standalone. MERLIN 0.0.1: распознаётся стандартная установка, но не её образец из бенчмарка.
- Существующие поддерживаемые профили можно восстановить из самостоятельного облачного архива без старого раннера. Идентификаторы профиля и поддерживаемая сборка по-прежнему проверяются, исходный архив при скачивании не переписывается. Распознанный новый каталог не означает поддержку записи: новые семейства остаются только для архивирования.
- Один переносимый EXE для Windows x64. Яндекс Диск и локальное хранилище; новый вход в Google Drive в публичном EXE не настроен. [0.8.9 для отката](https://github.com/FreemoV/gta-vi-save-vault/releases/tag/0.8.9-preview). Настоящие игровые сохранения, токены и данные пользователей не включены.

## English

New bounded discovery for Americas Launcher relocations, recompdev Tequila players, separate Suspect Classic/Native layouts, and MERLIN's default installation. Previous or ambiguous paths are not selected for restore. Fixes omitted same-second launcher backups; recognizes the VODKA Native host and attributes a verified standalone launcher clock without overriding in-save time. No generic account/title conversion, no new game-build claims, no blanket cross-runner write support. [Detailed compatibility / limitations](runner-migration.md).

### Upstream evidence

- [VODKA Continued 1.1.4 Stable](https://git.gtahub.st/ClemEsBot1/vodka-continued/releases/tag/vodka-continued-1.1.4) · [Native data directory](https://git.gtahub.st/ClemEsBot1/vodka-continued/src/commit/0209b943fd2b52faa66b208bb5c160a4d9d41fc4/launcher/src-tauri/src/process/native.rs#L275-L280) · [Launcher playtime](https://git.gtahub.st/ClemEsBot1/vodka-continued/src/commit/0209b943fd2b52faa66b208bb5c160a4d9d41fc4/launcher/src-tauri/src/playtime.rs).
- [Americas Launcher 3.6.9](https://github.com/isaac-btw/AmericasLauncher/releases/tag/v3.6.9) · [Config fields](https://github.com/isaac-btw/AmericasLauncher/blob/v3.6.9/src/AmericasLauncher/Models/AppConfig.cs) · [Backup store](https://github.com/isaac-btw/AmericasLauncher/blob/v3.6.9/src/AmericasLauncher/Services/SaveBackupStore.cs).
- [Tequila 0.8.2 profiles](https://github.com/recompdev/tequila/blob/v0.8.2/native/crates/tequila-pc/src/player/profiles.rs#L1-L54) · [Suspect 3.1.1 standalone Native home](https://github.com/DKSus17/Suspect/blob/v3.1.1/launcher/src-tauri/src/native.rs#L45-L61) · [MERLIN 0.0.1 install layout](https://github.com/neon-agi/merlin/blob/v0.0.1/installer/main.rs#L975-L990).

Only synthetic/local regression checks are claimed for this release. No in-game load/resave across these new families, live provider login, or manual benchmark was performed.
