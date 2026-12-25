# 0.8.7 Preview: runner migration

**Windows x64, one portable EXE (10.18 MiB).** This is a separate preview for testing the runner migration workflow; 0.8.6 remains available.

- Detects documented default Vodka, Vodka-RDNA, LarpCity Community and VIctory/Suspect-family save roots.
- Adds a local source/destination wizard, read-only compatibility preflight, explicit confirmation, verified recovery snapshots and rollback. Copying is allowed only for a matching supported title, authenticated story payloads, complete native container layout and matching initialized profile identity.
- A detected compatible dedicated target may be used for manual sync and on-demand local statistics. Automatic game-exit sync remains restricted to independently verified dedicated Vodka bindings.
- VIctory-family three-file profiles are supported for **preservation only**, in a separate verified ZIP. Standard restore never accepts that archive. No universal cross-version conversion or actual game-load guarantee.

**Cloud:** This preview bundles Yandex Disk and local mode. Google Drive integration code remains available, but this binary was built without the public Desktop registration parameter; a new Google sign-in needs an official Desktop registration. Google brand verification remained pending for the previous configured preview. Existing 0.8.6 is unchanged. No real cloud reauthorization was performed for 0.8.7.

**Verification:** 189 Rust tests, 56 isolated restore checks, 15 synthetic wizard UI checks at desktop sizes, native WebView2 and single-EXE distribution checks. Read-only actual-profile diagnostics detected both a four-file and a three-file native layout; all observed save files remained unchanged. No actual in-game load/resave or cross-build conversion was performed.

SHA-256: `fd14f8597a12a3d36f7ccf7f689eaef06e00eac3b2c9538c2df4c918fd33ee07`

## По-русски

Добавлен мастер поиска и переноса сохранений между совместимыми раннерами. Перед копированием проверяются профиль, формат и содержимое слотов; создаются защитные копии. Для VIctory доступна отдельная резервная копия, без обещания конвертации. Новый вход Google в этой сборке требует отдельной регистрации: используйте Яндекс Диск или локальный режим. Предыдущая версия 0.8.6 сохранена для отката.
