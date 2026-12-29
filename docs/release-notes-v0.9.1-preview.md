# Vice City Save Vault 0.9.1 Preview

## Исправление синхронизации

- В 0.9.0 строгая проверка новых путей могла отклонять явно выбранный standalone/portable VODKA Continued вне каталога стандартных установок. Теперь проверяется именно выбранный каталог при независимом совпадении конфигурации, исполняемого файла, лаунчера, пути данных и поддерживаемой структуры сохранений. Это не универсальный обход проверки.
- После переноса установки VODKA один подтверждённый standalone-каталог может быть использован при отсутствии противоречивых регистраций и неподтверждённых путей. Прежние и общие каталоги по-прежнему не выбираются автоматически.
- Если локальная проверка не прошла, приложение показывает понятную причину и доступную кнопку «Проверить версии». Повторная проверка не отправляет и не восстанавливает сохранения, не меняет облачный архив и не требует переподключать Яндекс Диск.
- Продолжают работать проверка закрытой игры, совпадение профиля, ограничения совместимости и создание страховочной копии перед восстановлением. No new game-build or arbitrary account conversion support. Detailed game statistics do not receive a new build/decoder adapter for these explicit paths.

## English

The explicit standalone path regression introduced in 0.9.0 is reproduced with isolated fixtures and corrected. The current local verification state can be checked again without reconnecting a cloud account or triggering a transfer. Existing protections for moved, shared, ambiguous and unsupported save roots remain. Real game load/resave and live provider login were not performed. Repair of an earlier transient status on a specific machine is not asserted merely from these tests.

[Compatibility guide](https://github.com/FreemoV/gta-vi-save-vault/blob/0.9.1-preview/docs/runner-migration.md) · [0.9.0 Preview (rollback)](https://github.com/FreemoV/gta-vi-save-vault/releases/tag/0.9.0-preview).

One portable Windows x64 EXE, system WebView2; Yandex Disk and local storage. Fresh Google Desktop sign-in remains unconfigured. No credentials, real saves or game resources included.
