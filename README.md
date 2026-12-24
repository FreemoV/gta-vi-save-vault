# Vice City Save Vault

**Back up your game saves. Keep your progress yours.**

A lightweight Windows utility for making ZIP snapshots of your own game saves, restoring an earlier snapshot, and viewing backup history in a local Vice City-inspired dashboard.

> **Preview.** This is an independent save-file utility, not an official Rockstar product or a GTA VI PC port. Rockstar lists PS5 and Xbox Series X|S on its [GTA VI page](https://www.rockstargames.com/VI/out-now). This Windows utility manages user-selected, compatible local saves only. Test on a copy first. No game files, mods, official logos, or access bypasses are included.

| What you can do | What happens |
| :--- | :--- |
| **Back up now** | Create a separate ZIP snapshot in the vault folder you choose. It can stay local or sit inside a cloud-synced folder. |
| **Restore** | Review the snapshot, close the game, and confirm the restore. The app creates a safety copy of existing supported saves before replacing them. |
| **View statistics** | Open a local dashboard on demand. See the latest backup, file counts, sizes and history. If the selected save folder matches a supported Americas Launcher index, the dashboard can show launcher-reported runtime and save metadata. It does not guess story completion, missions, or achievements. |
| **Back up after exit** | Optional. Enter the exact game executable name and leave the utility running. There is no system startup task or always-on service. |

## Preview

![On-demand statistics (synthetic demonstration)](docs/preview-stats.webp)

## Quick start

1. Download a build from [Releases](https://github.com/FreemoV/gta-vi-save-vault/releases) when available, or from the successful [Package Windows builds](https://github.com/FreemoV/gta-vi-save-vault/actions/workflows/package.yml) workflow's artifacts. GitHub may require sign-in for Actions artifacts.
2. Extract the ZIP. **Windows x64 standalone:** open **Vice City Save Vault.exe**; it does not require Python on your PC. **Source ZIP:** install [Python 3.10+ for Windows](https://www.python.org/downloads/windows/) if needed, then open **Launch Save Vault.cmd** or run `python main.py`. The control panel runs only on your computer. Keep its console open while after-exit backups are enabled. If the tab closes, reopen the local URL printed in your console; don't share that URL.
3. Choose the **folder containing your save files**, not the game installer, entire game directory, a launcher profile, or your whole Documents folder. If the utility can find a matching Americas Launcher index, **Detect** suggests a folder for you to review. Review the files shown before continuing.
4. Choose a **separate vault folder**. For cloud backups, create a dedicated subfolder inside a locally available folder synced by your cloud client's desktop app.
5. Close the game and launcher, then click **Back up now**. For the first test, use a copy of the save folder. Use **View statistics** to check the snapshot and **Quit** when finished.

### Use the cloud account you already have

Sign in directly in your provider's official desktop client. Save Vault never asks for your password, OAuth token, or API key. It writes the ZIP to the folder you select; your cloud client handles the upload.

- Compatible in principle with any client that exposes a normal, writable, locally available synced folder, such as OneDrive, Google Drive, Dropbox, Yandex Disk, or Cloud Mail.
- Prefer a mirrored/offline folder. If a cloud-only virtual folder is rejected or unavailable, use a normal local vault and manually upload/download the ZIP with your provider. This preview does not verify upload status or guarantee any specific provider's cloud-only mode.
- Before moving PCs, verify that the ZIP appears in your provider's web interface; on the other PC, download/sync it completely before restoring. Do not substitute Google Drive/OneDrive placeholders for local files.
- Keep this folder private. Snapshot ZIPs are **not encrypted by Save Vault**. Keep an independent offline copy of irreplaceable saves.

### Restore on this PC or another one

Select the intended save folder and the vault containing the downloaded ZIP, then choose the snapshot by its date and review the confirmation. Close the game and its launcher first and don't start either again until the restore has finished. The vault is not a two-way mirror of a live game folder. Only compatible snapshots are accepted. Importing an archive adds it to the vault; it does not apply the contents to your game by itself. Keep the automatically created safety snapshot; it contains the previous files when a nonempty destination is changed.

Native saves can only be restored to the matching profile/game IDs or to a truly empty folder. If an existing container has a newer version than the snapshot, the app refuses to overwrite it. Restore to a new empty folder for inspection and keep the live folder and its backup intact. The app does not rewrite IDs or delete extra files.

### Compatibility

The preview recognizes the bounded, versioned save-container layout observed with Americas Launcher and common standalone save extensions. It does not recursively copy random game or launcher files. If your save file is not shown in the preview, stop and report the format rather than changing the file extension or pointing the app at more folders.

Recognizing a save layout does not prove that different game builds can exchange saves. No console save conversion, account migration, or official Rockstar cloud integration is included.

### Choose how it works

The default is **manual**. After you have tested a manual backup, you may enable **after game exit**. It watches only the executable name you provide and only while Save Vault is open. It doesn't launch the game, stay resident at Windows startup, or restore automatically.

Prefer a different default or have a save format we should support? Vote in the [community poll](https://github.com/FreemoV/gta-vi-save-vault/issues/1) or open a [feature request](https://github.com/FreemoV/gta-vi-save-vault/issues/new/choose). Say whether you prefer manual, after-exit, or both, and what should happen when a cloud client is offline.

## Быстрый старт

1. Распакуй сборку для **Windows x64** и открой **Vice City Save Vault.exe**. Для ZIP с исходниками вместо этого нужен **Python 3.10+** и запуск **Launch Save Vault.cmd**.
2. Укажи **папку с сейвами**, не корень игры или профиль лаунчера. Для первой проверки возьми копию сохранений.
3. Укажи **отдельную папку архива**. Для облака сначала войди в официальный клиент, затем выбери папку синхронизации, доступную локально. Программа не запрашивает пароль или ключи и не проверяет, долетел ли ZIP до облака.
4. Закрой игру и лаунчер, затем нажми **Создать копию**. Статистика открывается отдельной кнопкой и остаётся на компьютере. Если подходит локальный индекс Americas Launcher, доступны время из лаунчера и данные о сохранениях; это не подтверждённое игровое время и не процент прохождения. После проверки можно включить копирование при выходе из игры; оно работает только пока утилита открыта.
5. Для восстановления дождись полной загрузки ZIP на компьютер, закрой игру и лаунчер, выбери снимок и подтверди восстановление. При конфликте профилей или версий распакуй снимок через утилиту в новую пустую папку, не удаляя исходную.

## Support the author

The app has an optional support panel with an Ozon Bank QR for transfers from Russian banks. It never initiates a payment. Availability from abroad is not verified.

## Development

Run these from a repository checkout:

```powershell
python -m unittest discover -s tests -v
python scripts/build_source_zip.py --output dist
```

See [CONTRIBUTING.md](CONTRIBUTING.md) and [SECURITY.md](SECURITY.md). Don't attach save files, credentials, personal paths, or screenshots with account details to public issues.

GTA VI and Rockstar Games are names of their respective owners. This independent project is not affiliated with or endorsed by Rockstar Games or Take-Two Interactive.
