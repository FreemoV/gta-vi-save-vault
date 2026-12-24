# Vice City Save Vault 0.8.0 — verified release candidate

**Public release pending Google brand verification.** The exact authorized private-test build is a single Windows x64 EXE, 9,181,696 bytes, SHA-256:

`bda163ccc36e51263c1fc18bb839ad28db7dc1a615fe5c424bb70af64c753ded`

- Full application rewrite in Rust, embedded local UI and original artwork; no Python or separate renderer. Native window uses the installed Microsoft Evergreen WebView2 Runtime, with system-browser fallback; the application does not install a runtime.
- Direct Google Drive and Yandex Disk browser authorization through the user's own account and app-only scopes. No developer-operated transfer server. The local-only fallback remains available.
- Verified current save ZIP, explicit pull, mandatory local safety snapshot before changing existing saves, optional dated history and optional after-exit push. Direct-provider archive limit is 5 MiB compressed; use local folder mode for larger archives. Review conflicts and do not run two PCs concurrently.
- On-demand local stats, recognized save metadata and optional local decoded JSON; unknown values stay unknown.
- 74 Linux and 69 Windows integrated tests passed; old archive compatibility, distribution smoke and PE dependencies verified (18 Windows system DLLs). Native WebView2 159.0.4402.78 at 1280×720, 1920×1080 and 3440×1440, no horizontal overflow. Stats only on request; six browser widths, 33 loopback requests, zero JavaScript errors.
- Both actual built-in provider sign-ins and synthetic save push/pull verified on this exact EXE: empty application-store preflight, exact save SHA-256 matches, test-only managed objects removed and active stores empty afterward, both test grants revoked. Read-only compatible local save metadata recognition passed without changing save files. Actual game-save transfer remains unverified.

## Русский

Проверенный кандидат: один EXE Windows x64, 9,181,696 байт, контрольная сумма выше. Нативное окно, прямой вход Google и Яндекс через браузер, перенос текущего ZIP с проверкой и локальной страхующей копией. Проверены 74 теста Linux и 69 Windows, 3 размера нативного окна, 6 ширин в браузере, нет ошибок JS. Реальный перенос искусственных сохранений обоих облак прошёл побайтно с точной контрольной суммой и очисткой тестовых объектов, активные хранилища пусты, оба тестовых разрешения отозваны. Чтение совместимых метаданных настоящего локального сохранения проверено без изменения файлов, но сквозной перенос реального сейва ещё не проверен. Публичный релиз ожидает проверки бренда Google. Используй копию сейвов, храни независимый бэкап.

[Privacy policy](https://freemov.github.io/gta-vi-save-vault/privacy.html) · [Feedback](https://github.com/FreemoV/gta-vi-save-vault/issues)
