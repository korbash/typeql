# План перехода к целевой архитектуре

Временный документ. Цель — [semantics.md](semantics.md) и [architecture.md](architecture.md);
при расхождении прав целевой документ, а этот план исправляется. История выполненных
порций — в git log, здесь не ведётся. Удалить файл, когда все шаги выполнены.

## 0. Что хотим получить

Один короткий конвейер вместо нескольких параллельных механизмов:

1. **Lua только исполняет код пользователя.** Он сообщает объявления, верхнеуровневые
   `tq.use`, default namespace и файл обращения. Он не вычисляет идентичность, типы,
   SQL, не восстанавливает объекты и не ветвится по семантическим результатам.
2. **Rust владеет всей семантикой.** Модель — граф неизменяемых ячеек
   `CellId = hash(op, inputs, literals)` с результатом `{value, type, type_hash}`.
   Изменяемы только имена. Обратные структуры — только `cells.users` и `names.users`,
   удаление — по refcount.
3. **Язык — факты, dimensions и метрики.**
   - Базовое свойство объявляется сразу с именем: `User:declare(name, type)`.
   - Вычисляемое публикуется присваиванием `Receiver.name = expr`.
   - Объекты (dimensions) публикуются как `ns.User = ...`.
   - Метрика применяется только как `x.name`. Выбор: полное покрытие раньше частичного,
     затем наиболее специфичная область. Неоднозначность — ошибка.
   - Ветвление — `Receiver:case`, проверки — `:is` / `:is_not`, null в Lua — `nil`.
4. **Видимость — файл.** `tq.use` на верхнем уровне действует на весь файл, а его опции
   меняют только имена метрик. Отчёт — это возвращённый dimension: колонки — видимые
   применимые метрики. Сущностей `result`, `select` и `tq.import` нет.
5. **Физика отдельно от логики.** Таблицы — это привязки с явным builder `from`.
   SQL = план + привязки. Изменение привязки не меняет логических ячеек и типов.
6. **Пересборка ленивая и пропорциональная.** Моделируются только сохранённые файлы.
   Правка одного объявления пересчитывает только его потомков, Lua потребителей не
   перезапускается из-за смены типа.

Вне этой миграции: автоматическое восстановление и codecs, генерация тестов
реальных данных, автоматическая диагностика символических значений в Lua-условиях,
перевод потребителей (StarPets).

Не входят в целевую семантику и не переносятся: множество выходных значений
метрики как отдельный вид множества (метрика в позиции множества — только
`Defined(f)`, конечные значения — литералы `:is(...)`) и составные публичные
fact inputs. Связанные отложенные тесты удаляются с пометкой в
[migration-test-decisions.md](migration-test-decisions.md). Если они понадобятся —
отдельное решение пользователя с правкой semantics.md.

## 1. Правила работы

- Строго последовательно, без параллельных линий: шаг 4 → шаг 3 → шаг 5 → остаток
  шага 6 → шаг 7. Порядок внутри шага — как в §3.
- Порция — это законченный кусок, который **удаляет** старый механизм и включает
  относящиеся к нему отложенные тесты. Не переносить операции поштучно рядом со
  старым кодом. Совместимость со старым публичным API не поддерживается; временные
  поломки допустимы, если перечислены в отчёте.
- Изменения семантики и архитектуры (`semantics.md`, `architecture.md`, ключевые
  правила `AGENTS.md`) — только после согласования с пользователем. Нашёл пробел —
  опиши варианты и остановись на этом вопросе.
- Документация и план вливаются с `force_reason`: «чем тебе гейт, если мы просто
  документацию обновляем или планы?». Код — через обычный gate.
- Локально — `cargo check` затронутых crates и изменённые спеки. Замеры
  производительности — только на шаге 7.
- Коммит — 3–5 строк: удалено, добавлено, возвращено.
- Отчёт порции — пять строк (§5) и четыре числа до → после, посчитанные командой
  `typeql-dev metrics` (добавить в `tools/typeql-dev` первой порцией; методика
  в её `--help`): строки production Rust, строки тестов Rust, строки `lua/typeql`,
  число `#[ignore]` + статических `it.skip`. Каждое число должно уменьшаться к
  концу шага; рост в порции — с названием порции, которая его вернёт.

## 2. Состояние

| Шаг | Статус | Осталось |
|---|---|---|
| 1. Сохранённые файлы, ленивая пересборка | готов | — |
| 2. Граф без старого пересчёта | готов | отложенное передано в шаг 5 (§3, шаг 5) |
| Синтаксис `nil`, `:is`, `Receiver:case` | готов | — |
| 4. Namespaces и видимость | готов логический контракт | перечисленный physical/owned остаток — шаг 5 |
| 3. Хранилище | 3a/3b: производные копии удалены | полный §8.1 после native inputs в 5.1/5.4/5.6 |
| 5. Граница Lua — Rust и привязки | не начат | 5.1–5.6 |
| 6. Идентичность и типы | 5 из 8 | `sets::Engine`, служебные `Composition`/`Namespace`, §4.2.C.5 |
| 7. Производительность | не начат | всё |

Уже сделано на шаге 4: `use` на весь файл; удалены захват локальных переменных,
upvalues и `lexical`, `project`/`p:`, `named`; прямые алиасы `B = A` через `names.users`;
ошибки до позднего `tq.use`; ответы редактора по saved Names/Cells и Rust AST.

## 3. Оставшиеся шаги

### Шаг 4. Namespaces, объявления, выбор метрики

Цель: семантика §7–§8, архитектура §3.4–§3.5.

**4.1. API объявлений — готово.**
- Добавить: `Dimension:declare(name, type[, options])`, `Receiver.name = expr`,
  `tq.set_default_namespace`, `Receiver.with_namespace`, `tq.file_namespace(name?)`.
  `tq.use` возвращает namespace, а его опции действуют только на метрики.
- Удалить: базовый `tq.metric(...)` без имени, `tq.import`, `tq.result`, select-колонки,
  `map` в опциях `use`.
- Ключи: объект — `(ns, name)`, метрика — `(ns, domain, name)`.
- Включить §4.2.D.1–4, D.8, D.10.

**4.2. Выбор метрики по областям.**
- Заменить правило «одно имя — одна метрика» (`d850b13`) на:
  - проверку совместимости при регистрации: области непересекающиеся или вложенные,
    иначе ошибка;
  - выбор по §7.5.
- Восстановить по новой семантике удалённый D.5 и тесты безусловного конфликта.
- Включить §4.2.D.5–7.

**4.3. Показ dimension — готов логический вход.** Возвращённый dimension показывает
прямые видимые применимые метрики (§7.8), выбранные тем же механизмом, что `x.name`
и LSP. Активны девять логических проверок §4.2.D.9 для сохранённого читателя и
preview; полный runtime-контракт через bindings и SQL остаётся в 5.1.

**4.4. Примеры и спеки.** Переписать логические `examples/` и `spec/` на целевой API.
После порции в живых логических fixtures нет старых форм (проверка grep в отчёте).
По решению пользователя физические/SQL/reverse/cube fixtures и подтверждённые
зависимости от owned kernels сохраняются на месте до шага 5; точные пути,
несовместимости и владелец остатка перечисляются в отчёте, без compatibility bridge.

**4.5. Ответы редактора — готов логический контракт.** Возвращены девять
отложенных editor/Name проверок; completion использует общий selector и группы §8.
Два независимых logical golden обновлены по функциональным ответам, strict
editor gate возвращён. Исторические physical позиции приложения А и точные
условия deferral в 5.1/5.4 перечислены в `migration-test-decisions.md`, порция 4.5.

**Готово, когда:** §4.2.D.1–8 и D.10 активны, логическая часть D.9 проверена;
полный runtime-контракт D.9 включается в 5.1. Ignores/skips с причиной «step 4» = 0,
эталоны редактора обновлены и проходят в gate.

### Шаг 3. Хранилище

Цель: архитектура §8. Одна-две порции.
- Удалить производные таблицы-копии (`objects.by_*`, представления, группы, каталоги,
  копии ячеек в `ObjectMap`).
- Ввести бинарные 32-байтные ключи, компактные значения и multimap для `users`.
- Одна транзакция на пересборку; несовместимость — полный сброс.

**Готово, когда:** схема совпадает с §8.1, число записей на правку одного объявления
указано в отчёте.

**Текущая схема 43 после 3a/3b.** `cells.formulas`, `cells.results`,
`cells.users` и `cells.refcount` используют fixed 32-byte ключи; `names` и
`names.users` — UTF-8 `namespace \0 name [\0 exact-domain]`. Formula, Candidate
и User хранятся позиционно с binary Cell references. Formula identity и внешние
hex-ссылки сохранены. `files` адресуется путём без `files.by_path`; `regions` —
компактным ключом владельца (native object или точный Name + declared_by),
`regions.by_file` — путём. Отдельных source-region IDs, `sources.by_object`,
`sources.objects` и `modules.by_file` нет.

`modules` содержит единственный execution Record под именем модуля, включая
native код/возвращённый дескриптор, экспорт NameKey и прямые ModuleRead.
`Module` в `objects`, `modules.by_name` и module:* в `objects.by_selector`
удалены. Обычные module get/work/version dependencies, exports, observations и
closure читают имя напрямую. Только id-only native DTO restoration/module_version
ещё разрешает numeric handle чтением modules; новый обратный индекс не добавлен.
Этот carrier убирается в 5.4. `scopes` хранит одну scope candidate по пути файла;
в `names` её копии нет. Прежний внутренний NameKey остаётся идентичностью
подписки через `names.users`, а чтение/замена/retire маршрутизируются в Scopes.
Metadata кандидата сохраняет владельца/диагностику и import_locations — только
namespace reference + source location выполненных tq.use. Семантические imports/views
читаются из CellResult; provenance не участвует в Formula/CellId/type hash.
`cells.calls` переименована в `calls`.

Удалены `ObjectMap::decoded/decoded_epoch`, производные declaration Group и
catalog directories, Presentation payload и их SELECTORS/multimap writes.
Каталоги/видимые члены/адреса — чтения Names и актуальных native owner inputs;
восстановление объявлений — чтение Regions/Names. Native owner.catalog — реальный
вход physical kernel, а Group для результата обычного Lua-кода — данные этого
результата; их не удаляли вместе с производными каталогами. Project и
Name-backed Namespace при сохранении не копируют текущие logical каталоги и
места определений; эти поля собираются на чтении.

`multimaps.indexed` и все `multimaps.members:*` удалены полностью. Уникальное
ребро users создаётся/снимается из уже известного перехода владельца: новый/GC
Formula с уникальными inputs, previous→next точного Candidate или source alias,
уникальный Input прямых ModuleRead независимо от execution phase. Этот же факт
меняет refcount. В staging остаются только разности; противоположные известные
переходы схлопываются. Native multimaps, callers которых не используют membership
bool, хранят последнее намерение для пары. Нет contains per edge, линейного
поиска обратного списка при добавлении или второго membership индекса. Одна
publish transaction и прежние pending/save/readers/rollback сохранены.

Обычная фикстура
`storage::cells::storage_tests::one_declaration_edit_has_ten_record_mutations_without_membership_copies`:
два независимых литерала fixture.x=1, fixture.y=10; замена только x на 2,
retarget его единственного кандидата, GC старой ячейки, один commit. До 3b:
10 staged + 2 helper mutations = 12. После: **10 mutations всего** —
formulas 2, results 2, users 2, refcount 2, names 1, meta 1. Проверяется отсутствие
всех multimaps.* tables. Это число записей/удалений строк, не страниц redb и не
тайминг. Lua/парсинг здесь не участвуют. Historical 2k/20k fixture и latency
threshold сохранены; их sparse accounting unit проверяет touched rows/private
bytes/reader snapshots, а не release latency или output budgets.

Существующий CellResult сравнивается с canonical codec bytes без декодирования
старого значения. Несовместимые schema/engine при открытии сбрасывают все таблицы,
в том числе уже удалённые/неизвестные, до чтения старых typed rows. Fallback к
старому формату нет. Вложенные result DTO, FileRecord policy и native execution
Record ещё named MessagePack: tagged/flattened Expression и skip-optional
Properties/ModulePolicy требуют явного typed DTO codec в 5.4. RegionOwner NameKey
использует явную тройку namespace/name/domain, включая None, без skip-поля.

**Оставшиеся native данные и владельцы удаления.** Полный registry —
`core/src/storage/tables.rs`. Схема §8.1 **ещё не выполнена полностью**: нет
bindings и остаются десять native таблиц ниже. Новых skips нет; возвращён
presentation_reads_select_only_matching_bindings_and_track_renamed_members.

| Таблицы/данные | Реальный caller/назначение; порция удаления |
|---|---|
| `objects`, `ObjectMap::pending/dirty/ephemeral/transient_ids` | Arena, Catalog, Sources, sets через load/save/flush; изменяемые native inputs/scratch, без decoded copies. Physical — 5.1, Lua facade/code identity — 5.4, Set/facts — 5.6. CoreContext.views — transient DTO. |
| `objects.by_name`; `objects` Scope/Binding/Function | storage::evaluate(scope/bind/name), Store::names, removal::delete_object; module_graph::project::{project,namespace,flush,namespace_code_binding} и export bind для callable, catalog::register_declarations native branch, executor::reject related code location. Это code namespace/project scope, не FileScope. Перенести настоящий code descriptor в execution metadata modules и удалить Lua identity в **5.4**, без нового Cell Value. |
| `objects.by_selector` | selected_id/find_selected_id для registry_get/put/forget, native function/application IDs, environment и file-as-data code inputs. Declaration directories и module:* здесь удалены. Остаток code/facade identity — 5.4; физические execution inputs — 5.1. |
| `objects.by_role_key` | lookup/keys/bind/reserve/intern_handle для native inputs и code identity. Physical plans/metrics/sources/Arena — 5.1; actual Lua output Group/Namespace and facades — 5.4; Set/facts — 5.6. |
| `objects.by_formula`, `objects.formula_key` | Arena::intern/flush, sources::Store::intern, codec::snapshot_source; реальный interning native expression/source — 5.1, остаток facade identity — 5.4. |
| `objects.type_key` | codec::type_name, Store::hydrate, bind(Role::Set) — фактический вход sets::Engine; удалить с ним в 5.6. |
| `declarations.positions`, `declarations.carriers` | codec::stored/restored, application carrier physical kernel; logical Name owner/location уже в Candidate/Regions. Удаление — 5.1. |
| `sources.symbols` | source::source_symbol/module_graph::cell_facades::source_symbol — стабильное native SQL имя; удалить с physical binding kernel в 5.1. |
| `FileRecord.id`, numeric module ID, named native/result DTO codecs | Native source-path diagnostics/code handles; path-keyed Files и Modules — единственные durable records. Удалить id-only API и named DTO вместе с Lua identity в 5.4. |

### Шаг 5. Граница Lua — Rust и привязки

Цель: архитектура §3.10, §4, §6.5; [reverse-sources.md](reverse-sources.md).

**5.1. Явные привязки.**
- Таблица `bindings` и `from` с обязательным builder.
- SQL собирается из плана и привязок при запросе; SQL убрать из `CellResult`.
- Условия данных принимаются как факты.
- Конечные каталоги как источник привязки (reverse-sources.md): объявление литералов
  каталога, его атрибуты как метрики и их материализация в SQL.
- Включить §4.2.C.6, §4.2.H.

**5.2. Агрегаты и связи.** Пустые агрегаты: `0` внутри области, `null` вне (§4.2.E).
Также `:asof`, inverse/relation collections, `User.deals:count()`.

**5.3. Куб.** Собственный dimension строк с метриками ключей (семантика §6.2,
архитектура §3.11), приёмка по списку ниже.

**5.4. Удаление Lua-идентичности.**
- Удалить: identity, restore, мемо конструкторов, отслеживание входов, копии графа
  типов и реестров в Lua, семантические барьеры и их module-users, JSON-транспорт
  внутри core.
- Внутренние вызовы — типизированные функции.
- Включить §4.2.F.1–2.

**5.5. Синтаксические ошибки** без выдачи старого результата (§4.2.F.3–4).

**5.6. Удалить `sets::Engine`** (закрывает и пункт шага 6).

Каждая порция перечисляет включённые отложенные тесты. Отложенное с шага 2 (list/range
parameters, `window:contains`, source-free Product/Union DTO, correlated variants,
finite literal declarations) распределить по 5.1–5.4 в первой порции шага.

Приёмка куба: отдельный dimension и обе стрелки ключей при `buyer: User` /
`seller: User`; разные итоги одного пользователя; общий итог без осей; частичный
куб; сохранение осей при переименовании; `0` для пустой группы внутри области;
исключение `null`-ключей до всех уровней; SQL с `GROUPING`; `avg` и `uniq` равны
исходной агрегации.

**Готово, когда:** 0 семантических барьеров на любом допустимом построении (счётчик
в тесте на `examples/`), в Lua нет identity/restore, ignores/skips «step 5» = 0.

### Шаг 6. Остаток

- Удалить служебные ячейки `Composition` / `Namespace` (композиция метрик §3.3 остаётся).
- Включить §4.2.C.5.

### Шаг 7. Производительность

- Замер 20k: сохранение одного объявления → hover; массовая правка; холодная сборка;
  правка большого Lua-модуля; правка популярного имени.
- Раздельно: Lua/разбор, посещённые ячейки, типы/планы, записи.
- Медиана трёх прогонов на тихой машине.
- Исторические фикстуры 2k и 20k и их пороги не менять.
- Предложить пользователю бюджеты для архитектуры §10. Включить §4.2.B.5.

## 4. Тесты

Статус каждого пункта A–H: «активен» или номер порции из §3. Частичное покрытие не считается активным.

### 4.1. Старые тесты: удалить или переписать


Правило: тест, проверяющий **механизм**, которого в цели нет, удаляется. Тест, проверяющий
**поведение**, которое остаётся (локализация синтаксической ошибки, отмена, падение
владельца, семантика `null`), переписывается под сохранённые файлы и ленивую пересборку.

Полная [инвентаризация решений по тестам](migration-test-decisions.md) перечисляет
каждый Rust test и каждый `spec/*.lua`, отдельно отмечает прочитанные тела и
непроверенную семантику. Она не является отчётом о полном semantic audit или PASS.
Сохранять её при следующих переносах. Отправные группы:

| Группа | Примеры | Решение |
|---|---|---|
| Несохранённые буферы, наложения, слои и контексты | `engine_host.rs`: `reverting_buffers_does_not_accumulate_unbound_context_layers`, `overlay_reuses_memory_layer_*`, `a_late_publication_cannot_erase_a_newer_buffer_signal`, `a_closed_buffer_does_not_pin_*`, `rebind_replaces_the_old_snapshot_*`, `independent_queues_keep_their_own_derived_explorer_state`, `context_creation_measurement`; `worker.rs`: `applies_and_removes_unsaved_dependency_overlays`, `resolves_unsaved_ordinary_imports_*`, `concurrent_lua_fallback_cannot_replace_the_editors_private_publication`; `tests/engine_host_lsp.rs`: `two_clients_keep_drafts_*`, `independent_unsaved_document_waits_*`, `closing_a_buffer_removes_its_snapshot_*`, `builder_survives_cancel_and_unsaved_changes_*`, `push_fallback_rejects_old_document_versions_*`, `edits_reap_background_work_*`; `core/tests/responsiveness.rs`: все `context_*`, `contexts_store_only_changed_records_*`, `replacing_a_context_*`, `unchanged_inputs_preserve_the_context_*`, `revalidating_common_modules_keeps_a_small_delta_*`; `tests/persistent_model.rs`: `unsaved_model_is_private_*`, `first_unsaved_consumer_buffer_*`; `tests/responsiveness.rs`: `owner_reconnect_preserves_open_unsaved_texts_*`; `editor_snapshot_tests.rs`: `saved_example_and_open_document_share_no_private_declarations`, `private_capture_survives_fresh_vms_and_rejects_unsaved_old_types` | удалить |
| Ответ «не готово», свежесть, публикация снимков | `published_module_table_hover_does_not_wait_*`, `module_commits_hide_stale_bindings_*`, `snapshot_reads_do_not_wait_for_an_input_signal_publication`, `query_snapshots_do_not_hold_up_*` | удалить; поведение «запрос ждёт пересборку» покрывает §4.2.A |
| Захват локальных переменных и лексические области Lua | `volatile_module_does_not_reuse_saved_lexical_scopes`, `different_builder_hovers_reuse_captured_scopes_*`, `opening_and_closing_saved_builders_preserves_the_graph_and_captured_scopes`, `client_environment_can_remove_a_previously_observed_variable`; `warmup_spec`: «captures failed expressions without aborting valid lexical bindings», «includes lexical declarations on an unowned built-in type interface», «keeps restored SDK source addresses outside the model lexical scope» | удалить на шаге 4; заменяются §4.2.D |
| Старый граф пересчёта, рецепты, строки отказов | `core/src/storage/recalculation.rs` (все), `tests/workspace_owner.rs`: `*_recipe*`; `core/src/context.rs`: `failures_are_scoped_*` | удалить на шаге 2 |
| Восстановление фасадов, публикация и идентичность в Lua | `warmup_spec`: «restores saved construction references…», «restores constructor namespaces…», «restores cached and fresh projects…»; `module_graph/identity_tests.rs`, `restored_domains.rs` | удалить на шаге 5 |
| Ячейки определения/состава | `warmup_spec`: «adds exactly a member cell and a composition cell», «retains anonymous type names … member compositions» | удалить на шаге 6 |
| Замеры, закрепляющие старое поведение | `change_propagation_*` с `marked`, `models_recomputed` | переписать под §4.2.B |
| Синтаксические ошибки, отмена, падение владельца, CLI, безопасность | `syntax_propagation_tests.rs`, `saved_syntax`, `lsp_cancellation`, `owner_crash_*`, `lsp_security.rs`, `tests/cli.rs` | переписать под сохранённые файлы, если используют буферы; иначе оставить |
| Управление Lua по семантическим результатам | проверки `type_of` / `is_subtype` в Lua `if`, барьерные чтения и повторное выполнение модулей по ним | удалить или переписать поведение как символические выражения TypeQL; автоматическую диагностику запрещённых Lua-условий пока не требовать |
| Семантика языка | `core/tests/semantics.rs`, `spec/*_sql_fixtures.lua`, `dimensions_spec`, `reverse_spec`, `builtin_dimensions_spec`, `inference_spec`, `compiler_spec` | оставить; API переписать на шаге 4 |

### 4.2. Приёмочные тесты


Пишутся черным ящиком: через LSP или CLI над **сохранёнными файлами** во временном
каталоге. Счётчики берутся из отчёта пересборки: выполненные модули, новые ячейки,
записи, удалённые ячейки, попадания мемо, барьеры. Тест, ожидающий будущий шаг, помечен
`#[ignore = "step N"]` и включается этим шагом.

**A. Сохранённые файлы и ленивая пересборка (шаг 1)**

1. **активен** — `didChange` без сохранения не влияет на hover: ответ по тексту на диске.
2. **активен** — Сохранение не запускает Lua и разбор: счётчик выполненных модулей не меняется до запроса.
3. **активен** — Запрос после сохранения пересобирает и отвечает по новой версии.
4. **активен** — Два сохранения, затем один запрос — одна пересборка.
5. **активен** — Запрос без сохранений — 0 работы пересборки.
6. **активен** — Сохранение во время пересборки попадает в следующую; запрос, пришедший после
   сохранения, видит его.
7. **активен** — Команда `rebuild` и CLI `check` пересобирают; `check` с ошибкой — код выхода ≠ 0.
8. **активен** — Сбой пересборки откатывает транзакцию, `pending` сохраняется, следующий запрос повторяет.

**B. Инкрементальность (шаги 1–2, бюджет — шаг 7)**

1. **5.4** — Фикстура из 20 модулей без обычных Lua-зависимостей от изменённого объявления:
   правка одного объявления — выполнен 1 модуль, новые ячейки
   только у изменённого объявления и его потомков, остальные модули не выполнялись.
2. **активен** — Правка пробелов и комментариев (кроме `---`) — 0 новых ячеек, 0 выполненных модулей.
3. **активен** — Сдвиг объявления на строки вниз — 0 новых ячеек, переписаны только записи имён.
4. **активен** — Повторный запуск владельца без изменений — 0 новых ячеек.
5. **7** — Release, игнорируемый в обычном гейте: 20k объявлений, правка одного → hover ≤ 1 с.
   Сохранить историческую фикстуру и порог для сравнения версий; новые сценарии её
   дополняют. Существующий замер 2k также сохранить, не подменяя его новым масштабом.

**C. Граф (шаги 2, 6)**

1. **активен** — `CellId` одинаков в двух независимых запусках и не зависит от позиции.
2. **активен** — Изменение `A` даёт новую ячейку `A + B` без изменения текста `A + B`.
3. **активен** — Удалённое объявление: ячейки без пользователей удалены (`cells.refcount`).
4. **активен** — Исправленная ошибка исчезает из `@error/<module>`; зависимые получают исходную причину.
5. **6** — Две базы с одинаковым носителем — разные ячейки и типы; две одинаковые структурные
   формулы под разными именами — одна ячейка.
6. **5.1** — Изменение физической привязки — 0 новых логических ячеек, SQL изменился.

Точечная проверка C.1/C.3/C.4 по телам: C.1 —
`independent_runs_and_positions_preserve_cell_identity` (независимые
движки и перенос позиции); C.3 —
`rebinding_one_alias_keeps_the_other_then_collects_the_whole_unrooted_chain`
(refcount, удаление формул/результатов и users) и
`namespace_memo_structural_cse_keeps_both_caller_roots_until_last_removal`;
C.4 — `executing_a_module_replaces_all_its_errors_and_preserves_other_modules`
(очистка конкретного `@error/a`) вместе с
`namespace_saved_provider_substitution_repairs_original_errors_without_consumer_lua`
(исходная причина у зависимого, ремонт без Lua и удаление старой ошибки).
Это не полный semantic audit других пунктов.

**D. Пространства имён и области (шаг 4)** — по [семантике §7](semantics.md)

1. **активен** — Именованное базовое свойство создаётся через declare; два разных имени одинаковой
   сигнатуры независимы. Анонимные базовые объявления отвергаются; анонимные
   вычисляемые формулы разрешены и структурно разделяются.
2. **активен** — Один namespace из разных файлов; несколько namespaces файла с разными именами;
   одинаковая пара путь/имя возвращает то же пространство. Default выбирает запись,
   не импорт; функция использует файл определения.
3. **активен** — Объект core.user и метрика Purchase.user сосуществуют. use возвращает namespace;
   only/hide/rename/prefix/suffix меняют только метрики, не доступ к объектам.
   include сохраняет область/объект метрики; транзитивного импорта нет.
4. **активен** — use действует на весь файл и запрещён внутри функции. with_namespace явно
   квалифицирует получателя, не создавая область Lua или новую базу.
5. **активен** — Disjoint/nested одноимённые области допустимы. Равные — повтор ключа;
   пересекающиеся невложенные — ошибка регистрации без читателей; изменение
   области повторяет проверку; unknown совместимость диагностируется.
6. **активен** — Разрешение: полное покрытие до частичного, затем наиболее специфичный кандидат;
   ambiguity без приоритета namespace/порядка/локальности. Union двух disjoint
   получателей не включает неявный dispatch. Null не включает fallback.
7. **активен** — Изменение состава namespace или областей перевыбирает кандидатов без consumer
   Lua; новый кандидат другого domain обнаруживается подпиской на семейство имени.
   Hover, completion и выполнение выбирают одинаково.
8. **активен** — Повторная публикация точного ключа ошибочна даже для того же объекта и при мемо.
   Пересборка заменяет только объявления владельца. Alias сохраняет исходную
   зависимость; BotUser.email не изменяет User.email.
9. **5.1** — Возвращённый dimension показывает прямые применимые метрики scope под
   импортированными именами. Nullable-колонка не фильтрует строки; отсутствие ID
   не склеивает факты; связи не разворачиваются рекурсивно. Ошибки выбора не скрываются.
10. **активен** — Старые tq.import/result и конструктор анонимного базового свойства не остаются
    вторым параллельным API. Прежние тесты обновляются по смыслу, не только по имени.



**E. Пустые агрегаты и область результата (шаг 5)** — семантика §6.

1. **5.2** — Все `sum`/`count`/`uniq`/`avg`/`min`/`max` дают `0` при отсутствии исходных
   фактов внутри области, включая пустой общий итог на `Unit`.
2. **5.2** — Для агрегации от `Bot` бот без сделок получает `0`, пользователь вне `Bot`
   получает `null`, с собственными сделками или без них. Применение через более
   широкий `User` не превращает внешние `null` в нули.
3. **5.2** — Тип включает нулевой результат, в том числе для нечисловых `min`/`max`;
   логическое применение и SQL согласованы при отсутствии физической строки группы.

E задаёт целевой контракт пустых агрегатов; прежние правила не считаются
выполнением этой приёмки. Реализация E остаётся частью шага 5.2.
D.1–8 и D.10 покрываются активными `app/tests/declarations_api.rs`. Девять
логических тестов D.9 из 4.3 проверяют
сохранённый return и scope/view, импортированные имена, ошибки выбора, прямые
ссылочные колонки, nullable/частичную применимость, сохранение Name provenance
при replay consumer после reopen, неизменность dimension при
скрытии ID, повторное чтение и обновление namespace без Lua читателя. Полный
целевой D.9 сохраняет проверку фактического множества строк: nullable не
фильтрует, отсутствие ID не склеивает факты, связанные факты не раскрываются.
Логические тесты: `d9_returned_dimension_uses_request_scope_and_direct_imported_names`,
`d9_qualified_return_and_saved_expression_choose_the_explicit_namespace_view`,
`d9_ambiguity_is_an_error_and_inapplicable_names_are_not_columns`,
`d9_namespace_changes_refresh_columns_without_reexecuting_the_saved_reader`,
`d9_anonymous_return_preserves_the_exact_set_through_reuse_reopen_and_replacement`,
`d9_partial_metric_is_nullable_without_narrowing_the_returned_dimension`,
`d9_legacy_query_documents_cannot_unwrap_dimensions_into_another_display_path`,
`d9_invalid_saved_source_never_displays_its_previous_return`,
`d9_cached_return_keeps_its_live_name_when_a_consumer_is_replayed`.
Исполнение этих сценариев через новые bindings/SQL включается в 5.1;
действующие поведенческие SQL-тесты сохранены. Логические примеры/спеки перенесены
в 4.4; точный physical/owned остаток записан в инвентаре и относится к шагу 5.
Ответы редактора и их эталоны — 4.5. Анонимный return проверяется через union;
target `filter` на новом объявлении пока отклоняется saved call lowering до
показа (`binary operation requires a metric`), owned перенос — 5.4,
исполнение через bindings — 5.1.

**F. Граница Lua и восстановление после ошибок** — архитектура §4, §6.5.

1. **5.4** — Изменение определения или типа символического входа перестраивает зависимые
   формулы без выполнения потребителя Lua. Изменение обычной Lua-константы или
   исполняемой функции из `require` выполняет зависимый модуль заново.
   Инвентарь составных type expressions: provider публикует `Selected = A`,
   consumer возвращает `Selected | Other`, затем provider меняет alias на `B`.
   Общий путь `$typeql_set → resolve → type_cell` пока нормализует Name-операнды
   в текущие type keys (так же при export составного типа). На 5.4 сохранить
   символические Name-зависимости и получить `B | Other` без Lua consumer,
   с графом, совпадающим со свежей сборкой. Этот сценарий не заявлен покрытым D.9;
   новый capture return сохраняет доступные Cell/Name inputs, а прямой
   именованный return адресуется живым NameKey. Отдельного парсера return нет.
2. **5.4** — Ветвление по семантическому условию выражается через `case` / `choose`; Lua не
   получает обычные значения метрик или вычисленных типов. Старые барьерные чтения,
   их module-users и повторное выполнение по ним удаляются на шаге 5. Запрет
   символических объектов в условиях Lua пока документированный; автоматическая
   диагностика и инструментирование исходника не входят в текущую приёмку.
3. **5.5** — Синтаксическая ошибка делает недоступными повреждённое объявление и его
   потребителей. Независимое неизменённое объявление сохраняется только при
   доказанном соответствии текущему исходнику; изменённое строится заново.
4. **5.5** — Если независимость установить нельзя, допустимо сделать недоступным весь модуль
   и затронутых потребителей. Независимые модули остаются доступны. Ни один вариант
   не выдаёт старый результат изменённого объявления за текущий.

Эти уточнения задают целевой контракт; наличие прежних барьерных тестов или
синтаксического восстановления в реализации не означает выполнения F.

**H. Явные bindings (шаг 5)** — [reverse-sources.md](reverse-sources.md)

1. **5.1** — from без builder отклоняется в прототипе; наличие старого auto_reverse не
   становится новой обязательной возможностью. Не добавлять автоматический fallback.
2. **5.1** — Контракт выбирает метрики target_view; добавление другого свойства базы не
   расширяет точный only. Декодер возвращает квалифицированный dimension, не result/map.
3. **5.1** — Явный обратимый ключ, типы/nullable, источники и циклы проверяются статически.
   Имя id не подразумевает уникальность. Условия данных принимаются без SQL-проверок.
4. **5.1** — Сохранить сценарии нескольких источников, составных ключей, null, явного
   приоритета архива, распознавания union и восстановления структур. Не вводить
   скрытый dispatch одноимённых метрик на union; использовать явный case.
5. **5.1** — Физический контракт зависит от scope автора; импорты читателя не меняют колонки.
   Изменение binding меняет SQL без изменения логических ячеек/типов.
6. **5.1** — Потеря информации допустима для представления, но недостающие целевые метрики
   дают ошибку восстановления. Агрегат не восстанавливает исходные факты.
7. **5.1** — Старые автоматические reverse-fixtures пересмотреть по смыслу: сохраняемые
   сценарии покрыть явными декодерами; собственно автовывод отметить будущей работой,
   не блокировать им текущую миграцию и не объявлять его реализованным.

## 5. Отчёт после порции

Пять строк:
1. Удалено / добавлено / возвращено.
2. Включённые тесты.
3. Четыре числа до → после.
4. Что осталось от старого механизма.
5. Следующая порция.

## Приложение А. Ответы редактора для 4.5

Ответы, потерянные на шаге 2 (удалено выполнение Lua при запросе). Категории: (a) непойманная позиция (глобалы Lua, члены `tq.*`, локальные переменные и поля), (b) метод или поле метрики, (c) completion, (d) файл вне модели, (e) прочее. Позиции — `строка:символ` LSP (с нуля) в эталонах `spec/golden/editor` до шага 2 (`955e830`).

| Файл | Кат. | Запрос | Число | Позиции |
|---|---|---|---|---|
| `examples/dimensions/builtins.lua` | a | hover | 79 | 2:9 3:11 6:41 6:52 6:63 6:75 7:54 7:63 7:74 7:83 7:91 7:100 7:110 10:57 16:14 17:22 18:16 18:34 25:47 27:36 28:57 30:11 30:26 30:45 30:65 31:20 31:42 31:65 34:19 35:20 36:19 37:17 38:16 39:17 40:18 41:17 42:24 43:20 44:26 45:23 45:34 49:13 49:28 50:25 52:15 52:66 53:12 53:49 54:13 54:54 55:10 55:48 55:69 56:18 56:65 56:87 57:12 57:60 57:67 57:90 57:97 57:117 58:12 59:13 59:28 59:64 60:18 60:36 62:14 63:13 66:24 66:65 68:11 69:21 69:44 72:27 72:76 73:17 73:55 |
| `examples/dimensions/builtins.lua` | b | hover | 30 | 10:15 11:13 15:17 21:14 22:11 23:14 24:15 25:15 26:11 27:13 28:20 29:6 29:13 34:22 35:23 36:22 37:20 38:19 39:20 40:21 41:20 46:31 50:32 59:34 59:42 59:71 65:28 66:36 66:68 69:78 |
| `examples/dimensions/builtins.lua` | c | completion | 53 | 3:11 6:41 6:52 6:63 6:75 6:79 7:54 7:63 7:74 7:83 7:91 7:100 7:110 7:114 10:57 16:14 17:22 18:16 25:47 27:36 28:57 34:22 35:23 36:22 37:20 38:19 39:20 40:21 41:20 42:24 43:20 44:26 46:31 49:13 50:32 52:15 53:12 54:13 55:10 56:18 57:12 57:67 57:97 58:12 59:34 59:42 59:71 62:14 66:36 66:68 68:11 72:76 73:55 |
| `examples/dimensions/main.lua` | a | hover | 48 | 1:11 2:15 3:16 8:6 8:28 8:41 9:20 10:15 11:18 12:23 14:30 15:10 15:27 16:17 16:34 18:21 18:44 18:50 19:20 20:21 22:36 22:42 24:16 24:61 25:19 26:19 26:25 27:43 27:49 27:59 29:22 30:14 30:34 30:43 30:66 31:23 31:35 31:46 33:6 34:20 35:9 35:18 35:32 35:41 35:63 35:72 38:17 38:55 |
| `examples/dimensions/main.lua` | b | hover | 6 | 18:28 22:18 27:27 30:69 33:22 33:34 |
| `examples/dimensions/main.lua` | c | completion | 22 | 8:28 9:20 14:30 15:27 16:34 18:28 18:50 19:20 22:42 24:16 25:19 27:59 29:22 30:34 30:69 31:23 31:35 34:20 35:18 35:41 35:72 38:55 |
| `examples/dimensions/schema.lua` | a | hover | 21 | 0:11 1:19 3:44 4:40 6:42 8:46 9:50 10:47 10:59 11:64 11:74 12:45 13:55 13:65 14:44 15:48 16:57 17:14 19:46 20:54 21:49 |
| `examples/dimensions/schema.lua` | b | hover | 17 | 3:22 4:20 5:21 6:21 8:24 9:26 10:22 11:27 12:21 13:26 14:23 15:25 16:27 17:19 19:24 20:22 21:23 |
| `examples/dimensions/schema.lua` | c | completion | 20 | 1:19 3:44 4:40 6:42 8:46 9:50 10:47 10:59 11:64 11:74 12:45 13:55 13:65 14:44 15:48 16:57 17:19 19:46 20:54 21:49 |
| `examples/dimensions/storage.lua` | a | hover | 29 | 0:15 3:6 3:28 4:17 5:2 5:14 6:15 7:20 8:14 9:19 11:6 11:28 12:17 13:18 13:24 14:16 17:10 18:10 19:9 20:8 20:15 20:29 20:36 22:22 22:27 23:24 23:29 26:17 26:32 |
| `examples/dimensions/storage.lua` | b | hover | 8 | 3:22 11:22 17:5 18:5 19:4 20:22 20:41 23:34 |
| `examples/dimensions/storage.lua` | c | completion | 6 | 13:24 20:22 20:36 20:41 23:29 23:34 |
| `examples/project.lua` | a | hover | 18 | 0:11 1:13 2:36 3:15 3:24 4:15 4:27 5:6 5:22 5:43 5:60 6:10 9:12 9:38 9:43 9:60 9:65 12:127 |
| `examples/project.lua` | b | hover | 6 | 2:15 3:2 4:2 5:16 6:5 7:2 |
| `examples/project.lua` | c | completion | 7 | 1:13 2:36 3:24 4:27 9:12 9:43 9:65 |
| `examples/reverse_sources.lua` | a | hover | 55 | 1:11 2:13 6:16 6:58 8:16 8:48 8:59 9:14 9:25 9:44 9:55 10:17 10:28 10:40 13:6 13:26 17:6 17:30 23:8 23:17 23:36 24:9 25:12 25:29 25:49 25:62 26:13 26:33 26:44 27:13 27:31 27:36 31:19 31:40 32:8 32:13 32:29 32:40 33:12 34:12 34:24 34:28 34:39 34:43 34:56 34:60 35:12 35:32 35:40 35:52 35:60 35:72 35:80 39:54 39:75 |
| `examples/reverse_sources.lua` | b | hover | 22 | 3:17 4:16 8:4 8:33 9:4 9:32 10:4 13:20 17:24 23:20 24:14 25:4 25:20 25:37 25:54 26:4 26:21 26:37 27:4 27:21 28:4 31:6 |
| `examples/reverse_sources.lua` | c | completion | 20 | 2:13 6:16 6:58 8:16 8:59 9:14 9:25 9:55 10:17 10:28 10:40 23:20 24:14 25:12 25:54 28:4 32:29 32:40 32:47 33:12 |
| `view.lua`, `consumer.lua` (тесты) | d | hover, completion, definition, diagnostic | — | любой файл вне модели: ответ пустой; диагностика — только синтаксис (ошибки выполнения и циклические `require` в таком файле не показываются) |
| все файлы модели | e | hover | — | ссылки «Исследовать в вебе» / «Открыть SQL» и селекторы Explorer с `locator` (`/e/...`) — ответ Explorer: «Ссылки на выражения из редактора временно недоступны» |
| файл с синтаксической ошибкой (тесты `saved_syntax`, `syntax_propagation_tests`) | e | hover | — | позиции в сохранённом файле с ошибкой разбора: области не совпадают с текстом, ответ пустой |

