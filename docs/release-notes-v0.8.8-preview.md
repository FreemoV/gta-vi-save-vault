# Vice City Save Vault 0.8.8 Preview

**Cloud save transfer without the original runner / Облачный перенос без старого раннера**

- Expanded discovery catalog: 42 additional fixed path entries (not 42 distinct supported runners), including both Tequila families, Darner, VIctory forks, LMB, CNF variants, XSEmu managed roots and others. Exact path and structural validation required.
- Vodka Continued standalone: explicit ordinary launcher config may bind the exact continued executable and sibling launcher to known dedicated save data, even outside LocalAppData.
- Guarded direct restore only for verified dedicated Vodka, Continued, RDNA, LarpCity Community, CNF original/AMD profiles under the supported title build. Other discovered roots are archival-only. No automatic watcher expansion.
- ZIP conversion 3 → 4 derives only the count file from the already-validated manifest; the original save payload, profile and revisions are unchanged. The new archive can be added to history and explicitly published to an empty selected vault without the old runner. Different existing cloud archive is not replaced.
- ZIP conversion 4 → 3 creates a separate preservation archive, not a live-import target.
- Yandex Disk and local storage supported. Google code remains; fresh Google authorization is not configured in this public EXE.
- Prior 0.8.7 Preview retained for rollback. Native Windows x64, one EXE; system WebView2.

## По-русски

Расширен каталог обнаружения путей (42 дополнительных записи). Добавлена проверяемая поддержка Vodka Continued, включая отдельный лаунчер со старой папкой данных, и CNF original/AMD. Прямой перенос разрешён только при подтверждённом профиле, сборке игры и содержимом; прочие раннеры доступны для архивирования при совместимой структуре.

Конвертер преобразует проверенный ZIP из 3 в 4 файла без изменения игрового содержимого. Старый раннер не нужен. При обратной конвертации 4 в 3 создаётся отдельный legacy-архив. Публикация в выбранное пустое хранилище не заменяет отличающийся облачный архив. Поддерживаются Яндекс Диск и локальное хранилище; новый вход Google в публичном EXE не настроен.

Реальная загрузка/пересохранение между раннерами, все варианты Windows-путей и настоящие облачные аккаунты не гарантированы. Проверено на изолированных тестовых данных; перед восстановлением сохраните независимую копию. См. [подробную совместимость](https://github.com/FreemoV/gta-vi-save-vault/blob/0.8.8-preview/docs/runner-migration.md).

Windows CI package and SHA-256 are recorded on the GitHub release. No live saves, credentials or game resources are distributed.
