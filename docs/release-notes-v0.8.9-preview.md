# Vice City Save Vault 0.8.9 Preview

**Recovery and automatic save-format normalization / Восстановление и автоматическая конвертация**

- Fixed cloud-only restore into an initialized but empty matching native account/profile. A dummy story save is no longer required.
- Scan bounded Americas Launcher backup directories automatically; identify the newest valid story save using SARC timestamp and revision rather than ZIP modification date.
- Inspect a user-selected native launcher or Vault ZIP. Verified three-member archives are automatically normalized to the supported four-member layout by deriving only the manifest-proven blob count.
- Google Drive / Yandex Disk download can normalize a supported legacy archive in a private temporary copy. Pull does not rewrite the original cloud object.
- Actual save-time counters take priority in the main statistics view when authenticated; launcher time remains distinctly labeled.
- Restore requires a closed game/runner, a compatible independently identified title build and matching profile. Before changing existing saves, the previous version is archived separately. Unrelated slots and older revisions are preserved. No unsupported profile rebinding, title conversion or native three-member target restore.
- A real Yandex Disk-to-VODKA Continued restore was verified by file hashes. Actual in-game load/resave across all runners is not guaranteed. Local tests use isolated synthetic data.
- The public EXE does not include a new Google Desktop registration. Yandex Disk and local storage remain available.

## По-русски

Исправлено восстановление в пустой, но уже созданный профиль. Добавлен автоматический поиск резервных копий Americas Launcher по настоящей дате сейва и ревизии SARC. Поддерживаемые старые ZIP из трёх файлов автоматически приводятся к четырёхфайловой структуре при импорте, в том числе из облака. Исходный архив не меняется. При совпадении сборки и ID профиля приложение создаёт страховочную копию текущего прогресса и проверяет восстановленные файлы. В общем профиле приоритет у подлинного игрового времени из сохранения, а не у локального таймера лаунчера.

Не гарантируется перенос между произвольными версиями игры и разными ID профилей. Для неподтверждённых раннеров и трёхфайловых целевых форматов остаётся архивирование/экспорт. Перед восстановлением закройте игру и лаунчер. Подробнее: [совместимость](runner-migration.md).

0.8.8 Preview остаётся доступен для отката. Один Windows x64 EXE, системный WebView2; без пользовательских сейвов, учётных данных и игровых ресурсов.
