---
name: jj-sync
description: Integrate completed jj changes or synchronize local bookmarks in this project through the shared MCP, preserving concurrent work and running only checks justified by the integration diff.
---

# Integrate saved task results

Read applicable AGENTS.md and the adjacent [workspace skill](../jj-workspace/SKILL.md).
Inspect bookmarks and immutable source commit IDs without a lease. Establish the
requested destination and integration method; do not assume main/master.
Only use completed saved results. An active writer's live files are not a handoff.
If the requested result is already present, report it without creating changes.

Before the first write acquire `workspace_lock` with repo/task/expected_seconds.
Use the returned workspace, revalidate the destination and source commits, and
hold ownership through conflict resolution, required checks and saving. Each
writer acquires its own identity/lease; do not spawn agents merely for this skill.
Never use the historical registry, allocate manual workspaces through run, or
copy tokens into model tool arguments.

Unlock releases both the workspace and protection of the completed task's
changes. While holding your own workspace lease, use dedicated MCP new, rebase,
squash, edit and bookmark_set tools to integrate released results, including
moving main. There is no permanent restriction based on which task created a
change. Changes you adopt remain protected until your own unlock. Other
outstanding leases, including legacy quarantine, retain their change protection.

Global undo, fetch and push require all other leases in the repository to be
released; generic run requires all other leases coordinated by the backend to be
released. These operations use the ordinary task lease. Do not bypass a refusal
with CLI or switch to compatibility mode. Do not initialize jj, delete workspaces
or publish without relevant authorization.

## Интеграция и выбор проверок

Прочитай diff источников и результат относительно исходного целевого commit. Для merge изучи изменения с обеих сторон от общей базы: важны также взаимодействия, даже если jj не сообщил конфликтов. Найди обязательные проверки проекта и ближайшие существующие команды тестов; не строй отдельную инфраструктуру проверки.

Выбери самый дешёвый набор, который проверяет конкретно затронутое поведение:

| Что изменилось | Достаточная проверка по умолчанию |
| --- | --- |
| Только сообщения changes или перемещение bookmark без изменения файлов | Проверить граф, целевую ревизию и отсутствие конфликтов; тесты не запускать. |
| Обычные комментарии, неисполняемая документация, правки текста | Просмотреть diff; тесты кода и сборку не запускать. Проверить ссылки или формат только если это затронуто и имеет практический смысл либо обязательно в проекте. |
| Комментарии-директивы, doctests, исполняемые примеры, аннотации генератора | Выполнить соответствующую узкую проверку: такие комментарии могут менять поведение. |
| Форматирование кода без изменения поведения | Просмотреть diff и при необходимости запустить formatter/check для затронутых файлов. Пробелы в строках, шаблонах и языках с отступами могут менять поведение. |
| Локальная логика одного модуля | Запустить ближайший тест или небольшой набор по изменённому поведению; включить непосредственно затронутых потребителей. |
| Только тесты или fixtures | Запустить затронутые тесты/сценарии. Fixtures могут обслуживать несколько наборов — проверь их использование. |
| Публичный API, общий контракт, схема или модель данных | Проверить затронутый контракт и его потребителей. Расширять до соответствующего набора интеграционных проверок только по реальной зависимости. |
| Конфигурация, зависимости, lockfile, сборка или CI | Проверить конкретный изменённый путь: валидацию конфига, нужную сборку или сценарий. Оцени влияние изменения версий; полный набор не назначай автоматически. |
| Разрешённый конфликт | Проверить итоговую семантику. Для текстового конфликта достаточно просмотра; для конфликта логики нужны тесты затронутого поведения и взаимодействия веток. |

Не выбирай проверки только по расширению или имени файла: документация может содержать исполняемый пример, а файл кода — только обычные комментарии. Чистое автоматическое слияние тоже может соединить несовместимые контракты.

Используй подтверждённые результаты уже выполненных проверок, если известны проверенный commit, команда, результат и значимые условия окружения. Они покрывают только сохранившееся поведение: проверь, что противоположная ветка и разрешение конфликтов не меняют код, зависимости, конфигурацию или контракты, на которых держался результат. Для несвязанных изменений можно повторно не гонять тесты источников; при взаимодействии выполни узкую проверку результата интеграции. Не выдавай проверки исходной ветки за запуск на итоговом commit.

Перед затратной проверкой кратко объясни её цель. Если тесты не нужны, достаточно одной строки с причиной; не запрашивай отдельного разрешения на их пропуск.

Полный прогон оправдан явным требованием проекта/пользователя или конкретным широким влиянием, которое нельзя покрыть более узко. Если область неизвестна, сначала исследуй зависимости и команды выбора тестов. Само отсутствие фильтра не доказывает необходимость всех тестов: используй самый маленький доступный подходящий набор.

## Execution and completion

Resolve conflicts in the assigned workspace, preserving both sides' intended
behaviour. Ask only about material business ambiguity; continue independent work.
Run selected checks once on the final result, repeating only checks invalidated
by later edits. Missing required checks must be reported and keep the task from
being described as fully verified. Do not install unrelated services to satisfy
optional checks or repair unrelated defects.

Before moving an authorized local bookmark, compare its current commit with the
inspected destination. Do not overwrite a concurrent change. Use a dedicated
tool and only a verified, conflict-free result permitted by the task lease.
Unlock is not integration or publication: after all processes stop and required
checks pass, call workspace_unlock with the final message/checks_complete.
Record the returned saved commit/change and use that immutable result for handoff.
No model-managed owner IDs or tokens belong in the handoff.

Report what reached the destination, the saved result, conflicts and check
results (including a concrete reason/source for reused or omitted checks).
Distinguish local integration from publishing and blocked maintenance. Stop when
the requested result is complete and sufficiently verified; do not append an
unjustified full test run.

## Проверки и границы TypeQL

- Применяй актуальные требования корневого и вложенных `AGENTS.md`. Изменения только этого скилла и обычной документации проверяются чтением и валидацией скилла: Rust, Lua, Angular, browser и `make zed-check` для них не запускай.
- Если в тестах только удалены или перенесены общие сценарии, сравни оставшиеся тела тестов и подтверждённое покрытие в месте переноса. Не запускай весь неизменённый inspection/LSP/namespace-набор лишь из-за удаления соседних тестов или переименования suite. Новые и изменённые сценарии проверяй выборочно.
- Для изменений Rust выбирай затронутые crates и тесты; для Lua — затронутые модули/сценарии; для SQL — соответствующие fixtures; для Angular — затронутые unit/browser-сценарии. Команды и доступные фильтры бери из текущего проекта, не добавляй новые runners ради синхронизации.
- Обязательный редакторный gate из `AGENTS.md` сохраняется для изменений core, app, `lua/typeql/lsp`, Lua runtime bridges, editor и build configuration: выполни `make zed-check` или эквивалент `typeql-dev zed` в назначенном workspace. Соблюдай требования актуальности release LSP и совпадения source hashes перед установкой соответствующих артефактов в интегрированный SDK. Не перезапускай пользовательские сервисы, не делай reload Zed и UI-проверки редактора.
- Приватные consumer-модели, credentials, fixtures, отчёты и тесты не включай в SDK. Внешние consumer-проверки выбираются явно. Публикуй SDK в Tangled только при авторизации пользователя; не выполняй push в GitHub.
