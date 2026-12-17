# Матрица решений по тестам миграции

**Архив после базы `be29a851c5b32af1f5bb88e308023e760dddb229`.**
Журнал дополняет [план миграции, §4.1](migration-plan.md#41-старые-тесты-удалить-или-переписать).
Имена тестов, примеры Lua, команды и статусы относятся к этапу соответствующей
записи. В первоначальную опись вошли атрибуты тестов Rust, включая асинхронные
тесты, и файлы `spec/*.lua` с блоками `it` и `it.skip`. Пометка «оставить»
означала сохранение покрытия до чтения тела. Общие группы задавали очередь
разбора. Решения по каждому тесту и результаты запусков записаны отдельно
по мере проверки.

| Что искать | Записи журнала |
|---|---|
| Исходное покрытие | [Rust](#полный-rust-inventory), [Lua](#полный-speclua-inventory) |
| Редактор и имена | [Ответы редактора](#порция-45-ответы-сохранённого-редактора), [области объявлений](#порция-46--точные-области-объявлений-метрик) |
| Хранение графа и SQL | [Канонические таблицы](#порция-3b-канонические-таблицы-без-производных-копий), [привязки](#порция-51--явные-bindings-и-sql-при-запросе), [замеры Snowflake](#тяжёлый-sql-snowflake-2026-11-24-фикстура-трёх-источников-и-замеры) |
| Перенос тестов и удаление старых механизмов | [Шаг 5](#закрытие-rust-отсрочек-шага-5), [типизированные запросы](#типизированные-запросы-к-сохранённой-модели), [после шага 6](#удаление-устаревших-путей-после-шага-6) |
| Физические таблицы и ссылки | [Ревью 7](#таблицы-как-локальные-объекты-и-from-со-списком-ревью-7-исполнитель-t1), [ревью 8](#ревью-8-интеграция), [числа и время](#проверка-чисел-и-времени-на-snowflake) |

Для новых тестов используйте [семантику языка](semantics.md),
[описание границы Lua и Rust](lua-rust-boundary.md),
[восстановление по материализациям](reverse-sources.md) и
[контракт первичных источников](fact-contracts.md).

## Уточнение контрактов 2026-11-17 — приоритет над исторической инвентаризацией

В этой записи зафиксировано, как [цель миграции](migration-plan.md#0-что-хотим-получить)
изменила первоначальную классификацию тестов на 17 ноября 2026 года.
Последующие порции уточняют, что удалось перенести и проверить.

| Семейство / прежняя проверка | Новое решение |
|---|---|
| Анонимный tq.metric(User, type), запрет до первого экспорта | Заменить именованным declare; анонимные базовые свойства запрещены, computed-формулы разрешены. Не чинить старый путь новым nominal ID. |
| same_namespace_different_domains_are_rejected_and_first_binding_survives; nested_domains_conflict_until_import_names_are_distinct | Переписать: disjoint/nested области допустимы; равные дублируют ключ; невложенные пересечения запрещены уже при регистрации. |
| d5_selection_specificity_conflicts_and_locals_over_imports (удалён) | Вернуть покрытие full-before-partial и наиболее специфичного кандидата по новому контракту; local-over-import и lexical scope не возвращать. |
| d1_assignment_exports_and_unassigned_declarations_stay_local | Разделить declare базового свойства и публикацию computed-формулы; отсутствие публикации допустимо для формул, не базовых свойств. |
| d3_import_views_chains_and_explicit_reexport_without_transitivity; namespace_map_receives_rust_transformed_names_after_only_hide_rename_prefix_suffix | Пять преобразований только метрик; use возвращает исходный namespace объектов. Lua map и отдельный tq.import удалить из целевой приёмки. |
| d6_a_new_metric_in_an_imported_namespace_reselects_without_running_consumers | Сохранить zero consumer Lua, добавить перевыбор при новом кандидате другой области и изменение колонок показа по составу namespace. |
| same_namespace_virtual_dimensions_conflict_and_distinct_namespaces_remain_nominal | Сохранить отдельные номинальные базы; добавить сосуществование объекта user и метрики Purchase.user, локальные Lua-алиасы объектов. |
| file_namespace_is_an_ordinary_global_namespace_with_dynamic_exports | Дополнить name?, несколькими namespaces одного файла, стабильностью пары путь/имя, отсутствием автоимпорта. |
| physical/reverse/SQL fixtures | Сохраняемые сценарии перенести на обязательный явный builder, views и выбранный ключ; auto_reverse отнести к будущему этапу. |
| result/select/assign columns, группировки и cube | Перенести именование колонок в namespaces, показывать возвращённый dimension; сохранить идентичность, null и явные проекции куба. |

## Прочитанные и удалённые тела этой порции

| Тест | Причина / активный контракт |
|---|---|
| `spec/warmup_spec.lua: keeps restored SDK source addresses outside the model lexical scope` | удалить, шаг 4. Чистый механизм scope.capture и SDK-path exclusion; замена capture не нужна. Определение файла функции: `a_helper_uses_its_definition_file_scope_including_tail_returns`. |
| `spec/warmup_spec.lua: retains formula declarations in the project directory after symbolic members are published` | удалить, шаг 4. Чистый project facade directory; в цели нет project. Экспорт формулы в Names: `independent_virtual_declarations_conflict_but_alias_and_structural_cse_survive`. |
| `spec/warmup_spec.lua: includes lexical declarations on an unowned built-in type interface` | удалить, шаг 4. Позиция и captured local больше не вводят имён; `dot_only_api_rejects_named_local_signature_brackets_and_metric_calls` проверяет отсутствие named-local API; `top_level_use_checks_the_actual_frame_including_tail_calls_and_aliases` — область файла. |
| `spec/warmup_spec.lua: keeps local declaration identities separate from cached namespace imports` | удалить, шаг 4. Чистая идентичность Lua import-index и origin=local; замена cache identity не нужна. Прежний namespace contract проверял `same_namespace_different_domains_are_rejected_and_first_binding_survives`; он подлежит переписи по таблице уточнений. |
| `spec/warmup_spec.lua: preserves a local metric name when the same declaration is imported under another name` | удалить, шаг 4. Локальное имя не конкурирует с импортом и не имеет приоритета. Явные alias/import views: `explicit_views_and_include_preserve_the_chosen_object`; конфликты: `d5_crossing_and_unknown_domains_fail_registration_even_when_hidden`. |
| `app/tests/target_acceptance.rs: d5_selection_specificity_conflicts_and_locals_over_imports` | удалить, шаг 4: на момент порции «narrower wins», «full before partial», «local over import» противоречили тогдашнему §7.5; теперь первые два контракта возвращаются по таблице уточнений, local priority остаётся удалённым. Полное покрытие и выбор областей проверяют `hidden_specific_declaration_cannot_shadow_visible_general_declaration` и другие тесты core/src/module_graph/tests.rs. Диагностики конкурентов и точечный API проверяют `editor_completion_reports_ambiguity_with_declarations_and_import_scope` и `dot_only_api_rejects_named_local_signature_brackets_and_metric_calls` в file_visibility.rs. |

Все названные эквиваленты находятся в [file_visibility.rs](../app/tests/file_visibility.rs).
Они заменяют только указанный целевой контракт, не внутренние cache/capture asserts.
Удалены также уже не имеющие callers scaffolds `ITEMS`, `items`, `cell` и
`assert_probe_reads_current_right` из target_acceptance.rs; это не удаление
дополнительных тестов. D/N/S в warmup используются оставшимися тестами.

## Активная приёмка namespace после базы 71f73095

Старые тела D.1/D.2/D.3/D.6 заменены при переходе на целевой API.
Покрытие находится в [declarations_api.rs](../app/tests/declarations_api.rs),
[domain_selection.rs](../app/tests/support/domain_selection.rs) и
[file_visibility.rs](../app/tests/file_visibility.rs).

| Активный тест | Сохранённый целевой контракт |
|---|---|
| `d1_named_bases_are_independent_and_computed_formulas_share`, `dot_only_api_rejects_named_local_signature_brackets_and_metric_calls` | Именованные базовые объявления независимы, эквивалентные вычисляемые формулы разделяют ячейку. Проверяются запреты на прежние имена и способы применения. |
| `d2_file_namespaces_defaults_and_definition_file`, `file_namespace_is_an_ordinary_global_namespace_with_dynamic_exports` | Пространства файлов, приоритет мест объявления и обычный доступ к объектам по опубликованному имени. |
| `d3_use_options_only_transform_metrics_and_include_is_explicit`, `saved_namespace_diagnostics_preserve_the_declaration_locations` | Пять преобразований имён метрик, явный include, независимость объектов от фильтра и отсутствие неявного реэкспорта. Диагностики сохраняют места объявлений. |
| `d6_new_domain_candidate_reselects_and_disappearance_repairs_without_consumer_lua`, `namespace_saved_provider_substitution_repairs_original_errors_without_consumer_lua` | Появление и удаление более узкой метрики, повторный выбор и восстановление исходной ошибки без исполнения потребителя. |
| `namespace_include_refreshes_saved_reads_after_exports_and_dependencies_change` | Перенос смешанного warmup-теста: новые exports, переключение include, появление имени и изменение определения обновляют сохранённые reads без consumer Lua. Старое тело с import_index/captured context удалено. |

Прежний блокирующий вопрос об анонимном базовом объявлении решён пользователем:
цель — именованный declare, а не использование анонимной заготовки до экспорта.
Анонимные computed-формулы остаются допустимыми. Старые D.1 и сообщение
«virtual declarations must be exported to a namespace before use» не проверяют
новый API; требуется перенос по таблице уточнений выше. Семантического вопроса
для повторного согласования больше нет, реализация ещё не объявлена завершённой.

## Прочитанные смешанные проверки: сохранить и перенести

| Тест/группа | Решение |
|---|---|
| warmup: shares indexed imports and refreshes existing bundles after exports and dependencies change | перенесён и активен: namespace_include_refreshes_saved_reads_after_exports_and_dependencies_change; exports/include/dependency refresh сохранён, import_index/captured context assertions удалены. |
| core responsiveness: module_output_cutoff_preserves_consumers_but_changed_output_does_not | сохранить до разбора/переписи: обычный Lua require и изменение output остаются; отсечение по значению — открытый вопрос архитектуры §12, прежняя очередь module_work не целевая приёмка. |
| core responsiveness: byte_reads_of_lua_files_do_not_use_the_source_semantic_fingerprint | переписать обычные byte-input зависимости через целевой граф; не удалять поведение по причине старого module_work fixture. |
| warmup: restores cached and fresh projects across garbage collection without facade observations | удалить старый facade механизм на шаге 5 по плану §1; в этой порции оставлен. |
| warmup: combines ordinary resolution and application while keeping explicit apply available; decodes a resolved winner with its own result alias among same-name declarations | переписать сохраняемую семантику применения/алиаса на dot-only namespace API; физический SQL — шаг 5, origin/explicit apply удалить. |
| target_acceptance D.1/D.2/D.3/D.6 | старые тела удалены; активные целевые тесты с теми же именами перенесены в file_visibility.rs (таблица выше). |
| editor_snapshot_tests: все три ignored теста, включая public_examples_editor_snapshot_equivalence | оставить полные bodies/golden; переписать зависимые physical/native source части на шаге 5. Full equivalence PASS не заявляется. |
| core semantic/type property tests, SQL/reverse/bindings/finite fixtures | сохранить язык и assertions; порт на шаге 5. Наличие старого setsEngine не делает семантику ненужной. |
| активные ModuleUser/barrier/replay tests (включая warmup counts each model semantic barrier...) | удалить механизм или переписать сохраняемое поведение на шаге 5 по F.2. Сейчас активны, но не целевые. Запрет symbolic Lua conditions контрактный, авто-диагностику не требовать. |
| saved files/lazy rebuild, syntax errors, cancellation/crash, CLI/security, independent stores | оставить поведение; старые API переносить без ослабления. Исторические 2k/20k сохранить до измерений шага 7. |

## Полный Rust inventory

Группировка по файлу и решению; каждый найденный test function перечислен один раз.
Причина ignore приведена буквально как очередь переноса, а не подтверждённый target design.

### `app/examples/compare_snapshots.rs`

| Решение | Тесты |
|---|---|
| оставить на месте; полный semantic audit не выполнен | `comparison_preserves_argument_order_and_literal_values` |

### `app/examples/support/sql.rs`

| Решение | Тесты |
|---|---|
| оставить на месте; полный semantic audit не выполнен | `parameter_values_keep_sql_null_and_quote_semantics`, `bindings_support_arbitrary_names_typed_sets_and_empty_sets`, `declared_parameter_without_a_value_fails`, `undeclared_binding_fails`, `forward_cte_reference_fails`, `calendar_boundary_and_unknown_timezone` |

### `app/src/bin/typeql-check.rs`

| Решение | Тесты |
|---|---|
| оставить на месте; полный semantic audit не выполнен | `binary_allocator_records_semantic_requests` |

### `app/src/descriptor.rs`

| Решение | Тесты |
|---|---|
| оставить на месте; полный semantic audit не выполнен | `descriptor_contract_and_sdk_precedence`, `dependency_requires_an_exact_complete_declaration` |

### `app/src/engine_host/tests.rs`

| Решение | Тесты |
|---|---|
| перенесены в отдельный модуль | `repeated_binding_preserves_references_but_executor_rebind_resets_them`, `disconnected_writer_aborts_and_unblocks_another_session`, `batches_preserve_order_and_session_ownership`, `failed_write_is_reported_at_its_boundary_and_rolls_back_the_callback`, `writes_and_module_reads_require_an_explicit_begin_after_connect_and_abort`, `oversized_reply_returns_an_error_instead_of_holding_the_session`, `external_sigkill_rolls_back_an_uncommitted_module_result` |

### `app/src/input_provider.rs`

| Решение | Тесты |
|---|---|
| оставить на месте; полный semantic audit не выполнен | `owner_retains_only_observed_values_after_the_launcher_disconnects` |

### `app/src/local_transport.rs`

| Решение | Тесты |
|---|---|
| оставить на месте; полный semantic audit не выполнен | `listener_wait_observes_queued_connections_and_timeouts` |

### `app/src/model_builder.rs`

| Решение | Тесты |
|---|---|
| оставить на месте; полный semantic audit не выполнен | `wait_checks_newly_observed_inputs_before_returning_ready`, `saved_checks_stamps_synchronously_and_preserves_the_accepted_version` |

### `app/src/native_lsp.rs`

| Решение | Тесты |
|---|---|
| оставить на месте; полный semantic audit не выполнен | `hover_links_exact_selected_name_and_candidate_cell_only` |

### `app/src/platform.rs`

| Решение | Тесты |
|---|---|
| оставить на месте; полный semantic audit не выполнен | `canonical_document_uris_keep_files_and_resolve_missing_descendants`, `file_uri_round_trips_unix_drive_and_unc_paths` |

### `app/src/syntax/tests.rs`

| Решение | Тесты |
|---|---|
| перенесены в отдельный модуль | `saved_namespace_view_uses_the_same_literal_address`, `rejects_strings_and_resolves_member_calls`, `resolves_local_bindings_and_ignores_bare_keys_and_strings`, `ordinary_record_keys_do_not_resolve_as_lua_variables`, `completion_does_not_treat_concatenation_or_varargs_as_member_access`, `completion_keeps_valid_receivers_and_source_intact`, `completes_empty_and_partial_fields_from_the_ast`, `rejects_comments_and_all_lua_string_forms`, `document_symbols_and_highlighting_do_not_need_a_model` (в `app/src/syntax/cold_start_tests.rs`) |
| Сохранить проверки сохранённых файлов и UTF-16. Удалён неиспользуемый строгий token_edits; восстановление по token_edits_recover остаётся в core/src/storage/source.rs. | `converts_lsp_utf16_positions_without_losing_the_identifier_range` |
| разобрать/переписать, шаг 4; механизм удалить, поведение сохранить | `keeps_bindings_inside_their_lexical_scope` |
| переписать/включить: isolated timing check: make responsiveness-check | `large_document_tokens_are_linear_in_lines_and_keep_utf16_columns` |

### `app/src/syntax_propagation_tests.rs`

| Решение | Тесты |
|---|---|
| сохранить проверку корректной правки, переписать восстановление на консервативную публикацию ошибки всего модуля (5.5) | `another_declaration_in_the_changed_file_is_current_after_saved_rebuild`, `a_broken_constructor_invalidates_the_whole_module_without_replay` |
| удалить отсрочку. Проверки нулевого выполнения и исходной причины у алиаса и вызывающего модуля перенесены в `a_broken_constructor_invalidates_the_whole_module_without_replay` | `broken_constructor_rebuild_executes_only_the_changed_module` |
| включить с целевым контрактом. Незакрытый комментарий аннулирует прежний результат модуля без выполнения | `an_unclosed_comment_replaces_the_previous_module_result_with_an_error` |

### `app/src/web/address.rs`

| Решение | Тесты |
|---|---|
| оставить на месте; полный semantic audit не выполнен | `arguments_and_derived_generation_survive_saved_urls` |

### `app/src/web/auth.rs`

| Решение | Тесты |
|---|---|
| оставить на месте; полный semantic audit не выполнен | `jwt_verifies_and_refreshes_with_plain_escaped_and_encrypted_keys`, `selects_only_requested_secret_and_sanitizes_errors` |

### `app/src/web/freshness.rs`

| Решение | Тесты |
|---|---|
| оставить на месте; полный semantic audit не выполнен | `prebuilt_assets_need_no_node_and_detect_missing_or_changed_inputs` |

### `app/src/web/in_flight.rs`

| Решение | Тесты |
|---|---|
| оставить на месте; полный semantic audit не выполнен | `concurrent_clients_share_the_workspace_queue`, `last_subscriber_cancels_started_and_queued_work`, `dropping_one_of_two_subscribers_keeps_the_running_job`, `subscribers_share_queue_capacity_and_other_subscribers_survive` |

### `app/src/web/query.rs`

| Решение | Тесты |
|---|---|
| оставить на месте; полный semantic audit не выполнен | `integer_bindings_keep_precision_and_work_in_integer_positions`, `execution_keeps_strings_dates_and_repeated_parameters_in_bindings`, `placeholders_preserve_quotes_comments_and_casts`, `sql_numbers_and_arrays_keep_javascript_number_formatting`, `typed_values_reject_injection` |

### `app/src/web/settings.rs`

| Решение | Тесты |
|---|---|
| оставить на месте; полный semantic audit не выполнен | `runtime_paths_follow_the_resolved_project_and_assets_follow_the_library`, `port_accepts_existing_integer_number_formats`, `dotenv_preserves_secrets_without_expansion` |

### `app/src/web/snowflake.rs`

| Решение | Тесты |
|---|---|
| оставить на месте; полный semantic audit не выполнен | `retries_with_same_request_id_polls_loads_partitions_and_preserves_precision`, `cancellation_and_deadline_cancel_pending_statement_with_independent_deadline`, `errors_are_sanitized_and_permanent_failures_are_not_retried`, `incomplete_and_invalid_rows_are_rejected` |

### `app/src/web/tests.rs`

| Решение | Тесты |
|---|---|
| переписать/включить: step 5: Explorer inspect fixture fails before disconnect checks with invalid formula allocation boundary; restore owned inspection first | `disconnect_drops_queued_work_keeps_started_worker_and_reloads_changed_inputs` |
| переписать/включить: step 5: SQL cancellation fixture cannot warm up because physical has no saved evaluator; restore bindings/SQL setup first | `http_disconnect_cancels_sql_and_releases_query_limit` |
| оставить на месте; полный semantic audit не выполнен | `http_request_after_recorded_save_does_not_share_older_work` |

### `app/src/worker.rs`

| Решение | Тесты |
|---|---|
| Сохранены чтение по точному сохранённому адресу и отказ для неподдерживаемых селекторов. | `saved_explorer_link_uses_selected_name_and_reads_without_lua_or_bindings` |
| оставить на месте; полный semantic audit не выполнен | `saved_name_documentation_refreshes_without_executing_modules`, `completed_reply_wins_at_the_deadline_and_cancellation_is_explicit`, `restricted_background_model_times_out_and_the_queue_can_continue`, `saved_failure_before_late_import_keeps_original_cause_and_repairs`, `repaired_disk_module_is_not_poisoned_by_previous_wave_failure`, `ready_declarations_and_dependency_edits_invalidate_presentations`, `cancellation_kills_only_the_request_and_preserves_the_saved_engine`, `reuses_transport_and_module_functions_without_rebuilding_model`, `consumer_edits_and_unrelated_lua_changes_do_not_rebuild_the_saved_model`, `modules_loaded_before_the_model_keep_their_dependency_in_the_registry`, `cached_hover_rejects_a_lock_changed_without_the_manifest`, `reuses_project_and_invalidates_disk_dependencies_even_at_the_same_length`, `a_saved_constructor_binding_is_read_without_executing_modules`, `change_propagation_one_module`, `unchanged_module_constructors_reuse_saved_cell_outputs`, `a_failed_generation_is_not_retained_after_the_dependency_is_repaired` |
| Удалён сценарий старой фабрики проекта. Повтор обычного Lua и сохранённую фабрику покрывают `f1_ordinary_require_values_and_code_reexecute_the_dependent_module` и `f1_saved_namespace_callable_reopens_and_tracks_ordinary_code`. | `module_change_runs_the_project_factory_with_cached_imports` |
| переписать/включить: step 5: derived presentation fixture requires row-field which has no saved evaluator | `saved_editor_roles_and_derived_provenance_use_declarations` |
| разобрать/переписать, шаг 4; механизм удалить, поведение сохранить | `explorer_snapshot_matches_the_lua_publication_and_the_catalog_golden`, `opening_and_closing_saved_builders_preserves_the_graph_and_captured_scopes` |
| переписать/включить: step 2: changed byte input leaves the field String instead of Number; restore byte-read module scheduling through users | `saved_user_byte_reads_invalidate_after_function_metadata_scans` |
| переписать/включить: step 2: legacy module cutoff executes the project as well as the edited module; restore exact one-module scheduling through users | `change_propagation_one_module_legacy_cutoff` |
| переписать/включить: step 7: isolated release 20k budget acceptance | `change_propagation_full_twenty_thousand_declarations` |
| переписать/включить: step 2: changed imported SDK type leaves the factory field String instead of Bool; restore module input scheduling through users | `imported_sdk_values_refresh_through_the_project_factory` |
| переписать/включить: step 2: legacy constructor/module cutoff executes two modules instead of one; restore saved-call memo and module scheduling criteria through users | `unchanged_module_constructors_preserve_legacy_execution_counters` |
| переписать/включить: step 5: native Explorer inspection rejects transient formula allocation boundary before source-path checks | `explorer_keeps_sources_when_parent_pwd_is_another_workspace` |

### `app/src/worker/editor_snapshot_tests.rs`

| Решение | Тесты |
|---|---|
| переписать/включить: step 5: example replay lacks a logical source for saved native source input; restore owned source construction first | `dimensions_entrypoint_replay_keeps_registered_declarations_current` |
| переписать/включить: step 5: realization SQL fixture requires the unported physical saved evaluator | `changing_only_realization_refreshes_sql_with_the_same_result_type` |
| переписать/включить: step 5: public example editor baselines require unported set-source-union, physical and saved logical-source reconstruction; restore owned kernels before exact equivalence | `public_examples_editor_snapshot_equivalence` |

### `app/src/workspace.rs`

| Решение | Тесты |
|---|---|
| оставить на месте; полный semantic audit не выполнен | `generated_lock_tracks_dependency_changes_even_with_a_local_override`, `installed_package_rejects_corruption_and_wrong_pin`, `project_and_library_paths_are_relative_to_the_descriptor` |

### `app/src/workspace_owner.rs`

| Решение | Тесты |
|---|---|
| оставить на месте; полный semantic audit не выполнен | `client_sends_only_observed_environment_digests_after_peer_verification` |

### `app/tests/build_cache.rs`

| Решение | Тесты |
|---|---|
| оставить на месте; полный semantic audit не выполнен | `cargo_waits_for_the_cache_lock` |

### `app/tests/cli.rs`

| Решение | Тесты |
|---|---|
| переписать/включить: step 5: legacy native project repair fails with unresolved graph reference @typeql:2:1; target C4 repair remains covered | `repaired_module_removes_committed_semantic_diagnostics` |
| переписать/включить: step 5: legacy SQL repair fixture fails because sdk has no owned constructor; target C4 CLI error repair remains covered | `sql_rejects_an_unused_model_error_and_succeeds_after_repair` |
| переписать/включить: step 5: restarted native query construction fails because sdk has no owned constructor | `ready_query_survives_process_restart_without_running_model_modules` |
| переписать/включить: step 5: callable SQL fixture requires physical which has no saved evaluator | `ready_callable_misses_keep_project_identity_after_reading_model_in_one_owner` |
| переписать/включить: step 5: legacy reopened Explorer construction fails because sdk has no owned constructor | `ready_explorer_reopens_without_replaying_model_and_preserves_its_description` |
| переписать/включить: step 5: namespace SQL fixture requires materialized_as which has no saved evaluator | `sql_lists_direct_namespace_queries` |
| переписать/включить: step 5: native asof materialization fails with unknown project reference @typeql:2:53 | `durable_restart_rebinds_sources_decoded_from_asof_formulas` |
| переписать/включить: step 5: durable native project replay fails with unknown project reference @typeql:2:8:native | `durable_owner_restart_reuses_definitions_plans_and_callable_bindings` |
| оставить на месте; полный semantic audit не выполнен | `run_keeps_the_calling_directory_when_the_project_is_redirected` |
| переписать/включить: step 5: filtered CLI inspect requires physical which has no saved evaluator | `public_cli_uses_an_unrelated_project` |

### `app/tests/dependency_lock.rs`

| Решение | Тесты |
|---|---|
| оставить на месте; полный semantic audit не выполнен | `cli_generates_and_checks_lock_without_loading_a_model_or_sdk` |

### `app/tests/dev_cargo_environment.rs`

| Решение | Тесты |
|---|---|
| оставить на месте; полный semantic audit не выполнен | `nested_cargo_does_not_rebuild_when_launcher_manifest_metadata_changes` |

### `app/tests/diagnostic_retention.rs`

| Решение | Тесты |
|---|---|
| оставить на месте; полный semantic audit не выполнен | `retention_age_budget_recent_and_symlinks`, `old_directories_are_deleted_but_recent_descendants_are_protected` |

### `app/tests/embedded_lua.rs`

| Решение | Тесты |
|---|---|
| оставить на месте; полный semantic audit не выполнен | `embedded_runtime_preserves_data_debug_and_pure_lua_without_external_tools`, `script_exit_code_and_stdout_pass_through_the_host`, `explicit_scripts_keep_independent_namespaces_and_check_reports_semantic_errors`, `semantic_commands_keep_their_protected_call_after_global_replacement`, `engine_identity_is_a_stable_build_constant`, `cli_run_reads_from_its_foreground_terminal`, `restricted_protected_calls_preserve_tracebacks_and_coroutine_yields`, `cli_spec_commands_isolate_modules_and_globals_and_reject_stale_indices` |
| Оставить проверки Lua-маркеров и недопустимых таблиц при переходе IPC на MessagePack. | `transport_rejects_lossy_lua_values_and_preserves_json_markers` |
| Старый сценарий снят ранее. Независимые ошибки скриптов проверяет explicit_scripts_keep_scoped_construction_errors_in_independent_namespaces. | `explicit_script_binary_barriers_keep_owner_only_namespaces_outside_the_model_user_graph` |

### `app/tests/engine_host_lsp.rs`

| Решение | Тесты |
|---|---|
| оставить на месте; полный semantic audit не выполнен | `saved_input_change_during_build_restarts_once_for_the_new_version`, `restricted_query_deadline_does_not_limit_the_saved_builder`, `shutdown_of_one_client_preserves_the_owner_and_other_client`, `pull_diagnostics_are_scoped_to_connection_and_all_inputs`, `shutdown_of_an_idle_builder_cannot_lose_an_input_notification`, `root_alias_reuses_owner_and_incompatible_peer_cannot_stop_it`, `owner_crash_reconnects_and_resynchronizes_the_open_client`, `invalid_cold_definition_is_a_request_error_and_the_server_keeps_serving`, `saved_diagnostics_move_after_a_comment_edit`, `independent_modules_progress_and_cyclic_imports_finish_with_diagnostics` |
| переписать/включить: step 2: changing an imported SDK type returns empty hover instead of Bool; restore discovered module-input scheduling through users | `a_dependency_discovered_during_build_keeps_its_prebuild_input_version` |
| переписать/включить: step 2: changing a closed imported SDK dependency leaves hover empty; restore saved dependency scheduling through users | `a_closed_dependency_changed_on_disk_recalculates_without_reopening` |

### `app/tests/file_visibility.rs`

| Решение | Тесты |
|---|---|
| оставить на месте; полный semantic audit не выполнен | `whole_file_use_before_and_after_expression_has_the_same_cell`, `own_export_without_use_is_not_visible_and_equal_domains_have_no_priority`, `independent_virtual_declarations_conflict_but_alias_and_structural_cse_survive`, `top_level_use_checks_the_actual_frame_including_tail_calls_and_aliases`, `file_namespace_is_an_ordinary_global_namespace_with_dynamic_exports`, `explicit_views_and_include_preserve_the_chosen_object`, `namespace_import_does_not_require_a_file_and_mutual_use_is_not_a_loading_cycle`, `a_helper_uses_its_definition_file_scope_including_tail_returns`, `dot_only_api_rejects_named_local_signature_brackets_and_metric_calls`, `same_namespace_virtual_dimensions_conflict_and_distinct_namespaces_remain_nominal`, `name_cycle_self_and_pair_are_original_operations_with_closed_chains_and_stable_cutoff`, `name_cycle_long_and_fanout_components_diagnose_every_metric`, `name_cycle_cross_module_break_edge_repairs_dependents_and_collects_rejections`, `namespace_memo_canonical_arguments_recreate_collected_nominal_results`, `namespace_memo_structural_cse_keeps_both_caller_roots_until_last_removal`, `namespace_memo_retained_second_caller_does_not_retain_the_first_nominal`, `namespace_memo_presentation_tracks_current_source_without_changing_identity`, `namespace_saved_provider_substitution_repairs_original_errors_without_consumer_lua`, `saved_type_alias_views_and_provider_edits_read_current_names_without_lua_on_requests`, `saved_type_aliases_do_not_replace_exact_subtypes_or_use_hidden_exports`, `saved_type_aliases_format_exact_nullable_and_shortest_union_covers`, `saved_type_aliases_use_executed_include_and_metric_views`, `selected_binding_provenance_uses_saved_import_alias_and_current_name_metadata`, `namespace_export_reexecution_replaces_own_candidates_and_updates_saved_consumers`, `compound_metric_domains_publish_and_rebind_saved_consumers`, `direct_namespace_aliases_follow_saved_rebinding_without_consumer_lua`, `direct_alias_deletion_error_and_cycle_repair_preserve_independent_cells_and_metadata`, `memo_returned_actual_namespace_reference_keeps_its_source_after_replay`, `failed_module_before_late_use_keeps_its_cause_after_owner_reopen` |
| Удалены прежние сценарии регистрации областей, наблюдателей собственного namespace и Lua-callback map. Действующие правила проверяют `d5_crossing_and_unknown_domains_fail_registration_even_when_hidden`, `hidden_specific_declaration_cannot_shadow_visible_general_declaration`, `editor_completion_reports_ambiguity_with_declarations_and_import_scope` и `d3_use_options_only_transform_metrics_and_include_is_explicit`. | `nested_domains_conflict_until_import_names_are_distinct`, `incomparable_domains_conflict_with_both_declaration_places`, `hiding_a_nested_domain_collision_preserves_the_unique_broad_read`, `namespace_map_receives_rust_transformed_names_after_only_hide_rename_prefix_suffix`, `namespace_disjoint_own_publication_keeps_the_same_observed_read_without_lua_replay`, `same_namespace_different_domains_are_rejected_and_first_binding_survives`, `shared_unused_scope_conflicts_belong_to_both_readers_and_repair_without_replay` |
| переписать/удалить механизм, шаг 5 (F.2); поведение сохранить | `module_barrier_own_unnamed_binary_fails_atomically_and_code_edit_recovers`, `module_barrier_foreign_reexport_requires_a_free_key`, `module_barrier_mixed_structural_outputs_cycle_and_break_edge_recover_without_replay`, `module_barrier_single_closing_read_diagnoses_the_whole_fanout_component`, `module_barrier_consumed_retiring_own_metric_is_not_erased_by_cleanup`, `module_barrier_same_read_external_candidate_change_recovers_and_late_writer_reexecutes`, `owner_only_raw_binary_barrier_remains_supported`, `late_file_use_after_actual_barrier_cannot_replay_a_stale_lua_branch`, `namespace_barrier_null_metadata_and_nil_return_slots_keep_the_nonnull_type`, `namespace_mid_module_foreign_barrier_keeps_early_published_and_not_yet_republished_outputs`, `namespace_memo_replayed_helper_declaration_still_causes_its_actual_owners_barrier_cycle` |
| разобрать/переписать, шаг 4; механизм удалить, поведение сохранить | `saved_visible_type_aliases_choose_shortest_then_lexical_and_share_completion_context` |

### `app/tests/lsp_cancellation.rs`

| Решение | Тесты |
|---|---|
| оставить на месте; полный semantic audit не выполнен | `cancellation_and_shutdown_interrupt_busy_workers_and_queued_requests` |

### `app/tests/lsp_inputs.rs`

| Решение | Тесты |
|---|---|
| разобрать/переписать, шаг 4; механизм удалить, поведение сохранить | `large_saved_models_ignore_unsaved_text_with_default_and_overridden_disk_stores` |
| оставить на месте; полный semantic audit не выполнен | `large_saved_models_complete_fields_with_default_and_overridden_disk_stores`, `saved_namespace_helpers_are_not_inferred_from_the_caller_file` |

### `app/tests/lsp_security.rs`

| Решение | Тесты |
|---|---|
| оставить на месте; полный semantic audit не выполнен | `local_projects_use_the_normal_runtime_by_default`, `real_editor_worker_blocks_the_metatable_escape_and_host_library_mutation`, `opening_a_dependency_remains_responsive_while_the_builder_is_busy`, `edits_and_explicit_cancellation_do_not_wait_for_unrelated_explorer_work`, `a_full_queue_keeps_edits_and_cancellation_responsive` |

### `app/tests/packaging.rs`

| Решение | Тесты |
|---|---|
| оставить на месте; полный semantic audit не выполнен | `runtime_tree_contains_only_lua_sources` |
| переписать/включить: requires typeql-dev package and TYPEQL_TEST_PACKAGE | `generated_package_has_no_native_lua_dependency_and_valid_checksums` |

### `app/tests/persistent_model.rs`

| Решение | Тесты |
|---|---|
| оставить на месте; полный semantic audit не выполнен | `initialize_and_shutdown_remain_responsive_while_preparation_waits_for_database_lock` |
| переписать/включить: step 5: persisted native identity fixture requires physical which has no saved evaluator | `restored_identity_metric_keeps_its_owner_without_rebuilding_the_registry` |
| переписать/включить: step 5: persisted set-union SQL fixture requires physical which has no saved evaluator | `set_union_fact_identity_survives_saved_plan_and_result_restarts` |
| переписать/включить: step 5: persisted CLI/LSP SQL setup requires physical which has no saved evaluator | `default_disk_model_serves_cli_and_restarted_lsp_without_reexecuting_modules` |
| переписать/включить: step 5: this persisted SQL crash fixture fails at physical setup before owner termination; target transaction rollback tests remain active | `killing_an_owner_mid_transaction_preserves_the_last_completed_model` |
| переписать/включить: step 5: persisted SQL source-edit fixture requires physical which has no saved evaluator | `saved_source_changes_invalidate_the_persisted_model` |
| переписать/включить: step 5: concurrent persisted SQL model setup requires physical which has no saved evaluator | `concurrent_cli_processes_share_one_completed_default_model` |
| переписать/включить: requires TYPEQL_PREVIOUS_RUNTIME with matching storage and semantics versions | `compiled_engine_change_preserves_model_with_the_same_storage_and_semantics` |

### `app/tests/project_layout.rs`

| Решение | Тесты |
|---|---|
| переписать/включить: requires release artifacts and the built Angular frontend; run make layout-check | `separate_project_runtime` |

### `app/tests/saved_rebuild.rs`

| Решение | Тесты |
|---|---|
| оставить на месте; полный semantic audit не выполнен | `did_change_without_save_uses_disk_hover`, `save_records_pending_without_parse_or_lua`, `first_request_after_save_rebuilds_and_waits`, `two_saves_coalesce_until_one_request`, `request_without_save_reports_zero_rebuild_work`, `save_during_rebuild_waits_for_the_next_revision`, `rebuild_and_check_build_saved_files_and_check_fails`, `failed_rebuild_rolls_back_and_next_request_retries_pending`, `one_of_twenty_saved_modules_executes_and_rebuilds_only_users`, `saved_trivia_produces_zero_module_or_cell_work`, `moving_saved_declaration_only_rewrites_name_locations`, `unchanged_owner_restart_creates_no_cells`, `a_created_module_is_discovered_and_built_on_the_next_request` |
| переписать/включить: step 2: legacy cutoff also executes demo.model after demo.m0; restore exact one-module scheduling through users | `one_of_twenty_saved_modules_preserves_legacy_execution_cutoff` |

### `app/tests/saved_syntax.rs`

| Решение | Тесты |
|---|---|
| перенести на проверку LSP и CLI для F.3–4, включая перезапуск владельца | `saved_syntax_reaches_graph_users_and_editor_queries_with_the_current_span` |

### `app/tests/support/aggregates.rs`

| Решение | Тесты |
|---|---|
| Проверки результата, изменения ключа и выполнения потребителя сохранены. Счётчик барьеров удалён. | `aggregate_saved_provider_key_value_changes_and_repair_preserve_consumer_execution` |
| оставить на месте; полный semantic audit не выполнен | `owned_metric_reader_keeps_name_docs_definitions_completion_and_method_hover`, `expression_export_comments_are_authoritative_in_saved_inspection` |
| Удалены тесты старого логического интерфейса и документации прежней формы. Документацию сохранённого объявления проверяет `expression_export_comments_are_authoritative_in_saved_inspection`. | `logical_namespace_expression_documentation_spec`, `logical_interface_operations_keep_the_symbolic_receiver` |

### `app/tests/support/application.rs`

| Решение | Тесты |
|---|---|
| оставить на месте; полный semantic audit не выполнен | `application_provider_body_rebinding_and_error_repair_preserve_consumer_lua_and_domain` |

### `app/tests/support/case.rs`

| Решение | Тесты |
|---|---|
| оставить на месте; полный semantic audit не выполнен | `case_narrowing_keeps_the_receiver_domain_and_repairs_saved_names_without_consumer_lua`, `case_public_literals_order_defaults_and_retired_names`, `case_over_independent_base_union_uses_namespace_bindings_and_saved_substitution` |

### `app/tests/support/dates.rs`

| Решение | Тесты |
|---|---|
| оставить на месте; полный semantic audit не выполнен | `temporal_saved_provider_body_unit_and_type_changes_update_owned_plans_and_hover_without_consumer_lua` |

### `app/tests/support/dimension_products.rs`

| Решение | Тесты |
|---|---|
| оставить на месте; полный semantic audit не выполнен | `public_dimension_product_sources_and_projections_rebind_without_consumer_lua`, `saved_local_structural_product_receiver_chain_has_hover` |

### `app/tests/support/membership.rs`

| Решение | Тесты |
|---|---|
| оставить на месте; полный semantic audit не выполнен | `membership_provider_value_target_and_error_repair_recompute_without_consumer_lua`, `shared_static_set_aliases_keep_separate_name_reads_and_retarget_declared_returns_without_lua`, `public_membership_method_names_keep_unique_named_metric_precedence` |

### `app/tests/support/nil.rs`

| Решение | Тесты |
|---|---|
| оставить на месте; полный semantic audit не выполнен | `nil_export_replacement_reopen_and_comparison_error_repair_rebuild_saved_users`, `undeclared_module_global_is_owned_error_and_repair_preserves_standards_require_and_external_reads` |

### `app/tests/support/projections.rs`

| Решение | Тесты |
|---|---|
| оставить на месте; полный semantic audit не выполнен | `public_projection_value_type_name_rebinding_errors_and_repair_use_saved_parent` |

### `app/tests/target_acceptance.rs`

| Решение | Тесты |
|---|---|
| переписать/включить: step 4: retained legacy project/named-local/entry-factory fixture; port this operation through the namespace API (active target coverage: file_visibility) | `c4_graph_only_invalid_result_is_diagnostic_and_cli_failure`, `c4_provider_name_repair_rebuilds_errors_without_consumer_lua`, `c2_saved_conditionals_recompute_without_consumer_lua`, `c2_saved_coalesce_recomputes_without_consumer_lua`, `c2_saved_unary_recomputes_without_consumer_lua`, `c2_saved_basic_calls_recompute_without_consumer_lua`, `c2_cross_module_descendants_rebuild_without_executing_unchanged_lua`, `c2_an_unchanged_exported_factory_body_executes_zero_times`, `c2_anonymous_factory_outputs_follow_graph_rewrites_and_survive_another_memo_hit`, `c2_named_factory_outputs_keep_the_original_symbolic_name`, `c2_same_name_and_domain_with_different_call_arguments_reports_ambiguity`, `c3_removing_the_entry_factory_retires_its_old_declarations_and_call_roots`, `c2_distinct_public_names_from_different_call_arguments_remain_independent`, `c2_created_declarations_recreate_the_canonical_cell_when_code_reverts`, `c2_cold_literal_branches_have_completed_number_metric_results`, `c4_saved_unary_type_error_keeps_its_cause_and_repairs_without_consumer_lua`, `c4_saved_conditional_type_errors_keep_their_cause_and_repair_without_consumer_lua`, `c4_saved_coalesce_type_error_keeps_its_cause_and_repairs_without_consumer_lua`, `c2_coalesce_provider_only_nullable_type_change_replaces_consumer_type_and_plan`, `c2_conditionals_provider_only_nullable_type_change_replaces_consumer_type_and_plan`, `c2_saved_products_recompute_without_consumer_lua`, `c4_saved_products_preserve_original_errors_and_repair_independently_without_lua` |
| переписать/включить: step 6 | `c5_bases_are_nominal_and_structural_formulas_share_one_cell` |
| переписать/включить: step 5 | `c6_physical_binding_changes_sql_but_creates_no_logical_cells` |
| переписать/включить: step 4 | `d7_hover_and_execution_choose_the_same_candidate_in_examples` |
| переписать/включить: step 6: Integer \| {0:Number} canonical normalization | `c2_coalesce_literal_fallback_has_the_canonical_integer_result` |

### `app/tests/workspace_owner.rs`

| Решение | Тесты |
|---|---|
| оставить на месте; полный semantic audit не выполнен | `explorer_is_owned_and_stop_closes_http_and_all_client_sessions`, `knowing_the_http_port_does_not_grant_workspace_access`, `foreground_web_sigint_detaches_without_stopping_other_clients`, `unused_explorer_waits_for_explicit_owner_stop`, `stale_tcp_discovery_is_never_contacted_and_socket_is_private`, `http_uses_saved_files_and_exposes_no_environment`, `semantic_errors_commit_but_executor_failures_roll_back_until_retry` |

### `core/src/arena.rs`

| Решение | Тесты |
|---|---|
| Удалены проверки handles Arena и закрытия нативного плана. Активные тесты графа проверяют сохранённые CellId и прямые зависимости. | `identical_nodes_share_handles_and_queries_keep_sparse_ids`, `compile_closes_persistent_formulas_without_lua_nodes`, `transformations_return_handles_and_keep_original_nodes_immutable`, `registered_plans_close_transitively_and_preserve_explicit_reverse_updates`, `registered_runtime_targets_close_their_plan_without_lua_discovery`, `runtime_sources_are_closed_and_missing_declarations_are_rejected` |

### `core/src/arena_transform_tests.rs`

| Решение | Тесты |
|---|---|
| Удалены проверки обхода Arena, переименования нативных handles и сравнения двух сериализаторов. См. раздел «Живые нативные пути шага 5». | `shared_roots_reuse_unchanged_nodes_and_process_each_dag_node_once`, `pullback_projection_precedes_identity_and_visits_nested_candidates`, `rebase_preserves_nested_source_boundaries_and_source_metadata`, `registered_keys_match_legacy_keys_for_formula_variants_and_renamed_fields`, `current_runtime_sources_targets_and_plan_identity_are_seen_after_updates`, `malformed_handles_cycles_and_runtime_sources_return_errors_without_borrow_panics`, `external_adapter_keeps_origin_metadata_and_matches_the_legacy_algorithm` |

### `core/src/catalog.rs`

| Решение | Тесты |
|---|---|
| Удалён тест восстановления нативного каталога. Явные каталоги и декодеры проверяют app/tests/declarations_api.rs и SQL-манифесты. | `membership_source_survives_a_fresh_owner_without_lua_runtime_aliases` |

### `core/src/context.rs`

| Решение | Тесты |
|---|---|
| Удалены проверки контекста Arena и переоткрытия её формул. Сохранённая модель и публикация проверяются на Cells и Names. | `persisted_formula_dag_reopens_in_a_fresh_owner_and_keeps_shared_arguments`, `isolated_contexts_are_released_and_nested_calls_restore_the_owner` |

### `core/src/dependencies.rs`

| Решение | Тесты |
|---|---|
| Удалён старый API поиска нативной метрики по зависимостям. Циклы проверяются на сохранённом графе. | `reads_current_canonical_metrics_through_cycles_and_filter_conditions` |

### `core/src/error.rs`

| Решение | Тесты |
|---|---|
| оставить на месте; полный semantic audit не выполнен | `messages_cannot_impersonate_control_errors` |

### `core/src/explorer/budget.rs`

| Решение | Тесты |
|---|---|
| оставить на месте; полный semantic audit не выполнен | `bounds_wide_presentations_deterministically_and_preserves_root` |

### `core/src/explorer/graph.rs`

| Решение | Тесты |
|---|---|
| оставить на месте; полный semantic audit не выполнен | `identical_metric_keeps_canonical_target_with_redundant_literal_in_inspection` |

### `core/src/explorer/mod.rs`

| Решение | Тесты |
|---|---|
| удалён вместе с проверками старого графа | `provenance_reads_typed_arena_and_bounds_cycles` |

### `core/src/explorer/model.rs`

| Решение | Тесты |
|---|---|
| оставить на месте; полный semantic audit не выполнен | `paths_are_relative_to_the_project_regardless_of_source_folder` |

### `core/src/formula.rs`

| Решение | Тесты |
|---|---|
| оставить на месте; полный semantic audit не выполнен | `rejects_unknown_variants_bad_reference_types_and_unknown_fields`, `absent_required_references_are_errors_and_optional_metadata_stays_optional`, `one_walk_handles_branches_named_fields_and_source_dimensions` |

### `core/src/inspection.rs`

| Решение | Тесты |
|---|---|

### `core/src/metric_create.rs`

| Решение | Тесты |
|---|---|
| Удалён тест нативного конструктора с изменяемым родителем. Действующие декларации и наследование проверяются в core/src/semantic_plan/evaluation и app/tests/declarations_api.rs. | `creation_reads_current_parents_and_honors_explicit_nullability` |

### `core/src/module_graph/executor.rs`

| Решение | Тесты |
|---|---|
| Удалены тесты очереди module_work и старого executor. Точные причины сохранённых ошибок и восстановление проверяет `saved_failure_before_late_import_keeps_original_cause_and_repairs`, устойчивость к сдвигу строк — `saved_rethrown_lua_error_has_one_cell_after_shifting_both_files`. | `module_work_enumeration_retains_unstarted_rows_and_a_later_external_event`, `module_errors_keep_semantic_causes_without_source_prefixes_or_tracebacks` |

### `core/src/module_graph/identity_tests.rs`

| Решение | Тесты |
|---|---|
| оставить на месте; полный semantic audit не выполнен | `conditional_members_keep_contracts_and_exact_literal_fallbacks`, `independent_runs_and_positions_preserve_cell_identity`, `nominal_type_hash_uses_namespace_and_not_a_native_key`, `inference_shape_reuses_input_types_after_formula_changes`, `shared_error_cells_preserve_each_references_original_cause`, `error_results_distinguish_causes_and_ignore_declaration_locations`, `changed_binary_formulas_keep_the_descendants_type_hash`, `namespace_ranges_keep_actual_owners_without_a_duplicate_export_catalogue` |
| переписать/удалить механизм, шаг 5 (F.2); поведение сохранить | `a_memory_engine_with_its_own_saved_module_frame_diagnoses_a_real_barrier_cycle` |

### `core/src/module_graph/native_view.rs`

| Решение | Тесты |
|---|---|
| Удалена проверка нативной проекции и её повторного декодирования. Сохранённые проекции вычисляются по CellId. | `projected_metric_and_type_survive_scratch_and_next_decode_without_saved_writes` |

### `core/src/module_graph/restored_domains.rs`

| Решение | Тесты |
|---|---|
| переписать/включить: step 5: retire mutable native project publication and queued composition projections | `a_new_publication_omits_old_dimensions_with_queued_projection_work` |
| переписать/включить: step 5: retire cold native facade reconstruction; saved field extension has no owned constructor yet | `a_cold_saved_dimension_accepts_members_without_replaying_its_constructor` |

### `core/src/module_graph/tests.rs`

| Решение | Тесты |
|---|---|
| оставить на месте; полный semantic audit не выполнен | `lua_catalog_registration_is_retired`, `rejected_records_without_project_keep_the_cause_and_clear_after_repair`, `changing_realization_does_not_invalidate_a_logical_member`, `cold_product_construction_retains_owned_cells_across_commit` |
| Удалена проверка копирования метаданных нативного типа. Имена и CellId сохранённых типов читаются непосредственно. | `cold_type_metadata_copy_uses_the_saved_declaration_cell` |
| переписать/включить: step 5: retire restored native declaration handle equality; owned immutable declaration identity is covered separately | `restored_identity_members_keep_their_declaration_and_formula` |
| переписать/удалить механизм, шаг 5 (F.2); поведение сохранить | `anonymous_type_projection_is_identical_at_construction_and_read_barriers` |
| переписать/включить: step 5: retire distinct native alias facade handles; recover name origins through owned names | `native_type_aliases_preserve_each_name_origin_and_store` |
| переписать/включить: step 5: retire bare native type facade publication; owned dimension reconstruction does not support view aliases yet | `bare_type_publication_does_not_adopt_an_unrelated_owned_view` |
| переписать/включить: step 5: retire cold storage identity reconstruction from unregistered native type keys | `cold_nominal_identities_share_source_path_spellings_but_not_declarations` |

### `core/src/project_stores.rs`

| Решение | Тесты |
|---|---|

### `core/src/read_model.rs`

| Решение | Тесты |
|---|---|
| оставить на месте; полный semantic audit не выполнен | `saved_revision_zero_and_one_are_presentation_strings_in_a_read_only_context`, `saved_explorer_reads_logical_result_and_exact_current_name_without_bindings` |

### `core/src/read_model/owned_metrics.rs`

| Решение | Тесты |
|---|---|
| оставить на месте; полный semantic audit не выполнен | `terminal_metric_reads_preserve_current_names_without_writes_or_bindings` |

### `core/src/semantic_plan.rs`

| Решение | Тесты |
|---|---|
| Удалены тесты пути бинарных операций через закрытый граф нативных узлов. Действующие операции используют прямые Cell inputs. | `binary_plan_has_only_its_formal_cell_inputs_and_nested_owned_nodes`, `saved_cell_operands_use_binary_semantics_without_catalog_or_arena` |

### `core/src/semantic_plan/basic.rs`

| Решение | Тесты |
|---|---|
| Удалена проверка прежней обвязки арифметики, сравнений и источников. Действующие операции проверяет `saved_basic_operations_share_types_plans_and_primary_errors_with_local_inputs`. | `comparison_boolean_and_null_guards_and_source_validation_use_one_body` |

### `core/src/semantic_plan/inference.rs`

| Решение | Тесты |
|---|---|
| оставить на месте; полный semantic audit не выполнен | `ordered_fallback_keeps_false_zero_empty_string_and_only_reachable_types`, `existing_case_guard_assumptions_and_unknown_default_feed_coalesce` |
| Удалён тест прежнего представления связанных исходов типизации. Действующие coalesce и case тестируются через сохранённые планы. | `declared_source_worlds_preserve_correlated_missing_fields` |

### `core/src/semantic_plan/saved.rs`

| Решение | Тесты |
|---|---|
| оставить на месте; полный semantic audit не выполнен | `saved_product_error_without_an_explicit_return_type_remains_selectable`, `saved_product_source_guards_and_error_repair_keep_the_original_formula`, `saved_product_preserves_exact_literals_and_ordered_shape`, `coalesce_null_fallback_retains_domain_and_distinct_formula_hashes`, `saved_conditionals_preserve_false_zero_empty_and_null_else_paths`, `saved_coalesce_uses_ordered_inference_with_local_inputs`, `saved_chain_recomputes_values_with_stable_types_and_direct_input_leaves`, `literal_operands_are_owned_nodes_without_synthetic_cell_edges`, `unsupported_and_internal_failures_never_become_completed_model_errors`, `saved_dependents_keep_the_original_error_without_calling_semantics_again`, `a_checked_name_miss_repairs_the_saved_member_without_lua_and_losers_can_become_ambiguous`, `direct_input_saved_chain_compiles_like_the_flat_owned_plan_with_local_inputs`, `lookup_checks_domains_and_unselected_body_edits_keep_identity`, `universal_literal_formulas_are_source_free_and_nominal_formulas_retain_their_population`, `saved_basic_operations_share_types_plans_and_primary_errors_with_local_inputs` |
| переписать/удалить механизм, шаг 5 (F.2); поведение сохранить | `barrier_cycles_follow_selected_names_and_transitive_cells_without_cse_false_ownership` |

### `core/src/semantic_plan/saved/scopes.rs`

| Решение | Тесты |
|---|---|
| Удалены тесты прежнего индексирования scope. Изменение view и зависимых имён проверяет `namespace_include_refreshes_saved_reads_after_exports_and_dependencies_change`. | `unused_collision_and_sparse_repair_keep_valid_scope_identity`, `include_leaf_dependencies_support_sparse_checks_and_view_repair` |

### `core/src/semantic_plan/saved/tests/aggregate.rs`

| Решение | Тесты |
|---|---|
| оставить на месте; полный semantic audit не выполнен | `saved_aggregates_have_key_domains_pre_group_null_filters_and_direct_tuple_inputs`, `saved_aggregate_family_empty_keys_fact_count_and_original_error_repair`, `saved_aggregate_nullable_values_empty_key_domain_and_nonnull_false_zero_empty_string`, `saved_aggregate_duration_rules_reuse_temporal_typing`, `aggregate_presentation_preserves_pre_group_filters_and_fact_counts` |

### `core/src/semantic_plan/saved/tests/application.rs`

| Решение | Тесты |
|---|---|
| оставить на месте; полный semantic audit не выполнен | `strict_application_checks_null_wider_disjoint_unknown_and_keeps_direct_sources`, `relation_chain_pullback_uses_selected_fields_identity_and_strict_constant_guards`, `grouped_filtered_application_preserves_input_and_keys_in_member_and_at`, `filtered_function_keeps_exact_population_guard_and_substitutes_underlying_fields`, `nominal_group_and_filter_bodies_bind_the_receiver_without_capturing_query_populations`, `compound_function_domain_guards_its_whole_population_on_a_wider_receiver`, `defined_union_function_domain_keeps_predicates_when_its_static_type_matches_user` |

### `core/src/semantic_plan/saved/tests/case.rs`

| Решение | Тесты |
|---|---|
| оставить на месте; полный semantic audit не выполнен | `ordered_case_keeps_falsy_values_and_exhaustive_singleton_sets_without_filtering_rows` |

### `core/src/semantic_plan/saved/tests/dates.rs`

| Решение | Тесты |
|---|---|
| оставить на месте; полный semantic audit не выполнен | `saved_temporal_family_uses_owned_scalar_kernel_for_precision_options_and_nullable_operands`, `saved_temporal_errors_retain_causes_and_repair_and_equal_types_keep_distinct_sources`, `saved_date_after_filtered_temporal_max_preserves_owned_group_source_and_arithmetic`, `saved_temporal_binary_literals_and_cells_reach_the_same_validator` |

### `core/src/semantic_plan/saved/tests/dimension_product.rs`

| Решение | Тесты |
|---|---|
| оставить на месте; полный semantic audit не выполнен | `dimension_products_have_direct_ordered_sources_and_structural_projection_metrics`, `saved_product_results_and_names_survive_store_reopen`, `dimension_product_inputs_substitute_with_separate_formula_type_and_primary_error_identity`, `null_components_remain_tuple_facts_and_false_zero_empty_are_bound_values` |

### `core/src/semantic_plan/saved/tests/membership.rs`

| Решение | Тесты |
|---|---|
| оставить на месте; полный semantic audit не выполнен | `literal_membership_is_total_and_keeps_false_zero_empty_string_and_nominal_facts`, `nullable_symbolic_checks_match_the_initial_kernel_and_have_boolean_types_and_distinct_cells`, `metric_as_dimension_uses_nonnullness_and_preserves_target_and_filtered_grouped_sources`, `fixed_finite_set_check_and_its_not_complement_lower_to_total_sql_with_an_explicit_query_source`, `static_namespace_name_reads_reselect_current_cells_with_same_and_different_types`, `public_is_truth_table_distinguishes_no_arguments_empty_list_explicit_null_and_long_lists`, `public_target_lists_keep_defined_populations_and_always_null_metrics_distinct_from_null_literals` |

### `core/src/semantic_plan/evaluation/tests/projection.rs`

| Решение | Тесты |
|---|---|
| Перенесены на кортежи с проверками порядка, ролей, вложенных форм, null всего кортежа и восстановления | `public_projections_keep_order_same_type_roles_nested_shapes_and_parent_cells`, `selected_nullable_tuple_projection_preserves_whole_parent_guard_original_error_and_repair` |

### `core/src/semantic_plan/saved/tests/union.rs`

| Решение | Тесты |
|---|---|
| оставить на месте; полный semantic audit не выполнен | `union_preserves_disjoint_nominal_facts_and_deduplicates_type_without_new_base`, `metric_union_uses_defined_input_facts_and_keeps_falsy_values` |
| Удалён тест прежней формы variants. Действующие объединения проверяют `union_preserves_disjoint_nominal_facts_and_deduplicates_type_without_new_base` и `metric_union_uses_defined_input_facts_and_keeps_falsy_values`. | `variants_validate_nullable_contracts_and_recompute_after_input_substitution` |

### `core/src/semantic_plan/types.rs`

| Решение | Тесты |
|---|---|
| Удалены проверки нативных атомов и их восстановления. Актуальные типы, базовые идентичности и точные значения проверяются через неизменяемые декларации и ячейки. | `normal_form_and_hash_ignore_native_keys_and_roundtrip_through_another_engine`, `an_unknown_atom_is_not_identified_by_its_name_or_carrier`, `owned_literal_sets_accept_their_value_and_reject_another_after_restore`, `sdk_number_and_owned_number_have_the_same_proven_base_in_both_directions`, `distinct_declared_bases_with_the_same_carrier_remain_disjoint`, `structural_refinement_names_do_not_change_identity_and_unions_restore_structurally` |

### `core/src/semantic_plan/values.rs`

| Решение | Тесты |
|---|---|
| оставить на месте; полный semantic audit не выполнен | `a_transitive_source_walk_keeps_only_direct_inputs_in_the_saved_descendant`, `a_saved_result_cannot_hide_a_cell_reference_in_an_expression_plan` |

### `core/src/semantics.rs`

| Решение | Тесты |
|---|---|
| оставить на месте; полный semantic audit не выполнен | `nullable_storage_keeps_the_declared_scalar_kind` |
| В порции 1 заменён тест старого носителя. Целевая проверка фиксирует непересечение номинального корня с Number и наследование числовой базы объявленным подмножеством. | `storage_representation_does_not_create_semantic_inheritance` |

### `core/src/sets.rs`

| Решение | Тесты |
|---|---|
| Удалены тесты scratch-арены и её ключей. Алгебра множеств проверяется в core/src/sets.rs и приёмке типов. | `lattice_scratch_is_discarded_and_escaping_types_are_promoted_transitively`, `compact_keys_and_product_shortcuts_match_the_general_evaluator` |

### `core/src/sources.rs`

| Решение | Тесты |
|---|---|
| Удалены тесты нативных source links, handle version и отдельной таблицы источников. Точные источники вычисляются из сохранённых формул. | `aliases_and_nested_sources_share_records_and_preserve_metadata`, `cyclic_source_expansion_returns_an_error`, `runtime_groups_keep_native_source_links_without_lua_revisions`, `versioned_handles_require_current_canonical_records_and_fresh_contexts` |

### `core/src/storage.rs`

| Решение | Тесты |
|---|---|
| оставить на месте; полный semantic audit не выполнен | `incompatible_schema_discards_unregistered_cache_tables`, `fresh_shared_store_survives_first_command_abort`, `abandoned_empty_database_is_repaired_on_shared_open`, `workspace_database_stays_open_between_commands_and_rejects_a_second_owner`, `ready_cells_use_read_transactions_and_writes_upgrade_only_when_needed`, `unrelated_added_modules_preserve_results_but_observed_mid_command_edits_cannot_publish`, `caught_input_errors_cannot_commit_a_stale_graph`, `changed_code_refreshes_policy_and_an_incompatible_engine_resets_the_cache`, `changed_file_imports_preserve_explicit_local_bindings`, `rollback_removes_formulas_names_users_and_refcounts`, `flattened_metadata_preserves_the_existing_transport_field_precedence` |
| Удалены тесты старых ObjectMap, native handle, повторного декодирования и транспортных форм. Транзакции и повторное открытие проверяются в core/src/storage/cells/storage_tests.rs и core/src/storage/tests.rs. | `typed_map_reports_corrupt_records_without_unwinding`, `storage_preserves_nonfinite_and_binary_bodies_verbatim`, `audit_does_not_promote_a_read_only_owner`, `scratch_ids_do_not_modify_the_persisted_allocator`, `native_handles_are_canonical_across_commands_and_reopening`, `literal_json_and_column_names_are_data_but_source_slots_reject_runtime_handles`, `dimension_columns_store_ids_and_round_trip_the_existing_engine_api`, `aliases_and_ambiguous_names_share_the_object_table_and_roll_back_together`, `command_commit_reloads_typed_nodes_without_retaining_decoded_records`, `repeated_reads_go_to_redb_without_retaining_records_or_index_keys`, `reopening_the_file_preserves_ids_and_typed_record_codecs` |
| переписать/включить: step 2: file-as-data observations no longer invalidate unported native records; restore through explicit module observations | `retargeting_a_file_link_invalidates_the_logical_file_dependency` |
| переписать/включить: step 2: native record dependency recomputation removed; port this saved import scenario to Cell/Name users | `changed_lua_inputs_invalidate_only_their_dependents_and_preserve_the_registry` |

### `core/src/storage/calls.rs`

| Решение | Тесты |
|---|---|
| Удалена проверка прежнего frame-механизма. Незавершённую команду проверяет откат сохранённого графа. | `rollback_discards_observed_frames_before_the_next_call` |
| переписать/удалить механизм, шаг 5 (F.2); поведение сохранить | `an_actual_inner_barrier_prevents_memo_for_every_active_outer_call` |

### `core/src/storage/calls/code.rs`

| Решение | Тесты |
|---|---|
| оставить на месте; полный semantic audit не выполнен | `named_argument_keeps_its_exact_name_across_rebind_without_merging_aliases`, `write_only_code_does_not_disable_memo_or_add_output_files_to_its_key` |

### `core/src/storage/calls/outputs.rs`

| Решение | Тесты |
|---|---|
| оставить на месте; полный semantic audit не выполнен | `literals_containers_aliases_and_nil_keep_their_data_shape`, `anonymous_aliases_share_one_cache_name_and_caller_roots_retire_atomically` |

### `core/src/storage/cells.rs`

| Решение | Тесты |
|---|---|
| оставить на месте; полный semantic audit не выполнен | `a_name_publication_replaces_roots_without_rewriting_retained_names_or_cells`, `discarded_name_publications_and_their_diagnostics_do_not_replace_saved_roots`, `removing_a_name_keeps_aliases_and_historical_cell_results`, `formula_versions_share_types_but_keep_results_and_names_independent` |

### `core/src/storage/cells/names.rs`

| Решение | Тесты |
|---|---|
| оставить на месте; полный semantic audit не выполнен | `errors_outside_execution_use_the_matching_candidate_owner_never_a_filepath`, `executing_a_module_replaces_all_its_errors_and_preserves_other_modules`, `saved_wave_ownership_preserves_other_modules_and_new_top_level_names`, `a_return_true_module_exports_and_releases_its_side_effect_names` |

### `core/src/storage/cells/project.rs`

| Решение | Тесты |
|---|---|
| Удалён тест каталога объектов старого project descriptor. Публичные объекты читаются из Names. | `project_catalogues_follow_current_names_without_republishing_a_descriptor` |

### `core/src/storage/cells/users.rs`

| Решение | Тесты |
|---|---|
| оставить на месте; полный semantic audit не выполнен | `one_name_keeps_one_owner_and_reference_on_idempotent_assignment`, `rejected_replacement_preserves_users_and_retarget_releases_old_cell`, `candidate_retarget_and_cascade_rollback_restore_names_and_user_edges`, `indexes_include_misses_and_count_users_not_repeated_input_slots`, `rebinding_one_alias_keeps_the_other_then_collects_the_whole_unrooted_chain`, `aborted_rebinding_and_collection_restore_names_results_and_indexes`, `direct_alias_source_edges_replace_atomically_without_an_extra_cell_reference` |
| Удалены тесты native ModuleUser и фаз отдельного индекса. Актуальные обратные рёбра проверяются на cells.users и names.users. | `owner_only_commands_have_no_orphan_module_user_and_local_model_frames_do`, `actual_module_reads_replace_by_phase_and_rollback_with_the_outer_transaction` |
| переписать/удалить механизм, шаг 5 (F.2); поведение сохранить | `a_module_barrier_keeps_its_input_until_that_execution_is_replaced` |

### `core/src/storage/cells/wave.rs`

| Решение | Тесты |
|---|---|
| оставить на месте; полный semantic audit не выполнен | `graph_error_roots_retarget_without_duplicate_references_and_repair_collects_them`, `a_checked_miss_can_reselect_without_a_changed_selected_input`, `rebinding_a_does_not_substitute_through_an_unchanged_b_alias` |
| переписать/удалить механизм, шаг 5 (F.2); поведение сохранить | `diamond_substitution_evaluates_each_affected_cell_once_and_returns_barrier_modules` |

### `core/src/storage/codec.rs`

| Решение | Тесты |
|---|---|
| Удалена проверка rebasing нативного carrier. Номинальный носитель определяется из декларации и логического типа. | `rebasing_a_declaration_carrier_keeps_its_payload` |

### `core/src/storage/facade.rs`

| Решение | Тесты |
|---|---|
| включён в 3b: представление читает актуальные inputs/Names без directory writes | `presentation_reads_select_only_matching_bindings_and_track_renamed_members` |

### `core/src/storage/modules.rs`

| Решение | Тесты |
|---|---|
| оставить на месте; полный semantic audit не выполнен | `cell_exports_do_not_change_consumer_executable_version`, `scalar_import_changes_consumer_executable_version`, `callable_import_changes_consumer_executable_version` |
| Удалены тесты прежнего export descriptor и direct-read fallback после ошибки. Noop повторного чтения проверяет `repeated_module_get_is_noop`. | `first_failed_module_preserves_direct_reads_and_repeated_get_is_noop`, `absent_export_descriptor_is_not_a_cell_export` |

### `core/src/storage/source.rs`

| Решение | Тесты |
|---|---|
| оставить на месте; полный semantic audit не выполнен | `name_source_anchors_follow_retarget_relocation_aliases_and_trivia_without_cell_roots` |
| Удалены проверки байтов нативной привязки и восстановления старых фрагментов декларации. Актуальные позиции проверяют `trivia_updates_callable_positions_without_a_model_write` и `name_source_anchors_follow_retarget_relocation_aliases_and_trivia_without_cell_roots`. Ошибку текущего модуля проверяет `a_broken_constructor_invalidates_the_whole_module_without_replay`. | `trivia_updates_native_binding_bytes_and_function_line_ranges_without_model_writes`, `table_field_tokens_select_the_observed_named_declaration`, `a_broken_operator_is_localized_without_rewriting_other_payloads` |

### `core/src/storage/transaction.rs`

| Решение | Тесты |
|---|---|
| оставить на месте; полный semantic audit не выполнен | `sparse_insert_does_not_inspect_untouched_payloads`, `sparse_multimap_keeps_membership_order_and_tombstones_at_high_fanout` |
| Удалены тесты прежнего кодека транзакций с отметками сборки и копиями объектов. Текущий формат и откат проверяются в core/src/storage/cells/storage_tests.rs. | `sparse_insert_preserves_nonfinite_payloads_without_json_conversion`, `identical_objects_drop_build_stamps_and_encoding_copies` |
| переписать/включить: isolated release timing check: typeql-dev check | `one_record_commit_scaling_stays_within_twenty_percent` |
| разобрать/переписать, шаг 4; механизм удалить, поведение сохранить | `one_record_units_keep_snapshots_and_incremental_accounting_at_both_scales` |

### `core/src/type_presentation.rs`

| Решение | Тесты |
|---|---|
| оставить на месте; полный semantic audit не выполнен | `explicit_composite_names_preserve_explorer_parts` |

### `core/tests/engine_epoch.rs`

| Решение | Тесты |
|---|---|
| Удалён epoch нативного движка. Изменения опираются на сохранённые Names и неизменяемые CellId. | `source_epoch_changes_for_semantic_updates_and_runtime_rebinding` |

### `core/tests/engine_lock.rs`

| Решение | Тесты |
|---|---|
| оставить на месте; полный semantic audit не выполнен | `one_owner_retains_the_database_until_explicit_drop` |

### `core/tests/fingerprint.rs`

| Решение | Тесты |
|---|---|
| оставить на месте; полный semantic audit не выполнен | `comments_and_formatting_do_not_invalidate_but_persisted_types_do`, `protocol_and_dependency_inputs_change_storage_identity` |

### `core/tests/layers.rs`

| Решение | Тесты |
|---|---|
| оставить на месте; полный semantic audit не выполнен | `layer_check_handles_grouping_aliases_relative_imports_and_test_scopes`, `lower_layers_do_not_import_request_routers_or_ui` |

### `core/tests/responsiveness.rs`

| Решение | Тесты |
|---|---|
| оставить на месте; полный semantic audit не выполнен | `trivia_preserves_semantics_and_maps_saved_locations`, `repeated_loaded_source_validation_still_rejects_a_changed_payload`, `cached_module_returns_still_guard_their_original_file_inputs_at_commit` |
| переписать/включить: step 2: replace legacy module readiness cutoff with Cell/Name user scheduling | `module_output_cutoff_preserves_consumers_but_changed_output_does_not` |
| переписать/включить: step 2: restore byte-input module scheduling through owned Cell/Name users after old graph deletion | `byte_reads_of_lua_files_do_not_use_the_source_semantic_fingerprint` |

### `core/tests/semantic_version.rs`

| Решение | Тесты |
|---|---|
| оставить на месте; полный semantic audit не выполнен | `golden_outputs_match_the_explicit_semantics_version` |

### `core/tests/semantics.rs`

| Решение | Тесты |
|---|---|
| перенесён в `d9_same_name_metrics_on_disjoint_domains_preserve_bindings_and_nullability` | `matrix_keeps_same_name_declarations_and_null_for_inapplicability` |
| оставить на месте; полный semantic audit не выполнен | `hidden_specific_declaration_cannot_shadow_visible_general_declaration`, `sql_rejects_cyclic_expression_graphs` |
| Удалена интеграционная обвязка нативных handles и закрытого графа. Действующие проекции и типизацию проверяют core/src/semantic_plan/evaluation/tests и SQL-фикстуры. Тесты паритета со старым API не перенесены. | `product_projection_is_access_not_set_inclusion`, `sql_compilation_accepts_closed_graph_without_lua`, `set_refinement_preserves_null_only_when_requested`, `literal_identity_normalizes_float_integers_without_rounding_large_integers`, `finite_lookups_preserve_false_and_validate_exact_integer_uniqueness`, `pullback_transforms_only_the_selected_domain_fields`, `unary_empty_results_never_reference_an_absent_right_operand`, `canonical_scalar_results_preserve_null_without_nominal_declarations`, `rebase_preserves_a_renamed_projection_by_formula_identity` |

### `editors/zed/src/lib.rs`

| Решение | Тесты |
|---|---|
| оставить на месте; полный semantic audit не выполнен | `launches_only_the_sdk_executable_with_an_empty_tool_path` |

### `protocol/src/contract.rs`

| Решение | Тесты |
|---|---|
| оставить на месте; полный semantic audit не выполнен | `rejects_missing_and_mistyped_fields_and_validates_recursive_links` |

### `protocol/src/engine.rs`

| Решение | Тесты |
|---|---|
| Проверять порядок, данные, коды ошибок и границы единственного формата MessagePack. | `messagepack_preserves_order_empty_containers_null_false_and_coded_failures` |

### `protocol/src/inputs.rs`

| Решение | Тесты |
|---|---|
| разобрать/переписать, шаг 4; механизм удалить, поведение сохранить | `cancelled_scans_never_publish_a_partial_or_reused_snapshot` |
| оставить на месте; полный semantic audit не выполнен | `shared_hashes_cover_tree_dependencies_and_startup_handoff`, `startup_hint_does_not_hide_same_size_preserved_mtime_replacement`, `overlapping_sdk_and_project_inventory_reads_each_file_once` |
| переписать/удалить механизм, шаг 5 (F.2); поведение сохранить | `failed_background_scan_is_an_error_at_the_barrier` |

### `protocol/src/lua.rs`

| Решение | Тесты |
|---|---|
| разобрать/переписать, шаг 4; механизм удалить, поведение сохранить | `documentation_is_adjacent_contiguous_and_lexical` |
| оставить на месте; полный semantic audit не выполнен | `modules_with_untracked_inputs_or_mutations_are_conservative`, `trivia_is_ignored_but_literals_and_invalid_syntax_are_not`, `token_diff_keeps_independent_changes_and_tracks_trivia`, `token_diff_handles_insertions_deletions_empty_streams_and_large_rewrites` |

### `protocol/src/lua_module_policy.rs`

| Решение | Тесты |
|---|---|
| оставить на месте; полный semantic audit не выполнен | `constructor_memo_does_not_hide_mutation_in_another_export_or_external_reads`, `local_export_function_declarations_are_not_global_mutations` |

### `protocol/src/lua_recovery.rs`

| Решение | Тесты |
|---|---|
| Удалены тесты подстановки исправленных фрагментов в прежний текст. Текущий контракт проверяет диагностику в UTF-16 и позволяет сохранить только доказанно независимые декларации. | `restores_whole_broken_assignment_and_executes_other_edits`, `separate_errors_restore_separate_operators`, `bracket_text_in_short_strings_and_comments_does_not_block_recovery`, `new_broken_operator_is_skipped_and_an_extra_end_is_not_guessed`, `open_comment_or_function_does_not_execute_the_module` |

### `protocol/src/protocol.rs`

| Решение | Тесты |
|---|---|
| оставить на месте; полный semantic audit не выполнен | `framing_rejects_oversized_and_truncated_messages_before_allocating`, `saved_address_requires_explicit_cell_and_one_name` |

### `tools/frontend-assets/src/lib.rs`

| Решение | Тесты |
|---|---|
| оставить на месте; полный semantic audit не выполнен | `freshness_requires_matching_inputs_and_complete_assets` |

### `tools/typeql-dev/src/cache.rs`

| Решение | Тесты |
|---|---|
| оставить на месте; полный semantic audit не выполнен | `evicts_old_units_across_projects_and_keeps_recent_incremental_and_release`, `busy_cargo_lock_removes_nothing`, `symlink_refusal_happens_before_any_deletion` |

### `tools/typeql-dev/src/gate.rs`

| Решение | Тесты |
|---|---|
| оставить на месте; полный semantic audit не выполнен | `stops_fixture_owners_and_accepts_already_stopped_roots`, `failed_stop_is_fatal_if_owner_remains_but_still_cleans_the_other_root`, `numbered_deferral_applies_only_to_the_adjacent_exact_test`, `general_unrelated_and_malformed_ignores_do_not_defer_editor_gate` |

### `tools/typeql-dev/src/main.rs`

| Решение | Тесты |
|---|---|
| переписать/удалить механизм, шаг 5 (F.2); поведение сохранить | `only_observed_examples_in_check_or_barrier_phases_are_deferred` |
| Удалены прежние исключения для отдельных fixtures. Правила запуска действующих проверок определены в gate.rs. | `unlisted_examples_suites_and_phases_are_not_deferred`, `only_the_two_observed_fixture_setup_failures_are_deferred`, `supported_kernels_other_fixtures_and_commands_are_not_deferred` |

## Полный spec/*.lua inventory

Точные групповые overrides имеют приоритет над предварительными строками ниже:
project/constructor facade restore и GC → удалить механизм на шаге 5 (§1);
member/composition publication → шаг 6; physical SQL/reverse/bindings/finite →
перенести семантику на шаге 5. Старые specificity/origin/block-scope assertions →
удалить на шаге 4, сохранив прочие assertions смешанного тела. Одно слово
«snapshot» или «capture» в имени не доказывает наличие старого механизма.


### `spec/asof_sql_fixtures.lua`

Оставить fixture/helper/runner; bodies не проходили полный semantic audit. Владелец переноса — использующее семейство spec (шаг 4 для namespace API; шаг 5 для physical/restore; шаг 7 для runner/замеров).

### `spec/builtin_dimensions_spec.lua`

| Решение | Тесты |
|---|---|
| переписать/удалить механизм, шаг 5 (F.2); поведение сохранить | `constructs durations without semantic barriers and reuses their syntax across projects` |
| переписать/включить: step 5: native declaration/project publication cannot resolve its saved symbolic reference; restore owned construction and reference projection | `canonicalizes typed literals without confusing their carriers`, `retains temporal types through grouping and navigation`, `keeps shifted calendar dates compatible with compound lookup keys`, `uses DATE buckets when looking up stored calendar days`, `projects component metrics through products and queries ambiguous paths`, `compiles finite set operations, self products and nested products` |
| включены в шаге 5 | `types row_number as an integer even on a nullable receiver and validates ordering`, `preserves refined columns through grouped queries and windows` |
| оставить на месте; полный semantic audit не выполнен | `models refinements and overlapping calendar boundaries`, `tracks rounding, arithmetic, nullability and conversions`, `keeps scalar temporal formats, units and arguments` |
| переписать/включить: step 5: duration constructor anchor and explicit as_type/literal saved calls remain unported | `checks temporal constructors and explicit casts` |

### `spec/compiler_spec.lua`

| Решение | Тесты |
|---|---|
| переписать/включить: step 5: legacy native facade validation/publication is unavailable: expected error containing \"has no reverse_from\ | `allows binding and extending a project after compilation and preview` |
| активен в 5.3 | `preserves the level of nested cube subtotals` |
| переписать/включить: step 5: native declaration/project publication cannot resolve its saved symbolic reference; restore owned construction and reference projection | `uses one ordered WITH block and shares repeated row inputs`, `reads only live columns and shares semantic joins without changing row multiplicity`, `compiles finite values, empty relations and typed missing union fields`, `compiles semantic aggregates through the receiver key`, `binds typed JSON sets and prunes parameters from unused columns`, `collects parameters required only by a semantic target's reverse read`, `escapes Snowflake strings and rejects non-finite numeric literals`, `queries recursive physical realizations instead of overflowing the stack` |

### `spec/conformance_spec.lua`

| Решение | Тесты |
|---|---|
| оставить на месте; полный semantic audit не выполнен | `checks an observed catalog against the declared storage contract` |

### `spec/constants_spec.lua`

| Решение | Тесты |
|---|---|
| переписать/включить: step 5: owned Product public type DTO materialization missing SDK definition in the full Lua suite; restore exact falsy literal and positional metadata assertions | `constructs owned tuple and pair values with exact falsy literals` |
| переписать/включить: step 5: native declaration/project publication cannot resolve its saved symbolic reference; restore owned construction and reference projection | `keeps exact source-free tuple values including false and empty strings`, `includes mixed tuples in either field order and binds constant declarations` |
| переписать/включить: step 5: legacy operation validation does not produce the expected checked rejection; restore this constructor validation through owned results | `requires an explicit domain when no field supplies rows` |

### `spec/constants_sql_fixtures.lua`

Оставить fixture/helper/runner; bodies не проходили полный semantic audit. Владелец переноса — использующее семейство spec (шаг 4 для namespace API; шаг 5 для physical/restore; шаг 7 для runner/замеров).

### `spec/construct_model.lua`

Модели и куб строятся в отдельных процессах SDK fixture runner. Проверяется успешное построение в construction_scope.

### `spec/core_spec.lua`

| Решение | Тесты |
|---|---|
| переписать/включить: step 5: transient native definition is unavailable through saved facade restoration; restore owned Cell/Name DTO projection | `uses declaration dimensions directly in fields, results and storage plans`, `keeps ordinary name, kind and property metric names available`, `records arithmetic without synchronous exchanges and reuses literal handles`, `shares one return contract between schema and navigation` |
| переписать/включить: step 5: native declaration/project publication cannot resolve its saved symbolic reference; restore owned construction and reference projection | `isolates identical finite dimensions across independent projects`, `keeps nested result fields when applying a local metric`, `keeps unused sibling fields out of a scalar dependency`, `retains public grouping handles after collecting temporary adapters` |
| оставить на месте; полный semantic audit не выполнен | `does not expose removed constructors or a compatibility entry point` |

### `spec/dimension_sql_fixtures.lua`

Оставить fixture/helper/runner; bodies не проходили полный semantic audit. Владелец переноса — использующее семейство spec (шаг 4 для namespace API; шаг 5 для physical/restore; шаг 7 для runner/замеров).

### `spec/dimensions_spec.lua`

| Решение | Тесты |
|---|---|
| оставить на месте; полный semantic audit не выполнен | `keeps inferred classification nodes available while decoding native responses`, `decides inclusion, complements, finite booleans and product differences`, `uses one imported binding for a dimension and its subtype`, `keeps namespace values separate from transformed file names and Lua locals`, `reports both declarations before considering broad and narrow domains`, `resolves a helper in its definition file rather than its caller` |
| переписать/включить: step 5: native declaration/project publication cannot resolve its saved symbolic reference; restore owned construction and reference projection | `infers finite classification values through formulas, projections and unions`, `infers filtered subsets and preserves them through row views and unions`, `keeps names of private filtered branches when inferring union types`, `declares finite literal dimensions and preserves them across nullable lowering`, `infers independent metrics from literal metadata without losing false or optional values`, `reuses variant declarations through nested sums and compiles reference navigation`, `infers literal result sets through finite actors, nested sums and projections`, `uses explicit literal ids consistently before and after inclusion in a sum`, `keeps declarations independent and null-absorbing`, `selects an explicit physical source and recovers projections automatically`, `recovers a reference through an invertible non-identity metric`, `uses IS NOT NULL for membership and preserves false`, `compiles the complete modular example including inverse joins and null-free groups`, `exposes one syntax and keeps row-engine constructors internal` |
| переписать/включить: step 6: legacy nominal parent/as_type validation does not produce the expected cannot-prove rejection; restore semantic type validation | `declares overlapping nominal subtypes with compatible identities` |
| разобрать/переписать, шаг 4; механизм удалить, поведение сохранить | `uses visible names and expands aliases outside their scope`, `uses the shortest exact union of visible model names including nullable aliases`, `keeps composite alias display identical after registry indexing`, `finds visible aliases through shared modules at different lexical depths`, `releases abandoned project graphs while retaining semantic equality` |
| переписать/включить: step 5: legacy operation validation does not produce the expected checked rejection; restore this constructor validation through owned results | `requires a manual inverse when stored formulas lose information` |

### `spec/finite_actor_sql_fixtures.lua`

Старый helper удалён после переноса всех восьми наборов строк в `spec.sql_suite` с текущим API.

### `spec/golden_spec.lua`

Динамический it.skip в цикле: `keeps relation stable through the public DSL`,
`keeps union stable through the public DSL`, `keeps metric_relation stable through the public DSL`.
Переписать/включить physical SQL на шаге 5, golden сохранить. Это одна статическая
регистрация и три runtime skips; строки с буквальным полным именем ниже её не включают.

| Решение | Тесты |
|---|---|
| переписать/включить: step 5: native declaration/project publication cannot resolve its saved symbolic reference; restore owned construction and reference projection | `does not leak global plan creation order into SQL aliases` |

### `spec/import_spec.lua`

| Решение | Тесты |
|---|---|
| переписать/включить: step 5: native declaration/project publication cannot resolve its saved symbolic reference; restore owned construction and reference projection | `keeps imported metrics on identical finite sets isolated between projects`, `reuses externally declared formulas and documentation in namespace views`, `keeps equivalent identity aliases usable as a row membership filter`, `limits access and inspection without changing union membership or source metrics`, `supports declaration imports, literal metadata, and validates import bundles` |

### `spec/import_sql_fixtures.lua`

Оставить fixture/helper/runner; bodies не проходили полный semantic audit. Владелец переноса — использующее семейство spec (шаг 4 для namespace API; шаг 5 для physical/restore; шаг 7 для runner/замеров).

### `spec/inference_spec.lua`

| Решение | Тесты |
|---|---|
| оставить на месте; полный semantic audit не выполнен | `keeps conditional branches and null guards without dropping false zero or empty text`, `uses ordered coalesce fallbacks without treating false zero or empty text as missing` |
| переписать/включить: step 5: pure Null receiver DTO materialization missing SDK definition | `selects the else branch for a pure Null CHOOSE receiver` |
| переписать/включить: step 5: transient native definition is unavailable through saved facade restoration; restore owned Cell/Name DTO projection | `preserves missing referenced identities without a primitive cast` |
| переписать/включить: step 5: native declaration/project publication cannot resolve its saved symbolic reference; restore owned construction and reference projection | `uses identity carrier types in aggregate lookups and record projections`, `keeps inferred literal types in derived fields and reverse bindings`, `infers declared formula metrics and retains explicit source contracts`, `infers nominal participants through membership guards without casts`, `narrows closed codes through equality filters combined with decoder hints`, `narrows guarded values without changing the source contract`, `removes an unreachable case default only for exhaustive domains`, `preserves explicit nominal targets and their optional properties`, `uses correlated source variants through row unions and product projections` |

### `spec/logical_checks_spec.lua`

| Решение | Тесты |
|---|---|
| оставить на месте; полный semantic audit не выполнен | `keeps the private literal validator on the membership kernel`, `builds total boolean symbolic checks and complements without reading values` |

### `spec/lsp_sandbox_spec.lua`

| Решение | Тесты |
|---|---|
| оставить на месте; полный semantic audit не выполнен | `rejects undeclared globals while preserving local and declared nil in both environments`, `passes standard require arguments to project module loaders`, `keeps saved module globals isolated and blocks process, native module and write access` |

### `spec/money_spec.lua`

| Решение | Тесты |
|---|---|
| переписать/включить: step 5: native declaration/project publication cannot resolve its saved symbolic reference; restore owned construction and reference projection | `looks up historical values without hiding absent lookup data`, `keeps the fact domain through assigned and renamed view metrics`, `preserves products, nested projections and heterogeneous identities` |

### `spec/money_sql_fixtures.lua`

Оставить fixture/helper/runner; bodies не проходили полный semantic audit. Владелец переноса — использующее семейство spec (шаг 4 для namespace API; шаг 5 для physical/restore; шаг 7 для runner/замеров).

### `spec/named_product_spec.lua`

| Решение | Тесты |
|---|---|
| оставить на месте; полный semantic audit не выполнен | `projects logical dimension products without physical bindings`, `projects owned public tuple and pair values through selected nullable metrics`, `public_dimension_product_sources_and_projections_rebind_without_consumer_lua`, `names record shapes without changing their structural identity`, `canonicalizes fields and includes names in type identity and set operations` |
| переписать/включить: step 5: native declaration/project publication cannot resolve its saved symbolic reference; restore owned construction and reference projection | `projects arbitrary arity and nested fields through physical recovery and nullable unions`, `projects inherited metrics and disambiguates same-type roles in named cross joins` |

### `spec/namespace_fixture.lua`

Оставить fixture/helper/runner; bodies не проходили полный semantic audit. Владелец переноса — использующее семейство spec (шаг 4 для namespace API; шаг 5 для physical/restore; шаг 7 для runner/замеров).

### `spec/namespace_sources_fixture.lua`

Оставить fixture/helper/runner; bodies не проходили полный semantic audit. Владелец переноса — использующее семейство spec (шаг 4 для namespace API; шаг 5 для physical/restore; шаг 7 для runner/замеров).

### `spec/namespaces_spec.lua`

| Решение | Тесты |
|---|---|
| оставить на месте; полный semantic audit не выполнен | `retains shared type origins and rejects repeated factory exports`, `creates stable global namespaces and validates names and values`, `publishes logical dimensions and metrics to the catalog and imports`, `publishes compound-domain metrics independently of a row owner`, `shares registration with export and reports the first binding on every replacement`, `refreshes file imports and receiver lookup after direct registration`, `requires explicit reexports and resolves equal-domain conflicts by renamed file imports` |
| переписать/включить: step 5: physical catalog, filter, assignment and SQL bindings | `keeps row columns ahead of same-name namespace qualifiers` |
| переписать/включить: step 5: physical catalog bindings and callable inspection projection | `projects callable namespace queries and compiles union sources` |
| переписать/включить: step 5: independent store factories and store boundary | `instantiates one required module independently for different projects` |

### `spec/native_support.lua`

Оставить fixture/helper/runner; bodies не проходили полный semantic audit. Владелец переноса — использующее семейство spec (шаг 4 для namespace API; шаг 5 для physical/restore; шаг 7 для runner/замеров).

### `spec/nil_spec.lua`

| Решение | Тесты |
|---|---|
| оставить на месте; полный semantic audit не выполнен | `uses nil as the only public null spelling and as a nullable type operand`, `preserves first middle and trailing nil operands and distinguishes omitted arguments`, `keeps nil named options and record fields structurally absent`, `rejects only literal nil equality comparisons through the Rust semantic path` |

### `spec/normalization_sql_fixtures.lua`

Старый helper удалён после переноса всех десяти наборов строк в `spec.sql_suite` с текущим API.

### `spec/packaging_spec.lua`

| Решение | Тесты |
|---|---|
| оставить на месте; полный semantic audit не выполнен | `uses the embedded worker contract` |

### `spec/paths_spec.lua`

| Решение | Тесты |
|---|---|
| оставить на месте; полный semantic audit не выполнен | `round trips Unix, Windows drive and UNC file URIs` |

### `spec/product_sql_fixtures.lua`

Оставить fixture/helper/runner; bodies не проходили полный semantic audit. Владелец переноса — использующее семейство spec (шаг 4 для namespace API; шаг 5 для physical/restore; шаг 7 для runner/замеров).

### `spec/reverse_sources_fixture.lua`

Оставить fixture/helper/runner; bodies не проходили полный semantic audit. Владелец переноса — использующее семейство spec (шаг 4 для namespace API; шаг 5 для physical/restore; шаг 7 для runner/замеров).

### `spec/reverse_sources_spec.lua`

| Решение | Тесты |
|---|---|
| разобрать/переписать, шаг 4; механизм удалить, поведение сохранить | `keeps assigned identity metadata in a scalar interface outside its lexical scope` |
| переписать/включить: step 5: native declaration/project publication cannot resolve its saved symbolic reference; restore owned construction and reference projection | `compiles both selected physical reads as a set union`, `compiles independent filters and explicit archive membership`, `runs the public example without private modules` |
| переписать/включить: step 5: legacy operation validation does not produce the expected checked rejection; restore this constructor validation through owned results | `requires named sources and an explicit builder`, `rejects incompatible branch types atomically` |
| переписать/включить: step 5: selected physical/manual reverse binding is unavailable to native SQL compilation | `supports a named singleton and a selected finite catalog` |
| переписать/включить: step 5: query-output candidates need an explicit bound value-set API; is(metric) checks Defined source facts, and foreign-binding validation must be ported | `rejects unselected physical and virtual dependencies, including membership` |

### `spec/reverse_spec.lua`

| Решение | Тесты |
|---|---|
| переписать/включить: step 5: legacy native setup queues unsupported model-domain until command completion; replace it with target owned plan/constraint construction | `keeps a saved source proxy out of the plan cache`, `does not discover an undeclared reverse during compilation` |
| переписать/включить: step 5: transient native definition is unavailable through saved facade restoration; restore owned Cell/Name DTO projection | `restores renamed fields without changing model identity or lineage`, `exposes reverse methods through the dynamic editor interface` |
| переписать/включить: step 5: selected physical/manual reverse binding is unavailable to native SQL compilation | `uses only the explicitly selected materialization`, `normalizes identity property navigation`, `accepts an explicitly supplied NULL only for a nullable manual result` |
| переписать/включить: step 5: native declaration/project publication cannot resolve its saved symbolic reference; restore owned construction and reference projection | `recomputes derived fields from stored operands`, `does not turn a stored sum into either of its alternatives` |
| переписать/включить: step 5: legacy operation validation does not produce the expected checked rejection; restore this constructor validation through owned results | `rejects incomplete or lossy formulas atomically`, `never treats a nullable missing field as a constant NULL`, `rejects row loss and unrelated sources even with matching field names`, `supports manual read formulas without reversing forward expressions`, `validates manual field types, nullability, completeness and unused dependencies`, `rejects recursive manual definitions and requires an actual physical source`, `validates transitive filter dependencies while allowing unused extra columns`, `rejects duplicate bindings before and after compilation` |

### `spec/run.lua`

Оставить fixture/helper/runner; bodies не проходили полный semantic audit. Владелец переноса — использующее семейство spec (шаг 4 для namespace API; шаг 5 для physical/restore; шаг 7 для runner/замеров).

### `spec/rust_core_spec.lua`

| Решение | Тесты |
|---|---|
| оставить на месте; полный semantic audit не выполнен | `restores Lua map iteration without nil entries and retains false values`, `replays immutable type metadata without mixing different type keys`, `replays union results with each callers known-node inventory`, `invalidates semantic-ID transport replies when a runtime source is rebound`, `keeps false, Null, empty arrays and transport errors distinct`, `grows the Lua stack for deeply nested native input and output`, `restores distinct display names without changing a shared semantic type`, `sends one metric draft with parent IDs and lets Rust inherit state`, `computes display forms in one Rust call with exact visible aliases` |
| переписать/включить: step 5: native declaration/project publication cannot resolve its saved symbolic reference; restore owned construction and reference projection | `reads known example declarations directly with the same locations as Lua`, `interns equal derived plans while preserving explicit projection order and project ownership`, `constructs builtin formulas and infers public results in one Rust operation`, `records case branches without synchronous construction and preserves false, null and row sources`, `narrows an entire record once and reports the narrowed type in its interface`, `computes union schemas together, including typed missing fields`, `registers plans at declaration time and compiles without Lua graph discovery`, `infers builder results through the shared Rust public operation API`, `registers type packets even when a native group projection is empty`, `gets builtin method descriptors from Rust and binds every implementation`, `looks up catalogue data in Rust and preserves false values` |
| разобрать/переписать, шаг 4; механизм удалить, поведение сохранить | `batches namespace semantic IDs without changing individual results`, `stores function aliases as bindings to one callable definition`, `snapshots definition packets before the caller mutates its Lua tables`, `returns global Null rows and filters lexical visibility by declaration identity` |
| переписать/включить: step 5: transient native definition is unavailable through saved facade restoration; restore owned Cell/Name DTO projection | `keeps the actual operand source when canonical sources have collected Lua aliases` |
| переписать/включить: step 5: this native column fixture queues physical construction and fails at command flush; restore the physical evaluator before materializing this case | `stores a column named _runtime as data` |

### `spec/set_union_spec.lua`

| Решение | Тесты |
|---|---|
| переписать/включить: step 5: native declaration/project publication cannot resolve its saved symbolic reference; restore owned construction and reference projection | `returns a dimension and keeps its facts after hiding the visible ID` |
| оставить на месте; полный semantic audit не выполнен | `uses metric inputs as Defined(f), including repeated and empty populations` |

### `spec/set_union_sql_fixtures.lua`

Оставить fixture/helper/runner; bodies не проходили полный semantic audit. Владелец переноса — использующее семейство spec (шаг 4 для namespace API; шаг 5 для physical/restore; шаг 7 для runner/замеров).

### `spec/sql_fixtures.lua`

Оставить fixture/helper/runner; bodies не проходили полный semantic audit. Владелец переноса — использующее семейство spec (шаг 4 для namespace API; шаг 5 для physical/restore; шаг 7 для runner/замеров).

### `spec/sql_suite.lua`

Оставить fixture/helper/runner; bodies не проходили полный semantic audit. Владелец переноса — использующее семейство spec (шаг 4 для namespace API; шаг 5 для physical/restore; шаг 7 для runner/замеров).

### `spec/support.lua`

Оставить fixture/helper/runner; bodies не проходили полный semantic audit. Владелец переноса — использующее семейство spec (шаг 4 для namespace API; шаг 5 для physical/restore; шаг 7 для runner/замеров).

### `spec/unit_cube_spec.lua`

| Решение | Тесты |
|---|---|
| оставить на месте; полный semantic audit не выполнен | `keeps unit distinct from null, false, zero and the empty string` |
| активен в 5.3 | `keeps omitted cube roles and the empty cube level distinct from Unit` (бывший `models optional cube axes as omitted keys and the empty grouping as Unit`) |
| переписать/включить: step 5: native declaration/project publication cannot resolve its saved symbolic reference; restore owned construction and reference projection | `normalizes symbolic support to Unit and accepts witnesses in filters` |

### `spec/warmup_spec.lua`

| Решение | Тесты |
|---|---|
| переписать/удалить механизм, шаг 5 (F.2); поведение сохранить | `counts each model semantic barrier and restores query mode after a failure`, `executes constructors with closures and semantic barriers on each build` |
| переписать/включить: step 5: native declaration/project publication cannot resolve its saved symbolic reference; restore owned construction and reference projection | `sends builtin metadata once per unowned formula packet`, `records derive, physical sources and reverse builders without synchronous exchanges`, `keeps copied physical type metadata on the original declaration cells`, `records SDK rows, imports, grouping keys and results without synchronous exchanges`, `resolves projected contract types before hashing and keeps unused fields out of selected data`, `keeps inherited metrics after narrowing and prefers the more specific declarations`, `records methods on restored metrics without synchronous exchanges`, `includes resolved field cells in selection identity`, `records explicit field and operation namespaces without synchronous exchanges`, `keeps finite set identity fields inside their population`, `records set operators and product projections without synchronous exchanges`, `records formula members, calls and operators without synchronous exchanges`, `retains anonymous type names and declared aliases when publishing member compositions`, `restores saved construction references without semantic queries`, `prefers group keys to ambiguous applicable declarations in editor catalogues`, `builds graph labels in one batch and rebuilds them after registry and model edits`, `combines ordinary resolution and application while keeping explicit apply available`, `keeps the published graph after temporary queries and invalidates public catalogue edits` |
| оставить на месте; полный semantic audit не выполнен | `matches construction errors only inside the asserted callback`, `publishes callable metadata without capturing Lua upvalue values`, `keeps failed namespace expressions separate from valid file bindings`, `describes a built-in interface without constructing a temporary project`, `reads composite type exports without publishing new cells`, `preserves scalar names, components and declaration identities in the display batch`, `reuses known Lua types and decodes new nodes after the owner map was collected`, `sends source declarations once and refreshes unversioned child mutations and conflicting handles`, `confirms source updates only after a successful metric response`, `keeps preferred aliases in fresh packets and resends nodes after a failed send`, `bounds packet combinations while retaining alias identity across eviction and GC`, `reads positive and negative product field paths without a local result cache` |
| переписать/включить: step 5: post-error tq.type_of(Row.text) materialization references an unavailable transient SDK definition; restore owned type DTO projection | `restores native metric type metadata after scoped construction errors` |
| переписать/включить: step 5: legacy publication or memo restoration supplies no expected facade/binding | `changes the reverse cell when an inverse declaration changes`, `restores constructor namespaces, symbolic arguments and nil return slots` |
| переписать/включить: step 5: transient native definition is unavailable through saved facade restoration; restore owned Cell/Name DTO projection | `keeps conversion formats and temporal method arguments in symbolic calls`, `decodes a resolved winner with its own result alias among same-name declarations` |
| переписать/включить: step 5: legacy model-factory project/store identity predicate is unavailable through native facades | `uses one project in a model factory and independent stores outside it` |
| переписать/включить: step 5: legacy constructor memo restoration returns no usable dimension/metric DTO | `reuses whole exported constructors through public declarations`, `removes members when a cached constructor augmentation is removed` |
| переписать/включить: step 4: legacy namespace duplicate-export callback is accepted instead of producing the expected conflict | `executes repeated constructor calls without hiding duplicate exports` |
| переписать/включить: step 5: native namespace memo restoration lacks an executable descriptor | `keeps same-name models when a preceding constructor is reused` |
| разобрать/переписать, шаг 4; механизм удалить, поведение сохранить | `restores cached and fresh projects across garbage collection without facade observations`, `constructs public declarations and namespace exports without synchronous exchanges`, `describes a function when unrelated lexical bindings are unavailable`, `refreshes source snapshots between metadata reads and cleans up failed reads` |
| переписать/включить: step 5: legacy native setup queues unsupported variants until command completion; replace it with target owned plan/constraint construction | `constructs parent dimensions and variants without synchronous exchanges` |
| переписать/включить: step 5: legacy operation validation does not produce the expected checked rejection; restore this constructor validation through owned results | `keeps a semantic error on its node and evaluates independent declarations`, `keeps distinct failed calls as independent diagnostics` |

Найдено: 541 Rust tests в 123 файлах; 220 регистраций it/it.skip с буквальным полным именем в spec/*.lua
плюс одна динамическая регистрация golden (три runtime instances).
Runtime skips этой инвентаризацией не измеряются; успешный запуск не выводится из классификации.

## Порция 4.1: точечная disposition удалённых API

Только перечисленные тела прямо используют удалённые формы (в file_visibility также
явные константы BASE/FOREIGN со старым API). Поведение сохранено для переноса 4.4;
физические сценарии требуют 5.1. Это статическая проверка зависимости от API,
не полный semantic audit. Новые D/C проверки в declarations_api не отключены.

| Файл | Тест | Решение |
|---|---|---|
| `app/src/syntax_propagation_tests.rs` | `another_declaration_in_the_changed_file_is_current_after_saved_rebuild` | step 4: 4.4 retained behavior requires target declarations after tq.metric/import/result removal |
| `app/src/worker.rs` | `saved_name_documentation_refreshes_without_executing_modules` | step 4: 4.4 retained behavior requires target declarations after tq.metric/import/result removal |
| `app/src/worker.rs` | `saved_explorer_link_uses_selected_name_and_reads_without_lua_or_bindings` | step 5: physical fixture requires explicit target bindings after declaration API removal |
| `app/src/worker.rs` | `saved_failure_before_late_import_keeps_original_cause_and_repairs` | step 4: 4.4 retained behavior requires target declarations after tq.metric/import/result removal |
| `app/src/worker.rs` | `opening_and_closing_saved_builders_preserves_the_graph_and_captured_scopes` | step 4: 4.4 retained behavior requires target declarations after tq.metric/import/result removal |
| `app/src/worker.rs` | `a_saved_constructor_binding_is_read_without_executing_modules` | step 4: 4.4 retained behavior requires target declarations after tq.metric/import/result removal |
| `app/src/worker.rs` | `module_change_runs_the_project_factory_with_cached_imports` | step 5: physical fixture requires explicit target bindings after declaration API removal |
| `app/src/worker.rs` | `unchanged_module_constructors_reuse_saved_cell_outputs` | step 4: 4.4 retained behavior requires target declarations after tq.metric/import/result removal |
| `app/tests/embedded_lua.rs` | `explicit_scripts_keep_scoped_construction_errors_in_independent_namespaces` | step 4: 4.4 retained behavior requires target declarations after tq.metric/import/result removal |
| `app/tests/embedded_lua.rs` | `explicit_script_binary_barriers_keep_owner_only_namespaces_outside_the_model_user_graph` | step 4: 4.4 retained behavior requires target declarations after tq.metric/import/result removal |
| `app/tests/file_visibility.rs` | `whole_file_use_before_and_after_expression_has_the_same_cell` | step 4: 4.4 retained behavior requires target declarations after tq.metric/import/result removal |
| `app/tests/file_visibility.rs` | `own_export_without_use_is_not_visible_and_equal_domains_have_no_priority` | step 4: 4.4 retained behavior requires target declarations after tq.metric/import/result removal |
| `app/tests/file_visibility.rs` | `independent_virtual_declarations_conflict_but_alias_and_structural_cse_survive` | step 4: 4.4 retained behavior requires target declarations after tq.metric/import/result removal |
| `app/tests/file_visibility.rs` | `file_namespace_is_an_ordinary_global_namespace_with_dynamic_exports` | step 4: 4.4 retained behavior requires target declarations after tq.metric/import/result removal |
| `app/tests/file_visibility.rs` | `explicit_views_and_include_preserve_the_chosen_object` | step 4: 4.4 retained behavior requires target declarations after tq.metric/import/result removal |
| `app/tests/file_visibility.rs` | `namespace_import_does_not_require_a_file_and_mutual_use_is_not_a_loading_cycle` | step 4: 4.4 retained behavior requires target declarations after tq.metric/import/result removal |
| `app/tests/file_visibility.rs` | `a_helper_uses_its_definition_file_scope_including_tail_returns` | step 4: 4.4 retained behavior requires target declarations after tq.metric/import/result removal |
| `app/tests/file_visibility.rs` | `dot_only_api_rejects_named_local_signature_brackets_and_metric_calls` | step 4: 4.4 retained behavior requires target declarations after tq.metric/import/result removal |
| `app/tests/file_visibility.rs` | `nested_domains_conflict_until_import_names_are_distinct` | removed obsolete mechanism / replaced by declarations_api |
| `app/tests/file_visibility.rs` | `incomparable_domains_conflict_with_both_declaration_places` | step 4: 4.4 retained behavior requires target declarations after tq.metric/import/result removal |
| `app/tests/file_visibility.rs` | `name_cycle_self_and_pair_are_original_operations_with_closed_chains_and_stable_cutoff` | step 4: 4.4 retained behavior requires target declarations after tq.metric/import/result removal |
| `app/tests/file_visibility.rs` | `name_cycle_long_and_fanout_components_diagnose_every_metric` | step 4: 4.4 retained behavior requires target declarations after tq.metric/import/result removal |
| `app/tests/file_visibility.rs` | `hiding_a_nested_domain_collision_preserves_the_unique_broad_read` | step 4: 4.4 retained behavior requires target declarations after tq.metric/import/result removal |
| `app/tests/file_visibility.rs` | `namespace_map_receives_rust_transformed_names_after_only_hide_rename_prefix_suffix` | removed obsolete mechanism / replaced by declarations_api |
| `app/tests/file_visibility.rs` | `module_barrier_own_unnamed_binary_fails_atomically_and_code_edit_recovers` | step 4: 4.4 retained behavior requires target declarations after tq.metric/import/result removal |
| `app/tests/file_visibility.rs` | `module_barrier_foreign_reexport_requires_a_free_key` | step 4: 4.4 retained behavior requires target declarations after tq.metric/import/result removal |
| `app/tests/file_visibility.rs` | `module_barrier_mixed_structural_outputs_cycle_and_break_edge_recover_without_replay` | step 4: 4.4 retained behavior requires target declarations after tq.metric/import/result removal |
| `app/tests/file_visibility.rs` | `name_cycle_cross_module_break_edge_repairs_dependents_and_collects_rejections` | step 4: 4.4 retained behavior requires target declarations after tq.metric/import/result removal |
| `app/tests/file_visibility.rs` | `module_barrier_single_closing_read_diagnoses_the_whole_fanout_component` | step 5: physical fixture requires explicit target bindings after declaration API removal |
| `app/tests/file_visibility.rs` | `module_barrier_consumed_retiring_own_metric_is_not_erased_by_cleanup` | step 4: 4.4 retained behavior requires target declarations after tq.metric/import/result removal |
| `app/tests/file_visibility.rs` | `module_barrier_same_read_external_candidate_change_recovers_and_late_writer_reexecutes` | step 4: 4.4 retained behavior requires target declarations after tq.metric/import/result removal |
| `app/tests/file_visibility.rs` | `owner_only_raw_binary_barrier_remains_supported` | step 4: 4.4 retained behavior requires target declarations after tq.metric/import/result removal |
| `app/tests/file_visibility.rs` | `late_file_use_after_actual_barrier_cannot_replay_a_stale_lua_branch` | step 4: 4.4 retained behavior requires target declarations after tq.metric/import/result removal |
| `app/tests/file_visibility.rs` | `namespace_memo_canonical_arguments_recreate_collected_nominal_results` | step 4: 4.4 retained behavior requires target declarations after tq.metric/import/result removal |
| `app/tests/file_visibility.rs` | `namespace_memo_structural_cse_keeps_both_caller_roots_until_last_removal` | step 4: 4.4 retained behavior requires target declarations after tq.metric/import/result removal |
| `app/tests/file_visibility.rs` | `namespace_memo_retained_second_caller_does_not_retain_the_first_nominal` | step 4: 4.4 retained behavior requires target declarations after tq.metric/import/result removal |
| `app/tests/file_visibility.rs` | `namespace_barrier_null_metadata_and_nil_return_slots_keep_the_nonnull_type` | step 4: 4.4 retained behavior requires target declarations after tq.metric/import/result removal |
| `app/tests/file_visibility.rs` | `namespace_mid_module_foreign_barrier_keeps_early_published_and_not_yet_republished_outputs` | step 4: 4.4 retained behavior requires target declarations after tq.metric/import/result removal |
| `app/tests/file_visibility.rs` | `namespace_memo_presentation_tracks_current_source_without_changing_identity` | step 4: 4.4 retained behavior requires target declarations after tq.metric/import/result removal |
| `app/tests/file_visibility.rs` | `namespace_memo_replayed_helper_declaration_still_causes_its_actual_owners_barrier_cycle` | step 4: 4.4 retained behavior requires target declarations after tq.metric/import/result removal |
| `app/tests/file_visibility.rs` | `namespace_saved_provider_substitution_repairs_original_errors_without_consumer_lua` | step 4: 4.4 retained behavior requires target declarations after tq.metric/import/result removal |
| `app/tests/file_visibility.rs` | `namespace_disjoint_own_publication_keeps_the_same_observed_read_without_lua_replay` | step 4: 4.4 retained behavior requires target declarations after tq.metric/import/result removal |
| `app/tests/file_visibility.rs` | `same_namespace_different_domains_are_rejected_and_first_binding_survives` | removed obsolete mechanism / replaced by declarations_api |
| `app/tests/file_visibility.rs` | `shared_unused_scope_conflicts_belong_to_both_readers_and_repair_without_replay` | removed obsolete mechanism / replaced by declarations_api |
| `app/tests/file_visibility.rs` | `saved_visible_type_aliases_choose_shortest_then_lexical_and_share_completion_context` | step 4: 4.4 retained behavior requires target declarations after tq.metric/import/result removal |
| `app/tests/file_visibility.rs` | `saved_type_alias_views_and_provider_edits_read_current_names_without_lua_on_requests` | step 4: 4.4 retained behavior requires target declarations after tq.metric/import/result removal |
| `app/tests/file_visibility.rs` | `saved_type_aliases_do_not_replace_exact_subtypes_or_use_hidden_exports` | step 4: 4.4 retained behavior requires target declarations after tq.metric/import/result removal |
| `app/tests/file_visibility.rs` | `saved_type_aliases_format_exact_nullable_and_shortest_union_covers` | step 4: 4.4 retained behavior requires target declarations after tq.metric/import/result removal |
| `app/tests/file_visibility.rs` | `saved_type_aliases_use_executed_include_and_map_views` | step 4: 4.4 retained behavior requires target declarations after tq.metric/import/result removal |
| `app/tests/file_visibility.rs` | `selected_binding_provenance_uses_saved_import_alias_and_current_name_metadata` | step 4: 4.4 retained behavior requires target declarations after tq.metric/import/result removal |
| `app/tests/file_visibility.rs` | `namespace_export_reexecution_replaces_own_candidates_and_updates_saved_consumers` | step 4: 4.4 retained behavior requires target declarations after tq.metric/import/result removal |
| `app/tests/file_visibility.rs` | `compound_metric_domains_publish_and_rebind_saved_consumers` | step 4: 4.4 retained behavior requires target declarations after tq.metric/import/result removal |
| `app/tests/file_visibility.rs` | `direct_namespace_aliases_follow_saved_rebinding_without_consumer_lua` | step 4: 4.4 retained behavior requires target declarations after tq.metric/import/result removal |
| `app/tests/file_visibility.rs` | `direct_alias_deletion_error_and_cycle_repair_preserve_independent_cells_and_metadata` | step 4: 4.4 retained behavior requires target declarations after tq.metric/import/result removal |
| `app/tests/file_visibility.rs` | `memo_returned_actual_namespace_reference_keeps_its_source_after_replay` | step 4: 4.4 retained behavior requires target declarations after tq.metric/import/result removal |
| `app/tests/file_visibility.rs` | `failed_module_before_late_use_keeps_its_cause_after_owner_reopen` | step 4: 4.4 retained behavior requires target declarations after tq.metric/import/result removal |
| `app/tests/file_visibility.rs` | `d1_assignment_exports_and_unassigned_declarations_stay_local` | removed obsolete mechanism / replaced by declarations_api |
| `app/tests/file_visibility.rs` | `d2_namespaces_span_files_and_files_span_namespaces` | removed obsolete mechanism / replaced by declarations_api |
| `app/tests/file_visibility.rs` | `d3_import_views_chains_and_explicit_reexport_without_transitivity` | removed obsolete mechanism / replaced by declarations_api |
| `app/tests/file_visibility.rs` | `d6_a_new_metric_in_an_imported_namespace_reselects_without_running_consumers` | step 4: 4.4 retained behavior requires target declarations after tq.metric/import/result removal |
| `app/tests/file_visibility.rs` | `namespace_include_refreshes_saved_reads_after_exports_and_dependencies_change` | step 4: 4.4 retained behavior requires target declarations after tq.metric/import/result removal |
| `app/tests/persistent_model.rs` | `initialize_and_shutdown_remain_responsive_while_preparation_waits_for_database_lock` | step 4: 4.4 retained behavior requires target declarations after tq.metric/import/result removal |
| `app/tests/saved_rebuild.rs` | `did_change_without_save_uses_disk_hover` | step 4: 4.4 retained behavior requires target declarations after tq.metric/import/result removal |
| `app/tests/saved_rebuild.rs` | `failed_rebuild_rolls_back_and_next_request_retries_pending` | step 5: physical fixture requires explicit target bindings after declaration API removal |
| `app/tests/saved_rebuild.rs` | `a_created_module_is_discovered_and_built_on_the_next_request` | step 4: 4.4 retained behavior requires target declarations after tq.metric/import/result removal |
| `app/tests/saved_syntax.rs` | `saved_broken_constructor_keeps_other_models_available_to_a_cold_lua_vm` | step 4: 4.4 retained behavior requires target declarations after tq.metric/import/result removal |
| `app/tests/support/aggregates.rs` | `aggregate_saved_provider_key_value_changes_and_repair_preserve_consumer_execution` | step 4: 4.4 retained behavior requires target declarations after tq.metric/import/result removal |
| `app/tests/support/aggregates.rs` | `owned_metric_reader_keeps_name_docs_definitions_completion_and_method_hover` | step 4: 4.4 retained behavior requires target declarations after tq.metric/import/result removal |
| `app/tests/support/aggregates.rs` | `expression_export_comments_are_authoritative_in_saved_inspection` | step 4: 4.4 retained behavior requires target declarations after tq.metric/import/result removal |
| `app/tests/support/aggregates.rs` | `logical_interface_operations_keep_the_symbolic_receiver` | step 4: 4.4 retained behavior requires target declarations after tq.metric/import/result removal |
| `app/tests/support/application.rs` | `application_provider_body_rebinding_and_error_repair_preserve_consumer_lua_and_domain` | step 4: 4.4 retained behavior requires target declarations after tq.metric/import/result removal |
| `app/tests/support/case.rs` | `case_public_literals_order_defaults_and_retired_names` | step 4: 4.4 retained behavior requires target declarations after tq.metric/import/result removal |
| `app/tests/support/case.rs` | `case_over_independent_base_union_uses_namespace_bindings_and_saved_substitution` | step 4: 4.4 retained behavior requires target declarations after tq.metric/import/result removal |
| `app/tests/support/membership.rs` | `shared_static_set_aliases_keep_separate_name_reads_and_retarget_declared_returns_without_lua` | step 4: 4.4 retained behavior requires target declarations after tq.metric/import/result removal |
| `app/tests/support/membership.rs` | `public_membership_method_names_keep_unique_named_metric_precedence` | step 4: 4.4 retained behavior requires target declarations after tq.metric/import/result removal |
| `app/tests/support/projections.rs` | `public_projection_value_type_name_rebinding_errors_and_repair_use_saved_parent` | step 4: 4.4 retained behavior requires target declarations after tq.metric/import/result removal |
| `app/tests/workspace_owner.rs` | `http_uses_saved_files_and_exposes_no_environment` | step 4: 4.4 retained behavior requires target declarations after tq.metric/import/result removal |
| `spec/builtin_dimensions_spec.lua` | `tracks rounding, arithmetic, nullability and conversions` | step 4: 4.4 retained behavior requires target declaration API |
| `spec/builtin_dimensions_spec.lua` | `keeps scalar temporal formats, units and arguments` | step 4: 4.4 retained behavior requires target declaration API |
| `spec/core_spec.lua` | `does not expose removed constructors or a compatibility entry point` | переписан и активен: целевой API, без второго compatibility-входа |
| `spec/dimensions_spec.lua` | `uses one imported binding for a dimension and its subtype` | step 4: 4.4 retained behavior requires target declaration API |
| `spec/dimensions_spec.lua` | `keeps namespace values separate from transformed file names and Lua locals` | step 4: 4.4 retained behavior requires target declaration API |
| `spec/dimensions_spec.lua` | `reports both declarations before considering broad and narrow domains` | step 4: 4.4 retained behavior requires target declaration API |
| `spec/dimensions_spec.lua` | `resolves a helper in its definition file rather than its caller` | step 4: 4.4 retained behavior requires target declaration API |
| `spec/inference_spec.lua` | `keeps conditional branches and null guards without dropping false zero or empty text` | step 4: 4.4 retained behavior requires target declaration API |
| `spec/inference_spec.lua` | `uses ordered coalesce fallbacks without treating false zero or empty text as missing` | step 4: 4.4 retained behavior requires target declaration API |
| `spec/logical_checks_spec.lua` | `builds total boolean symbolic checks and complements without reading values` | step 4: 4.4 retained behavior requires target declaration API |
| `spec/named_product_spec.lua` | `projects logical dimension products without physical bindings` | step 5: physical fixture requires explicit target bindings |
| `spec/named_product_spec.lua` | `projects owned public tuple and pair values through selected nullable metrics` | step 4: 4.4 retained behavior requires target declaration API |
| `spec/named_product_spec.lua` | `public_dimension_product_sources_and_projections_rebind_without_consumer_lua` | step 4: 4.4 retained behavior requires target declaration API |
| `spec/namespaces_spec.lua` | `retains shared type origins and rejects repeated factory exports` | step 4: 4.4 retained behavior requires target declaration API |
| `spec/namespaces_spec.lua` | `creates stable global namespaces and validates names and values` | step 4: 4.4 retained behavior requires target declaration API |
| `spec/namespaces_spec.lua` | `publishes logical dimensions and metrics to the catalog and imports` | step 4: 4.4 retained behavior requires target declaration API |
| `spec/namespaces_spec.lua` | `publishes compound-domain metrics independently of a row owner` | step 4: 4.4 retained behavior requires target declaration API |
| `spec/namespaces_spec.lua` | `shares registration with export and reports the first binding on every replacement` | step 4: 4.4 retained behavior requires target declaration API |
| `spec/namespaces_spec.lua` | `refreshes file imports and receiver lookup after direct registration` | step 4: 4.4 retained behavior requires target declaration API |
| `spec/namespaces_spec.lua` | `requires explicit reexports and resolves equal-domain conflicts by renamed file imports` | step 4: 4.4 retained behavior requires target declaration API |
| `spec/nil_spec.lua` | `preserves first middle and trailing nil operands and distinguishes omitted arguments` | step 4: 4.4 retained behavior requires target declaration API |
| `spec/set_union_spec.lua` | `uses metric inputs as Defined(f), including repeated and empty populations` | step 4: 4.4 retained behavior requires target declaration API |
| `spec/warmup_spec.lua` | `keeps failed namespace expressions separate from valid file bindings` | step 4: 4.4 retained behavior requires target declaration API |

Итого точечной disposition 4.1: 87 отложены в 4.4, 5 в шаг 5; 7 прежних механизмов/заменённых тел удалены; 1 переписан и активен.
C.1 переименован в `independent_runs_and_positions_preserve_cell_identity`: убран
старый повтор публикации в том же построении, сравнение независимых движков,
позиций и порядка создания сохранено. C.4 дополнительно активен в
`c4_original_error_and_namespace_diagnostics_disappear_after_repair`.
Удалена безусловная проверка конфликта всех видимых имён в scope: отдельные
ключи объектов и метрик требуют этого уже в 4.1. Проверка совместимости областей
при регистрации и полный выбор остаются 4.2.

Уточнение двух сохранённых core fixtures после 4.1: `namespace_ranges_keep_actual_owners_without_a_duplicate_export_catalogue` обращается к точным ключам метрик с семантическим domain и проверяет отсутствие метрики под ключом объекта; проверки владельцев и отсутствия записей при range-read сохранены. `changing_realization_does_not_invalidate_a_logical_member` читает compound по точному ключу nullable-domain; проверки полного логического результата до/после physical realization и после открытия нового reader сохранены. Новых ignores/skips нет.

## Порция 4.1: активные fixtures после удаления API

Эта запись уточняет прежние строки «semantic audit не выполнен» только для
перечисленных тестов. Новых ignores/skips нет; 92 отложенных проверки из предыдущей
порции остаются отдельным инвентарём 4.4/5. Выбор областей 4.2 этим не объявляется
готовым. Fixtures используют именованные `declare`, публикацию через получателя,
объектный доступ через namespace и точные ключи метрик с областью.

| Активные тесты | Сохранённое покрытие |
|---|---|
| `syntax_propagation_tests::a_broken_constructor_invalidates_the_whole_module_without_replay` | При синтаксической ошибке модуль и его зависимые обращения получают исходную диагностику без исполнения повреждённого файла. Исправление восстанавливает новый тип. |
| `worker::tests::a_failed_generation_is_not_retained_after_the_dependency_is_repaired`, `cached_hover_rejects_a_lock_changed_without_the_manifest`, `cancellation_kills_only_the_request_and_preserves_the_saved_engine`, `consumer_edits_and_unrelated_lua_changes_do_not_rebuild_the_saved_model`, `modules_loaded_before_the_model_keep_their_dependency_in_the_registry`, `ready_declarations_and_dependency_edits_invalidate_presentations`, `repaired_disk_module_is_not_poisoned_by_previous_wave_failure`, `reuses_transport_and_module_functions_without_rebuilding_model`, `reuses_project_and_invalidates_disk_dependencies_even_at_the_same_length` | сохранённый движок, отмена, зависимости, исправление ошибок, lock и отсутствие лишнего Lua; исходные assertions сохранены |
| `worker::tests::change_propagation_one_module` | исторический генератор и пороги сохранены; только синтаксис объявлений и адрес hover перенесены; локальный performance-запуск не выполняется, проверка остаётся в gate |
| `case::case_narrowing_keeps_the_receiver_domain_and_repairs_saved_names_without_consumer_lua` | ветвь, исходная область, nullable и восстановление сохранённых пользователей; исходная case-формула проверяется под узлом публикации |
| `dates::temporal_saved_provider_body_unit_and_type_changes_update_owned_plans_and_hover_without_consumer_lua` | body/unit/type/error edits, hover, Unit и consumer execution; точные счётчики сохранены с новой структурой графа |
| `dimension_products::public_dimension_product_sources_and_projections_rebind_without_consumer_lua`, `saved_local_structural_product_receiver_chain_has_hover` | разные проекции, Name-зависимости, типы, ошибки, completion получателя и тихий rebuild; исходная проекция проверяется под публикацией |
| `membership::membership_provider_value_target_and_error_repair_recompute_without_consumer_lua` | total checks, смена target и исходная ошибка `x:is()` с восстановлением без consumer Lua; ошибочный metric-target выражен как Defined через one_of |
| `nil::nil_export_replacement_reopen_and_comparison_error_repair_rebuild_saved_users` | nil, смена значения, исходная ошибка, reopen и сохранённые пользователи; проверяются публикация, прежняя формула и null literal |
| `large_saved_models_ignore_unsaved_text_with_default_and_overridden_disk_stores`, `large_saved_models_complete_fields_with_default_and_overridden_disk_stores`, `saved_namespace_helpers_are_not_inferred_from_the_caller_file` | saved-only ответы, большие строки, обе disk store конфигурации, helper scope, точные ranges, reopen и счётчик Lua; namespace completion содержит объекты, метрики читаются на получателях через явный prefix-view |

В temporal fixture добавлены 10 узлов публикации: два в provider, восемь в
consumer. Body/type edit заменяет ещё шесть публикаций (`value`, `day`, `month`,
`diff`, `zone`, `latest`); unit/error edit — две (`epoch`, `epoch_day`). Поэтому
точные `(new_cells, writes, deleted_cells)` теперь: initial `(73,1182,0)`, body
`(15,254,15)`, unit `(5,92,5)`, error/repair `(5,98,5)`, type `(17,328,16)`.
Writes включают их Cell/Name ownership edges и актуальные метаданные представления;
проверки не заменены диапазонами или нижними границами.

Дополнительно `builtin_unit_accepts_receiver_publication` проверяет публикацию на
встроенном Unit. Общий конструктор формулы использует существующий
`construction_input` для семантической ячейки области, без ненужного восстановления
нативного Expression и без назначения проектного контекста чужим ссылкам.

## Порция 4.1: production helpers после gate 165

Gate 165 подтвердил исправление предыдущих 20 сценариев, но выявил ещё 20
production-сценариев с общим старым `support/saved_lsp.rs` и отдельным
`lsp_security` factory. 4.1 не считается интегрированным до успешного gate.
Следующие записи уточняют прежний статус этих активных проверок; ignores/skips
не добавляются, старые отложенные тела других тестов не переносятся этой порцией.

| Активные проверки | Перенос и сохранённые проверки |
|---|---|
| `engine_host_lsp::{owner_crash_reconnects_and_resynchronizes_the_open_client, independent_modules_progress_and_cyclic_imports_finish_with_diagnostics, root_alias_reuses_owner_and_incompatible_peer_cannot_stop_it, saved_diagnostics_move_after_a_comment_edit, saved_input_change_during_build_restarts_once_for_the_new_version, shutdown_of_an_idle_builder_cannot_lose_an_input_notification, restricted_query_deadline_does_not_limit_the_saved_builder, shutdown_of_one_client_preserves_the_owner_and_other_client}` | shared factory использует declare и чтение `Item.field`; сохранены reconnect, scope, diagnostics, compatibility, дедлайны и счётчики исполнения |
| `lsp_security::{real_editor_worker_blocks_the_metatable_escape_and_host_library_mutation, local_projects_use_the_normal_runtime_by_default}` | отдельный factory и hover перенесены; metatable/native/debug escape checks и ограничения среды сохранены |
| `saved_rebuild::{first_request_after_save_rebuilds_and_waits, request_without_save_reports_zero_rebuild_work, save_during_rebuild_waits_for_the_next_revision, rebuild_and_check_build_saved_files_and_check_fails, save_records_pending_without_parse_or_lua, two_saves_coalesce_until_one_request, unchanged_owner_restart_creates_no_cells}` | сохранены saved-only barrier, SIGSTOP/SIGCONT сценарий, CLI check failures, coalescing, restart, точные нулевые счётчики и все временные ограничения |
| `saved_rebuild::{one_of_twenty_saved_modules_executes_and_rebuilds_only_users, saved_trivia_produces_zero_module_or_cell_work, moving_saved_declaration_only_rewrites_name_locations}` | исторические 20×100 объявлений сохранены; перенесены только declare, field read и адрес definition/hover; прежние semantic-table/cell/module assertions сохранены; локальный запуск 2k не выполняется, проверка остаётся в gate |

Локальная проверка 17 перечисленных сценариев без 2k fixture и пяти
контрольных сценариев тех же factories: `engine_host_lsp` 10 passed,
`lsp_security` 5 passed, `saved_rebuild` 7 passed. Три активных 2k сценария
исключены только фильтром запуска, не атрибутами ignore.

Gate разделяет обычную app-группу и production-группу из `saved_rebuild`,
`engine_host_lsp`, `persistent_model`, `workspace_owner`, `lsp_security`.
Shared helper используется первыми двумя и `target_acceptance`; оставшиеся
старые API в `target_acceptance` относятся к уже отложенным телам.
В production factories `persistent_model` и `workspace_owner` старые формы
остались только в уже отложенных тестах. Отдельный security factory перенесён.
Обычная app-группа прошла gate 165; старые helpers отложенных случаев не
превращаются этой записью в активное покрытие.

Общий test-only `lsp_test_binary` по умолчанию выбирает прежний release executable.
Для локальных целевых запусков `TYPEQL_TEST_LSP_BINARY` явно выбирает matching
debug executable. Production selection, release artifacts и все константы
дедлайнов остаются прежними.

## Порция 4.2: выбор по областям

D.5–7 перенесены в `app/tests/support/domain_selection.rs`, подключённый к
существующему `declarations_api` harness. Старые проверки безусловной коллизии
в `file_visibility` и bulk D.7 в `target_acceptance` заменены целевыми
объявлениями; массовый examples остаётся 4.4. В core сохранён реальный users-index
тест с новым ожиданием: disjoint loser не меняет выбор, nested winner меняет.

Найденный остаток для 5.4/6: Lua-область `(A | B) & A` при публикации
материализуется через старый `M.reference → set_source`; owned constructor этого
адаптера отсутствует. Семантика пересечения не менялась. Приёмка равных областей
здесь использует разные написания нормализованного union: `A | B`, `B | A | A`
и `A | (B | A)`. Нового skip для пересечения нет; исправление этого маршрута
не включено в результат 4.2.

Символическая смена domain отдельно сравнивается со свежей сборкой: canonical
CellId и точный NameKey совпадают, старый ключ снят, users/refcount согласованы.
Обычное повторное выполнение владельца не дублирует публикацию. Занятый новый
ключ диагностируется; откат domain восстанавливает зависимый результат без Lua
читателя. Перенос использует прежнюю транзакцию Names и существующие users.

В temporal saved-fixture сохранены все семантические/hover/zero-consumer-Lua
assertions и точные счётчики. Холодный сценарий теперь создаёт 88 вместо 73 cells:
15 обычных registration cells для семейств provider/consumer. Обновлены точные
writes и замены этих проверок при body/unit/error/type edits; это не новый
performance budget и не замена исторических 2k/20k fixtures.


## Порция 4.4: целевые логические fixtures и точный остаток

База: main `35ae820c86db7cf6600efc68283dc79176a15e56`. Это уточнение
исторических строк выше для перечисленных тел; полный аудит остальных fixtures
не заявляется. Возвращены 75 отложенных тестов, удалены 10 тестов
заменённых механизмов. Исходный сценарий saved Explorer links отделён от активного
Name-doc теста и сохранён отдельным ignore 4.5, поэтому суммарное снижение skips —
84: 321 → 237. Официальные metrics: production Rust 60143 → 60144, test Rust
23615 → 23541, Lua SDK 6810 → 6810. Прирост одной production-строки связан
с исправлением порядка перевыбора affected lookup в существующем users-wave;
сокращение старых facade/transport механизмов остаётся 5.4. Исправление сохраняется.

### Возвращённые проверки

Все перечисленные assertions сохранённого поведения проверены целевыми запусками.

| Файл | Активные тесты |
|---|---|
| `app/src/syntax_propagation_tests.rs` | `another_declaration_in_the_changed_file_is_current_after_saved_rebuild` |
| `app/src/worker.rs` | `saved_name_documentation_refreshes_without_executing_modules`; `saved_failure_before_late_import_keeps_original_cause_and_repairs`; `opening_and_closing_saved_builders_preserves_the_graph`; `a_saved_constructor_binding_is_read_without_executing_modules`; `unchanged_module_constructors_reuse_saved_cell_outputs` |
| `app/tests/embedded_lua.rs` | `explicit_scripts_keep_scoped_construction_errors_in_independent_namespaces` |
| `app/tests/file_visibility.rs` | `whole_file_use_before_and_after_expression_has_the_same_cell`; `own_export_without_use_is_not_visible_and_equal_domains_have_no_priority`; `independent_virtual_declarations_conflict_but_alias_and_structural_cse_survive`; `file_namespace_is_an_ordinary_global_namespace_with_dynamic_exports`; `explicit_views_and_include_preserve_the_chosen_object`; `namespace_import_does_not_require_a_file_and_mutual_use_is_not_a_loading_cycle`; `a_helper_uses_its_definition_file_scope_including_tail_returns`; `dot_only_api_rejects_named_local_signature_brackets_and_metric_calls`; `name_cycle_self_and_pair_are_original_operations_with_closed_chains_and_stable_cutoff`; `name_cycle_long_and_fanout_components_diagnose_every_metric`; `name_cycle_cross_module_break_edge_repairs_dependents_and_collects_rejections`; `namespace_memo_canonical_arguments_recreate_collected_nominal_results`; `namespace_memo_structural_cse_keeps_both_caller_roots_until_last_removal`; `namespace_memo_retained_second_caller_does_not_retain_the_first_nominal`; `namespace_memo_presentation_tracks_current_source_without_changing_identity`; `namespace_saved_provider_substitution_repairs_original_errors_without_consumer_lua`; `namespace_export_reexecution_replaces_own_candidates_and_updates_saved_consumers`; `compound_metric_domains_publish_and_rebind_saved_consumers`; `direct_namespace_aliases_follow_saved_rebinding_without_consumer_lua`; `direct_alias_deletion_error_and_cycle_repair_preserve_independent_cells_and_metadata`; `memo_returned_actual_namespace_reference_keeps_its_source_after_replay`; `failed_module_before_late_use_keeps_its_cause_after_owner_reopen`; `namespace_include_refreshes_saved_reads_after_exports_and_dependencies_change` |
| `app/tests/persistent_model.rs` | `initialize_and_shutdown_remain_responsive_while_preparation_waits_for_database_lock` |
| `app/tests/saved_rebuild.rs` | `did_change_without_save_uses_disk_hover`; `a_created_module_is_discovered_and_built_on_the_next_request` |
| `app/tests/saved_syntax.rs` | `saved_broken_constructor_keeps_other_models_available_to_a_cold_lua_vm` |
| `app/tests/support/application.rs` | `application_provider_body_rebinding_and_error_repair_preserve_consumer_lua_and_domain` |
| `app/tests/support/case.rs` | `case_public_literals_order_defaults_and_retired_names`; `case_over_independent_base_union_uses_namespace_bindings_and_saved_substitution` |
| `app/tests/support/membership.rs` | `shared_static_set_aliases_keep_separate_name_reads_and_retarget_declared_returns_without_lua`; `public_membership_method_names_keep_unique_named_metric_precedence` |
| `app/tests/support/projections.rs` | `public_projection_value_type_name_rebinding_errors_and_repair_use_saved_parent` |
| `app/tests/target_acceptance.rs` | `c4_provider_name_repair_rebuilds_errors_without_consumer_lua`; `c2_saved_conditionals_recompute_without_consumer_lua`; `c2_saved_coalesce_recomputes_without_consumer_lua`; `c2_saved_unary_recomputes_without_consumer_lua`; `c2_saved_basic_calls_recompute_without_consumer_lua`; `c2_cross_module_descendants_rebuild_without_executing_unchanged_lua`; `c2_cold_literal_branches_have_completed_number_metric_results`; `c4_saved_unary_type_error_keeps_its_cause_and_repairs_without_consumer_lua`; `c2_coalesce_provider_only_nullable_type_change_replaces_consumer_type_and_plan`; `c2_conditionals_provider_only_nullable_type_change_replaces_consumer_type_and_plan`; `c2_saved_products_recompute_without_consumer_lua`; `c4_saved_products_preserve_original_errors_and_repair_independently_without_lua` |
| `app/tests/workspace_owner.rs` | `http_uses_saved_files_and_exposes_no_environment` |
| `spec/builtin_dimensions_spec.lua` | `tracks rounding, arithmetic, nullability and conversions`; `keeps scalar temporal formats, units and arguments` |
| `spec/dimensions_spec.lua` | `uses one imported binding for a dimension and its subtype`; `keeps namespace values separate from transformed file names and Lua locals`; `selects broad and narrow declarations without namespace priority`; `resolves a helper in its definition file rather than its caller` |
| `spec/inference_spec.lua` | `keeps conditional branches and null guards without dropping false zero or empty text`; `uses ordered coalesce fallbacks without treating false zero or empty text as missing` |
| `spec/logical_checks_spec.lua` | `builds total boolean symbolic checks and complements without reading values` |
| `spec/named_product_spec.lua` | `projects owned public tuple and pair values through selected nullable metrics`; `public_dimension_product_sources_and_projections_rebind_without_consumer_lua` |
| `spec/namespaces_spec.lua` | `retains shared type origins and rejects repeated factory exports`; `creates stable global namespaces and validates names and values`; `publishes logical dimensions and metrics to the catalog and imports`; `publishes compound-domain metrics independently of a row owner`; `shares registration with export and reports the first binding on every replacement`; `refreshes file imports and receiver lookup after direct registration`; `requires explicit reexports and resolves equal-domain conflicts by renamed file imports` |
| `spec/nil_spec.lua` | `preserves first middle and trailing nil operands and distinguishes omitted arguments` |
| `spec/set_union_spec.lua` | `uses metric inputs as Defined(f), including repeated and empty populations` |
| `spec/warmup_spec.lua` | `keeps failed namespace expressions separate from valid file bindings`; `executes repeated constructor calls without hiding duplicate exports` |

Вместо p:metric с объявленным возвращаемым типом используются Receiver-публикации
с выводом результата. Domain, план операции, nullable/type changes, исходные причины
ошибок и нулевое выполнение consumer Lua сохраняются. Лишняя ordinary Lua
require-table зависимость заменена явным tq.use namespace; entrypoint по-прежнему
исполняется при изменении обычного provider-кода. Это не изменение правил require.
Точные исторические 2k/20k fixtures, пороги и счётчики не менялись и локально не запускались.

Alias-регрессии используют настоящий целевой metric alias через Receiver.
Сохранены исходный Name-источник, renamed read, retarget на другой Name, цепочка
b → c → applied, независимая ветвь, удаление, исходная ошибка, цикл и ремонт
без consumer Lua. Одинаковый CellId старого ns.metric alias и копия Name.source
заменены проверкой зависимости от выбранной исходной ячейки. В users-wave affected
member/lookup-read сначала перевыбирается, затем существующие waits выбранных входов
ставят его после ещё изменяющегося кандидата; отдельного графа нет. Метаданные
ошибок содержат semantic NameKey.name, а не storage_name с доменом.

Name docs и definition остаются актуальны (включая Unicode, явный doc, multiline
и dynamic объявления); селектор Rust editor_candidates сохраняет comment. Старый
I.describe receiver-facade пока не переносит этот doc: его поведение оставлено 4.5.

### Удалённые проверки заменённых механизмов

| Файл | Тест | Основание |
|---|---|---|
| `app/tests/target_acceptance.rs` | `c4_saved_conditional_type_errors_keep_their_cause_and_repair_without_consumer_lua` | Удалённый computed-callback return annotation: целевая формула выводит тип. Nullability/coalesce/case и независимые operand-error/repair проверки активны. |
| `app/tests/target_acceptance.rs` | `c4_saved_coalesce_type_error_keeps_its_cause_and_repairs_without_consumer_lua` | Удалённый computed-callback return annotation: целевая формула выводит тип. Nullability/coalesce/case и независимые operand-error/repair проверки активны. |
| `spec/dimensions_spec.lua` | `uses visible names and expands aliases outside their scope` | Удалённый lexical/value-map catalogue, публичный project lifetime/restore или его private cache. Файловые namespaces, видимость и aliases проверяются активными сохранёнными моделями. |
| `spec/dimensions_spec.lua` | `uses the shortest exact union of visible model names including nullable aliases` | Удалённый lexical/value-map catalogue, публичный project lifetime/restore или его private cache. Файловые namespaces, видимость и aliases проверяются активными сохранёнными моделями. |
| `spec/dimensions_spec.lua` | `keeps composite alias display identical after registry indexing` | Удалённый lexical/value-map catalogue, публичный project lifetime/restore или его private cache. Файловые namespaces, видимость и aliases проверяются активными сохранёнными моделями. |
| `spec/dimensions_spec.lua` | `finds visible aliases through shared modules at different lexical depths` | Удалённый lexical/value-map catalogue, публичный project lifetime/restore или его private cache. Файловые namespaces, видимость и aliases проверяются активными сохранёнными моделями. |
| `spec/dimensions_spec.lua` | `releases abandoned project graphs while retaining semantic equality` | Удалённый lexical/value-map catalogue, публичный project lifetime/restore или его private cache. Файловые namespaces, видимость и aliases проверяются активными сохранёнными моделями. |
| `spec/rust_core_spec.lua` | `batches namespace semantic IDs without changing individual results` | Удалённый prepare_semantic_ids batching helper. Целевые Cell/Name identity и CSE проверяются активными namespace fixtures. |
| `spec/rust_core_spec.lua` | `returns global Null rows and filters lexical visibility by declaration identity` | Удалённый lexical/value-map catalogue, публичный project lifetime/restore или его private cache. Файловые namespaces, видимость и aliases проверяются активными сохранёнными моделями. |
| `spec/warmup_spec.lua` | `restores cached and fresh projects across garbage collection without facade observations` | Удалённый lexical/value-map catalogue, публичный project lifetime/restore или его private cache. Файловые namespaces, видимость и aliases проверяются активными сохранёнными моделями. |

### Сохранённые отложенные тела и владельцы

Это полный остаток прежних step-4 тел из затронутой очереди, включая отдельную
полную проверку Explorer links. Ни один из этих случаев не заявлен активным.

| Файл | Тест | Точная причина / владелец |
|---|---|---|
| `app/tests/embedded_lua.rs` | `explicit_script_binary_barriers_keep_owner_only_namespaces_outside_the_model_user_graph` | step 5: explicit-script binary barrier bookkeeping is removed with semantic observations in 5.4 |
| `app/tests/file_visibility.rs` | `module_barrier_own_unnamed_binary_fails_atomically_and_code_edit_recovers` | step 5: 5.4 retained semantic-barrier observations/replay bookkeeping are removed with the Lua facade kernel |
| `app/tests/file_visibility.rs` | `module_barrier_foreign_reexport_requires_a_free_key` | step 5: 5.4 retained semantic-barrier observations/replay bookkeeping are removed with the Lua facade kernel |
| `app/tests/file_visibility.rs` | `module_barrier_mixed_structural_outputs_cycle_and_break_edge_recover_without_replay` | step 5: 5.4 retained semantic-barrier observations/replay bookkeeping are removed with the Lua facade kernel |
| `app/tests/file_visibility.rs` | `module_barrier_consumed_retiring_own_metric_is_not_erased_by_cleanup` | step 5: 5.4 retained semantic-barrier observations/replay bookkeeping are removed with the Lua facade kernel |
| `app/tests/file_visibility.rs` | `module_barrier_same_read_external_candidate_change_recovers_and_late_writer_reexecutes` | step 5: 5.4 retained semantic-barrier observations/replay bookkeeping are removed with the Lua facade kernel |
| `app/tests/file_visibility.rs` | `owner_only_raw_binary_barrier_remains_supported` | step 5: 5.4 retained semantic-barrier observations/replay bookkeeping are removed with the Lua facade kernel |
| `app/tests/file_visibility.rs` | `late_file_use_after_actual_barrier_cannot_replay_a_stale_lua_branch` | step 5: 5.4 retained semantic-barrier observations/replay bookkeeping are removed with the Lua facade kernel |
| `app/tests/file_visibility.rs` | `namespace_barrier_null_metadata_and_nil_return_slots_keep_the_nonnull_type` | step 5: 5.4 retained semantic-barrier observations/replay bookkeeping are removed with the Lua facade kernel |
| `app/tests/file_visibility.rs` | `namespace_mid_module_foreign_barrier_keeps_early_published_and_not_yet_republished_outputs` | step 5: 5.4 retained semantic-barrier observations/replay bookkeeping are removed with the Lua facade kernel |
| `app/tests/file_visibility.rs` | `namespace_memo_replayed_helper_declaration_still_causes_its_actual_owners_barrier_cycle` | step 5: 5.4 retained semantic-barrier observations/replay bookkeeping are removed with the Lua facade kernel |
| `app/tests/file_visibility.rs` | `namespace_disjoint_own_publication_keeps_the_same_observed_read_without_lua_replay` | step 5: 5.4 retained semantic-barrier observations/replay bookkeeping are removed with the Lua facade kernel |
| `app/tests/file_visibility.rs` | `saved_visible_type_aliases_choose_shortest_then_lexical_and_share_completion_context` | step 4: 4.5 receiver/namespace editor positions, exact display names and transformed import provenance |
| `app/tests/file_visibility.rs` | `saved_type_alias_views_and_provider_edits_read_current_names_without_lua_on_requests` | step 4: 4.5 receiver/namespace editor positions, exact display names and transformed import provenance |
| `app/tests/file_visibility.rs` | `saved_type_aliases_do_not_replace_exact_subtypes_or_use_hidden_exports` | step 4: 4.5 receiver/namespace editor positions, exact display names and transformed import provenance |
| `app/tests/file_visibility.rs` | `saved_type_aliases_format_exact_nullable_and_shortest_union_covers` | step 4: 4.5 receiver/namespace editor positions, exact display names and transformed import provenance |
| `app/tests/file_visibility.rs` | `saved_type_aliases_use_executed_include_and_map_views` | step 4: 4.5 receiver/namespace editor positions, exact display names and transformed import provenance |
| `app/tests/file_visibility.rs` | `selected_binding_provenance_uses_saved_import_alias_and_current_name_metadata` | step 4: 4.5 receiver/namespace editor positions, exact display names and transformed import provenance |
| `app/tests/support/aggregates.rs` | `aggregate_saved_provider_key_value_changes_and_repair_preserve_consumer_execution` | step 5: 5.4 Key type-alias and product receiver operands lose Name dependencies; key changes leave paired/dependent domains stale |
| `app/tests/support/aggregates.rs` | `owned_metric_reader_keeps_name_docs_definitions_completion_and_method_hover` | step 4: 4.5 exact Name metadata, definition/completion and method hover rendering |
| `app/tests/support/aggregates.rs` | `expression_export_comments_are_authoritative_in_saved_inspection` | step 4: 4.5 SDK inspection must project saved Name docs through receiver metric reads; Name metadata is active |
| `app/tests/support/aggregates.rs` | `logical_interface_operations_keep_the_symbolic_receiver` | step 5: 5.4 interface-driven Lua construction depends on the old semantic observation kernel |
| `app/tests/target_acceptance.rs` | `c4_graph_only_invalid_result_is_diagnostic_and_cli_failure` | step 5: 5.1 retained SQL --list and check scenario needs explicit physical query bindings |
| `app/tests/target_acceptance.rs` | `c2_an_unchanged_exported_factory_body_executes_zero_times` | step 5: 5.4 retained legacy entry-factory and memo-output Cell/Name projection requires owned constructor migration |
| `app/tests/target_acceptance.rs` | `c2_anonymous_factory_outputs_follow_graph_rewrites_and_survive_another_memo_hit` | step 5: 5.4 retained legacy entry-factory and memo-output Cell/Name projection requires owned constructor migration |
| `app/tests/target_acceptance.rs` | `c2_named_factory_outputs_keep_the_original_symbolic_name` | step 5: 5.4 retained legacy entry-factory and memo-output Cell/Name projection requires owned constructor migration |
| `app/tests/target_acceptance.rs` | `c2_same_name_and_domain_with_different_call_arguments_reports_duplicate_publication` | step 5: 5.4 target Namespace argument replay loses SDK definition 4503599627370496 on caller/code edits |
| `app/tests/target_acceptance.rs` | `c3_removing_the_entry_factory_retires_its_old_declarations_and_call_roots` | step 5: 5.4 retained legacy entry-factory and memo-output Cell/Name projection requires owned constructor migration |
| `app/tests/target_acceptance.rs` | `c2_distinct_public_names_from_different_call_arguments_remain_independent` | step 5: 5.4 target Namespace argument replay loses SDK definition 4503599627370496 on caller/code edits |
| `app/tests/target_acceptance.rs` | `c2_created_declarations_recreate_the_canonical_cell_when_code_reverts` | step 5: 5.4 target Namespace argument replay loses SDK definition 4503599627370496 on caller/code edits |
| `core/src/storage/facade.rs` | `presentation_reads_select_only_matching_bindings_and_track_renamed_members` | возвращён в 3b; derived Group/catalog/Presentation directories удалены, read-only поведение проверяется напрямую |
| `spec/reverse_sources_spec.lua` | `keeps assigned identity metadata in a scalar interface outside its lexical scope` | step 5: assigned identity fixture requires physical reverse restoration and an explicit decoder |
| `spec/rust_core_spec.lua` | `stores function aliases as bindings to one callable definition` | step 5: callable semantic_id has no immutable cell; retain alias binding assertions for owned callable projection |
| `spec/warmup_spec.lua` | `constructs public declarations and namespace exports without synchronous exchanges` | step 5: target declarations currently perform 400 synchronous exchanges for 100 rows; remove facade observations in 5.4 |
| `app/src/worker.rs` | `saved_name_documentation_keeps_explorer_links_after_metadata_edits` | step 4: 4.5 saved Explorer links must retain exact metric-domain keys after comment edits |

Подтверждённые owned зависимости: aggregate fixture проходит body edit без consumer
Lua; смена Key User → String оставляет Pair = Key * Bool и receiver зависимыми
от прежнего type key, затем paired/dependent неприменимы. Это F.1 из 5.4, а не
новый контракт агрегатов. Три target Namespace-argument factory fixtures строятся
с новым declare, но marker/code replay теряет SDK definition 4503599627370496.
Их bodies и assertions сохранены до 5.4; обход другим способом передачи аргумента
не объявляется исправлением. Транспорт 100 rows сейчас делает ровно 400 sync
exchanges; исходный assert 0 сохранён в отложенном теле 5.4.

### Примеры и обычные gate-входы

| Вход | Статус и остаток |
|---|---|
| `examples/project.lua`, `examples/metrics.lua` | Target declare/publication, file use/views, explicit source qualification, возвращённый Item. Existing construction_barriers для examples.project активирован: 0. |
| `examples/dimensions/schema.lua` | Target User/Bot declarations, core alias и отдельный bots namespace. Existing construction_barriers вручную: 0. Возвращает только логические User/Bot. |
| `examples/dimensions/main.lua`, `storage.lua`, `verify.lua` | Сохранённый physical fixture 5.1–5.2. Потребители требуют отсутствующие schema.project, Deal, user_id/bot_id/bot_name и свойства registration_date/kind/confirmed; main использует tq.result и старые projection/inverse/group-by входы, storage — project:table и automatic from. Ни schema-map, ни bridge не добавлялись. |
| `examples/dimensions/builtins.lua` | Сохранённый physical fixture 5.1–5.3: project/finite/catalog/query/result, источник union/product, temporal grouping и cube. |
| `examples/reverse_sources.lua` | Сохранённый physical/reverse fixture 5.1: project, selected row/select, decoder source tables. Нужен полный explicit from decoder и inverse identity. |
| `examples/project_legacy.lua.step5`, `examples/dimensions/schema_legacy.lua.step5` | Полные исторические physical тела сохранены без удаления. |
| `spec/run.lua` | 63 passed, 0 failed, 152 skipped. Logical bodies активны, исторические physical bodies сохранены. |
| `spec/construction_barriers.lua examples.project` | Удалена прежняя physical deferral в typeql-dev; команда реально даёт 0 и снова входит в обычный gate. |
| Проверки main/builtins/reverse в typeql-dev | Сохранены точные deferrals 5.1; unit tests разрешают только эти три примера/фазы. |
| `sql_check spec/dimension_sql_fixtures.lua`, `typeql-check spec.sql_suite` | Два прежних SQL setup deferrals сохранены, включая import_sql_fixtures; fixtures и golden SQL не удалены/не обновлены. |
| `spec/golden/editor` | Исторические golden без изменений; позиции/format/columns — 4.5, physical-backed snapshots — 5.1. |

### Grep старых форм

Команда: `rg -n 'tq\.(metric|import|result|project|null|Null)\b|:select\s*[{(]|:named\s*[(]' lua examples spec --glob '*.lua' --glob '*.step5'`.
В Lua SDK нет публичных tq.metric/import/result/project/null/Null вызовов. Единственный
`:select` в `lua/typeql/query_document.lua` — private physical materialization
preview, владелец 5.1; логический returned-dimension путь его не использует.

В живых logical example modules старых форм нет. Остаток examples — только
physical пути таблицы выше. В specs negative checks удалённых имён
(`core_spec.lua`, `nil_spec.lua`) сохранены; SQL/physical fixtures, skipped
owned/facade bodies и их helpers сохранены до перечисленных 5.x. Исходные
физические fixtures не превращены в пустые replacements. Golden SQL/editor
не считаются живым API и сохранены как историческая приёмка.

Grep по .rs/.lua ignores step 4 оставляет только девять конкретных проверок 4.5:
worker Explorer link, шесть file_visibility editor/provenance сценариев и две
SDK/Name inspection проверки aggregates. Generic step-4 API skips больше нет.
D.9 остаётся полным runtime пунктом 5.1; девять logical tests 4.3 перечислены в плане.

Финальные целевые проверки: Lua 63 passed; file_visibility 39 passed/22 ignored;
target_acceptance 12 passed/11 ignored; embedded_lua 9 passed/1 ignored;
saved_syntax 1 passed; шесть worker/syntax проверок passed; два saved_rebuild,
один persistent_model lock и один workspace_owner HTTP сценарий passed.
Существующие users-wave regressions — 4 passed (diamond, checked miss, alias
independence, error roots); example deferral tests — 2 passed. Cargo check
затронутых core и app прошёл. Полный gate/editor/release/performance локально
не запускался; normal submit запускает серверный gate.

HTTP fixture прежде жёстко запускал target/release/typeql-lsp и на локальном старом
release не находил native.file_access. Fixture использует существующий test-only
TYPEQL_TEST_LSP_BINARY helper, как остальные saved tests: opt-in matching debug
прошёл реальный HTTP hover. Default остаётся release, обычный gate проверяет
production путь после собственной сборки. Проверка status/String и отсутствие
environment сохранены; бинарники в shared release не копировались.

Дополнительный grep: p:/project/named, scope.with, старые membership/case имена
и metric-call/bracket формы. p:metric/project и email(nil) остаются только в
сохранённых deferred/physical fixtures и их helpers; helper.amount(Item) —
обычная Lua-функция, не применение метрики. SDK scope.with/with_origin/with_bound
в inspection_registry, explorer, interaction и runtime/definitions — старые
private диагностические/facade wrappers до 5.4: capture берёт только executing
file и не использует их values/override для metric visibility. Три
debug.getlocal(function, parameter_index) в inspection/interaction/definitions
читают только метки параметров функции для callable metadata; stack-level
getlocal и getupvalue для захвата значений/видимости отсутствуют. Встроенные
String:contains и target Receiver:case не относятся к удалённым membership/case
формам; negative checks прежних имён сохранены.

## Порция 4.5: ответы сохранённого редактора

База: main `1c30f0113d4f5ec7aefc4692cb5be16b3a06b113`.
`semantics.md`, `architecture.md` и AGENTS не менялись.

1. Удалены module-only запрет ответа (`source_has_module`, вместе с неиспользуемым
   методом), запрет показа derived receiver в native renderer и AST-ветвь
   удалённого `tq.import`. Прежний scratch dotted reader расширен в один Reader
   для AST aliases, arithmetic/unary/call/member: он использует существующие
   saved Evaluator и selector 4.2/4.3, не пишет Cells/Names и не выполняет Lua.
   Возвращены все девять отложенных проверок 4.5. Domain проходит через Name
   metadata, receiver projection и SavedAddress до Explorer.
2. Включены шесть `file_visibility` type/provenance сценариев, две aggregates
   Name/SDK inspection проверки и worker Explorer metadata-edit проверка.
   Добавлены outside-model/no-executed-use, nullable/full/partial/disjoint/empty,
   ambiguity и anonymous AST result проверки; exact domain проверен в protocol,
   web address и core Explorer. Два независимых логических golden проверяют
   полное структурное равенство ответов, как прежде.
3. Официальные metrics: production Rust **60144 → 60429**, test Rust
   **23541 → 23678**, Lua SDK **6810 → 6810**, ignores/skips **237 → 228**.
   Прирост 285 production-строк — Rust saved-AST/SDK metadata, расширение общего
   transient reader и exact-domain адресов, включая удаление старых запретов;
   не дополнительный Lua/facade путь. Прирост тестов 137 строк — возвращённая
   приёмка и проверки разделения domain/scope. JSON golden в LOC не входят.
4. Legacy native facade/transport adapters остаются в 5.4; SQL/Bindings и полная
   физическая D.9 — в 5.1. Старые position/locator URL не превращаются в guessed
   Name: актуальный hover даёт `/c/` с точным `(namespace, domain?, name, cell)`.
   Сохранённые `/c/` ссылки стабильны: удаление exact key делает ссылку
   устаревшей, даже если тот же Cell жив под другим ключом. `/m/ns.Name` читает
   текущую публикацию object key `(ns, Name)`; неизвестное имя даёт 404, имя
   метрики требует домен и открывается только по `/c/`. Метаданные имени обновляются без смены Cell и без reader Lua.
5. Следующая порция — шаг 3 (хранилище) по очереди плана; перечисленный physical
   и owned остаток сохраняет владельца 5.1/5.4. Performance-бюджеты измеряются
   на шаге 7. Таймеры не менялись: литерального 1800ms в текущих app/tools/spec
   нет; существующие Budget и внешние ограничения сохранены.

### Точные проверки и перенос старых fixtures

Восстановленные tests:

- `saved_visible_type_aliases_choose_shortest_then_lexical_and_share_completion_context`;
  `saved_type_alias_views_and_provider_edits_read_current_names_without_lua_on_requests`;
  `saved_type_aliases_do_not_replace_exact_subtypes_or_use_hidden_exports`;
  `saved_type_aliases_format_exact_nullable_and_shortest_union_covers`;
  `saved_type_aliases_use_executed_include_and_metric_views` (прежнее имя заканчивалось
  на `map_views`); `selected_binding_provenance_uses_saved_import_alias_and_current_name_metadata`.
- `owned_metric_reader_keeps_name_docs_definitions_completion_and_method_hover`;
  `expression_export_comments_are_authoritative_in_saved_inspection`;
  `saved_name_documentation_keeps_explorer_links_after_metadata_edits`.

В старых телах были namespace-чтения метрик, `tq.metric`, `tq.import` и `map`.
Они перенесены на `declare`, receiver publications/reads и явные namespace views.
`only/hide/rename/prefix/suffix` меняют только метрики: object aliases сохраняют
свои имена и доступны через namespace. Поэтому старые ожидания переименования
типа через metric view заменены проверками исходных object names. Удаление
эквивалентного type alias проверяется удалением его объявления, а не `hide`.
Сохранены exact type/header/definition assertions, nullable и минимальное union
cover, отсутствие подмены подтипа широким именем, lexical tie-break, оригинальный
Name provenance и нулевые Lua/cell счётчики запросов. Прямая publication alias
имеет целевую formula-оболочку; её не приравнивают к исходному base-property Cell.

SDK hover/completion берёт callable location/parameters из сохранённого Rust AST:
явные exports, literal require aliases, два известных native file wrappers и
функции над literal string lists SDK. Это metadata, а не восстановление closure
или исполнение factory. Private engine builtins не предлагаются как `tq.*`.
`declare` и `with_namespace` добавлены в canonical descriptors уже существующих
builder-методов, без расширения scalar-call семантики. Вне модели явно адресованные
Names и SDK/AST факты читаются; неисполненный `tq.use` не создаёт file Scope,
выполнение файла и его runtime errors не симулируются.

### Приложение А: покрытие и точный остаток

Историческая таблица `migration-plan.md` не переписана. Для `project` и `schema`
сопоставлены выражения `955e830` через dedicated revision diff, затем текущие
функциональные ответы: `p:dimension` → namespace object + `tq.dimension`,
`p:metric` → `Receiver:declare`, `tq.*` → SDK Names/AST metadata, чтения полей →
receiver lookup, computed values → сохранённые формулы/AST operands. Старые
номера строк не использовались как позиции изменённых исходников. SQL table/from
и прежний отдельный result API не объявляются эквивалентными новым logical
файлам: их binding/query поведение переносится в 5.1.

| Исходник | Запросов в историческом golden main | Потерянных позиций А: a / b / c | Текущая приёмка / остаток |
|---|---:|---:|---|
| `examples/project.lua` | 63 | 18 / 6 / 7 | `project.json`: 497 позиций, 185 разных запросов; 44 hover и 141 completion с ответом, diagnostics пусты. Старые table/from/Items обращения — 5.1, а не новый logical golden. |
| `examples/dimensions/schema.lua` | 169 (внутри прежнего `dimensions.json`) | 21 / 17 / 20 | отдельный `schema.json`: 494 позиции, 246 запросов; 56 hover и 190 completion с ответом, diagnostics пусты. Старый полный physical schema с Human/Deal и остальными свойствами переносится вместе с main/storage в 5.1; он не приравнен к нынешнему logical User/Bot. |
| `examples/dimensions/main.lua` | 172 | 48 / 6 / 22 | 5.1: schema.project/Deal, result/reverse и физические источники; сохранить полный сценарий при переносе bindings. |
| `examples/dimensions/storage.lua` | 97 | 29 / 8 / 6 | 5.1: таблицы и восстановление исходников, зависимые от полного physical schema. |
| `examples/dimensions/builtins.lua` | 439 | 79 / 30 / 53 | 5.1/5.4: project/table/result и оставшиеся owned set/source kernels. |
| `examples/reverse_sources.lua` | 177 | 55 / 22 / 20 | 5.1: обязательные explicit from builders и inverse identity, затем SQL/Bindings. |

Четыре physical строки main/storage/builtins/reverse содержат **378** потерянных
позиций исторического приложения и **885** записей прежних golden; они не удалены
и не подменены пустыми ответами. Старый `dimensions.json` также сохраняет 169
исторических schema-запросов; нынешняя logical schema проверяется отдельно.
Gate снова запускает strict editor equality для обоих logical models; каждый из
трёх physical selectors проверяет точный source marker и наличие retained
`tq.result`/`p:table` inputs перед deferral. Изменение этих условий требует нового
решения, а не молчаливого продолжения skip. Whole-editor numbered deferral удалён;
обычный `full-position release editor gate` ignore вызывается gate через `--ignored`.

Категория d покрыта outside-model тестом: hover, completion, definition и diagnostics,
явная qualification и отсутствие видимости от неисполненного use. Категория e:
актуальные ссылки используют exact SavedAddress, включая domain; worker проверяет
Name docs/definition после comment edits без Lua. SQL по этим адресам остаётся 5.1.
Синтаксическое восстановление по-прежнему использует только текущие saved Names;
AST initializer с ошибкой разбора не используется как адрес.

Локально: cargo check app (включая core/protocol); file_visibility saved-группа
19 passed / 1 прежний 5.4 ignore; три новых editor сценария passed; две aggregates
проверки passed; worker Explorer link passed; core saved_explorer 3 passed;
protocol SavedAddress 2 passed; web exact-domain address passed. Debug helpers
выбраны через `TYPEQL_TEST_LSP_BINARY`; shared release не менялся. Полный
release/gate/performance локально не запускался; normal submit запускает gate.

Финальный strict editor запуск: **1 passed**, оба logical golden совпали полностью
(991 исходная позиция, 431 различный запрос: 100 hover и 331 completion, все с
ответом; diagnostics пусты). Три retained physical selectors прошли свои точные
условия deferral. Snapshot tests теперь останавливают только owner своих временных
workspace; после всех checks процессов задачи нет, external_activity пуст.

### Исправление gate 172

Обычный gate 172 остановился на frontend до Rust: после изменения SavedAddress
не был обновлён `web/shared/wire.generated.ts`. Официальный
`node web/server/generate-contract.ts --write` добавляет ровно `domain?: string`.
Отдельный Node regression выявил сохранённый ручной browser validator на три
ключа: теперь он принимает и сохраняет optional domain с теми же ограничениями,
различает same-name/domain URLs и продолжает отклонять лишние/некорректные поля.
Связанный HTTP saved-explorer fixture падал на удалённом `tq.metric`; он перенесён
на уже принятые declare/receiver publications с прежними source positions,
усиленными Name-doc/domain/other-store/stale-domain assertions. Остальная
Rust/editor логика не менялась. Повторный frontend build, generator check,
TypeScript noEmit и три относящихся Node/HTTP проверки прошли; metrics прежние:
60429 / 23678 / 6810 / 228. Полный gate локально не запускался.

### Исправление gate 173

Frontend и protocol gate 173 прошли. Core выявил регрессию моих editor изменений:
`scope::visible_names` трактовал любой `domain=None` как object и перестал
применять rename. В низкоуровневом selector fixture Metric CellResult намеренно
лежит под таким синтетическим ключом; `broad → choice` пропадал и оставались два
Cell input (receiver, Scope) вместо трёх (receiver, выбранная broad metric, Scope).
Общий selector traversal возвращён к main. Только `file_entries(types=true)`
использует inventory исходных Object names с очищенными metric views/includes;
публикуемые Metric keys не входят в эту type-name проекцию. Новый selector или
изменение persistent формул/зависимостей для редактора не добавлены.

Исходный count=3, identity, nonselected-body и reverse-index/incremental assertions
оставлены без изменения. Добавлены явные проверки receiver/selected metric/Scope
inputs и checked missing `later` Name. Существующий shortest-AA fixture усилен
одноимённой Metric AA рядом с Object AA; его прежние exact type/completion
assertions проверяют, что эти ключи остаются независимыми.

Editor golden digest независимо пересчитан по sorted path/NUL/bytes/NUL и совпал
с gate: `3453c7f433cb2adece765a6312aa74fd2b6ebe92d75c0ea220414913302af249`.
Обновлена только текущая запись `12` в `spec/semantic-goldens.json`; версии 1–11
сохранены и `SEMANTICS_VERSION=12` не менялся: inference rules не изменены,
обновился presentation golden. Целевые semantics/architecture документы не менялись.
Официальные metrics после исправления: **60440 / 23680 / 6810 / 228**;
+11 production строк — локализация object-name inventory, +2 test — явное покрытие
сохранённых зависимостей. Суммарно от базы 4.5: +296 production, +139 test, −9 skips.

Проверки исправления 173: исходный lookup regression — 1 passed; golden semantic
version — 1 passed; весь `semantic_plan::saved::tests` с вложенными selection,
application, union и aggregate модулями — **49 passed**, без skips; shortest-AA
Object+Metric fixture — 1 passed; остальные type-alias regressions — 4 passed.
Cargo check app/core/protocol прошёл. Shared `core/src/scope.rs` в итоговом diff
против main не изменён. Полный gate/release/performance локально не запускался.

### Исправление gate 174

Оба disk-store варианта `lsp_inputs` остановились на старом общем negative для
ID 39 и 47. Фактический ID 39 (`missing.saved`) пуст; ID 47 явно адресует
существующий `inputs` и возвращает ровно объект Item, без метрик. Теперь тест
проверяет точный completion, hover range `view.lua` 4:18–22, исходные declaration
и Binding `inputs.Item` на `model.lua#L5`, definition 4:0. Missing namespace,
ordinary require, unsaved текст и отсутствие видимости от неисполненного use
остаются отрицательными проверками. Эквивалентный outside-file SDK fixture при
сломанной основной модели проверяет String, SDK provenance и range 2:13–18;
циклические imports и их прежний deadline сохранены.

Production не менялся. С matching debug через `TYPEQL_TEST_LSP_BINARY` прошли
весь `lsp_inputs` — **3 passed**, outside-model Name/SDK/use target — **1 passed**,
independent SDK/cyclic-import regression — **1 passed**. Официальные metrics:
**60440 / 23690 / 6810 / 228**; прирост +10 test строк — точные положительные
ответы вместо устаревшего outside-model negative. Полный gate/release/performance
локально не запускался, binaries в shared release не копировались.

## Порция 3a: бинарное хранилище графа

1. Удалены hex-ключи Cell-таблиц, JSON-ключи `cells.names` и сохранённая
   Option-обёртка кандидата. Добавлена схема 42: fixed 32-byte Cell keys,
   `names`/`names.users` с namespace-NUL-name-exact-domain byte ranges,
   позиционные Formula/Candidate/User и binary Cell references; result envelope
   позиционный, nested legacy DTO ещё named. Транспортные hex-ссылки, canonical
   formula identity, точный NameKey alias source и семантика чтений сохранены.
2. Добавлены пять storage-проверок: бинарный reopen/alias owners, точные
   ranges/Unicode, старшая и младшая схема/engine mismatch с настоящими старыми
   redb типами, rollback pending и успешный retry, обычная правка одного Name.
   Targeted `--lib storage::`: **71 passed / 3 прежних ignored**;
   `--lib read_model::`: **4 passed**; `--lib module_graph::`: **18 passed /
   6 прежних ignored**; `cargo check` core и app прошли. App saved-link hover
   unit — **1 passed**. На matching debug прошли три точных integration target:
   `saved_rebuild::first_request_after_save_rebuilds_and_waits`,
   `file_visibility::direct_namespace_aliases_follow_saved_rebinding_without_consumer_lua`,
   `file_visibility::failed_module_before_late_use_keeps_its_cause_after_owner_reopen`.
   Измерено **10 staged records +
   2 существующих membership mutations = 12** за правку: точная фикстура и
   разбивка по таблицам приведены в migration-plan, шаг 3a. Это не тайминг.
3. Официальные `typeql-dev metrics` до → после: production Rust **60440 →
   60597**, test Rust **23690 → 23988**, Lua SDK **6810 → 6810**, ignores/skips
   **228 → 228**. +157 production — отдельный binary/tuple codec и диапазоны;
   +298 test — проверки формата и атомарности. Сокращение за счёт удаления
   membership-дубля, ObjectMap decoded copies и derived directory/group paths
   относится к 3b, включая прежние тесты удаляемых механизмов; фактические native
   kernel inputs и их тесты удаляются в 5.1/5.4/5.6.
4. Полный инвентарь оставшихся таблиц, read/write callers и их владельцы
   зафиксированы в migration-plan, шаг 3. `multimaps.members:*` ещё дублирует
   каждый multimap; без замены staging contains его удаление включает линейное
   сканирование. `ObjectMap::decoded` и derived catalogues остаются 3b;
   native mutable inputs отделены от этих копий. Полного совпадения §8.1 пока
   нет. Nested result DTO и сравнение через декодирование названы отдельно.
5. Следующая порция — 3b только от merged 3a. Никакие golden, thresholds,
   historical 2k/20k fixtures, skips или исходные architecture/semantics/AGENTS
   не менялись. Локально запускались targeted unit suites; исторические scaling
   fixtures исключены параметрами запуска. Full gate/release/editor/performance
   оставлены серверной очереди и соответствующим порциям. Первый расширенный
   `cargo test core storage::` затронул лишний integration artifact semantics и
   завершился linker `undefined hidden symbol` в incremental libtypeql_core /
   std::io. Это локальная проблема incremental integration artifact; затем
   перечисленные `--lib` и targeted app проверки прошли. Этот запуск не считается
   успешным прогоном integration semantics; полный набор проверит обычный gate.


## Порция 3b: канонические таблицы без производных копий

1. Удалены ObjectMap decoded copies, все multimaps.indexed/members:* таблицы,
   files.by_path, modules.by_name и Module в objects, module:* SELECTORS,
   modules.by_file, sources.objects/by_object; source regions теперь адресуются
   владельцем и файлом. Удалены declaration Group/catalog directory writes и
   Presentation payload; logical Project/Name-backed Namespace поля не копируются
   при записи. Добавлена схема 43: path Files/Scopes, name Modules, owner Regions,
   calls. CellResult сравнивается canonical bytes без decode прежнего результата.
2. Возвращён presentation_reads_select_only_matching_bindings_and_track_renamed_members:
   старая проверка двух derived-index reads заменена проверкой отсутствия writes;
   поведение matching bindings/aliases/renames сохранено. Добавлены проверки
   единственной scope row с reopen/rollback и Name subscriptions, canonical Module
   без objects/SELECTORS copy с tombstone/rollback и сохранённым owner export,
   а также повторных ModuleRead в двух фазах, coalescing retarget, повторного
   forget и rollback: committed refcount равен числу уникальных живых users.
   Final targeted --lib: storage **76 passed / 3 прежних ignored**, read_model
   **4 passed**, module_graph **18 passed / 6 прежних ignored**. Cargo check core
   и app прошли; matching debug после последней source-правки пересобран.
   Matching-debug integration: saved_rebuild::first_request_after_save_rebuilds_and_waits
   — **1 passed**; file_visibility direct alias/rebind, same-file declaration
   deletion/error/cycle repair и failed-module/reopen late-use — **3 passed**;
   workspace_owner::semantic_errors_commit_but_executor_failures_roll_back_until_retry
   — **1 passed** (error/timeout/exit). Дополнительно выбранный старый saved_rebuild
   physical rollback fixture остался прежним ignored до 5.1; он не засчитан в passes.
   Обычная та же фикстура правки одного объявления: **12 → 10** durable record
   mutations (formulas2/results2/users2/refcount2/names1/meta1), без helper writes.
   Набор таблиц и отсутствие multimaps.* проверяются тестом. Sparse accounting
   unit на исторических 2k/20k проверяет touched rows/private bytes/reader snapshot;
   release latency и output budgets не измерялись, timing fixture/threshold прежние.
   После удаления FILE_PATHS/FILE_OBJECTS их fixtures используют Files/names.users
   с теми же размерами payload/key (integer payload 8 bytes, multimap key 8 bytes),
   масштабами, количеством итераций и порогом; сценарии не урезаны.
3. Официальные typeql-dev metrics до → после: production Rust **60597 → 59883**,
   test Rust **23988 → 24084**, Lua SDK **6810 → 6810**, ignores/skips **228 → 227**.
   Production −714; test +96 — проверки атомарности и canonical ownership вместо
   удалённого membership индекса. Native fixture/glue tests ещё принадлежат 5.1/5.4;
   их сокращение идёт с заменой native inputs, не через удаление нужной coverage.
4. Реестр оставшихся десяти native таблиц, их точные callers и владельцы удаления
   обновлены в migration-plan, шаг 3. Native namespace/project Scope, Binding и
   Function реально хранят callable exports (module_graph/project.rs, native
   catalog branch и related diagnostics), поэтому уходят в 5.4 вместе с Lua code
   identity и переводом code descriptor в modules metadata. Это не FileScope;
   новый semantic Cell Value для кода не вводился. Native owner.catalog и SQL
   symbol/carriers — 5.1; Set/facts — 5.6; named nested DTO и id-only API — 5.4.
   Основные module callers читают имя напрямую; id-only DTO restoration читает
   canonical Modules без обратного индекса. Полное совпадение §8.1 ещё не заявлено.
5. Следующая порция — 5.1: явные bindings, SQL при запросе и удаление physical
   kernel inputs. Architecture/semantics/AGENTS, golden и performance thresholds
   не менялись. Full gate/release/editor/performance локально не запускались;
   matching debug предназначен только для выбранных integration tests, сервисы
   и редактор не перезапускались. Интеграция 3b — обычная серверная очередь без force.


### Исправление отказов gate 177 в той же порции 3b

Gate 177 подтвердил 226 core tests, затем дважды воспроизвёл два app-отказа.
Первый — потеря tq.use provenance: при удалении полной копии semantic imports
в Scope metadata были удалены и source locations. Теперь единственная candidate
в Scopes хранит import_locations (namespace reference + definition), без views,
only/hide/rename/prefix/suffix. Диагностика использует эту provenance; typed
FileScope, формула, CellId и type hash не содержат source positions. Исходные
assertions d5_null_does_not_fall_back_and_namespaces_have_no_priority сохранены.
Добавлен d5_import_diagnostic_sites_move_and_reopen_without_changing_scope_identity:
он проверяет declaration/use labels с точными строками, перенос trivia на две
строки, неизменность scope cell, отсутствие новых cells и cold owner reopen.

Второй отказ — устаревшие exact writes в temporal fixture. Baseline измерен
существующим тестом на точном main 9fb8619e7abac980112c30ddb10732a843a3f158
в исходном пустом leased change, после чего dedicated edit вернул сохранённый 3b.
Baseline test прошёл без изменений. Все шесть фаз полностью исполнены и в gate
177; ниже их exact totals и named table differences. Счётчики module/cell/GC,
factory/constructor/barrier, планы, hover, ошибки, repair и запрет consumer Lua
не ослаблялись. Поменялись только три проверенные writes-константы.

| Фаза | writes 3a → 3b | Разница записей по таблицам |
|---|---|---|
| initial | 1295 → 1182 | files.by_path −42; modules.by_file −3; sources.by_object −25; sources.objects −9; objects.by_role_key 260→232 (25 region handles + 3 Module bindings); objects.by_selector 4→1; objects 196→193. modules.by_name 3→modules 3; names 70→67 + scopes 3; sources.regions/by_file 25→regions/regions.by_file 25 — перенос без net delta. Всего −113. |
| body | 334 → 333 | objects 32→29, modules 0→2: два Module records перенесены, ещё одна objects mutation отсутствует после удаления копий; net −1. Все остальные named tables совпадают. |
| unit | 120 → 120 | objects 9→7 + modules 2; sources.regions 1→regions 1. Net 0. |
| invalid unit | 126 → 126 | objects 9→7 + modules 2; sources.regions 1→regions 1. Net 0. |
| repair | 126 → 126 | objects 9→7 + modules 2; sources.regions 1→regions 1. Net 0. |
| type | 423 → 414 | objects 41→39 + modules 2; objects.by_role_key 47→44 (3 region handles); sources.by_object −3; sources.objects −3. sources.by_file 3→regions.by_file 3 и sources.regions 10→regions 10 — перенос без net delta. Всего −9. |

Ниже полный состав write_tables после удаления копий (gate 177; повторная
проверка repaired source сверяет те же exact totals и каждый named table).
Это исходный attempt.writes/staged counter, не число всех redb calls: старые
helper-membership operations до 3b в него не входили. Это также не latency,
объём страниц или performance budget.

```jsonl
{"phase":"initial","writes":[1295,1182],"write_tables":{"cells.formulas":88,"cells.refcount":88,"cells.results":88,"cells.users":174,"files":42,"meta":2,"modules":3,"names":67,"names.users":57,"objects":193,"objects.by_formula":5,"objects.by_role_key":232,"objects.by_selector":1,"objects.formula_key":5,"objects.type_key":83,"regions":25,"regions.by_file":25,"scopes":3,"sources.symbols":1}}
{"phase":"body","writes":[334,333],"write_tables":{"cells.formulas":42,"cells.refcount":42,"cells.results":42,"cells.users":86,"files":1,"meta":2,"modules":2,"names":19,"names.users":22,"objects":29,"objects.by_formula":3,"objects.by_role_key":32,"objects.formula_key":3,"objects.type_key":8}}
{"phase":"unit","writes":[120,120],"write_tables":{"cells.formulas":14,"cells.refcount":14,"cells.results":14,"cells.users":30,"files":1,"meta":2,"modules":2,"names":11,"names.users":14,"objects":7,"objects.by_formula":2,"objects.by_role_key":6,"objects.formula_key":2,"regions":1}}
{"phase":"invalid unit","writes":[126,126],"write_tables":{"cells.formulas":14,"cells.refcount":14,"cells.results":14,"cells.users":33,"files":1,"meta":2,"modules":2,"names":14,"names.users":14,"objects":7,"objects.by_formula":2,"objects.by_role_key":6,"objects.formula_key":2,"regions":1}}
{"phase":"repair","writes":[126,126],"write_tables":{"cells.formulas":14,"cells.refcount":14,"cells.results":14,"cells.users":33,"files":1,"meta":2,"modules":2,"names":14,"names.users":14,"objects":7,"objects.by_formula":2,"objects.by_role_key":6,"objects.formula_key":2,"regions":1}}
{"phase":"type","writes":[423,414],"write_tables":{"cells.formulas":47,"cells.refcount":50,"cells.results":47,"cells.users":102,"files":1,"meta":2,"modules":2,"names":20,"names.users":34,"objects":39,"objects.by_formula":2,"objects.by_role_key":44,"objects.formula_key":2,"objects.type_key":9,"regions":10,"regions.by_file":3}}
```

Аудит exact writes по app/tests и spec: единственный активный nonzero fixture —
эти dates phases; aggregates counterpart остаётся прежним ignored 5.4 из-за
Name dependencies у type-alias/product receivers и не редактировался. Активные
exact-zero assertions в saved_rebuild и structural-product reader сохранены;
production suites не содержат другого nonzero exact writes expectation.
Исторические 2k/20k fixtures, их iterations, deadlines и thresholds не менялись.
Полный gate/release/editor/performance локально не запускался.

Repaired source: targeted nextest с неизменённой .config/nextest-app.toml и
matching debug — **6/6 passed без retry**: исходный d5, import-site metadata
move/reopen, temporal, direct namespace alias rebind, selected binding provenance
и ambiguity completion. Все шесть temporal write_tables повторно совпали с
приведёнными maps; каждый исходный logical counter и behavior assertion прошёл.
Cargo check core/app прошли. Official metrics после исправления: **59883 /
24084 / 6810 / 227** (к первой отправке 3b: +4 production / +19 test / 0 / 0).

Дополнительные exact-zero regression под тем же nextest app config — **2/2
passed**: production saved_rebuild::request_without_save_reports_zero_rebuild_work
и structural-product reader. Исторический 2k correctness не понадобился и не
запускался; никаких performance выводов из этих запусков не делалось.

## Порция 5.1 — явные bindings и SQL при запросе

Пользователь выбрал отдельный `tq.catalog`. Реализована форма schema/rows с
необязательным локальным name для разных источников одной schema/view. Schema —
обычный dimension и его объявленные метрики; inline literals не выводят логические
типы. Типизированные PhysicalLiteral хранятся только в canonical binding row.
Semantics/architecture/AGENTS не изменялись. Конкретный API записан в
reverse-sources.md; p:values и legacy sdk_catalog удалены, второго пути нет.

Canonical `bindings` хранит representation и recovery отдельно от логических
результатов. Ссылки строк — обычные owned Name candidates в
`@project/binding-inputs/<key>`, якорь — `@project/bindings`; нового User::Binding,
глобального вида namespace или второго графа нет. В `CellResult` уже до этой
порции были только value/type/type_hash; SQL туда не добавляется и собирается
только по запросу из owned plan и bindings. Терминальное чтение реализации не
создаёт новую базовую виртуальную размерность. Данные из Lua не читаются.

Удалены прежние model/physical/result constructors, automatic recovery,
project materialization/reverse catalogue, catalog reverse override,
`Plan.reverse`, `@reverse`, Lua AST reverse traversal, `sources.symbols`,
`declarations.positions` и `declarations.carriers`. Новое SQL lowering не
обращается к старому Scope/registry/Arena/Catalog за физическим выбором. Остаток
native facade/operation transport, numeric code identity, Lua identity/restore,
memo и JSON DTO остаётся в 5.4; Set/facts — в 5.6. Тестовый closed-graph adapter
`presentation::graph` оставлен под cfg(test), с явной инъекцией bindings fixture.

Внутренняя row identity чтения — execution-local `(source key, row number)`.
Один handle в одном запросе имеет один полный read plan/CTE, даже при разных
проекциях; два выбранных sources не склеиваются. Это не экспортируемый факт и
не стабильный ключ между SQL-запросами. Восстановление использует выбранную
явную inverse identity metric, а declared completeness/uniqueness/nonnull/image
принимаются как доверенные условия без проверки реальных данных.

| Приёмка / перенесённая проверка | Активная проверка |
|---|---|
| C.6, row edit → другой SQL и 0 новых logical cells | `storage::bindings::changing_physical_storage_creates_zero_logical_cells_and_ordinary_names_own_gc` — exact zero creations на прямой правке canonical row; `target_acceptance::c6_physical_binding_changes_sql_but_creates_no_logical_cells` — saved storage-column rename и неизменные logical declaration CellIds. Implementation cells отдельно могут заменяться. |
| Освобождение при замене/удалении | `storage::bindings::module_replacement_and_removal_release_owned_implementation_inputs`: ordinary module Name ownership, удаление старой строки и GC реализации, сохранение logical root. |
| H.1–3: обязательные builder/identity/view, типы, nullable, missing field, terminal source и cycle | `h_requires_explicit_builder_inverse_and_a_qualified_complete_decoder`, `h_nullable_target_requires_an_explicit_decoder_value_and_accepts_null`, `h_rejects_unselected_terminal_reads_and_logical_recovery_cycles` (включая membership в filter). |
| H.2/5: author scope, transformed physical names, exact only, новый невыбранный property | `h_author_scope_fixes_physical_names_and_exact_only_survives_new_properties`, `h_named_handle_survives_module_reopen_and_storage_edits_leave_logical_cells_identical`. |
| H.4: named sources, composite keys, null/false/0/empty string, filters и archive | `h_named_sources_use_explicit_union_case_and_keep_equal_external_ids_distinct`, `h_reverse_sources_example_executes_composite_keys_nulls_filters_and_archive_priority`. Archive — активный explicit grouped candidate, не deferral 5.2. |
| Независимые события с одинаковым external ID / повторное чтение handle | Первое сохраняет old/current события и два CTE; `h_repeated_reads_of_one_handle_share_one_execution_local_row_identity` сохраняет один source и один CTE. |
| Копии одного события | `h_explicit_grouped_decoder_distinguishes_copies_of_one_event` активен: два экземпляра одного id группируются явно, amount вычисляется min. Полный nullable вариант отдельно сохранён ниже. |
| D.9 runtime | `h_explicit_binding_compiles_the_saved_dimension_on_request`, `d9_binding_runtime_keeps_relation_references_direct_and_nullable_rows_present`, no-ID rows в named-handle тесте, `d9_sql_rejects_ambiguous_visible_columns`, `h_multiple_implementations_are_ambiguous_instead_of_ordered_fallback`. Nullable projection не фильтрует; related facts — прямые references; нет projection dedup или import-order fallback. |
| Main SQL fixtures | `h_dimension_examples_use_explicit_bindings_and_return_dimensions`: все семь исходных expected rowsets profiles/confirmed/sales/bots/inverse/membership/narrowed через saved selectors с explicit scope, без Lua replay. Прежние массивы ожиданий отображены в имена колонок, значения не ослаблены. |
| CLI SQL | `h_cli_sql_compiles_the_saved_entrypoint_and_reports_failures`, `h_no_recovery_is_discovered_and_duplicate_contracts_are_rejected`; active C.2/C.4 original-cause checks используют `sql`, а не удалённый `sql --list`. |

21 старое skipped тело заменены активными saved/Rust проверками либо удалены как
утверждения именно об отменённом automatic API. Это не перенос неудобных проверок
в skips. Их распределение:

| Старое имя | Решение |
|---|---|
| restores renamed fields without changing model identity or lineage | author-scope + named-handle/C.6; old materialization/reverse_binding inspection удалён вместе с сущностью. |
| uses only the explicitly selected materialization | explicit selected source H + ambiguity, без ordered fallback. |
| does not discover an undeclared reverse during compilation | h_no_recovery_is_discovered…; materialized_as сам не создаёт recovery. |
| recomputes derived fields from stored operands | units/100 и составной id в runtime reverse_sources. |
| rejects incomplete or lossy formulas atomically | missing target metrics/type checks активны; heuristic losslessness automatic decoder больше не контракт. |
| never treats a nullable missing field as a constant NULL | h_nullable_target_requires… проверяет missing label и отдельно явный nil. |
| rejects row loss and unrelated sources even with matching field names | unrelated/unselected reads активны; полнота выбранной population — доверенный from constraint, автоматическая проверка данных удалена по контракту. |
| does not turn a stored sum into either of its alternatives | builder обязателен; automatic expression inversion не восстанавливается. |
| supports manual read formulas without reversing forward expressions | explicit units decoder + filters runtime H. |
| validates manual field types, nullability, completeness and unused dependencies | negative H + explicit nullable decoder + target only/extra source fields. |
| rejects recursive manual definitions and requires an actual physical source | h_rejects_unselected_terminal_reads_and_logical_recovery_cycles и invalid handle H. |
| validates transitive filter dependencies while allowing unused extra columns | transitive membership filter H + exact contract selection. |
| accepts an explicitly supplied NULL only for a nullable manual result | h_nullable_target_requires… + nonnullable nil rejection. |
| rejects duplicate bindings before and after compilation | h_no_recovery_is_discovered… проверяет обе фазы; иная implementation неоднозначна при SQL, не выбирается по порядку. |
| compiles both selected physical reads as a set union | named-sources/runtime reverse_sources H; explicit case metrics вместо неявного dispatch. |
| compiles independent filters and explicit archive membership | три режима runtime reverse_sources, прежние thresholds и expected values. |
| requires named sources and an explicit builder | H rejects empty/numeric-name/invalid handles, missing builder/options. Old independent project entity не возвращается. |
| rejects incompatible branch types atomically | selected decoder type/nullable negative H; shared saved case/type kernels остаются активны. |
| rejects unselected physical and virtual dependencies, including membership | transitive filter + terminal read + logical-property cycle H. |
| runs the public example without private modules | standalone reverse_sources --check + сохранённый runtime SQL fixture. |
| supports a named singleton and a selected finite catalog | h_named_table_and_catalog_handles_keep_false_and_null_and_selected_column_names; прежние false/null и mixed table+finite source исполняются через explicit id. |

Сохранены прежние deferred тела native source-proxy cache и dynamic/scalar
interface metadata (5.4), identity/inverse property navigation (5.2), selected
finite catalog заменён active catalog tests; Остальные агрегаты/связи (5.2),
cube (5.3), list/range/window/DTO (5.4) не заменены упрощёнными fixtures.

Полный старый reverse_sources data fixture с двумя copies события duplicate
сохранён. Его явный replacement —
`h_grouped_copies_preserve_all_original_nullable_reverse_source_rows` и
`spec/reverse_source_model_fixture.lua(copies=true)`: исходные 6/4/5 событий для
plain/filtered/archive и все восемь полей. Decoder использует group by native_id,
min, а для nullable comment/enabled — count-presence + choose. Точный текущий
отказ: capability selector не предоставляет min для String/Bool (`no metric min`),
что относится к 5.2/E.3. Неявный dedup при нарушении trusted unique condition
не возвращается. Независимые old/current события same остаются активным тестом.

Standalone main/reverse_sources --check проходят. Неизменённый historical
construction_barriers harness ещё наблюдает native qualified-return publication:
58 barriers у main, 8 у reverse_sources (arena/schema, metric/plan/source DTO и
resolve). Это отдельная 5.4 обязанность; threshold 0 не менялся. Direct Lua
`spec/dimension_sql_fixtures.lua` ещё теряет computed set source в namespace-alias
DTO и требует unbound String implementation; saved main rowsets уже активны.
Finite literals/attributes/VALUES исполняются через tq.catalog. Deferral dispatch/tests обновлены по
этим точным фазам, а не на все примеры/проверки.

Exact temporal counters после полного исполнения6фаз: initial1182→1181.
В SDK closure добавлен source.lua (files42→43), удалены sources.symbols1 и
соответствующий objects.by_role_key entry (232→231); net−1. builtin_schema.lua
не входит в этот module closure и не добавляет file record. Первоначальная
гипотеза о втором файле была проверена и отвергнута, expected исправлен по
полному named-table map. Все остальные named tables совпали с baseline3b.

| Фаза | modules | new cells | deleted cells | writes3b→5.1 |
|---|---:|---:|---:|---:|
| initial |3|88|0|1182→1181|
| body |2|21|21|333→333|
| unit |2|7|7|120→120|
| invalid unit |2|7|7|126→126|
| repair |2|7|7|126→126|
| type |2|24|23|414→414|

factory_calls=1, constructor_calls=0, barriers=0 сохранены во всех6фазах;
исходные планы/hover/errors/repair и запрет consumer Lua не ослаблены.
Повторная проверка exact constants и named maps записана ниже.
Исторические 2k/20k fixtures, iterations, deadlines и thresholds не менялись.

Дополнительный H boundary probe воспроизвёл реальную утечку: при inverse id с
nominal result `out.id=read:fact()` выдавал user id из __typeql_read_identity.
Закрыты только преобразования raw implementation population в scalar fact:
explicit fact, Set body в formula и структурная projection Set. Проверка смотрит
на resolved Read/Filter/Union/Product вне Group; общего taint-графа нет. Внутренние
case/membership guards продолжают использовать SQL-local separators, grouped keys
по declared columns и обычные logical facts разрешены. Рядом с H сохранены
negative wrappers и positive SQL ordinary/grouped fact checks.

Catalog checks дополнительно проверяют exact SQL literals, пустой источник,
nullable attrs (false/0/empty/null), ошибки имён после author view rename, type
mismatch, named table+catalog и grouped duplicate count. Row-only edit после
cold reopen даёт strict new_cells=0 и другой SQL; core bindings unit отдельно
изменяет Table/Finite rows и проверяет ноль cell creations. Ключи/selection не
включают rows. Qualified lookup использует только explicit scope input, а не
семантически незначимый caller path; tq.catalog берёт author access через native
file_access, включая tail return. Временный SQL row separator не экспортируется.

После пользовательского уточнения main77c48dd editor deferral удалён: три
physical модели обязаны пройти strict minimum955e830, без переноса этого условия
в5.4. Входы: dimensions — schema/storage/main; builtins — builtin_schema/builtins;
reverse — полноценный reverse_sources.lua. Generic decoder plain/filtered/archive
и full copies сохранён как independent spec/reverse_source_model_fixture.lua;
plain runtime проверяет непосредственно публичныйexample. Синтаксические позиции
и окончательные nonempty counts фиксируются после strict проверки ниже.

Перенесённые каталожные skips дополнительно: reverse selected finite source1;
compiler finite empty/nullable union1 и escaping/nonfinite1; builtins finite
products1. Отменённые механизмы: Rust catalog:value/values/map1, project isolation
через p:values2, literal one_of data-inferred dimension/metadata/ids3 и warmup
population.value inferred-from-rows1. Эти10 тел удалены; retained target behavior
literals/attrs/duplicates/false/null/empty/escaping проверяется saved runtime.
Новый public catalog не выводит logical types из physical rows. Дополнительно
бывший5.1-tag C4 graph-only invalid result/CLI sql/check активен с исходной причиной
ошибки и repair. Это отдельно от20 прежних automatic reverse skips и C6.

Ещё один catalog-backed namespace priority skip перенесён в
h_catalog_columns_and_same_name_namespace_objects_use_explicit_views: обычный
объект ns.raw и колонка raw не конкурируют, source.columns задаёт явный view.
Boolean id=false/true отдельно исполняется как два факта через inverse metric.
Итого catalog:5 behavioral skips заменены active saved checks,7 assertions об
отменённых constructors/data-read mechanisms удалены. Rust5.1-tag:C4,1→0;
C6 отдельно активен. Старый CLI sql_lists_direct_namespace_queries с --list
удалён как проверка отменённой отдельной query-list сущности; saved sql/check,
JSON и failure/repair исполняются активными H/C4. Native callable inspection/cache
не является finite data catalog и остаётся5.4 с отдельной обязанностью.


Strict editor 5.1: capture и повтор штатного strict check прошли для всех трёх
моделей. Считаются отдельно уникальные request keys с непустым hover markdown
и completion.items, а не число items, позиций или сумма двух операций.

| Модель | Реальные входные .lua | Позиций / разных requests | Nonempty hover / completion | Minimum955e830 |
|---|---|---:|---:|---:|
| builtins | examples/dimensions/builtin_schema.lua; examples/dimensions/builtins.lua |5577/2475|358/1235|258/54|
| dimensions | examples/dimensions/schema.lua; examples/dimensions/storage.lua; examples/dimensions/main.lua |4575/1972|336/1044|244/69|
| reverse | examples/reverse_sources.lua |3158/1549|194/612|105/29|

Диагностики пустые, error-like hover отсутствуют. Пробники не расширялись ради
счётчика: parser обходит настоящий AST исполняемых примеров и transitive schema.
Одна schema.lua содержит полный самостоятельный User/Bot/Deal пример; отдельной
копии dimensions schema для сохранения прежнего golden нет. Логический strict
schema control также обновлён по этим объявлениям и повторно PASS (98/347).

Исторический полный список выпавших coordinates из Appendix A сохранён выше,
в подразделе «Приложение А: покрытие и точный остаток» порции4.5. После замены
AST старые координаты не притворяются теми же запросами. Удалённые синтаксические
позиции (LSP строки с нуля в955e830) перечислены отдельно:

| Исходник | Удалённые старые формы и их строки | Сохраняемая обязанность |
|---|---|---|
| builtins.lua | tq.project2; p:values7,8,12; p:dimension17; p:metric18–24; p:table/from25; tq.result47–53,57,63; .value на finite population | tq.catalog sources + declared columns, explicit grouped dedup, обычные output metrics; все9 исходных SQL rowsets |
| schema.lua | tq.project1; project:dimension3–6; project:metric8–16,19–21; anonymous return-table publication | namespace keys/declare/computed expression и canonical returned namespace; full logical schema |
| main.lua | tq.result8,13,18,23,24,28,33; metric-call/inverse application26; tq.contains29,30 | return dimension + scoped metrics, явная inverse metric application, membership/null checks; все7 SQL rowsets |
| storage.lua | project:table3,11; automatic from17,18; старый read proxy builder19 | materialized_as + source.columns + mandatory from builder + explicit identity |
| reverse_sources.lua | tq.project1; p:dimension2,3; tq.returns7–9; p:table12,16; read:assign23; :select27; старый from30 | explicit selected views/decoders, named sources и inverse id; public plain/filtered/archive runtime |

Старые local aliases p/project/queries и адреса самих отменённых result/table
entities не должны иметь нового semantic ответа. Обычные locals, literal require
и qualified expressions читаются по сохранённым ячейкам; reader не восстанавливает
неизвестный return из Lua тела. Out-of-model/unexecuted require по-прежнему не
импортирует names; отрицательный lsp_inputs fixture сохранён с прежними IDs/deadline.




Temporal exact recheck прошёл все6фаз: initial1181, body333, unit120,
invalid126, repair126, type414. Named maps совпадают с указанной выше разницей.
Планы, hover, исходные diagnostics/repair и нулевые barriers сохранены.


Распределение оставшихся после шага2 сценариев:

| Сценарий | Порция и состояние |
|---|---|
| finite literal declarations/attrs |5.1: активный tq.catalog schema/rows, typed literals и SQL через source.columns/from; data lookup constructors удалены |
| source-free Product/Union DTO |5.1: реальные finite population SQL products/unions и исходные9 builtins rowsets активны; isolated native metadata/restore DTO callers остаются5.4, не становятся вторым source graph |
| correlated variants/inverse relation collections/asof |5.2: существующие deferred fixtures/expected rows сохранены; runtime named-source case H работает сейчас |
| cube structural identities/rollup |5.3: исходные cube fixtures и expected schema сохранены, не подменены bindings |
| list/range parameters, window:contains |5.4: native method/parameter DTO lowering и capability interface; прежние fixtures сохранены, отдельный новый kernel в5.1 не вводился |

Physical callers из инвентаря3b теперь используют bindings: request SQL не читает
objects.by_selector/by_role_key/by_formula/formula_key и objects как physical
выбор или native expression authority. Исторические code/facade transport записи
этих таблиц ещё создаются Lua мостом при построении; их удаление вместе с
identity/restore относится к5.4, sets/type_key — к5.6. declarations positions/
carriers и sources.symbols удалены из схемы44. Это не заявление об удалении всех
native tables: оставшиеся callers и новые exact write maps явно перечислены.

Дополнительный exact-target H probe воспроизвёл ложную подмену: recovery для
Item:filter(Item.amount:gt(0)) обслуживал return Item, потому что выбирался по
статическому type hash. Matching заменён сравнением resolved Source сохранённого
target expression; cache и selected-column bindings используют тот же exact key.
Новый h_filtered_recovery_does_not_supply_the_base_population проверяет отказ для
базы и исполняет положительный SQL самого подмножества. Новый MetricDeclKey/proof
механизм4.6 не добавлялся.

Итоговые четыре числа (штатная typeql-dev metrics):
production_rust_loc59883→58881 (−1002), test_rust_loc24084→24654 (+570),
lua_typeql_loc6810→6664 (−146), ignored_or_skipped_tests227→193 (−34).
Это статический inventory, не количество runtime assertions. Каталожные skips:
12→0 в покрываемых/отменённых механизмах (5 behavioral +7 отменённых API).
Точная сверка с базой: удалена одна метка с буквальным `5.1` (C.4);
у C.6 снята одна общая метка `step 5`. Всего удалено или переназначено
39 строк статических ignore/skip и добавлено 5 (4 переназначения и новый
отложенный тест 5.2), итог −34.
20 прочих automatic reverse skips заменены/отменены по таблице выше; новый
точный String/Bool min fixture5.2 добавляет один ignore и сохраняет все строки.

Пять строк отчёта5.1:
1. Удалены physical/result/reverse authorities и stored native SQL selection; добавлены canonical bindings, typed terminal reads, separate tq.catalog и request SQL из owned plan+bindings.
2. Включены C.6/H и D.9 runtime, finite behavioral cases, main7/builtins9/reverse SQL, три strict editor capture/recheck; saved kernels49, owned binding GC/zero cells2, temporal6фаз проверены целево.
3. Метрики59883/24084/6810/227→58881/24654/6664/193; temporal initial1182→1181, остальные5 exact maps без изменений; historical2k/20k thresholds не менялись.
4. Остались native Lua identity/restore/code DTO/barriers5.4, aggregates/relations5.2, cube5.3 и sets5.6; полной release/gate/perf проверки локально не запускалось.
5. Следующая последовательная порция —4.6 exact-domain metric declaration keys; затем5.2 с отдельно согласованной aggregate null семантикой.5.1 её не реализует.

Финальный digest всех spec/golden файлов: `6abf747a60a973b3200ba96958e992ef43aa6f7c91d8efb4a5ae834ee8aeace7`.
SEMANTICS_VERSION 13 обязателен из-за конкретного inference change:
metric application на доказанно покрытой exact Source больше не добавляет
ложный null; dimension case по всем известным union populations не включает
недостижимый null default. Например, (A|B):case с метриками A/B становится
nonnull при полном покрытии. Это существующее правило определённости на области,
впервые реализованное для typed implementation populations в 5.1. Один editor
capture сам по себе bump не требовал бы. Записи 1–12 сохранены побайтно, новый
audited digest добавлен как 13. SQL exact-target matching отдельно не меняет
inference. Целевые semantics/architecture/AGENTS не редактировались.

Финальные targeted результаты после exact-target SQL fix: declarations_api65passed/1 retained5.2 ignore; target_acceptance14passed/9 прежних ignores; lsp_inputs3passed; tools/typeql-dev16passed. Temporal fixture повторно прошёл с точными1181/333/120/126/126/414 writes и исходными semantic assertions. Full local gate/release/editor UI/perf не запускались. Frontend protocol/schema не менялись.

Финальное version13 подтверждение: matching debug typeql-lsp rebuilt; h_filtered_recovery_does_not_supply_the_base_population повторно PASS на нём. core::semantic_version PASS (тот же тест checksum, с dev opt-level=0 для завершающей сборки). Аудит sorted paths/NUL/bytes/NUL независимо подтвердил9 golden files, неизменную запись12 и новую запись13. Все собственные fixture owners и процессы завершены перед release lease.

#### Исправление gate 181

| Проверка | Решение |
|---|---|
| `registered_plans_close_transitively_and_preserve_explicit_reverse_updates` | Три зарегистрированных плана теперь связаны двумя обычными `input`. Проверяются транзитивное замыкание, актуальная схема после повторной публикации, зависимое выражение и SQL. Удалены запрос override и обход поля `reverse` удалённого Plan. |
| `current_runtime_sources_targets_and_plan_identity_are_seen_after_updates` | Удалён только вызов reverse override. Остались оба чтения актуального runtime source/target, изменение ключа выражения и pullback после обновления identity. |
| `projected_metric_and_type_survive_scratch_and_next_decode_without_saved_writes` | `Source::Group` попадает в `owned_reference_view`: `syntax.value` пуст, `syntax.owned_source` указывает на исходную immutable Cell. Сохранены Group/Filter/Unit, literal и тип, проверки повторного чтения и изоляции после flush, decode reset, commit и открытия нового контекста. Ожидание native ID группы заменено проверкой точной CellId. |
| `changing_realization_does_not_invalidate_a_logical_member` | Прежний compound nullable member сверяется целиком до/после обновления canonical representation row и в новом reader. Проверки прежнего native reader сохранены. При обновлении row счётчик новых ячеек равен нулю, а внешний C.6 уже проверяет неизменные logical IDs и изменение request-time SQL. |
| `finite_lookups_preserve_false_and_validate_exact_integer_uniqueness` | Перенесён в `h_catalog_lowers_exact_large_integer_ids_and_false`: тот же соседний integer pair и связанные true/false исполняются через `tq.catalog`, явную inverse identity и SQL. SQL fixture сравнивает большие целые без f64-округления. Прежняя проверка API-уникальности относится к удалённому lookup; производство сохраняет дубли физических строк, что проверяет `h_catalog_duplicates_are_preserved_until_an_explicit_grouped_decoder`. |
| `cli_commands_isolate_user_modules_globals_files_and_specs` | При аудите app найдена активная ссылка на удалённый `tq.project` в entrypoint. Он объявляет и возвращает обычный dimension, тест изоляции закрытий, модулей, globals, файлов и spec оставлен прежним. |

`typeql-dev metrics` в порядке production Rust / test Rust / Lua / ignore+skip:
база 59883 / 24084 / 6810 / 227 → исправленная порция
58884 / 24697 / 6664 / 193. Относительно первой отправки
58881 / 24654 / 6664 / 193 добавились проверки, среди которых штатный
счётчик относит SQL fixture helper из `app/examples` к production Rust.

Аудит активных Rust, CLI, production LSP и Lua/SQL сценариев учитывает
отрицательные проверки отсутствующих методов и сохранённые deferred тела.
Пороги и fixtures 2k/20k, temporal write maps и strict editor golden остаются
на исходном для этой отправки контракте 5.1. Исправление не затрагивает
SEMANTICS_VERSION 13 и его digest.

Локальная проверка исправления: core library 204 прошли, 9 прежних ignored;
`core/tests/semantics` 12 прошли; `cargo check` core и app прошли.
На matching debug прошли пять catalog SQL tests, C.6, CLI isolation,
63 активных Lua specs и `construction_barriers.lua examples.project` с 0
барьеров. Strict release editor, production timings и полный gate выполняет очередь.

#### Исправление снимка project после gate 182

Gate 182 прошёл остальные этапы, включая четыре других strict editor снимка.
Полная сверка нормализованных ответов `project` нашла добавление
`materialized_as()` в 14 hover и метода `materialized_as` в 6 completion.
После вычитания этих добавлений все 185 ответов и диагностика совпадают со
старым снимком. Захват прошёл 497 позиций без ошибок запросов, непустые ответы
сохранили 44 hover и 141 completion, диагностика пуста.

Обновлён только editor golden `project.json`. В таблице дайджестов заменена
запись 13, записи 1–12 сохранены побайтно. Повторный строгий захват `project`
на release-бинарниках gate 182 и тест `semantic_version` прошли. Метрики
`typeql-dev metrics` после ремонта 58884 / 24697 / 6664 / 193, новых
ignore/skip нет.

## Порция 4.6 — точные области объявлений метрик

| Приёмка | Активная проверка |
|---|---|
| D.5. Разные Defined с общим статическим типом | `d5_exact_filters_with_the_same_type_keep_separate_registrations`: два номинальных поля с разными ключами, две позиции и недоказанная совместимость без читателей |
| D.5. Равенство, непересечение, вложение, пересечение | `d5_exact_filters_prove_equal_disjoint_nested_and_crossing_domains`: поглощение в объединении доказывает равенство разных формул, противоположные проверки null доказывают непересечение, отдельная база доказывает строгость, общая и две раздельные базы доказывают пересечение без вложения |
| D.6–7. Сохранённая пересборка и выбор | `d6_exact_domain_rekey_revalidates_family_and_keeps_the_consumers_saved`: смена поставщика переводит имя между областями, повторяет проверку, после ремонта и открытия совпадает с чистым построением, освобождение занятого ключа переводит ранее конфликтовавшего кандидата без изменения формулы, Lua исполняется по одному разу у двух потребителей, ссылки согласованы, definition/hover/completion указывают на выбранное объявление |
| D.7. Покрытие важнее специфичности | `d7_exact_filter_coverage_wins_before_specificity_and_ignores_unused_imports`: точный Defined и полный User конкурируют в разных пространствах, выбор зависит от области получателя, ключ стабильный при добавлении неиспользованного импорта и сдвиге строк |
| D.3/D.5. Совместимость реэкспорта без читателей | `d5_reexported_exact_families_are_validated_without_readers`: прямое объявление и include, два include, повторная видимость одного исходного ключа, изменение поставщика после открытия и диагностика в принимающем модуле без выполнения его Lua |

Кандидат хранит область во входе объявления или в неизменяемом логическом
`Source` результата. При чтении из сохранённого графа тот же анализ извлекает
область для ключа, регистрации, wave и выбора. От ссылок формул, используемых
в условиях отбора, остаётся семантика выбранной функции и получателя.
Подписки на имена и области файла остаются в графе для пересчёта и не влияют
на адрес точной области. Формат NameKey, схема таблиц и wire-адрес прежние.
Расширенное сравнение переиспользует Source и Type: доверяет доказанным
статическим отношениям, повторению одного предиката, противоположным сравнениям,
ветвям объединения и свидетельствам из известных подмножеств. Для произвольных
предикатов гарантии включения, непересечения и строгой вложенности ограничены
этими доказательствами.

Принимающий namespace проверяет группы реэкспорта тем же `metric-family`.
Представления разрешаются существующим обходом scope, а `names.users`
подписывает ячейку на диапазоны только затронутых namespaces. Начальный
repro давал пустую диагностику для обоих вариантов реэкспорта без читателей.

SEMANTICS_VERSION 13 → 14 сбрасывает кэш с прежними ключами и уже выбранными
ячейками. В D.7 одинаковый статический тип User преждевременно уравнивал
кандидатов с полным покрытием и с частичным Defined. Теперь сохранённая
программа выбирает широкое объявление для User и узкое для Defined, с разными
типами результата. Публичные golden сохранены побайтно, запись 14 использует
тот же digest `6abf747a60a973b3200ba96958e992ef43aa6f7c91d8efb4a5ae834ee8aeace7`.

Официальные метрики `typeql-dev metrics`, до → после: production Rust
**58884 → 59675**, test Rust **24697 → 24892**, Lua **6664 → 6664**,
ignore/skip **193 → 193**. Снято пометок 4.6: **0**. Рост — общий анализ
точных Source, их условий отбора и четырёх исходов регистрации плюс активные
public fixtures. Замена type-only пути затронула построение и перепривязку
ключа, семейство, ранжирование и проверку guard при применении.
В 5.4 устраняется оставшийся временный вход selector из legacy native
projection при переносе native-операций на owned kernels.

### Исправление gate 184

- Поиск циклов сохраняет фактический NameKey как адрес запроса. Диагностический
  MetricKey по-прежнему описывает выбранную область, включая циклы через
  неметрические имена. `static_namespace_name_reads_reselect_current_cells_with_same_and_different_types`
  проверяет идентичность адреса и подстановку без изменений теста.
- Вход selector из set engine использует уже загруженные узлы как точные
  статические множества. Owned Source и эти множества проходят общее
  ранжирование. `hidden_specific_declaration_cannot_shadow_visible_general_declaration`
  сохраняет исходные синтетические номинальные множества и проверку видимости.
- Метрики после исправления 59710 / 24892 / 6664 / 193. Рост на 35 строк Rust
  к первой заявке порции приходится на общий временный вид области в set engine.
  Версия семантики 14 и её дайджест сохранены. Снятых пометок 4.6 нет.

## Порция 5.2 — агрегаты и однозначные связи

- По уточнённой семантике §6 все шесть агрегатов пропускают `null`. Пустой
  набор наблюдений даёт `null`; `count` по фактам включает существующие факты,
  даже когда отдельные значения отсутствуют. В SQL `count` и `uniq` преобразуют
  отсутствие наблюдений в `null`. Булевы `sum`, `min` и `max` сохраняют
  наблюдение `false`. Фильтры по агрегатам строятся после группировки.
- Непустоту можно доказать на `Defined(f)` или на населённых группах того же
  источника с теми же ключами, если вход агрегата ненулевой. Для общего
  ключевого домена тип остаётся nullable.
- Убраны native-проекция агрегата, старый native `:asof`, заглушка `:inverse`
  и Lua/native обёртка отношения. Сохранённые `:asof`, `:at`, скалярная обратная
  функция объявленного инъективного ключа и агрегаты используют один путь
  из ячеек и явных bindings. По последнему решению пользователя обратная
  коллекция `User.deals` исключена. Однозначный `Deal.buyer` используется ключом
  для подсчёта сделок и публикации результата на `Bot`.

| Приёмка | Проверка |
|---|---|
| E.1 | `e1_e3_aggregate_observations_keep_zero_null_temporal_types_and_unit` исполняет строки ключевого домена и три отдельных итога `Unit`: нулевой результат, факты с одними null-значениями и отсутствие фактов. Покрыты все шесть value-агрегатов, отдельный count фактов, одинаковые значения разных фактов, null-ключ, `false` и пустая строка. `empty_sql_cube_total_preserves_the_fact_and_has_null_observations` проверяет пустой общий итог и `GROUPING` на SQL-уровне; схема строк куба в 5.3. |
| E.2 | `e2_aggregates_published_on_bots_preserve_their_exact_domain` проверяет частичную применимость и четыре строки `User`: бот с двумя сделками, бот без сделок, человек со сделкой, человек без сделок. |
| E.3 | В E.1 исполняются `min/max(Date)` и следующие операции по дате. Дескрипторы — `Date \| Null`, нулевой `avg` виден отдельно от пустого. Повторно исполняются точные строки grouped reverse decoder для plain/filtered/archive, в том числе nullable String/Bool. |
| Исторические asof и inverse | `durable_restart_rebinds_saved_asof_and_preserves_original_rows` проверяет неизменные строки lookup/renamed/aggregate после нового owner, nullable и неверный fallback. `asof_uses_calendar_date_buckets_with_date_keys` проверяет шесть Date buckets и час. `declared_inverse_navigates_identity_and_returns_null_for_a_missing_key` проверяет переход по обратному ключу и выход за его образ. |

Удалены семь пометок ignore/skip, относящихся к 5.2, из них две с явным номером
порции. Отложенные сценарии grouped copies, restart/asof, календарного asof
и scalar inverse заменены
активными сохранёнными сценариями. Тест времён группировки восстановлен в Lua.
Проверка равенства удалённых native declaration handles удалена вместе с полем;
наблюдаемая навигация и идентичность сохранённых имён проверяются активными
тестами. Сценарии, требующие старого native DTO, compound lookup fixture и
оконный API остаются в своих прежних отложенных группах.

Локально прошли 78 тестов `declarations_api`, 204 теста core library
(8 прежних ignored), 64 Lua-спеки (116 runtime skips), `cargo check` для app
и проверка декодирования с mock Snowflake. Прежние
строки main/builtins/reverse, включая 5.1 exact SQL rowsets, сохранены.
Метрики `typeql-dev metrics`: **59710 / 24892 / 6664 / 193 →
59673 / 25246 / 6589 / 186**. Рост тестового Rust покрывает точные
строки и перезапуск; сокращение оставшихся старых тестовых тел — 5.4.

Захват редактора сопоставлен со всеми пятью эталонами. Изменились только 36
hover-ответов: 35 добавили методы `min`/`max` для `Bool`, один также уточнил
тип `confirmed` до `Bool` на `Defined(confirmed)`. Раскладка изменений
`schema`, `dimensions`, `builtins`, `reverse` — 1/10/12/13. Позиции, completion
и диагностика совпали. Непустые hover/completion `dimensions` 336/1044,
`builtins` 358/1235, `reverse` 194/612. Нормализованный полный захват совпал с
обновлёнными эталонами. Исторические 2k/20k fixtures и пороги сохранены.

`SEMANTICS_VERSION` 14 → 15 из-за nullable-результатов агрегатов. Текущий
дайджест `spec/golden` — `2c99928c439694268770fa820a6ab7b535e37a274f9588bbe384cd9a7ddd355b`.

### Исправление gate 188

- В сохранённом сценарии `temporal_saved_provider_body_unit_and_type_changes_update_owned_plans_and_hover_without_consumer_lua`
  начальный hover `latest` показывает `Day | Null`. Проверка после двух
  изменений значения, ошибки, восстановления и смены типа сохраняет хеш
  nullable-типа `latest` на `Unit`.
- При первом построении `max():to_day()` старый адаптер метода строит
  представление `Null | Time`. Из 89 созданных ячеек остаются прежние
  88 формул, результатов и счётчиков ссылок. Относительно прежних 1181 записей
  дополнительные 71 приходятся на `objects` (+30), `objects.by_role_key` (+31)
  и `objects.type_key` (+10). Сравнение холодных баз с вызовом `to_day` и без
  него показало 10 пересечений множеств, 10 фактов пустоты, 9 фактов
  подтипизации и DTO типа для существующего обращения к методу. Удаление
  фасада относится к 5.4, перенос операций `sets::Engine` к 5.6.
- Точные итоги для первого построения и пяти правок — 1252, 333, 120, 126,
  126 и 414 записей. Все карты записей инкрементальных фаз совпали с прежними.
  Потребительский Lua исполняется один раз. Исторические пороги сохранены.
- Метрики после исправления — **59673 / 25253 / 6589 / 186**. Добавились
  семь строк проверок в temporal fixture.

## Порция 5.3 — куб с именованными осями

> Далее описан прежний API. Сейчас [куб](semantics.md#62-куб-и-unit) собирает
> Lua-фабрика из ключей, образов, агрегатов и `tq.one_of`.

`tq.cube{namespace=out, by=keys, metrics={...}}` создаёт структурный
`CubeRow` и публикует оси, `level` и агрегаты в `out` обычными именами
метрик. Идентичность схемы учитывает соответствие ролей их типам и
разрешённые наборы ролей. Факт хранит ключи только присутствующих ролей.
Перестановка полей и псевдонимы имён при импорте сохраняют схему,
уровень и идентичность фактов. Общий итог имеет непустую метрику
`level` со значением `{}`; отдельный агрегат без ключей имеет домен `Unit`.

Типизированный план строит строки из `by` независимо от наблюдений
каждой метрики и исключает null-ключи до любой группировки. Один путь
привязок компилирует население и агрегаты через `CUBE` и `GROUPING`.
Декодер восстанавливает именованный уровень и идентичность строки из
флагов группировки. Значения `avg` и `uniq` вычисляются по исходным
наблюдениям каждого уровня. Удалено старое построение осей как союза
типов и итога как `Unit`.

| Проверка | Приёмка |
|---|---|
| `saved_cube_sql_counts_original_rows_and_keeps_equal_user_keys_in_distinct_roles` | SQL и декодирование всех четырёх уровней, одинаковые ключи двух ролей `User`, перестановка, null-ключи, исходные суммы/средние/различимые значения, отдельно отфильтрованная метрика, повторное открытие и опубликованные оси. |
| `partial_cube_keeps_fixed_axis_and_rename_keeps_grouping_identity` | Точные SQL-строки частичного куба, фиксированная роль, переименование оси и метрики через обычный namespace view. |
| `nested_cube_counts_seller_groups_at_the_selected_subtotal` | Подсчёт фактов вложенного уровня после фильтрации; отдельный итог на `Unit` и детализация на обычном ключе `User`. |
| `empty_sql_cube_total_preserves_the_fact_and_has_null_observations` | Общий итог пустого источника есть, все шесть значений null, `level` — пустое множество. |

Возвращены **два** исходных Lua-пропуска 5.3 с проверками выбранного
уровня вложенного агрегата и типизации строк куба. Остаток старых
native DTO и оконных сценариев относится к 5.4. Метрики
`typeql-dev metrics` — **59673 / 25253 / 6589 / 186 →
60256 / 25753 / 6633 / 184**.

Локально прошли пять cube-тестов в `declarations_api`, тест декодера
строк куба, 66 Lua-спеков (114 прежних пропусков), проверка контракта
Explorer, TypeScript и тест frontend-группировки. `cargo check --tests`
для app, 205 тестов core library (8 прежних ignored) и digest test прошли.
Вложенный агрегат,
опубликованный на обычном `User`, читается по owned Cell вместо
материализации переходного native DTO.

В пяти строгих LSP-эталонах добавлен один пункт `tq.cube` в 116
completion-ответов (`project`, `schema`, `dimensions`, `builtins`,
`reverse` — 7/16/31/43/19). Позиции, hover и диагностика совпали.
Непустые hover/completion по тем же моделям — 44/141, 98/347, 336/1044,
358/1235 и 194/612. Исторические пороги, включая 2k/20k, сохранены.
`SEMANTICS_VERSION` 15 → 16. Дайджест `spec/golden` —
`9fb4e8f7756ddf33dd4e19d419114779713f7337353f0aacb5b5b7b5323e2c33`.

Остаток 5.4 (F.1, восстановление результата модуля). В сохранённой
`demo.model` объявить обычный dimension, опубликовать `:count()` и
`:sum()` на `tq.Unit.with_namespace(tq.file_namespace('output'))` и
вернуть этот receiver. Первый rebuild чистый. Перед тем же `return`
добавить `require('demo.details')`, где второй модуль возвращает свой
qualified `Unit` с обычной метрикой. Следующий rebuild на gate 189
(`81791e16`) и на 5.3 выдаёт `no namespace export
@project/module-returns.demo.model` и `memo output name is absent`.
Проверка вложенных SQL-агрегатов строит каждый из двух entrypoint
отдельно. Проверка перестановки ролей куба с сохранением и повторным
открытием активна.

## Порция 5.4 — символические результаты Lua

Результаты модуля и экспортированного Lua-вызова несут `Cell` или живой
`Name` с объявленной формой. Для анонимного результата модуля используется
обычный корень имени. На попадании в мемо Rust возвращает текущую ячейку или
исходное имя. Тело обычной Lua-функции повторно не исполняется. Обычные
`require`, чтения файлов и окружения остаются входами кода. Именованный
Lua-экспорт в namespace адресует метаданные кода в записи модуля. Удалены
`objects.by_name` и `objects.by_selector`, старые native Binding/Function и
семантические module-users.

| Приёмка | Выполняемый сценарий |
|---|---|
| F.1, возвращаемое измерение | `f1_qualified_unit_return_survives_loading_a_new_sibling_after_save` проверяет сохранение с новым `require('demo.details')` перед тем же квалифицированным `Unit` с count и sum. |
| F.1, выражение множества | `f1_symbolic_set_alias_rebuilds_return_and_publication_without_consumer_lua` переводит `Selected\|Other` с `A\|Other` на `B\|Other` и сравнивает ответ и CellId с холодным построением. |
| F.1, обычный Lua | Активные проверки возвращаемых значений и функций `require`, чтения файла и изменения обычной namespace-функции. Два имени одной функции сохраняют один callable. |
| F.2, запросы и параметры | `f2_saved_list_and_range_parameters_keep_their_binding_contracts` проверяет SQL и необходимые входы для списка и интервала. `window:contains(at)` реализует полуоткрытый интервал и возвращает false для null; строковый contains сохранён. |
| F.2, коррелированные поля | `f2_named_operation_branches_narrow_exact_fields_and_keep_the_wide_union_nullable` использует `Incoming` с обязательным `left` и `Outgoing` с обязательным `right`. На `tq.one_of{Incoming, Outgoing}` поля nullable, на своей ветке обязательны. Проверены `case`, `choose` и строки SQL. Отдельный API variants снят по решению пользователя, старый evaluator вариантов удалён. |
| C.2–3, мемо функций | Семь прежде отложенных тестов вызывают обычные экспортированные Lua-функции. Проверяются исходное имя, текущий анонимный результат, удаление корней, разные аргументы и повторная публикация. |
| D.6, точное имя | При конфликте области публикуется причина. После ремонта читатель и его проверенное имя обрабатываются в той же волне по `names.users`, промежуточная диагностика удаляется. Читатель не запускается повторно. |
| Каталоги | Оба изменения только строк проходят с `new_cells = 0`. Использование заимствованного namespace view не публикует namespace от имени читающего модуля. |

Удалены тесты старого семантического барьера, replay module-users и
восстановления идентичности proxy. Поведение явных inverse, grouped recovery
и сохранённых экспортов проверяется SQL- и LSP-сценариями. Активированы
source-free Product, tuple/pair с false, 0 и пустой строкой, обычные aliases
функций, 100 объявлений без синхронного транспорта и применение метода на
символическом receiver. Legacy correlated-variants fixture заменена проверкой
двух объявленных ветвей выше.

| Прежний отложенный тест | Активная поведенческая проверка |
|---|---|
| reuses whole exported constructors through public declarations | `namespace_memo_canonical_arguments_recreate_collected_nominal_results` и семантические проверки C.2 фиксируют канонические аргументы, публикацию и повторный вызов. |
| restores constructor namespaces, symbolic arguments and nil return slots | `exported_lua_function_preserves_nil_slots_false_and_symbolic_metric` проверяет четыре позиции, false, повторную ссылку и сохранённый результат после открытия. |
| executes constructors with closures and semantic barriers on each build | Счётчик семантических барьеров проверяется на реальных моделях со значением 0. F.1 проверяет повторное исполнение при изменениях входов обычного Lua. |
| removes members when a cached constructor augmentation is removed | `c3_removing_the_entry_call_retires_its_old_declarations_and_call_roots`, `namespace_memo_structural_cse_keeps_both_caller_roots_until_last_removal` и `saved_named_dimension_accepts_another_module_field_without_lua_replay` проверяют публикацию, дополнение и удаление живых корней. |
| keeps same-name models when a preceding constructor is reused | `namespace_memo_retained_second_caller_does_not_retain_the_first_nominal` сохраняет независимый одноимённый номинальный результат второго исполнителя. |
| describes a function when unrelated lexical bindings are unavailable | Тест включён. Добавлена проверка структуры аргументов и двух Name-публикаций одной обычной Lua-функции. |


Точные счётчики `new_cells/deleted_cells/writes` остаются частью проверок.

| Редактирование | Время | Агрегаты |
|---|---:|---:|
| Холодное построение | 88/0/1067 | 87/0/912 |
| Изменение тела | 21/21/257 | 29/29/381 |
| Изменение единицы времени или ключа | 7/7/102 | 36/35/501 |
| Ошибка | 7/7/108 | 30/30/416 |
| Исправление | 7/7/108 | 31/30/416 |
| Изменение типа | 24/23/314 | |

В холодной временной фикстуре сохранились 88 записей в каждой из
`cells.formulas`, `cells.results` и `cells.refcount`. По сравнению с gate 190
`objects` уменьшились с 223 до 162, `objects.by_role_key` с 262 до 171,
`objects.type_key` с 93 до 83. На последнем переносе вызова и namespace
ушло 85 записей относительно предыдущей реализации порции
(`objects` 185→162, `objects.by_role_key` 217→171, `regions` и
`regions.by_file` 25→18, `names` 67→66, `cells.users` 174→173).
Связанный метод использует ячейку receiver и устраняет промежуточную
ячейку типа дескриптора. Повторные сохранения временной фикстуры
убрали по одной записи прежнего каталога при неизменных созданиях и удалениях.

В холодной фазе агрегатов `objects` 112→98, `objects.by_role_key` 141→113,
`names` 69→67, `cells.users` 175→173, `regions` и `regions.by_file` 22→20.
Это 50 записей старых дескрипторов, корней и их диапазонов. Точные
`cells.formulas` в пяти фазах составили 87, 58, 70, 60 и 60.
Записи `names.users` составили 51, 46, 51, 52 и 52. В каждой правке
исполняется только `demo.provider`. Вычисленные типы, SQL, hover и
восстановление после ошибки проверяются на тех же сценариях.

Проверка B.1 `one_of_twenty_saved_modules_executes_and_rebuilds_only_users`
сохраняет исходный размер фикстуры. В отчёте редактирования ровно
`demo.m0`, одна Lua-отработка, три создания, два удаления и ноль
барьеров. Корни остальных 19 модулей совпадают с исходными. Настройка
исторических запусков 2k/20k и их пороги не менялись.

Команды счётчика проходят с нулём для `examples.project`,
`examples.dimensions.schema`, `examples.dimensions.main`,
`examples.dimensions.builtins`, `examples.reverse_sources` и
`spec.cube_support`. Семантическая версия 17 фиксирует total range
membership и lowering параметров. `golden_outputs_match_the_explicit_semantics_version`
проходит.

Снята отсрочка прямой команды `sql_check spec/dimension_sql_fixtures.lua`.
SQL для `sales` получает исходный CellId агрегированной популяции через
типизированное имя. Обе группы ожидаемых строк проходят через SQLite,
семь сценариев dimensions и девять builtins.

### Инспекция готовой модели

По решению пользователя вычисленный тип читается при инспекции готовой модели.
Вызов `tq.type_of(metric)` в построении останавливается до семантического
запроса. Запрос семантического доказательства также отклоняется на границе.
`tq.type_of(nil)` адресует объявленный Null. Тест переносит проверку вычисленного
типа в сохранённый Rust reader. Проверка документации экспортной метрики и
алиасов использует выдачу редактора по текущим Names.

CLI `inspect` и `preview --inspect` используют тот же сохранённый reader
для `namespace.Name` и dimension, возвращённого файлом. Упразднены путь
через старую Lua-таблицу `base.Item`, флаг `inspect --filter` и старый
Explorer benchmark с фазами `expanded_graph` и `expanded_types`.
Подмножество инспектируется как возвращённый dimension. Исторические
фикстуры измерения остаются в шаге 7.

Удалены Lua Explorer dispatcher и подготовка графа из реестра Lua.
Проверка `ready_explorer_reopens_without_replaying_model_and_preserves_its_description`
инспектирует текущий Name, возвращаемый файл и метрику, затем открывает
тот же результат после рестарта владельца без запуска модуля.
Тест сравнения нативного Explorer с прежней публикацией, два теста
графа из Lua-реестра и HTTP-тест с задержкой внутри удалённого Lua
dispatcher проверяли прежний путь. Очередь и отмена остаются под
активными `last_subscriber_cancels_started_and_queued_work`,
`dropping_one_of_two_subscribers_keeps_the_running_job`,
`lsp_cancellation` и тестами сохранённых ссылок Explorer.

Повторное ревью заменило `cancellation_retains_started_work_and_removes_queued_work`
двумя проверками: очередь отменяет начатую работу после ухода последнего
подписчика, а оставшемуся подписчику отдаёт исходный результат.
`published_table_revalidates_a_column_that_gains_a_second_nominal_base`
заменён на `invalid_physical_column_is_diagnosed_reactively_without_hiding_other_tables`:
тёплая и холодная сборки дают одинаковую диагностику и сохранённую схему
остальных таблиц. Исправление колонки возвращает исходную привязку без
повторного выполнения Lua модуля хранения.

### Граница и оставшиеся нативные чтения

Приложение декодирует Lua-пакет один раз в `DeclarationBatch`. В core
`project_stores::name_facts` получает типизированные аргументы. Ветка
`module_graph::append` в core, обход произвольных record-объектов и
сохранённые DTO `Group`, `Namespace`, `NamespaceEntry`, `PhysicalSource`
удалены. Результаты Namespace и Physical задаются объявленным именем
и ключом привязки. Связанный метод несёт типизированный receiver в
контексте исполнения. Идентичность файлов задаётся путями.

Нативный набор операций шага 5.6 продолжает использовать `Role::Set` и
`objects.type_key`. Его точные адаптеры `module_graph::cell_facades::type_facade`,
`module_graph::dimensions` и `set_sources::set_row` переносят объявленные
типы, конечные источники и примитивные native view. `formula_inputs` переносит
аренные узлы только для чтения необёрнутой нативной метрики
(`formulas::expression`), ключа нативной группировки
(`formulas::members::Member::GroupKey`) и атрибутов enum
(`formulas::finite::enumeration`). `objects.by_formula` и
`objects.formula_key` интернируют Arena и Sources. `objects.by_role_key`
сохраняет ключи этих нативных планов, типов, прототипа project и его raw
row/metric projections. `Role::Definition` обслуживает явное чтение raw SDK.
Сохранённые Names и Cells для LSP/Explorer читаются через `read_model` и
заимствованные `native_view` в контексте запроса.

Смежный `typeql schema` исторически обращается к `r.tables` в Lua Bridge.
На базе gate 190 `definitions.load` возвращает `{project, namespaces}`. Команда
`schema-check` проверяет переданные контракты отдельно. Пути сохранённого
Explorer, `inspect` и `preview --inspect` используют текущий Rust reader.

Из 25 явных отсрочек с отметкой 5.4 десять сняты включением поведенческих
тестов. Это семь C.2–3, два сценария агрегатов и проверка транспорта
на 100 объявлениях. Остальные 15 проверяли удалённый механизм.
Одиннадцать в `file_visibility.rs` ожидали семантических барьеров и Lua replay.
Одна в `embedded_lua.rs` ожидала барьер в явном скрипте. Три в reverse specs
ожидали идентичности source proxy, скалярного DTO и Lua editor interface.
SQL, точные имена, повторное открытие модели и навигация проверяются
активными сценариями. Снимки редактора по-прежнему запускаются в gate через
`--ignored`. Оставшиеся старые отсрочки CLI относятся к native fixture
replay и прежней поверхности. Две в `target_acceptance.rs` относятся к
нормализации Integer и номинальной идентичности в шаге 6.

Официальный `typeql-dev metrics` с базы gate 190 до этой порции.

| Счётчик | Gate 190 | 5.4 |
|---|---:|---:|
| Production Rust LOC | 60 256 | 59 315 |
| Test Rust LOC | 25 753 | 25 085 |
| Lua SDK LOC | 6 633 | 5 996 |
| Статические ignore/skip | 184 | 135 |

### Фикстуры gate 191

Первый gate прошёл 211 из 215 активных проверок core. Четыре фикстуры
обращались к удалённому DTO объектов, реестра или функции. Проверки
хранилища теперь создают типизированные Names и исполненный FileScope.
Два алиаса указывают на одну Cell, два импортированных `total` остаются
неоднозначными, точный повтор ключа отклоняется, отмена транзакции
восстанавливает видимость. Смена импортов сохраняет явно квалифицированный
локальный `Row` при импорте одноимённого объекта.

Проверка защиты входов фиксирует обычное файловое наблюдение на типизированном
результате модуля. Чтение кешированного результата по-прежнему отклоняет
commit после изменения файла. Проверка trivia читает Callable из сохранённого
модуля и сравнивает прежний результат и семантическую ревизию вместе с точным
сдвигом диапазона определения с 1–3 до 2–4. Эта правка gate затрагивает тестовые
фикстуры. Статические отсрочки сохранились в прежнем составе.

### Синтаксическое восстановление в gate 192

В app прошли 269 из 270 активных проверок. Тест повреждённого конструктора
ожидал один вызов через удалённый путь фабрик. Теперь он проверяет
нулевой счётчик, текущее объявление `Right` с типом Bool, появление новых
ячеек после изменения и наличие синтаксической диагностики. Точные
границы пересборки и синтаксическое восстановление в целом остаются
предметом шага 5.5. С пересобранным debug LSP обе активные проверки
`syntax_propagation_tests` прошли. В активных проверках production app
ожиданий ненулевого счётчика фабрик нет.

### Итоговая проверка

Снимки пяти моделей совпали с текущими эталонами редактора. Непустые
hover/completion составили 44/141 для `project`, 98/347 для `schema`,
336/1044 для `dimensions`, 358/1235 для `builtins` и 194/612 для `reverse`.

На одной реализации runtime прошли 90 API, 55 visibility, 21 target
acceptance, 2 CLI, 8 engine host, 71 Lua spec и 16 исполняемых SQL
проверок. B.1 прошёл отдельно с исходным deadline. Исходные пороги и
файлы эталонов редактора сохранены.

После переноса фикстур прошли все 215 активных проверок library и integration
core с шестью прежними отсрочками. Повторно прошли два активных CLI теста,
проверка транспорта Lua и команды `doctor`, `check`, `sql --json`,
`schema-check` и `test` на отдельной модели с типизированным источником.

## 5.5. Синтаксические ошибки сохранённых файлов

- Удалено выполнение прежних операторов и возврат кешированного результата
  повреждённого модуля. Ошибка tree-sitter публикуется в `@error/<module>`
  в той же ревизии, что и недоступность Names, с текущим диапазоном UTF-16.
  Исполняемые зависимости передают исходную причину, а формулы получают её
  через обычные `names.users` и `cells.users`.
- Для F.3–4 применяется консервативная недоступность всего повреждённого
  модуля. Старый тест выборочного восстановления ожидал Bool из соседнего
  конструктора, но прежний механизм выполнял тело повреждённого конструктора
  из предыдущей ревизии. Новый тест проверяет отсутствие такого выполнения,
  недоступность изменённого конструктора в повреждённом файле и его актуальный
  Bool после исправления. Отдельный LSP-сценарий проверяет независимый модуль,
  прямой и транзитивный графовый результат, обычный и динамический `require`,
  hover, completion, Explorer, SQL, сдвиг комментариями, перенос и повторную
  вставку ошибки, перезапуск владельца и исправление.
- Один старый ignore шага 2 включён с целевым контрактом для незакрытого
  комментария. Второй удалён после переноса проверки отсутствия выполнения
  в активный сценарий. Явных ignore/skip с меткой 5.5 было 0 и осталось 0.
  Тесты подстановки старого текста в протоколе и хранилище заменены
  проверками текущего диапазона и полной недоступности.

| `typeql-dev metrics` | 5.4 | 5.5 |
|---|---:|---:|
| Production Rust LOC | 59 315 | 59 058 |
| Test Rust LOC | 25 085 | 25 019 |
| Lua SDK LOC | 5 996 | 5 993 |
| Статические ignore/skip | 135 | 133 |

Gate 194 обнаружил регрессию hover при обычной ошибке Lua до позднего
`tq.use`. Ответ снова передаёт исходную ошибку исполнения из опубликованного
`@error/<module>`. Диагностика отдельного объявления оставляет доступными
корректные hover, как проверяет исходный сценарий.


## 5.6. Типы и точные домены

- Сохранённые объявления, вывод выражений и выбор опубликованных метрик
  используют неизменяемый `Type`. Пустота, подтип и непересечение доказываются
  общими операциями над типами. Точные домены учитывают источник и предикат.
  Проверка публикации различает равные домены, доказанную совместимость,
  доказанное несовместимое пересечение и отсутствие доказательства.
- На общем наборе операций работают сохранённые и явные SDK конструкции
  объединения, произведения и полей, конечных множеств, nullable-типов,
  именованных измерений, временных типов, применения, case, агрегации,
  кубов и коррелированного вывода. Физический источник остаётся привязкой.
  Проекция для SQL, reverse и просмотра/редактора читает тип и источник из
  плана и ячеек. Имя и вид физического представления не входят в хеш типа.
- Удалены `sets::Engine`, четыре роли Set/EmptyFact/SubtypeFact/DisjointFact,
  `objects.type_key`, гидратация типов и связанная с ней аллокация. Схема
  хранилища 48 заново строится из сохранённых файлов. Оставшиеся кодеки
  нативных записей хранят собственное типизированное значение и при
  необходимости метаданные отображения. Ключ формулы уточнения хранится
  в отдельном поле как ключ формулы.
- При чтении имён и Cell/Name используется тип из результата ячейки.
  SDK получает временный дескриптор формы типа. Декодирование его
  самодостаточного значения не требует регистрации, восстановления
  сохранённого фасада или записи в хранилище. Явные raw SDK запросы
  на Arena, Catalog, Sources и Definition остаются. Вместе с ними
  остаются 110 вхождений общей метки «step 5» в тестах. Основные группы —
  нативное построение и фикстуры SQL/привязок, raw-проекции SDK, CLI,
  повторное открытие физической модели, worker, снимки редактора и веб.
  Composition/Namespace и C.5 остаются в шаге 6.

Поведение в тестах D.5/D.6, F.2, сохранённых имён после открытия,
редактора, конечных типов, произведений, временных типов и вызовов
из Lua проверяется через действующие точки входа. Тесты аллокатора Set и
его старого формата хранения, повторной передачи пакетов типов и
восстановления сохранённого нативного фасада удалены. Вместо проверок
фасада действуют проверки именованного продукта, повторного чтения
алиаса и повторного открытия сохранённого имени без записей. Четыре
общие метки «step 5» сняты переносом tuple, проекций, чтения после ошибок
и чистого Null в choose на публичные объявления. Ещё одна снята
удалением проверки регистрации пакета типов при пустой проекции.
Низкоуровневые сценарии Explorer и core semantics получают типы из
действующих входов. В тестах
агрегатов и дат уточнены счётчики записей и фактические числа ячеек.
Исторические сценарии 2k/20k и их пороги сохранены. Явных меток 5.6
в ignore/skip было 0 и осталось 0.

| `typeql-dev metrics` | 5.5 | 5.6 |
|---|---:|---:|
| Production Rust LOC | 59 058 | 58 143 |
| Test Rust LOC | 25 019 | 24 460 |
| Lua SDK LOC | 5 993 | 5 937 |
| Статические ignore/skip | 133 | 126 |


На актуальном debug-бинаре прошли 55 проверок file visibility, 12 saved
rebuild, 21 target acceptance, 74 Lua spec и 16 исполнений SQL. Шесть
примеров, включая reverse и куб, дали ноль семантических барьеров.


Gate 196 выявил два случая несовпадения с действующим поведением. Проверка
совместимости теперь применяет статическое доказательство вложения для
объявленного дочернего измерения, сохраняя отдельное доказательство
пересечения. В hover ссылка в заголовке типа берётся из видимого алиаса,
а ссылки объявления и привязки берутся из выбранного Name. После исправлений
на актуальном debug-бинаре прошли все 90 declarations API и три LSP inputs.


В Gate 197 сравнение всех пяти снимков выявило потерю имён длительностей
и объявленных уточнений, а также методов для представлений фактов.
Форматирование использует имена из типизированных структур. Интерфейс
берёт представление идентичности из входа сохранённого объявления.
Физические привязки в этих чтениях не участвуют. Шесть расходившихся
позиций примера dimensions совпали с эталоном на актуальном debug-бинаре.
Три LSP inputs прошли повторно. Эталоны и пороги сохранены.


## Закрытие Rust-отсрочек шага 5

База `fe2aa832` (gate 198). В Rust было 22 вхождения `step 5`, из них
20 `#[ignore]` и два комментария. Оба счётчика теперь равны нулю.
Включены или перенесены 11 проверок, пять дубликатов сведены к целевым
проверкам, четыре проверки упразднённых механизмов удалены.

| Исходный тест | Решение |
|---|---|
| `web::tests::http_disconnect_cancels_sql_and_releases_query_limit` | Включён. Сохранённый entrypoint возвращает измерение с явной привязкой. HTTP compile/execute принимает путь сохранённого файла через существующую проверку границы проекта. SQL содержит физическую таблицу. Повторная компиляция сохраняет поколение, четвёртый запрос получает 429, разрыв соединения прерывает backend и освобождает место новому запросу. |
| `worker::tests::saved_explorer_link_uses_selected_name_and_reads_without_lua_or_bindings` | Включён. Два имени у одной ячейки сохраняют разные позиции и описания. Применение открывает выбранное имя. После правки старая ссылка отвергается, ссылка второго имени работает. Чтения проверяются без записи ячеек и запуска Lua. |
| `worker::tests::saved_editor_roles_and_derived_provenance_use_declarations` | Включён. Hover различает опубликованное измерение и метрику отфильтрованного измерения. Привязка берётся из сохранённой декларации. |
| `worker::tests::module_change_runs_the_project_factory_with_cached_imports` | Перенесён в `editing_a_required_module_refreshes_declarations`. Изменение зависимого файла обновляет тип поля. В счётчике один выполненный модуль при содержательной правке и ноль при сдвиге строк. Счётчик вызовов старой фабрики больше не требуется. |
| `worker::tests::explorer_keeps_sources_when_parent_pwd_is_another_workspace` | Включён. SavedAddress открывает Name с путём и строкой объявления в workspace fixture. Legacy `sourceFiles/sourceCode` DTO убран из проверки. |
| `dimensions_entrypoint_replay_keeps_registered_declarations_current` | Удалён старый replay и ожидания пустого hover/completion до шага 4. `public_examples_editor_snapshot_equivalence` проверяет dimensions целиком, включая обёртку entrypoint и текущие ответы сохранённых файлов. |
| `changing_only_realization_refreshes_sql_with_the_same_result_type` | Дубликат `h_named_handle_survives_module_reopen_and_storage_edits_leave_logical_cells_identical`. Он сравнивает идентификаторы логических метрик, проверяет SQL до/после смены таблицы и исполняет обе версии. |
| `repaired_module_removes_committed_semantic_diagnostics` | Дубликат `c4_original_error_and_namespace_diagnostics_disappear_after_repair`. Ошибки имени и зависимого алиаса совпадают, `@error` исчезает после правки, потребитель без replay. |
| `sql_rejects_an_unused_model_error_and_succeeds_after_repair` | Дубликат `c4_graph_only_invalid_result_is_diagnostic_and_cli_failure`. Независимый от реализации вывод метрики ошибочен, check и sql отвергают его с исходной причиной, после восстановления имени обе команды успешны. |
| `ready_query_survives_process_restart_without_running_model_modules` | SQL и счётчик запусков после остановки владельца проверяет перенесённый `default_disk_model_serves_cli_and_restarted_lsp_without_reexecuting_modules`. Старый список callable-запросов и передача `--shift` удалены. Изоляция окружения владельца проверяется в `workspace_owner.rs`. |
| `ready_callable_misses_keep_project_identity_after_reading_model_in_one_owner` | Удалено сравнение Lua project ID при вызове функции из `queries`. Сохранённые измерения читаются через Name и возвращаемое значение entrypoint. |
| `durable_owner_restart_reuses_definitions_plans_and_callable_bindings` | Удалено воспроизведение сырого Lua проекта и проверка нативных фасадов, их идентификаторов и счётчика объектов. Перезапуск сохранённой модели покрывают `unchanged_owner_restart_creates_no_cells` и `default_disk_model_serves_cli_and_restarted_lsp_without_reexecuting_modules`. |
| `public_cli_uses_an_unrelated_project` | Перенесён в `persistent_model.rs`. Действующие команды doctor, inspect, sql и test проверяются в независимом каталоге. Удаление `--filter` проверяет `ready_explorer_reopens_without_replaying_model_and_preserves_its_description`. Старый вызов schema опирался на Lua `r.tables` (известный остаток из 5.4), его перенос остаётся отдельной работой. |
| `restored_identity_metric_keeps_its_owner_without_rebuilding_the_registry` | Удалено восстановление владельца Lua-фасада identity и `identity.field`. `h_execution_local_row_identity_cannot_be_a_user_identity_value` проверяет текущую границу явного ключа и выдаёт совпадающие значения логического ключа и факта. |
| `set_union_fact_identity_survives_saved_plan_and_result_restarts` | Включён. Два символических чтения одного источника объединяются в явном декодере. SQL содержит одно нумерование строк и совпадает после остановки владельца без запуска модели. Исполняемые строки проверяет также `h_repeated_reads_of_one_handle_share_one_execution_local_row_identity`. |
| `default_disk_model_serves_cli_and_restarted_lsp_without_reexecuting_modules` | Включён. Проверяет физическую таблицу в SQL, повторное открытие базы, hover, completion, точную позицию definition и CLI SQL при живом LSP. Счётчик запуска Lua остаётся равным одному. |
| `killing_an_owner_mid_transaction_preserves_the_last_completed_model` | Старое тело с raw `allocate` удалено. Перенесено в A.8, который убивает процесс исполнителя после завершения первого модуля, проверяет откат ревизии, Cells и Names, pending и компиляцию новой таблицы только после повтора. |
| `saved_source_changes_invalidate_the_persisted_model` | Включён. Проверяет смену String на Number в hover и замену таблицы в SQL на сохранённой правке, всего два запуска модели. |
| `concurrent_cli_processes_share_one_completed_default_model` | Включён. Два параллельных процесса получают одинаковый непустой SQL и вместе запускают сохранённый модуль один раз. |
| `failed_rebuild_rolls_back_and_next_request_retries_pending` | Включён как A.8 с явной привязкой. SQL на сохранённой ревизии до сбоя читает старую таблицу. Восстановленный запрос читает новую таблицу. |

Два комментария. В Worker ветка для legacy `metric_field` продолжает
возвращать пустой ответ для ключей старой схемы. Прежняя ссылка на будущий
нативный kernel убрана. Кодек `CellResult` сохраняет позиционную оболочку
типизированного результата. Ссылка на удалённые DTO устарела.

Пять строгих эталонов редактора и KPI, исторические фикстуры 2k/20k и
их пороги сохранены. Отсрочки Lua и Composition/Namespace остаются.

| `typeql-dev metrics` | Gate 198 | После переноса |
|---|---:|---:|
| Production Rust LOC | 58 143 | 58 159 |
| Test Rust LOC | 24 460 | 23 876 |
| Lua SDK LOC | 5 937 | 5 937 |
| Статические ignore/skip | 126 | 106 |

На актуальном debug LSP прошли `cargo check --tests`, 5 целевых unit-тестов
HTTP/worker, 2 CLI, 6 persistent model, A.8, 5 C.4 и 3 проверки H для
явных источников и идентичности. Один внешний тест совместимости
`TYPEQL_PREVIOUS_RUNTIME` остаётся условным. HTTP сохранил отдельное
предупреждение старой фоновой команды Explorer `--warmup`, которая не
участвует в компиляции возвращённого измерения. Полный release gate,
пять эталонов редактора и замеры локально не запускались.

## Закрытие Lua-отсрочек шага 5, первая порция

База gate 199. Снято 28 статических Lua-отсрочек: 14 переписаны в активные
тесты, остальные 14 объединены с активными проверками или проверяли удалённый
механизм. В этой порции остаются 58 статических Lua-отсрочек, три случая из
динамической таблицы SQL-эталонов и одна отсрочка команды
`typeql-check spec.sql_suite`. Эта команда содержит отдельные физические
сценарии, которые требуют инвентаризации перед её включением.

| Старый тест | Решение |
|---|---|
| `core_spec`: uses declaration dimensions directly in fields, results and storage plans | `uses named declaration dimensions directly as nullable property types`: публичная метрика, именованный целевой dimension и Null. Удалены raw aliases/handle assertions. |
| `core_spec`: keeps ordinary name, kind and property metric names available | Включён. Типы из inspection компиляции и физическая колонка PROPERTY через явный decoder. |
| `core_spec`: records arithmetic without synchronous exchanges and reuses literal handles | `records arithmetic without synchronous exchanges` проверяет две одинаковые формулы и их тип после построения. Канонические ячейки, а не ID Lua-литералов, проверяют `d1_named_bases_are_independent_and_computed_formulas_share` и `c2_created_declarations_recreate_the_canonical_cell_when_code_reverts`. |
| `core_spec`: shares one return contract between schema and navigation | Nullable навигация в `infers optional explicitly declared keys through relation navigation`, точные типы физических полей в `keeps ordinary name, kind and property metric names available`, документация и метаданные в `saved_named_dimension_accepts_another_module_field_without_lua_replay`. Lua-идентичность contract удалена. |
| `core_spec`: keeps nested result fields when applying a local metric; retains public grouping handles after collecting temporary adapters | `keeps nested aggregate fields available through ordinary metric reads` публикует кортеж на Unit после GC, выводит Integer \| Null и компилирует COUNT через поле кортежа. Исключены tq.result и обратное отображение выражения в Lua handle. |
| `core_spec`: keeps unused sibling fields out of a scalar dependency | `does not read an unselected property through the selected source`. Чтение id успешно, hidden отсутствует в SQL, явное обращение к hidden диагностируется. Исправлено lowering: необеспеченное объявленное свойство ранее порождало ссылку на колонку, отсутствующую в CTE. |
| `constants_spec`: includes mixed tuples in either field order and binds constant declarations; requires an explicit domain when no field supplies rows | `includes mixed tuples in either field order and displays constants on an explicit domain`. Проекции литералов сохраняют точные значения, опубликованные метрики имеют скалярные типы, физический источник выбран явно, SQL без JOIN и WHERE. Проверка ошибки конструктора p:derive снята вместе с конструкцией. |
| `inference_spec`: preserves missing referenced identities without a primitive cast | `infers optional explicitly declared keys through relation navigation`. Nullable String остаётся при точечной навигации по объявленному id и публикации результата. |
| `inference_spec`: uses identity carrier types in aggregate lookups and record projections | `uses declared identity types in aggregate lookups and product projections`. Объявленные Day и структурный ключ, lookup Number \| Null, String после публикации проекции. |
| `inference_spec`: infers declared formula metrics and retains explicit source contracts | `infers declared formulas while keeping declared source types`. Исходный Number \| Null и Bool, вычисленный nullable результат и non-null после проверки. Старые ошибки аннотаций вычисленного callback сняты вместе с p:metric. |
| `inference_spec`: narrows guarded values without changing the source contract | Включены символьные ветви числового сравнения и проверки на null с исходным типом Number \| Null. Набор фактов свидетеля Unit проверяет `normalizes symbolic support to Unit and uses their defined facts`. Оставшаяся проверка вывода полей отфильтрованной записи относится к `narrows an entire record once and reports the narrowed type in its interface`. |
| `inference_spec`: removes an unreachable case default only for exhaustive domains | Включён. Полное конечное множество исключает Null из результата, неполное и явная ветвь nil его сохраняют. |
| `unit_cube_spec`: normalizes symbolic support to Unit and accepts witnesses in filters | `normalizes symbolic support to Unit and uses their defined facts`. Сохранены Unit, Unit \| Null, SQL IS NOT NULL и CASE. Множество фактов записывается как Defined, а filter использует Bool-предикат. |
| `rust_core_spec`: interns equal derived plans while preserving explicit projection order and project ownership | ID native plan и порядок p:select сняты. Структурное CSE и независимость номинальных ключей проверяют `d1_named_bases_are_independent_and_computed_formulas_share` и `same_namespace_virtual_dimensions_conflict_and_distinct_namespaces_remain_nominal`. |
| `rust_core_spec`: keeps the actual operand source when canonical sources have collected Lua aliases | Удалены создание raw alias и сравнение Lua source. Использование выражения после GC проверяет `keeps nested aggregate fields available through ordinary metric reads`. |
| `rust_core_spec`: stores a column named _runtime as data | `compiles a physical column named _runtime as data`. Явно объявлен Number, отдельная проверка Snowflake-физического имени и отображаемого алиаса. |
| `rust_core_spec`: registers plans at declaration time and compiles without Lua graph discovery | Проверки старого каталога и p:select удалены. `h_named_handle_survives_module_reopen_and_storage_edits_leave_logical_cells_identical` компилирует и исполняет сохранённый выбор после остановки владельца, проверяет переход на новую таблицу и прежние CellId. |
| `rust_core_spec`: gets builtin method descriptors from Rust and binds every implementation | Raw descriptor, единичный вызов operations:interface и Lua closures сняты. Публичные числовые и временные методы проверяют `tracks rounding, arithmetic, nullability and conversions`, `keeps scalar temporal formats, units and arguments` и `symbolic_operation_uses_the_method_receiver_without_a_construction_read`. |
| `warmup_spec`: keeps copied physical type metadata on the original declaration cells | Удалена проверка копий DTO. `h_named_handle_survives_module_reopen_and_storage_edits_leave_logical_cells_identical` сравнивает CellId объявленных id/amount и исполняет SQL до и после изменения binding. |
| `warmup_spec`: records methods on restored metrics without synchronous exchanges | Удалено восстановление raw Lua-фасада. Символьное построение проверяют `records nested formula operators and dotted reads in one notification` и `symbolic_operation_uses_the_method_receiver_without_a_construction_read`. |
| `warmup_spec`: includes resolved field cells in selection identity | Снято сравнение ID старого p:select. `d9_namespace_changes_refresh_columns_without_reexecuting_the_saved_reader` проверяет смену разрешённых полей в сохранённом представлении. |
| `warmup_spec`: records explicit field and operation namespaces without synchronous exchanges | Удалены отдельные Row.fields/Row.ops и их восстановление. `public_membership_method_names_keep_unique_named_metric_precedence` проверяет приоритет именного свойства. `records nested formula operators and dotted reads in one notification` проверяет чтение и формулу без синхронного обмена. |
| `warmup_spec`: records formula members, calls and operators without synchronous exchanges | `records nested formula operators and dotted reads in one notification` проверяет ноль синхронных обменов, одно уведомление, результирующий Number после построения. Форма вызова метрики заменена точкой. |
| `warmup_spec`: uses one project in a model factory and independent stores outside it | Удалено сравнение native project IDs и выбор хранилища через p:. Изоляцию Lua-кода между командами проверяет `cli_commands_isolate_user_modules_globals_files_and_specs`. Сохранённая модель проверяет область проекта и неизменность построения при повторном запуске в `default_disk_model_serves_cli_and_restarted_lsp_without_reexecuting_modules`. |
| `warmup_spec`: restores saved construction references without semantic queries | Удалён Lua restore. `f1_saved_namespace_callable_reopens_and_tracks_ordinary_code` читает сохранённую ссылку после перезапуска и отслеживает правку функции. `d7_hover_completion_definition_and_execution_share_domain_selection` проверяет сохранённые чтения общим способом. |
| `warmup_spec`: combines ordinary resolution and application while keeping explicit apply available | Явная форма apply удалена. `selects full coverage then specificity through named receiver publications` и `d7_hover_completion_definition_and_execution_share_domain_selection` проверяют выбор и применение точкой в типах, редакторе и выполнении. |

Наборы SQL-эталонов и исторические размеры 2k/20k сохранены. Native
Arena/Catalog/Sources/Definition и старые пути `schema` и `--warmup` остаются
документированными остатками. Перенос окон, top и SQL-фикстур выполнен
частично только в прежних порциях. Необработанные legacy тела в этой порции
сохранены для отдельного переноса.

Локально: `cargo check --tests` для app, полный `declarations_api` — 90
успешных тестов, `spec/run.lua` — 88 успешных, 62 пропущенных (один шаг 6).
Длинный путь временного каталога внутри managed workspace превышал лимит
Unix-сокета, поэтому Rust-тесты запущены с обычным TMPDIR и двумя потоками.
Lua-тесты использовали TMPDIR в app/target. Полный release/editor gate
локально не запускался.

| `typeql-dev metrics` | Gate 199 | Первая порция |
|---|---:|---:|
| Production Rust LOC | 58 159 | 58 168 |
| Test Rust LOC | 23 876 | 23 876 |
| Lua SDK LOC | 5 937 | 5 937 |
| Статические ignore/skip | 106 | 78 |

## Окна в сохранённых формулах шага 5

| Старый тест или сценарий | Решение |
|---|---|
| `builtin_dimensions_spec`: `types row_number as an integer even on a nullable receiver and validates ordering` | Включён. `row_number` возвращает Integer даже для nullable-метрики. Проверяются именованные ключи, списки и одиночные метрики, обязательный `order_by`, `offset` только у `lag`, положительное целое смещение и источник обеих частей окна. Символьное построение обоих окон выполняется с нулём семантических барьеров. |
| `builtin_dimensions_spec`: `preserves refined columns through queries, enumeration and windows` | Включён как `preserves refined columns through grouped queries and windows`. Исходный счётчик имеет Integer \| Null, публикация на населённых группах — Integer. Сохранены Hour, nullable `lag` и арифметика с ним. Перечисление перенесено на сохранённый display в `saved_group_and_cube_windows_order_population_keys`, который проверяет тип Day, колонки и nullable. |
| `sql_fixtures`: `row_number`, `row_number_filtered`, `window_filter` | Точные строки выполняет `saved_row_windows_keep_grain_under_display_and_predicate_filters`. Повторяющийся видимый id сохранён у двух различных фактов с явными обратимыми ключами. Отфильтрованный id=2 сохраняет позицию 3. Предикат по `lag` пропускает две строки. Отдельно проверены nullable-значение, смещение 2 и тождественный SQL двух независимых моделей. |
| `sql_fixtures`: `window`, `window_cube` | `saved_group_and_cube_windows_order_population_keys` выполняет точные значения `lag` на дневных группах и уровнях куба, созданных с явной привязкой. Snowflake SQL содержит `GROUPING` и `LAG`. Для куба проверяются роли, transport identity и строки каждого уровня через SQLite. |
| `sql_fixtures`: `top`, `top_cube` | Перенесены в `saved_top_ranks_summed_categories_and_labels_every_original_row`: активные группы `s1 = 40`, `Other = 15`, итог куба `55`. Исходная фикстура использует строковый ключ `Reading.sensor.id` для совместимости с явно заданным `Other`. |
| Динамические SQL-эталоны `golden_spec` | Остаются `keeps relation stable through the public DSL`, `keeps union stable through the public DSL`, `keeps metric_relation stable through the public DSL`. Сохранены исходные файлы `spec/golden/*.sql`. |
| Команда `typeql-check spec.sql_suite` | Остаётся отсрочка `step 5: direct fixture construction fails in import_sql_fixtures import with an unresolved native project reference; restore owned import/physical fixture construction`. Точные сценарии окон теперь выполняются через `declarations_api`. |

Статических Lua-отсрочек шага 5 осталось 56. Исходный
`spec/sql_fixtures.lua` по-прежнему содержит `join`, `same_table`, `pullback`,
`shared_union`, `count`, `empty`, `flags`, `union`, `cube`, `nested_cube`,
`previous_calendar_day`, `parameter` и заготовку списка `sensors` для сверки
с соответствующей сохранённой приёмкой. Остальные статические ярлыки
перечислены в инвентаре каждого набора.

| `typeql-dev metrics` | Gate 200 | Окна |
|---|---:|---:|
| Production Rust LOC | 58 168 | 58 283 |
| Test Rust LOC | 23 876 | 24 086 |
| Lua SDK LOC | 5 937 | 5 937 |
| Статические ignore/skip | 78 | 76 |

Локально на соответствующем debug LSP прошли `cargo check --tests`,
`declarations_api` (92 теста) и `spec/run.lua` (90 тестов, 60 пропусков).
Пять сценариев окон выполнены через SQLite. Полный release/editor gate
передан очереди интеграции.

## Ранжирование категорий `:top` в сохранённых формулах шага 5

> Эта запись документирует проверку старой реализации. Операции языка для
> новых запросов перечислены в [семантике](semantics.md).

`:top{by, limit, other}` группирует исходные факты по ненулевому ключу
категории, упорядочивает категории по `SUM(by) DESC NULLS LAST` и по самому
ключу при равном счёте. Выбранные категории сохраняют ключ на каждой
исходной строке, остальные получают заданный `other` или null. Результат
имеет исходный grain. Совместимость `other` проверяется по типу ключа,
включая номинальную идентичность. Rust сохраняет формулу и использует
существующие Top IR и SQL. Удалена прежняя ветка нативного построения.

`saved_top_ranks_summed_categories_and_labels_every_original_row` проверяет
`A, A, Other` для покупок `60, 60, 100`, группы `120` и `100`, итог `220`.
Проверки используют фактические строки в SQLite и Snowflake SQL. Также проверены
равные суммы, исходная строка с null-ключом и суммой выше лидера, вход с
фильтром, уже сгруппированный вход и исключение отсутствующих ключей
до всех уровней куба. `saved_top_requires_a_compatible_fallback_and_positive_limit`
исполняет номинальный `other` из явного свойства, проверяет тип ссылки
и диагностирует строковый литерал для номинальной категории, неверный
`limit` и нечисловой `by`. Lua-тест
`constructs top category labels without semantic barriers` проверяет
нулевое число барьеров, необязательный `limit` и типы при наличии и
отсутствии `other`.

Исторический фрагмент Gate 201. Он воспроизводил дефект SQL в прежнем API:

```lua
local total = Reading.value:sum { by = Reading.day }
local rows = tq.defined(total)
local out = rows.with_namespace(tq.file_namespace('output'))
out.day = rows:fact()
out.value = total
out.previous = out.value:lag { order_by = out.day }
return out
```

Обычный `out.value` и вариант с `lag` проецировали значение из
`LEFT JOIN` вне `GROUP BY`. Общий SQL-компилятор добавляет проекцию
скалярного lookup в `GROUP BY`, если его аргумент совпадает с уже
существующим ключом группы. Значение lookup постоянно для этого ключа,
поэтому сохраняются состав и кратность исходных групп. Для куба действуют
его структурные оси. Проверка Snowflake AST сверяет проекцию и группировку
в обычных группах, а SQLite сравнивает точные строки для обычного
агрегата, `lag` и `:top`.

Остаются 56 статических Lua-отсрочек шага 5, динамические эталоны
`keeps relation stable through the public DSL`,
`keeps union stable through the public DSL` и
`keeps metric_relation stable through the public DSL`.
Команда `typeql-check spec.sql_suite` остаётся отложена из-за legacy
`import_sql_fixtures`. Эталоны редактора, их пороги и SQL-эталоны сохранены.

| `typeql-dev metrics` | Gate 201 | Сохранённый `:top` |
|---|---:|---:|
| Production Rust LOC | 58 283 | 58 242 |
| Test Rust LOC | 24 086 | 24 393 |
| Lua SDK LOC | 5 937 | 5 937 |
| Статические ignore/skip | 76 | 76 |

На соответствующем debug LSP прошли `cargo check --tests`, `declarations_api`
(94 теста) и `spec/run.lua` (91 тест, 60 пропусков). CLI `sql --json` и
Explorer возвращают одинаковые SQL и параметры. Проверка диалекта использует
Snowflake AST, выполнение строк использует SQLite.

## Структурные Lua-проверки после gate 204

Снято 24 статических отсрочки шага 5. Девятнадцать сценариев переписаны,
пять объединены с активными проверками.
Три исторических SQL-эталона и команда `typeql-check spec.sql_suite` остаются
отложенными. Их файлы и данные сохранены.

| Файл и прежняя проверка | Активное покрытие |
|---|---|
| `builtin_dimensions_spec`: constructs durations without semantic barriers and reuses their syntax across projects | `constructs one duration without a barrier and reuses it across domains`: общий литерал, независимые области, симметричное сложение, Hour и Minutes после построения, ноль барьеров. |
| `builtin_dimensions_spec`: keeps shifted calendar dates compatible with compound lookup keys | Включён. Именованный ключ day/category, три сдвига с точным Day, DATEADD и CAST AS DATE в SQL. Почасовой сдвиг остаётся Hour и не понижается до DATE. |
| `builtin_dimensions_spec`: projects component metrics through products and queries ambiguous paths | Объединён с `disambiguates same-type roles in named cross joins` и `projects logical dimension products without physical bindings`. Сохранены обе именованные/позиционные проекции, вложенный путь и приоритет именованной компоненты. Неявный поиск произвольной метрики компоненты заменён явным role.metric. |
| `dimensions_spec`: infers finite classification values through formulas, projections and unions | `keeps finite classification results across disjoint facts and named output fields`: точные литералы для CASE/CHOOSE/COALESCE, Null в неполной ветви, отдельный String fallback и явный CASE над различными областями. `f2_named_operation_branches_narrow_exact_fields_and_keep_the_wide_union_nullable` проверяет области, а `saved_finite_case_cells_supply_the_coalesce_result` исполняет опубликованный CASE → COALESCE для двух фактов с различными значениями. |
| `dimensions_spec`: infers filtered subsets and preserves them through row views and unions | `keeps filtered populations across renamed output views and unions`: фильтры остаются в SQL объединения, namespace view показывает только twice, выражение и второй предикат применяются. Доказательства включения и различия точных областей проверяют `d5_exact_filters_prove_equal_disjoint_nested_and_crossing_domains` и `d7_exact_filter_coverage_wins_before_specificity_and_ignores_unused_imports`. |
| `dimensions_spec`: keeps names of private filtered branches when inferring union types | `keeps named filtered branches separately addressable in their union`: два именованных объекта с предикатами по разным сторонам границы, отдельные ветви CASE над одним сохранённым источником. Старый механизм локальных алиасов представления снят. |
| `dimensions_spec`: keeps declarations independent and null-absorbing | `keeps independent declarations and prevents null inverse keys`: независимые свойства, точный nullable тип, диагностируемый nullable inverse, литералы false/0/пустая строка. Null pullback — `infers optional explicitly declared keys through relation navigation` и `d9_binding_runtime_keeps_relation_references_direct_and_nullable_rows_present`. |
| `dimensions_spec`: selects an explicit physical source and recovers projections automatically | Автовывод снят. `h_explicit_binding_compiles_the_saved_dimension_on_request` и `h_author_scope_fixes_physical_names_and_exact_only_survives_new_properties` проверяют выбранную таблицу, переименованные физические столбцы и явный decoder. |
| `dimensions_spec`: requires a manual inverse when stored formulas lose information | `uses an explicit decoder for a stored normalization`: обязательный builder, сырые USER_ID/NORMALIZED и отсутствие повторного LOWER при чтении сохранённой колонки. |
| `dimensions_spec`: recovers a reference through an invertible non-identity metric | `recovers a nullable reference through a separately declared inverse key`: email отдельно от ключа id, nullable buyer, inverse(nil) и LEFT JOIN по сохранённым email. |
| `dimensions_spec`: uses IS NOT NULL for membership and preserves false | `uses IS NOT NULL for defined membership regardless of boolean value`. Фактические строки false/null/true проверяет `h_dimension_examples_use_explicit_bindings_and_return_dimensions` в confirmed и membership. |
| `dimensions_spec`: compiles the complete modular example including inverse joins and null-free groups | Объединён с `h_dimension_examples_use_explicit_bindings_and_return_dimensions`, который исполняет все семь сохранённых запросов, включая sales, bots и inverse. |
| `dimensions_spec`: exposes one syntax and keeps row-engine constructors internal | Объединён с `does not expose removed constructors or a compatibility entry point`, `d10_removed_map_and_anonymous_declaration_paths_are_rejected` и `records arithmetic without synchronous exchanges`. |
| `import_spec`: reuses externally declared formulas and documentation in namespace views | `reuses the same published formula through a renamed namespace view`: исходный видимый LOWER, преобразованный алиас, Bool-формула на общей области, прежнее имя недоступно. Документация и Name provenance проверяются в `expression_export_comments_are_authoritative_in_saved_inspection` и `selected_binding_provenance_uses_saved_import_alias_and_current_name_metadata`. |
| `import_spec`: keeps equivalent identity aliases usable as a row membership filter | `keeps equivalent fact aliases usable in membership filters`: два alias одного факта, объявленный String id, физический SQL WHERE. |
| `import_spec`: supports declaration imports, literal metadata, and validates import bundles | Удалены опции import у старых конструкторов и формы p:derive/p:values. Сохранённые scope/view и ошибки проверяют `d3_use_options_only_transform_metrics_and_include_is_explicit`, `d9_namespace_changes_refresh_columns_without_reexecuting_the_saved_reader`, `h_catalog_literals_attributes_and_storage_edits_use_typed_owned_bindings` и `requires explicit reexports and resolves equal-domain conflicts by renamed file imports`. |
| `inference_spec`: keeps inferred literal types in derived fields and reverse bindings | `keeps exact literal types in explicit decoder fields`: конечный тип status, вывод обеих ветвей в decoder, физический источник содержит только id. Неверный decoder type проверяет `h_requires_explicit_builder_inverse_and_a_qualified_complete_decoder`. |
| `inference_spec`: infers nominal participants through membership guards without casts | `narrows nominal participants through case membership without casts`: два номинальных подмножества в одном поле, nullable на неполном CASE, широкий тип исходного поля. |
| `inference_spec`: narrows closed codes through equality filters combined with decoder hints | `narrows one result branch of a closed code without changing the declaration`: CASE по одному точному литералу, вывод open \| Null и неизменный контракт open \| closed. Удалена подсказка semantic_subtype. |
| `money_spec`: keeps the fact domain through assigned and renamed view metrics | `keeps the fact domain through published, renamed, and hidden view metrics`: исходный Number, независимый String, renamed Number, partial nullable над union и исключение hidden имени. |
| `named_product_spec`: projects arbitrary arity and nested fields through physical recovery and nullable unions | `projects arbitrary arity and nested fields through an explicit decoder`: плоские физические колонки, трёхэлементный payload, вложенная price, nullable projection и ARRAY_CONSTRUCT в SQL. |
| `named_product_spec`: projects inherited metrics and disambiguates same-type roles in named cross joins | `disambiguates same-type roles in named cross joins`: роли buyer/seller с одним типом, явные проекции email, конфликт источников tuple, структурная компонента при совпадающем имени и CROSS JOIN с отдельными алиасами. |
| `namespaces_spec`: projects callable namespace queries and compiles union sources | `uses a namespace callable to compile explicitly classified union facts`: две базы и явный CASE, возвращаемый dimension и SQL UNION. Сохранённые метаданные и вызов после перезапуска покрывает `f1_saved_namespace_callable_reopens_and_tracks_ordinary_code`; старый inspection_registry не используется. |
| `set_union_spec`: returns a dimension and keeps its facts after hiding the visible ID | `retains the explicit identity and its parameter when the display hides ID`: overlap и параметр объявленного ключа сохраняются при скрытом id. `hidden_union_identity_still_uses_its_parameter_and_preserves_equal_labels` исполняет SQL: одна строка пересечения удаляется, два различных факта с одним label остаются. |

Приёмка в §4.2 приведена в соответствие с активными сценариями:

- B.1 — `one_of_twenty_saved_modules_executes_and_rebuilds_only_users`.
- C.6 — `c6_physical_binding_changes_sql_but_creates_no_logical_cells` и
  `changing_physical_storage_creates_zero_logical_cells_and_ordinary_names_own_gc`.
- D.9 — `d9_binding_runtime_keeps_relation_references_direct_and_nullable_rows_present`,
  `h_named_handle_survives_module_reopen_and_storage_edits_leave_logical_cells_identical`
  и `d9_sql_rejects_ambiguous_visible_columns`.
- F.1 — `f1_symbolic_set_alias_rebuilds_return_and_publication_without_consumer_lua`
  и `f1_ordinary_require_values_and_code_reexecute_the_dependent_module`.
- F.2 — `f2_named_operation_branches_narrow_exact_fields_and_keep_the_wide_union_nullable`,
  `model_code_cannot_read_inferred_types_or_semantic_proofs` и
  `construction_barriers.lua` на публичных примерах.
- F.3–4 — `saved_syntax_reaches_graph_users_and_editor_queries_with_the_current_span`.
  Независимый модуль доступен, повреждённое объявление и его потребители
  недоступны до ремонта. Старая ревизия не служит текущим ответом.
- H.1–5 — явные builder, key, view, полнота, типы, циклы, выбор источника,
  composite identity и приоритет архива покрыты в H-таблице порции 5.1.
  H.6–7 сохраняют статус 5.1 до отдельной сверки агрегированного представления
  и полного остатка прежних reverse-fixtures.

Исправление CASE оставляет пересечение доказанной области ветви и исходного
типа, когда результат ветви имеет ту же ячейку, что и receiver. Значения
других метрик по-прежнему используют свои типы. Сохранённый вывод условий
читает также литеральные ячейки, на которые ссылаются ветви CASE. Ранее
публикация CASE → COALESCE завершалась ошибкой `inference input has no metric result`.
Сохранённые результаты получают
семантическую версию 19. Запись добавлена с прежним digest, файлы
`spec/golden/` не изменены.

Точные следующие пробелы. `sdk_literal` пропускает явный `ScalarSyntax.dtype`:
публикация `tq.value(tq.Time,'2026-06-01')` отображается как String и SQL
строка без temporal cast. В `basic_literal` явный Time, переданный в сравнение
как дата, отклоняется из-за физического Lua-носителя String. Тесты
`canonicalizes typed literals without confusing their carriers` и
`checks temporal constructors and explicit casts` остаются отложенными.
Сценарий номинальной цели с `:as_type` также сохранён. Открыты
старые арена и тёплые native facade проверки,
вычисление и выполнение остальных legacy SQL fixtures. Native
Arena/Catalog/Sources/Definition, `schema` и `--warmup` в этой порции
не менялись.

В `compile_facts` для bound dimension ранее выбиралась ветка анонимного
результата. Она формировала один общий ключ группы для всех строк. В тесте
пересекающегося union это приводило к ложному конфликту двух разных id.
План с явно заданным fact domain использует декодированный id. Проверка
исполняет SQL с `identity_salt=7` и сохраняет обе строки с label=5.

Остаётся 32 статические Lua-отсрочки шага 5: builtin_dimensions 2, compiler 7,
dimensions 2, golden 1, import 1, inference 1, money 1, namespaces 1,
rust_core 5, warmup 11. Отдельно остаются три динамических golden и
одна команда SQL. Lua-раннер выполняет 110 тестов, 36 пропущены вместе с
одним тестом шага 6. Активные SQL-фикстуры dimensions и builtins проходят
все 16 проверок на актуальном debug-бинарнике.

| `typeql-dev metrics` | Gate 204 | Этот перенос |
|---|---:|---:|
| Production Rust LOC | 58 242 | 58 251 |
| Test Rust LOC | 24 393 | 24 473 |
| Lua SDK LOC | 5 937 | 5 937 |
| Статические ignore/skip | 76 | 52 |

Отдельный воспроизводимый случай частично применимой метрики: в
`f2_named_operation_branches_narrow_exact_fields_and_keep_the_wide_union_nullable`
`wide = Operation.with_namespace(ns)`, `Operation = tq.one_of{Incoming,Outgoing}`,
и `left` объявлена только на Incoming. Перед `return out` добавить
`local label=wide.left:case{{10,'cv'}}` и
`out.classification=label:coalesce('lite')`. Это допустимая обычная публикация:
`wide.left` имеет тип Number | Null, и CASE даёт две строки cv/lite
с исходными данными теста. На актуальном evaluator сохранённый `rebuild`
возвращает `inference input has no scalar result`, даже с включённой поддержкой
литеральных ячеек. Сценарий отдельный от исправленного CASE → COALESCE на
исходной базовой метрике.

Итог на совпадающем debug-бинарнике: `cargo check --tests`,
96 тестов `declarations_api`, один тест `saved_syntax`,
`golden_outputs_match_the_explicit_semantics_version`, полная Lua-проверка и
16 seeded SQL-проверок прошли. Первая попытка `saved_syntax` выбрала старый
release-бинарник. Повтор с `TYPEQL_TEST_LSP_BINARY` прошёл.

### Типизированные литералы и частичная применимость после Gate 205

- `canonicalizes typed literals without confusing their carriers` включён.
  `tq.value` записывает объявленный тип и представление. Rust проверяет их в
  ячейке литерала и канонизирует моменты UTC. Тест проверяет различие Time и
  String, эквивалентные UTC-записи и равенство целого и вещественного представлений
  одного числа. Ветка с `p:values` и чтением `engine.state(...).plan.rows`
  относится к удалённому API. Источник `tq.catalog` и обработку повторов через
  явный декодер проверяет `h_catalog_duplicates_are_preserved_until_an_explicit_grouped_decoder`.
- `checks temporal constructors and explicit casts` включён на именованных
  объявлениях. Проверяются длительности, `:literal`, доказанное расширение
  Hour до Time, сохранение null и ошибки недопустимого уточнения.
  `typed_literals_keep_their_saved_carrier_and_sql_representation` проверяет
  сохранённый тип, исходную диагностику даты и её исчезновение после исправления.
  Snowflake SQL использует timestamp и DATE без преобразования по часовому поясу
  сессии. Фикстура выполняется в SQLite и сравнивает строки для inline-литерала,
  именованной метрики и CASE.
- `preserves explicit nominal targets and their optional properties` заменён на
  `keeps optional nominal references and requires proof for a cast`. Равные
  String-идентификаторы в двух непересекающихся базах не доказывают принадлежность
  факта другой базе (семантика §4.1 и §5). Тест проверяет отказ такого `:as_type`
  и сохраняет nullable-навигацию через доказанный Cast в прямом и вложенном
  обращениях. Явное декодирование чужого ключа проверяется в
  `declared_inverse_navigates_identity_and_returns_null_for_a_missing_key`.
- В `f2_named_operation_branches_narrow_exact_fields_and_keep_the_wide_union_nullable`
  прежний симптом `inference input has no scalar result` воспроизводил guard
  частичного применения, который обращается к текущему факту dimension.
  Inference читает его завершённый тип из той же ячейки. SQL сохраняет обе строки
  `cv` и `lite` без барьера построения.

Семантическая версия 20 использует прежний digest `spec/golden/`. Добавлена
строка в `spec/semantic-goldens.json`.

| `typeql-dev metrics` | Gate 205 | Эта порция |
|---|---:|---:|
| Production Rust LOC | 58 251 | 58 294 |
| Test Rust LOC | 24 473 | 24 521 |
| Lua SDK LOC | 5 937 | 5 937 |
| Статические ignore/skip | 52 | 49 |

Остались 29 статических отсрочек шага 5: compiler 7, dimensions 2, golden 1,
import 1, money 1, namespaces 1, rust_core 5, warmup 11. Отдельно остаются
три динамических golden и команда SQL `typeql-check spec.sql_suite`.
Остаток включает native Arena/Catalog/Sources/Definition и запросы
`schema` и `--warmup`. Отсрочка nominal parent/as_type из шага 6 остаётся.

На совпадающем debug-бинарнике прошли `cargo check --tests`,
97 тестов `declarations_api`, один `saved_syntax`, проверка семантической
версии, 113 Lua-тестов (33 пропуска) и 16 SQL-проверок примеров. Адаптер SQLite
применяет общий форматтер YYYY-MM-DD для `TO_CHAR` в UTC-приведении DATE.

Gate 206 выявил, что проверка принадлежности уже декодированного номинального
факта повторно применяла проверку сырого литерала. Проверки принадлежности и
равенства используют идентичность базы декодированного факта. Переданная в
`tq.value` аннотация продолжает требовать доказательства, в том числе при
восстановлении результата модуля или вызова. Исходный Rust-тест сохранён и
дополнен отказом для сырого значения и аннотации. Lua-тест проверяет то же
различие на границе с Rust.
После исправления прошли 182 теста библиотеки core (два прежних ignore),
сохранённые сценарии типизированного SQL и частичного CASE, а также повторная
Lua-проверка (113 тестов, 33 пропуска).

## Сохранённые SQL-фикстуры шага 5, первая порция

База gate 207. Команда `typeql-check spec.sql_suite` включена в gate.
Модуль содержит независимые строки и ожидаемые результаты для SQLite.
Свежий Lua-контекст читает только входной манифест без владельца модели.
Компиляция обращается к сохранённым Names и явным views в проекте
`spec/sql_models`. Результат компиляции проходит проверку Snowflake AST
(упорядоченный WITH без вложенных WITH и derived tables) и исполняется на исходном зерне.

| Исторический сценарий | Текущая проверка |
|---|---|
| `sample.join`, `same_table`, `pullback` | Точные исходные строки, включая две строки с видимым id=1. У этих фактов разные явные ключи `row_key`. Прямой sensor остаётся ссылкой, опубликованные total/mean читаются по связи. Отдельная проверка SQL сверяет два разделяемых JOIN для join, отсутствие JOIN для same_table и два lookup по ключу без таблицы sensors для pullback. |
| `sample.shared_union`, `count`, `empty`, `flags` | Точные проверки. shared_union возвращает 3 вместо прежних 2: совпадение отображаемого id не склеивает два факта. count=6, пустой count=null, false/true/null сохранены. |
| `sample.cube`, `nested_cube` | cube сохраняет north=40, south=7, итог=47 и проверяет роли level и данные идентичности. Физический контракт повторного подсчёта групп на уровне subtotal и на детальном уровне выполняет `nested_cube_counts_seller_groups_at_the_selected_subtotal`. |
| `sample.parameter`, `sensors`, reverse-only parameter | Точные результаты 3, 4 и шесть строк score соответственно. Скалярный параметр в предикате агрегата теперь попадает в SQL metadata. Список имеет роль set и encoding json_array. Score offset существует только в используемом декодере; соседние запросы имеют пустой список параметров. Диапазоны и типизированное числовое множество проверяет `f2_saved_list_and_range_parameters_keep_their_binding_contracts`. |
| `sample.window`, `window_cube`, `window_filter`, `row_number`, `row_number_filtered`, `top`, `top_cube` | Точные строки в `saved_group_and_cube_windows_order_population_keys`, `saved_row_windows_keep_grain_under_display_and_predicate_filters` и `saved_top_ranks_summed_categories_and_labels_every_original_row`. |
| `sample.union`, `set_union.conflict`, `conflict_count` | Удалён механизм legacy assign/select, задававший двум видам одного факта разные значения исчисляемого поля. Точная дедупликация сохраняется в `overlap`, `count`, `repeated` и `nested`, row metadata не участвует в идентичности. Различные базы с одинаковым ключом сохраняются в `distinct`, `distinct_count`, `independent_count`, ветви задаются явным case. |
| `set_union.projection`, `projection_count`, `sum`, `groups`, `cube_count`, `product_count`, `empty_projection` | Точные результаты. projection и empty_projection сами сверяют кратность, включая две равные проекции amount=5. Повторные product и cube сохраняют факт и уровень. |
| `set_union.parameter_count`, `finite_count` | `hidden_union_identity_still_uses_its_parameter_and_preserves_equal_labels` проверяет ровно две строки с одинаковым label и обязательный identity_salt. Конечные каталоги выполняются в `h_builtin_examples_catalogs_and_typed_sql_keep_original_expected_rows`; точный overlap 3 строк `a,b,c` для `{a,b} ∪ {b,c}` остаётся на следующий перенос. |
| `reverse_sources`, `reverse_sources_filtered`, `reverse_sources_archive` | Те же две таблицы и все прежние точные строки, включая сгруппированные копии с nullable String/Bool, пустой ID, архивный приоритет, составной ключ и два одинаковых локальных ID из разных источников. Добавлены точные count 6, 4, 5 поверх действующих декодеров. H.7 активен. |
| H.6 | `h_aggregate_storage_retains_the_summary_but_requires_original_metrics_to_restore_rows` выполняет сумму из сохранённого представления на отдельном Summary. Декодер исходной базы с одним вымышленным id отклоняется из-за отсутствия amount. |
| `golden_spec` | Сняты три динамические и одна статическая отсрочка. `saved_relation_union_and_metric_relation_sql_are_stable_across_independent_builds` сопоставляет SQL и параметры двух независимых проектов с обратным порядком загрузки. Точные строки исполняет включённая команда. Исторические `spec/golden/*.sql` сохранены. |
| `compiler_spec` | Сняты семь статических отсрочек. Пересборка binding и точная ошибка отсутствия реализации покрыты `h_named_handle_survives_module_reopen_and_storage_edits_leave_logical_cells_identical` и `h_no_recovery_is_discovered_and_duplicate_contracts_are_rejected`; физические циклы и неподключённые источники покрыты `h_rejects_unselected_terminal_reads_and_logical_recovery_cycles`. WITH, единичный физический read, общие joins, GROUP BY, счёт исходных фактов, scalar/list metadata и параметры целевого декодера покрываются активными SQL-фикстурами. Полный терминальный CTE ещё читает `ingestion` и другие неиспользуемые поля. Декодер и итоговая проекция выбирают нужные метрики, а сужение единого терминального CTE относится к оптимизации шага 7. |
| `sample.previous_calendar_day` | Точные старые результаты `(1,null), (1,null), (2,20), (3,null), (4,null), (5,null)` ожидают сохранённую приёмку compound lookup. Простая подстановка `lag` изменила бы календарный контракт. Минимальное расширение сохранённого sample воспроизводит `no metric at`: `local day=Reading.timestamp:to_day(); local key=sensor.id:coalesce(''); local total=Reading.value:sum{by=tq.tuple{day=day,sensor=key}}; query('previous_calendar_day', Reading, {id=Reading.id,previous=total:at(tq.tuple{day=day-tq.days(1),sensor=key})})`. Импорт schema активен, объявленное время называется timestamp. Локальный составной сдвиг проверяет `keeps shifted calendar dates compatible with compound lookup keys`, сохранённый скалярный asof имеет отдельные точные строки. |
| `imports`, `money`, `products`, `normalization`, `constants`, `finite_actors` | Старые fixture-модули сохранены для следующей порции. Активные проверки импортов, nullable CASE, структур и конечных каталогов покрывают часть контракта; сверка каждой строки и вывода этих групп остаётся в инвентаре. |

Снято 8 статических и 3 динамические Lua-отсрочки. Команда выполняет
30 SQL-проверок в пяти группах. Остаётся 21 статическая отсрочка шага 5:
dimensions 2, import 1, money 1, namespaces 1, rust_core 5, warmup 11.
Отдельно остаются шесть SQL-групп и указанные выше сценарии compound lookup
и конечного overlap. Семантическая версия 20 и её дайджест сохранены.

На совпадающем debug прошли `cargo check --tests --features sql-check`,
99 тестов `declarations_api`, 113 Lua-тестов (22 пропуска), 30 SQL-проверок
и 12 тестов инструмента `typeql-dev`. Тест чтения манифеста проверяет
сохранённую правку зависимого модуля между вызовами, включая false, 0 и null.

| `typeql-dev metrics` | Gate 207 | SQL-порция |
|---|---:|---:|
| Production Rust LOC | 58 294 | 58 301 |
| Test Rust LOC | 24 521 | 24 662 |
| Lua SDK LOC | 5 937 | 5 937 |
| Ignore/skip в исходниках | 49 | 40 |

Метрика исходников считает динамическую регистрацию SQL golden как одну
строку. При выполнении она давала три пропущенных теста.

### Шаг 5. Календарный ключ, конечное объединение, константы и произведения

| Исторический сценарий | Активные SQL-проверки |
|---|---|
| `sample.previous_calendar_day` | В текущей модели сохранённый `:at` принимает составной ключ `tq.tuple{day=day-tq.days(1),sensor=key}`. Точные строки `(1,null), (1,null), (2,20), (3,null), (4,null), (5,null)` сохранены. Два наблюдения 1 января имеют разное время и дают сумму 20. В `calendar_gap` новое наблюдение датировано 4 января для того же сенсора. За 3 января результата нет, хотя 2 января есть наблюдение. SQL группирует по дню в UTC с типом DATE и применяет DATEADD с приведением к DATE внутри точного LEFT JOIN по обоим компонентам ключа. |
| `set_union.finite_count` | Две выборки конечного каталога образуют `{a,b} ∪ {b,c}`. `finite_overlap` сверяет ровно три строки `a,b,c`, включая единственный `b`. `finite_count` сверяет значение 3. |
| `constants` | Включены все пять запросов `plain`, `anchored`, `cases`, `explicit`, `assigned`. Сохранены три исходных факта, все значения полей, повторяющиеся проекции, `false`, 0, пустая строка и `null`. Публикация на исходном dimension заменяет старые `:derive`, `:assign` и `tq.result`. |
| `products` | Включены четыре исходные строки `grid` и восемь строк `nested`. Явный ключ Event даёт два факта, Bool-ключ Flag сохраняет `false`, каталог содержит метки `x,y`. Именованные компоненты дают значения прежних проекций, включая отсутствующий label и вычисленный double. |
| `imports` | Пробный сохранённый `public` показал три строки вместо двух из-за повторной физической строки A. Для точного восстановления нужен явный сгруппированный декодер. Старый тест ожидает строки VARIANT `1.0` и `"b"` для идентификаторов. Сохранённый явный `case` возвращает в SQLite число 1 и строку b. Сопоставление представлений и точная приёмка группы остаются открытыми. |

Календарный запрос проходит через действующий evaluator сохранённых формул.
Порция выполняет 41 SQL-проверку в восьми группах на семантической версии 20.
Остались четыре группы `imports`, `money`, `normalization`, `finite_actors`.


### Шаг 5. SQL-фикстуры импортов и валютных произведений

База gate 209. Команда исполняет 54 проверки в 10 группах:
`calendar_gap` 1, `constants` 5, `imports` 7, `money` 6, `products` 2,
три режима `reverse_sources` по 2, `sample` 12 и `set_union` 15.

| Сценарий | Проверка |
|---|---|
| `imports` | Все шесть исходных запросов. Две физические копии A восстанавливаются одним фактом через явную группировку по id; значения одинаковы по контракту. Public и diagnostic имеют разные точные колонки, счёт без полей равен 2, фильтр сохраняет 2/4 и 3/6, два алиаса одного Person сохраняют исходную принадлежность. Отдельная проекция двух одинаковых label проверяет кратность при скрытых ключах. |
| `money` | Все пять исходных запросов. Явные декодеры восстанавливают плоские колонки как именованные вложенные произведения, в том числе Currency, нулевую сумму, отсутствующую сумму и оба Bool. Исходные три факта сохраняются при выводе одинаковых label без id. |
| Идентификаторы Number и String | Старый SQLite golden ожидает сериализацию значения VARIANT в строку, например `1.0` и `"b"`. Сохранённый явный CASE даёт в SQLite точные логические числа 1, 2 и строки b, two. Независимая проверка inspection сверяет тип `Number \| String`, поэтому строка с цифрой не заменяет число. Адаптер и исторический SQL не менялись. |
| Две прежние Lua-отсрочки `import_spec`, `money_spec` | Новая проверка сохранённых моделей сверяет области видимости и типы, а также SQL двух независимых сборок с обратным порядком загрузки модулей. Отдельные ошибочные сборки проверяют отсутствие backend в public и невозможность восстановить Product без currency. Старые проверки auto reverse и select/view API сняты вместе с этими механизмами. |
| `normalization`, `finite_actors` | Полное покрытие блокирует применение метрики к двум разным номинальным фактам с одинаковым скалярным ключом. Исходные fixture-файлы и ожидаемые строки сохранены для исправления общего SQL lowering. |

Минимальный сценарий для сохранённого проекта `spec/sql_models` с существующим
`support.lua`:

```lua
local tq = require('typeql')
local fixture = require('support')
local schema = tq.file_namespace('schema')

local function catalog(name, properties, row)
  schema[name] = tq.dimension(tq.String)
  local dimension = schema[name]
  local view = dimension.with_namespace(schema)
  view:declare('id', tq.String, {inverse=true})
  for field, dtype in pairs(properties) do view:declare(field, dtype) end
  local source = tq.catalog{schema=view, rows={row}}
  fixture.bind(view, {source=source,namespace='sql.repro.' .. name}, function(out, raw)
    out.id = raw.id
    for field in pairs(properties) do out[field] = raw[field] end
  end)
  return dimension
end

local User = catalog('User', {}, {id='shared'})
local Bot = catalog('Bot', {bot_type=tq.String}, {id='shared',bot_type='interactive'})
local Actor = tq.one_of{User,Bot}
fixture.queries('actor_repro')('actors', Actor, {
  kind=Actor.with_namespace(schema).bot_type,
})
```

Компилируется Name `sql.actor_repro.actors` в одноимённом view. Строки двух
каталогов заданы в модуле, внешних таблиц нет. Ожидаемые строки SQLite
`[{"kind":null},{"kind":"interactive"}]`, наблюдаемые строки
`[{"kind":"interactive"},{"kind":"interactive"}]`. Дедупликация уже сохраняет
обе строки. Последующие `IN (SELECT "__value" ...)` и `LEFT JOIN` сопоставляют
только carrier id. Номинальная ветвь теряется после объединения.

Та же ошибка воспроизводится у скалярной ссылки. В перенесённой пробе
`finite_actors.references` явный discriminator выбирает inverse User или Bot.
При добавлении `{id=6,actor_id='shared',variant='user'}` и
`{id=7,actor_id='shared',variant='bot'}` ожидаются `(6,null,null)` и
`(7,'interactive','Requests')`, но получены `(6,'interactive','Requests')`
и `(7,'interactive','Requests')`. Исходные ссылки с разными ключами и
проверка отсутствующего ключа проходят. У `normalization` отдельно проходят
`kinds`, `kind_details`, `flags`, `partial_names`, `references`,
`reference_details`; запросы по объединению зависят от закрепления номинального
ключа в общем SQL lowering.

Сняты две статические отсрочки шага 5. Остаются 19: dimensions 2, namespaces 1,
rust_core 5, warmup 11. Динамических SQL-отсрочек и отсрочек команды нет.
Семантическая версия 20 и исторические эталоны сохранены.


Конфликт разных источников для одного tuple продолжает проверяться в
`disambiguates same-type roles in named cross joins`. Терминальные CTE пока
могут читать физическое поле backend, исключённое из public view. Проверка
точной проекции и недоступного имени отделена от оптимизации CTE шага 7.

| `typeql-dev metrics` | Gate 209 | Импорты и деньги |
|---|---:|---:|
| Production Rust LOC | 58 301 | 58 301 |
| Test Rust LOC | 24 662 | 24 734 |
| Lua SDK LOC | 5 937 | 5 937 |
| Ignore/skip в исходниках | 40 | 38 |

### Шаг 5. Номинальная идентичность в сохранённом SQL

Служебный ключ факта используется для проверки принадлежности и соединения с
метрикой. Тег базы следует за ветвью `one_of` и за скалярным результатом
`case` с явным `inverse`. Видимый идентификатор сохраняет представление
значения. Отсутствующий результат обратного поиска остаётся SQL `NULL`,
включая проекцию ключа. Физические привязки определяют чтения, а тег
номинального факта берётся из ключа базового объявления.
Проекция оси куба несёт этот же тег при обычной группировке над строками
куба. Тест выбранного subtotal сохраняет отдельный итог на `Unit` и
соединяет детальные агрегаты с номинальными фактами `User`.

Сохранённые SQL-группы `normalization` и `finite_actors` используют явные
декодеры, именованные схемы и конечные каталоги. Все прежние строки проверяются,
включая навигацию к описанию вида, вложенные объединения, фильтр определённости,
nullable-ссылки и конечный тип результата. Два теста в `dimensions_spec`
используют текущий API для проверки типов и проекций. Прямые сценарии
`nominal_identity` проверяют совпадающий carrier `shared` в двух базах,
фильтр `Defined`, пользовательский идентификатор и результат membership
для отсутствующей ссылки. Формулы, выведенные типы, семантическая версия 20
и байты редакторских эталонов сохранены.

### Шаг 5. Номинальные ключи групп, кубов и окон

`spec/sql_models/nominal_identity.lua` группирует три сделки по ссылке,
полученной из явного `case` и обратных ключей:

```lua
local total = Deal:count{by=reference}
local grouped = tq.defined(total)
local key = grouped:fact()
query('grouped', grouped, {id=key, total=total, kind=key.bot_type})
```

Сделки 6 и 7 дают две строки `{id='shared', total=1}`. Только у строки
`Bot/shared` есть `kind='interactive'`. Сделка 8 имеет null-ключ, не
попадает в группу и получает `null` при применении агрегата к ссылке.
Две ссылки на один `User/shared` через исходное имя и alias образуют одну
группу из двух наблюдений.

SQL сохраняет carrier для показа и использует точный ключ для группировки
и соединения. В кубе `GROUPING` отмечает присутствие роли, а служебные
проекции сохраняют теги `sql.nominal_identity.schema.User` и
`sql.nominal_identity.schema.Bot`. Проверены две детальные строки, по
две строки уровней `{buyer}` и `{seller}` и итог `{}` со счётом 2.
Ключи `buyer` и `seller` остаются двумя ролями даже у одного факта. В рейтинге
по сумме ключей `6` и `7` побеждает `Bot/shared`. В окне обе ссылки
получают позицию 1 в своих разделах.

Прежние контрольные случаи кубов, окон, рейтинга и составного календарного
ключа проходят. Файлы прежних fixtures normalization и
finite actors удалены после проверки отсутствия потребителей и переноса
всех 18 наборов строк. Семантическая версия 20 и золотые эталоны
сохранены.

Остаются 17 статических отсрочек шага 5 (namespaces 1, rust_core 5,
warmup 11). По всем шагам в Lua-наборе остаются 18 пропусков. Выполнены
82 проверки в 13 SQL-группах, включая шесть новых сценариев, и 115
Lua-тестов. Динамических SQL-отсрочек
и отсрочек команды нет.

| `typeql-dev metrics` | Gate 212 | Номинальные ключи групп |
|---|---:|---:|
| Production Rust LOC | 58 509 | 58 642 |
| Test Rust LOC | 24 734 | 24 734 |
| Lua SDK LOC | 5 937 | 5 937 |
| Ignore/skip в исходниках | 36 | 36 |

## Остаток Lua-проверок после gate 213

Закрыты прежние 17 статических Lua-отсрочек шага 5. Девять поведенческих
сценариев включены полностью, один перенесён с активной и отложенной частями,
пять объединены с точными активными проверками, два проверяли удалённый
механизм. Lua-отсрочек шага 5 нет. Точная Rust-приёмка динамического
номинального сужения остаётся в шаге 5. Все 82 сохранённых SQL-проверки
в 13 группах остаются активными.

| Файл и прежняя проверка | Решение и активное покрытие |
|---|---|
| `rust_core_spec`: constructs builtin formulas and infers public results in one Rust operation | `records borrowed methods and grouped formulas without construction barriers` сохраняет снятые с receiver методы gt/choose/sum, точные положительный и запасной литералы, CASE, GROUP BY и ноль барьеров. Число внутренних вызовов через старый Rust транспорт больше не проверяется. |
| `rust_core_spec`: records case branches without synchronous construction and preserves false, null and row sources | `keeps the row source and false and null in ordered symbolic cases` проверяет false, недостижимую ветвь, nullable и non-null поля и SQL CASE без JOIN. Фактические литералы и порядок проверяет `case_public_literals_order_defaults_and_retired_names`. Синтаксические аргументы и исходные причины проверяет `saved_constructor_errors_keep_independent_causes_and_repair`. |
| `rust_core_spec`: narrows an entire record once and reports the narrowed type in its interface | `shows the narrowed optional metric for its defined facts` проверяет один отображаемый String без Null, IS NOT NULL и сохранение исходного nullable объявления. `defined_direct_member_removes_null_but_a_self_relation_does_not` исполняет SQL для обеих форм и проверяет тип из завершённой модели. Сняты счётчики старого Lua-каталога. |
| `rust_core_spec`: computes union schemas together, including typed missing fields | Объединён с `f2_named_operation_branches_narrow_exact_fields_and_keep_the_wide_union_nullable` и `spec.sql_suite` imports/money. Проверяются числовые nullable колонки, точные строки с отсутствующей метрикой и ноль барьеров построения. Типизированное отсутствующее значение добавляет Rust; старая Lua-копия схемы и конкретная форма SQL CAST сняты. |
| `rust_core_spec`: infers builder results through the shared Rust public operation API | Объединён с `records borrowed methods and grouped formulas without construction barriers`: снятый с id метод literal даёт точное значение builder после построения. Типизированные литералы дополнительно исполняются в `typed_literals_keep_their_saved_carrier_and_sql_representation`. |
| `warmup_spec`: changes the reverse cell when an inverse declaration changes | `selected_inverse_key_changes_recovered_facts_and_invalid_key_repairs` меняет выбранный inverse id на account, сохраняя логические CellId полей, и исполняет SQL с ключами 1 и 99. Утрата обратимости диагностируется, исправление возвращает прежний SQL. Отдельная reverse cell старого фасада больше не проверяется. |
| `warmup_spec`: records derive, physical sources and reverse builders without synchronous exchanges | `records physical representations and one explicit decoder call without barriers` проверяет один вызов builder, сырой PUBLIC_ID, восстановление amount из amount_cents и ноль барьеров. Nullable ссылки и явный inverse отдельно в `d9_binding_runtime_keeps_relation_references_direct_and_nullable_rows_present` и `declared_inverse_navigates_identity_and_returns_null_for_a_missing_key`. |
| `warmup_spec`: records SDK rows, imports, grouping keys and results without synchronous exchanges | Объединён с `construction_barriers.lua` на examples.dimensions, `normalizes symbolic support to Unit and uses their defined facts`, `includes mixed tuples in either field order and displays constants on an explicit domain` и `spec.sql_suite` products/imports/set_union. Они покрывают Defined и свидетелей, ложные значения, конечные строки, кортежи, повторный union, группировки и непосредственный показ. p:values, tq.result и порядковые ключи прежнего результата сняты. |
| `warmup_spec`: resolves projected contract types before hashing and keeps unused fields out of selected data | Объединён с `d1_named_bases_are_independent_and_computed_formulas_share`, `public_projection_value_type_name_rebinding_errors_and_repair_use_saved_parent` и `does not read an unselected property through the selected source`. Проверяются точный тип и hash сохранённого выражения, перепривязка входа, отсутствие hidden в SQL и исходная ошибка его чтения. Анонимное p:derive поле и восстановление его DTO сняты. |
| `warmup_spec`: keeps inherited metrics after narrowing and prefers the more specific declarations | `declared_bot_subtype_keeps_five_inherited_and_two_specific_bindings` и активный `membership_filter_keeps_five_inherited_and_two_specific_bindings` проверяют семь колонок и точные ячейки `Bot.id` / `Bot.name` на объявленном `Bot` и после `User:filter(User:is(Bot))`. |
| `warmup_spec`: keeps conversion formats and temporal method arguments in symbolic calls | `preserves conversion arguments from symbolic calls in compiled SQL` проверяет девять выходных метрик, 1000, YYYY-MM-DD, 999.99, needle, hour и UTC после символьного построения. Ошибки unit и точные временные типы — `keeps scalar temporal formats, units and arguments` и `temporal_saved_provider_body_unit_and_type_changes_update_owned_plans_and_hover_without_consumer_lua`. |
| `warmup_spec`: retains anonymous type names and declared aliases when publishing member compositions | Снята проверка Definition DTO, восстановления id и объекта Member Composition. Анонимный nullable и точные aliases проверяют `saved_type_aliases_format_exact_nullable_and_shortest_union_covers` и `saved_type_aliases_do_not_replace_exact_subtypes_or_use_hidden_exports`; именованные поля отображаются в `h_reverse_sources_example_executes_composite_keys_nulls_filters_and_archive_priority` и `public_dimension_product_sources_and_projections_rebind_without_consumer_lua`. |
| `warmup_spec`: prefers group keys to ambiguous applicable declarations in editor catalogues | Снят старый автоматический приоритет ключа :keys и metric catalogue. Именованные роли общего ключа и явный выбор отображения проверяют `saved_cube_sql_counts_original_rows_and_keeps_equal_user_keys_in_distinct_roles` и `partial_cube_keeps_fixed_axis_and_rename_keeps_grouping_identity`; настоящую неоднозначность проверяет `d9_ambiguity_is_an_error_and_inapplicable_names_are_not_columns`. |
| `warmup_spec`: keeps a semantic error on its node and evaluates independent declarations | `saved_constructor_errors_keep_independent_causes_and_repair` проверяет точный исходный диапазон nullable inverse, сохранённый тип независимой Number метрики и её прежний CellId после исправления. |
| `warmup_spec`: keeps distinct failed calls as independent diagnostics | Тот же сохранённый тест проверяет отдельные строки для отсутствующих name/description и обе ошибки структуры CASE. Ошибка recipe сохраняется как ошибка конструктора вместо аварийного выхода всей пересборки. |
| `warmup_spec`: decodes a resolved winner with its own result alias among same-name declarations | Объединён с `selects full coverage then specificity through named receiver publications`, `d7_hover_completion_definition_and_execution_share_domain_selection` и `saved_type_aliases_choose_shortest_then_lexical_and_share_completion_context`. Победившая Name, точный тип и показываемый alias проверяются через общий reader. Lua-идентичность десериализованного типа и явный apply сняты. |
| `namespaces_spec`: instantiates one required module independently for different projects | `one_required_model_has_independent_names_and_rows_in_two_stores` исполняет один требуемый модуль в двух сохранённых проектах, проверяет отсутствие чужого Marker и SQL значения 5/2/5. Сняты p: и сравнение живых объектов Lua. |

Тип результата прямого чтения `Defined(Item.optional).optional` теперь
учитывает доказательство наличия. Точное совпадение выбранной функции и
применение к dimension сохраняют доказательство. Чтение метрики через
самоссылку `Item.parent.optional` относится к другому факту и оставляет
исходное nullable. Версия семантики 21 использует тот же digest; содержимое
golden и строгий предел 1800 ms сохранены.

## Живые нативные пути шага 5

| Точка входа и живой вызов | Целевой путь |
|---|---|
| `lua/typeql/runtime/definitions.lua::begin_request` загружает `typeql.ast` и вызывает `arena:schema`. `graph.snapshot` ещё вызывают `metric.lua::expression_key` и `compiler.lua::compile_plan`. Создание нативных метрик передаёт expression и source через `ast.prepare` и `ast.prepare_source`. `core/src/lib.rs` обрабатывает raw arena и `arena::capture/finish`. | Для деклараций оставить типизированные формулы Cells и SDK ссылки. Сохранённый SQL использует собственный request-local план из Cells/bindings. После переноса вызывающих мест убрать transport schema/get/put и persisted интернирование native expression. |
| Удалены `:ir()`, `typeql.ir` и native `ir:{expression,plan,metric}`. | Сохранённые формулы и их связи читают `typeql inspect` и Explorer через `read_model`. |
| `lua/typeql/metric.lua::restore/from_engine/adopt` использует `catalog:metric_get`, затем `ast.plan` и `ast.source_from_id`. `dimensions/core.lua::attach` записывает raw source через `catalog:source`; старые проектные и row adapters всё ещё присутствуют. Каталог в Rust владеет `Role::Plan` и `sources::Registry`. | Видимые метрики и навигация разрешаются через Name/Cell, физические реализации через явные bindings. Перенести оставшиеся raw inspection/row consumers на эти два действующих пути, затем стереть Catalog DTO и native plan ownership. |
| `lua/typeql/ast.lua::describe_source/plan/source_from_id` разыменовывает `catalog:source_get/plan_get/source_node` и передаёт source updates при native Arena вызовах. `core/src/sources.rs::Registry` адресует `Role::Source/SourceKey`; Lua source aliases ещё употребляются восстановленными metric/plan фасадами. | Сохранённый логический `Source` остаётся частью типизированного CellResult и формул декодера. Из него и bindings строить план текущего запроса. Убрать старую адресацию source id, Lua snapshots и registry после миграции raw callers. |
| `lua/typeql/runtime/declarations.lua::materialize/load_projection` используется при явных SDK `type_of`/interface чтениях, обращается к `reference_view`, raw `definition_get`, `definitions.get/get_reference`. `module_graph/executor.rs::single` дополняет raw `definition_get` временным `_record`. `Role::Definition` и нативные фасады остаются достижимы. `definitions.lua` также выполняет настоящие Lua module/callable дескрипторы, например `module_function`/storage `module_callable`. | Завершённая инспекция использует `read_model` и Name/Cell DTO ответа. Обычные Lua code descriptors и require-зависимости остаются execution metadata модулей. Убрать object restoration отдельно от исполнения кода. |
| `app/src/cli.rs::schema` запрашивает `Bridge::load`, затем Lua `r.tables`, `materialization` и `fields`. `lua/typeql/lsp/session.lua::project` и `runtime/definitions.lua::load` теперь возвращают `{project,namespaces}`; сохранённый entrypoint не поставляет старый r.tables. | Запрашивать представления физических таблиц из `storage::bindings::Contract::Representation` через Rust после lazy rebuild. Использовать canonical author selection для fields и тот же путь определения физического имени, что в SQL. Проверка supplied contracts в schema-check уже отдельна. |
| Удалён фоновый `App::lua(["--warmup"])` из `app/src/web/mod.rs::serve`. | Сохранённые SQL/inspection выполняют lazy rebuild через ModelBuilder. Явная команда `rebuild` доступна в CLI. |

Из editor golden удалены упоминания снятого метода `ir` в 267 completion
и 588 hover: builtins 102/210, dimensions 86/185, project 6/22,
reverse 56/127, schema 17/44. Позиции, число непустых ответов, остальные
поля ответов и лимит 1800 ms сохранены. Digest для редакторской
поверхности семантики 22 —
`332ad8281d64f8f7e9d4a98f0fe75b0aa2fbd3d5ab8c4646d399cfac2e87e192`.

Из кода этой порции удалён забытый
забытый helper `runtime/declarations.project_data`, который использовал
снятый тест старого reverse DTO, и мёртвый импорт в Lua-spec. Исторические
`.lua.step5` тела без runtime callers сохранены как исходные примеры миграции.

### Сохранённые воспроизведения области Bot

Использовать объявления из `app/tests/support/saved_lua_contracts.rs`,
`assert_seven_bot_columns`: User, Bot с parent=User, метрики id и name
в обеих областях. Область показа импортирует core и bots.

1. `local OnlyBots=User:filter(User:fact():is(Bot)); return OnlyBots`.
   `typeql rebuild` успешен без барьеров. Сохранённый display возвращает
   семь колонок, но id и name выбирает из core (User). Ожидаются
   Bot.id и Bot.name с полной применимостью. Остальные пять, confirmed,
   email, kind, registration_date, upper_name, выбираются на User.
   Это точная отсрочка `direct_fact_filter_keeps_five_inherited_and_two_specific_bindings`.
   Доказательство должно распознавать проверку именно идентичности исходного
   факта в наследуемом номинальном множестве. Неизвестный предикат и переход
   к другому факту по ссылке сохраняют широкий тип.
2. В том же saved entrypoint `local OnlyBots=User & Bot; return OnlyBots`
   приводит при чтении display к `cell operation set-source-virtual has no saved evaluator`.
   Вариант `core.OnlyBots=User & Bot; return core.OnlyBots` даёт ту же причину
   уже на rebuild. Целевая операция §4.2 — существующее типизированное
   пересечение множеств. Старый native `set-source-virtual` не требуется
   реализовывать вторым способом. `return Bot` проходит проверку всех семи
   победителей. Неизменённый пример `examples/dimensions/main.lua` исполняет
   прежние семь запросов, включая явные формулы показа динамического подмножества.

Дальнейшая очистка шага 5 охватывает schema через canonical bindings,
достижимые SDK inspection и raw row callers, старые фасады, хранение
нативных ролей и обработчики транспорта. Два случая области Bot описывают
отдельные воспроизведения для семантических изменений.

| `typeql-dev metrics` | Gate 213 | Этот перенос |
|---|---:|---:|
| Production Rust LOC | 58 642 | 58 661 |
| Test Rust LOC | 24 734 | 24 964 |
| Lua SDK LOC | 5 937 | 5 931 |
| Статические ignore/skip | 36 | 20 |

Совпадающие debug executables прошли `cargo check --tests`, 120 Lua-spec
(одна прежняя отсрочка шага 6), 82 SQL-проверки в 13 группах и пять
целевых проверок сохранённого Lua-контракта. Digest v21 сверен независимо.
Один намеренный локальный запуск отложенной динамической проверки подтвердил
указанную ошибку выбора. Локальный release/editor/perf gate не выполнялся.

### Удаление Lua membership и старого инспектора

| Удалённый путь | Целевой путь |
|---|---|
| `tq.membership`, `:membership`, SDK-операция `membership`, старые признаки `member_of/same_receiver` и неиспользуемый `sets:accepts_literal` | Символический предикат `x:is_not():and_(x:is(A))` с `:choose(tq.unit, nil)` выражает принадлежность. `tq.witness` выражает поддержку метрики. Проверки над значениями и типами остаются в типизированном Rust. |
| `typeql.inspection*`, `typeql.query_document`, `typeql.interaction`, `typeql.presentation`, `tq.get_matrix` и `:get_matrix()` | Сохранённые `inspect`, Explorer и LSP. `description`, `inspection`, `matrix`, `nearest`, `graph_nodes`, `lattice` больше не принимаются в `sets`. Алгоритмы графа типов и решётки вызываются из Explorer напрямую. |
| Нативный запрос `explorer` и `metrics:visible` | Explorer из `PublishedModel` и видимость при выборе деклараций в Rust. Старый `explorer:provenance` заменён имеющимися связями сохранённых Cell/Name; форматирование нативной формулы, нужное Rust reader, вызывается напрямую. |
| Остаток | `tq.type_of`, `tq.is_subtype`, `sets:contains_literal`, чтения `interface`, compile и восстановление нативных DTO ещё имеют вызывающие места. |

Имена Lua-spec `normalizes symbolic support to Unit and uses their defined facts`,
`describes a built-in interface without constructing a temporary project` и
`describes a function when unrelated lexical bindings are unavailable` перенесены
в `symbolic_support_uses_unit_and_keeps_false_as_an_observation` и
`saved_builtin_inspection_is_read_only_and_callable_aliases_keep_code_metadata`.
Сохранённые сигнатуры экспортированных Lua-функций проверяются через
типизированные module/callable дескрипторы Rust.
`d9_saved_inspection_is_the_display_path` проверяет текущий CLI и Explorer,
включая nullable столбец и отсутствие старых Lua входов.
Границы циклов проверяют `name_cycle_self_and_pair_are_original_operations_with_closed_chains_and_stable_cutoff` и
`h_rejects_unselected_terminal_reads_and_logical_recovery_cycles`.
Сохранённые ссылки и формулы покрывает
`saved_explorer_reads_logical_result_and_exact_current_name_without_bindings`.

Из editor golden удалены 369 completion записей `membership`, 115 записей
`get_matrix` и 588 hover упоминаний `membership()`. Позиции, число непустых
ответов, остальные поля и лимит 1800 ms сохранены. Digest v23 —
`746bf0ebead0855a99d38bc96eeabe458e432ccd677227c3da8efd4cff921025`.

Production Rust LOC 58 365 → 57 701, test Rust LOC 24 964 → 25 047,
Lua SDK LOC 5 893 → 5 117. Ignore/skip 20. Число файлов core с
`serde_json` 104 → 103, текстовых Lua совпадений `.request` 95 → 88,
пар operation/method из SDK 80 → 73.

Совпадающий debug прошёл три сохранённые проверки этой порции, 117 Lua-spec
с одной прежней отсрочкой и все 82 проверки SQL в 13 группах плюс 16
проверок примеров в двух группах. `cargo check --tests` для core и app
и тест digest v23 прошли. Strict editor и performance проверяет сервер.

Gate 217 обнаружил три обращения тестов к удалённым частям. Проверка слоёв
обходит действующие нижние модули. Проверка решётки вызывает алгоритм
Explorer и сохраняет рёбра A → A∪B → Any. Сохранённый тест двух метрик
`value` различает точные привязки A → B и B → A. У C нет применимого
столбца, а результат применения на A∪C сохраняет B и Null.
Строки старой матрицы для неприменимых деклараций удалены вместе с DTO.
Test Rust LOC после переноса 25 072. Digest v23 сохранён.
Совпадающий debug прошёл все 203 теста core с четырьмя прежними пропусками
и все 12 тестов D.9.

### Удаление синхронной SQL-компиляции из Lua

SQL для сохранённых dimension строят CLI, Explorer и `typeql-check` из
типизированного плана и выбранных bindings. Удалены `tq.compile`,
`tq.compile_sql`, `tq.parameters`, `typeql.compiler` и четыре запроса
`compile`: без метода, `dimension`, `quote` и `qualified`.
Удалены `typeql.graph`, синхронный `tq.is_group_key` и его запросы
`expressions:key`, `metrics:group_dimension`; вместе с ними сняты
неиспользуемые `expressions:row_formula`, `grouping` и `sets:group_branches`.
Типизированные ключи, куб и рейтинг категорий по `SUM(by)` продолжают работать
в сохранённом планировщике.

| Прежние проверки | Куда перенесены |
|---|---|
| `dimension_sql_fixtures`, SQL-проверка примеров из `examples/dimensions/verify.lua` | `typeql-check spec.dimension_sql_fixtures`: те же 16 запросов, таблицы, строки и независимые ожидания. `h_builtin_examples_catalogs_and_typed_sql_keep_original_expected_rows` читает те же данные без текстовой подмены Lua. Типы временных операций, пересечений и литералов проверяют `builtin_dimensions_spec` и сохранённая инспекция. |
| `core_spec` и `named_product_spec` | `spec.compile_sql_fixtures`: базовые колонки, вложенный агрегат, выбранный binding и его ошибка, nullable поля декодера, отдельные роли CROSS JOIN и ошибка непривязанного продукта. |
| `compiler_spec` и `unit_cube_spec` | `subtotals`, `partial`, `full`, `ordinary_total`: SQL и flags, разные схемы полного и частичного кубов, nullable оси и метрики, CubeLevel и Unit. Ошибка аргумента cube остаётся в Lua. |
| `import_spec`, `dimensions_spec`, `namespaces_spec` | Сохранённые представления с rename/only, ветви union, фильтры, навигация по inverse, явная классификация и callable. |
| `builtin_dimensions_spec`, `constants_spec`, `inference_spec` | Сохранённые SQL для литерала DateTime, календарных сдвигов, кортежей с константами и точных литералов декодера. Семантические проверки в Lua сохранены. |
| `rust_core_spec`, `warmup_spec`, `set_union_spec` | Точные колонки и nullability CASE/Defined, `_runtime` как данные, GROUP BY, Snowflake quoting, явное восстановление, аргументы преобразований, `:identity_salt` через настоящее binding и SQLite. Проверки построения остаются в Lua. |
| Raw Rust SQL-запросы | Пустой куб с шестью агрегатами исполняется из сохранённой модели. Arena closure и защита SQL lowering от циклической формулы проверяются напрямую в Rust. FALSE и NULL исполняются в сохранённом CASE. |

`ast` и `model_reference` ещё нужны нативным фасадам:
`runtime/definitions.lua::begin_request` запускает `arena:schema`;
`metric.lua::new_metric` вызывает `ast.prepare` / `ast.prepare_source`
перед `metric_create`; `metric.from_engine` восстанавливает plan и
логическую базу, `metric.lua::ensure_metric` разрешает ожидаемый тип.
`dimensions/core.lua` использует `refs.restore` при восстановлении и
`refs.type_of` при поиске идентичности физической строки. Raw capture и
restore остаются для следующей порции нативных входов.

В editor golden удалены только completion-записи `compile` (116),
`compile_sql` (116), `parameters` (121) и `is_group_key` (115).
Обновлён текущий digest v24 —
`7df5dc66b227c9f7068518c6303708d9ec0efd3cae5919a2b6d0b75207def8e9`.

Production Rust LOC 57 470 → 57 305, test Rust LOC 25 196 → 25 212,
Lua SDK LOC 5 086 → 4 928. Ignore/skip 20. JSON используется в тех же
102 файлах core через остающиеся обработчики. В SDK 87 → 78 вызовов
`.request`, 71 → 63 уникальных пар operation/method.

Сохранённые SQL-наборы: 82 проверки в 13 группах, 16 запросов примеров
в двух группах, 38 дополнительных проверок из бывших Lua-тестов в одной
группе. Из последних 33 сравнивают исполненные строки, две проверяют
ошибки компиляции, три проверяют форму плана и инспекцию.
111 Lua-spec и одна прежняя отсрочка шага 6. Шесть Lua-тестов с
перенесёнными проверками полностью сняты с регистрации Lua.

### Удаление синхронной инспекции типов из Lua

Удалены публичные `tq.type_of`, `tq.is_subtype`, методы `:returns()`,
`:is_subset()`, запросы `sets:subtype` и `sets:contains_literal`.
Символьные фасады не материализуют вычисленный тип при чтении поля
`type`. `tq.returns(...)` сохраняет роль аннотации.

| Прежние проверки | Действующий путь |
|---|---|
| `builtin_dimensions_spec` | `saved_type_inspection_preserves_temporal_precision_and_nullable_windows`: точные типы арифметики и преобразований, casts, окна, top, nullable и агрегаты. Типы ключей календарного lookup проверяет `saved_identity_lookups_aggregate_results_and_inverse_references_keep_exact_returns`. Включение и пересечение календарей проверяет Rust `calendar_inclusion_preserves_coarser_precision_and_overlap`. Диагностики конструктора остаются активны. |
| `inference_spec`, `nil_spec`, `logical_checks_spec` | `saved_types_follow_guards_and_keep_the_exact_falsy_and_null_branches`, `saved_membership_types_are_total_and_nominal_branches_keep_their_carriers`: точные singleton, Null, narrowing и неизменное объявление, закрытые case, порядок и пропуски аргументов. `case_public_literals_order_defaults_and_retired_names` инспектирует тело сохранённой метрики. Конечные значения decoder дополнительно проверяет SQL fixture `decoder`. |
| `core_spec`, `constants_spec`, `named_product_spec`, `unit_cube_spec`, `warmup_spec` | `saved_product_roles_constants_and_nested_projection_types_are_exact`, `saved_identity_lookups_aggregate_results_and_inverse_references_keep_exact_returns`: exact tuple/product, roles, nested projection, Unit, 80 выражений в одном построении, aggregate count и тип поля ссылки. SQL fixtures продолжают проверять explicit decoder и same-type CROSS JOIN. Lua сохраняет диагностики и утверждения о транспорте. |
| `dimensions_spec`, `set_union_spec` | Rust `inclusion_distinguishes_nominal_carriers_and_product_roles`, `metric_union_uses_defined_input_facts_and_keeps_falsy_values`, `literal_membership_is_total_and_keeps_false_zero_empty_string_and_nominal_facts`: включение, дополнение, различие ролей и Empty, Null и точное членство. Сохранённые `case`, `projection`, `application` и SQL проверяют классификацию, навигацию и выбор ветви. |
| `domain_selection_spec`, `import_spec`, `money_spec`, `namespaces_spec`, `rust_core_spec` | `saved_scope_selection_keeps_broad_specific_partial_and_renamed_results`, `a_helper_uses_its_definition_file_scope_including_tail_returns` и D.5–D.9: точные результаты выбора, попадание в нужную область и область файла. `saved_membership_types_are_total_and_nominal_branches_keep_their_carriers` сохраняет типы borrowed methods. SQL fixture `runtime_column` проверяет `_runtime` как число. Ambiguity и другие ошибки остаются активными. |
| Отсутствие API и доступ к результатам после построения | `model_code_cannot_read_inferred_types_or_semantic_proofs`, `saved_builtin_inspection_is_read_only_and_callable_aliases_keep_code_metadata` и `d9_saved_inspection_is_the_display_path`. Точный `CellResult` читается из завершённой модели. |

Raw restore требуется `runtime/declarations.lua::interface`,
`dimensions/core.lua::unwrap/backing/read_fields` и
`metric.lua::symbol/native_metric`. Они ещё вызывают
`materialize/load_projection`, `reference_view`, `resolve`,
`definitions.get/get_reference` и `definition_get`; storage читает
`Role::Definition`. `runtime/cli_request.lua::schema` использует
`storage_fields` и raw metadata для conformance. `begin_request`
загружает `ast` и `arena:schema`, `new_metric` вызывает
`ast.prepare/prepare_source` и `metric_create`. `native_metric`
восстанавливает `catalog:metric_get`, `ast.plan/source_from_id/ref`,
`model_reference.restore/resolve` сохраняют нужную raw-связь типа и
native plan. `sets:identity_reference` сохраняет Rust caller Explorer.

Editor goldens теряют 117 completion-записей `type_of`, 115
`is_subtype`, 253 метода `returns` и 588 упоминаний `returns()`
в hover. Все 6 626 запросов пяти снимков совпадают с gate 222 после
этих удалений. Число непустых hover/completion: dimensions 336/1044,
reverse 194/612, builtins 358/1235. Конструктор `tq.returns`
и прежние baseline-версии сохранены. Текущий digest v24 —
`60934f14b386753c53f8da7231edd3ca1e803757c72c3359b4521ac9bb0d094b`.

Из 111 активных Lua-тестов осталось 82, прежняя отсрочка шага 6
сохранена. Проверки типов исполняются в Rust на опубликованных
CellResult и типизированных ядрах. Все 136 SQL-проверок в 16 группах
сохранили свои SQL fixtures и ожидаемые строки.

Production Rust LOC 57 305 → 57 293, test Rust LOC 25 212 → 25 848,
Lua SDK LOC 4 928 → 4 788. Rust-тесты добавляют сохранённые модели и
точные ожидаемые типы вместо вызовов из Lua-spec. Ignore/skip 20.
JSON используется в тех же 102 файлах core, где остаются другие
обработчики. В SDK 78 → 75 вызовов `.request` и 63 → 59 пар
operation/method: ушли `subtype`, `contains_literal`, `accessible`
и `identity_reference` со стороны SDK. `accessible` сохраняют
нативный каталог и Rust-проверка доступных проекций.

### Удаление синхронного интерфейса и raw schema

Удалены методы Lua `:interface()`, `:metrics()`, `:storage_fields()`,
`:members()`, `:operations()`, `:descriptions()` и read-only
`tq.source_of`. Удалены восстановление объектов из Definition в Lua,
кэш проекций, `module_graph:{interface,reference_view,resolve,file_entries,namespace_catalog,editor_candidates}`,
`storage:definition_get`, `sets:display_form`, `row_members`,
`group_projection`, wire-операция `operations` и Lua-команда `fields`.
Определения Lua-функций по-прежнему загружаются через module/callable metadata.
Редактор вызывает сохранённый Rust selector напрямую. Синхронная ветка
`set_source(query=true)` снята; символьный `set_source` остаётся.

`typeql schema` читает сохранённые табличные представления
`Contract::Representation` и канонический набор выбранных полей автора.
Сохраняются имена столбцов после импорта, типы, nullable, уникальность,
признак ignored и документация выбранного объявления. Конечные каталоги и
контракты восстановления не дают отдельных строк таблиц. `schema-check`
сопоставляет переданные Lua/JSON и JSON-файлы в Rust; удалены SDK-модуль
`typeql.conformance` и wire `conformance:{primitive_type,compare}`.
Схема описывает существующий физический контракт. Для частично применимой
метрики сохранённый `lookup-read` в прежнем `core/src/semantic_plan/saved/declarations.rs`
хранил Cell объявления. Реализация физического столбца в
`core/src/semantic_plan/saved/implementation.rs` читала его результат.
Например, допускающая null проекция `User.bot_only` с ненулевой декларацией
на `Bot` всё ещё имеет исходный тип объявления в контракте физического
столбца. Уточнение этого контракта вместе с SQL остаётся отдельной задачей.

Проверку списка операций перенесли в
`saved_builtin_inspection_is_read_only_and_callable_aliases_keep_code_metadata`.
`saved_visible_type_aliases_choose_shortest_then_lexical_and_share_completion_context`
проверяет разные позиции имён одного Cell. Точные объединения, nullable
и роли проверяют `saved_type_aliases_format_exact_nullable_and_shortest_union_covers`
и `saved_product_roles_constants_and_nested_projection_types_are_exact`.
`selected_binding_provenance_uses_saved_import_alias_and_current_name_metadata`
проверяет происхождение выбранной метрики. Lua-тесты проверяют построение,
видимость, ошибки и ноль дополнительных обменов. Проверки data-transport
сохраняют снимок, глубину, JSON-маркеры, rollback и ограничение кадра на
действующем Arena transport. `schema_reads_only_saved_table_bindings_in_the_authors_view`
проверяет ленивую пересборку и преобразованные колонки, а
`schema_check_compares_supplied_lua_and_json_contracts` сохраняет сценарии
соответствия и трёх диагностик прежнего `conformance_spec`.

Совпадающий debug прошёл 22 целевых app-теста, включая schema, inspect,
Explorer, обратные источники, `:top()` и границы транспорта. Все 82
активных Lua-spec прошли, прежняя отсрочка шага 6 сохранена. Сохранены
136 SQL-проверок в 16 группах. Core unit — 187 успешных и две прежние
отсрочки; проверка semantic digest прошла.

Из пяти editor golden удалено 1 589 completion-записей и 3 528
упоминаний функций в hover. Остальные поля и все 6 626 позиций
совпадают с исходными снимками. Число непустых hover/completion
dimensions 336/1044, builtins 358/1234, reverse 194/611.
Две completion-позиции возвращают пустой список после снятия
единственного подходившего метода. Порог 1800 ms и минимумы покрытия
сохранены. Текущий digest v24 —
`f93976f566824a02efdc4734adef1b406290a0b51c27f69e7ebf8b941d4049f0`.

Production Rust LOC 57 293 → 56 812, test Rust LOC 25 848 → 25 921,
Lua SDK LOC 4 788 → 3 730, static ignore/skip 20 → 20. Файлов core
с `serde_json` 102 → 101 после удаления raw каталога.
В SDK 75 → 54 вызова `.request` с учётом трёх вызовов через pcall.
Повторяемый подсчёт литеральных присваиваний operation/method даёт
49 → 38; прежние 59 включали ручное разрешение обёрток.
Среди снятых вызовов через обёртки — `sets:display_form` и
`sets:storage`; снят и `row_members` без отдельного поля method.

Gate 224 обнаружил преждевременную отправку Scope при первом вызове
агрегата с таблицей аргументов. Ленивый `require('typeql.fields')`
регистрировал чтение файла SDK и отправлял очередь деклараций до последнего
`tq.use('out')` потребителя. Незавершённая область дала 33 временные
ячейки, собранные до commit. После загрузки этого модуля до начала
построения холодная сборка снова создаёт 87 ячеек вместо 120. Число
записей (703), удалений (0) и четыре точных инкрементальных результата
сохранились. Тест и семантика счётчиков сохранены.

Остаток нативных путей:
- `runtime/definitions.lua::begin_request` загружает `typeql.ast`,
  который вызывает `arena:schema`; `metric.lua::new_metric` использует
  `ast.prepare/prepare_source` и `metric_create`, включая активные
  тесты черновиков и обновлений источников.
- `ast.ref` и декодирование дочерних источников используют
  `arena:get`, `catalog:{plan_get,source_node,metric_get}` и
  `metric.from_engine/restore`. Запрос `catalog:metric_get` остаётся
  также в Rust `read_model::describe` для нативного фасада.
- `Role::Definition` остаётся для внутренних Rust-фасадов. Wire
  `definition_put` обслуживает тест ошибки записи; прежние отложенные
  storage fixtures ещё записывают тестовые Definition.
- `namespace_exports` и `cell_identity` обслуживают отдельные проверки
  происхождения экспорта и идентичности. Rust Explorer сохраняет
  `sets:identity_reference`. Доказательство области фильтра по факту
  и сохранённое пересечение dimension остаются за пределами этой порции.

### Удаление нативного конструирования

Lua отправляет декларации, операции и факты области в прежнем порядке.
Возвращённые значения и аргументы используют адрес Name или Cell.
Типизированные операции, выбор имён и вызовы работают на `CellResult`.
Rust строит SQL-граф из этих ячеек и явных привязок. Индексы выражений и
планов живут внутри одной компиляции SQL. Сохранённые метаданные обычного
Lua-кода и memo результатов остаются в `modules` и `calls`.

Удалены `typeql.ast`, `typeql.metric`, `typeql.model_reference`, eager
`arena:schema`, сырой `metric_create`, Arena/Catalog/Sources, numeric
`Definition`, `native_view.rs`, `CoreContext.views` и все четыре таблицы
`objects*`, существовавшие в схеме 48. Убраны wire `arena`, `catalog`,
`metric_create`, `expressions`, `metrics`, `dependencies`, `finite`,
`temporal`, `storage:{scope,definition_put,definitions_put,audit}`,
`sets:identity_reference` и `NameFact::{MetricView,SetSource}`.
Устаревшие ветви закрытого SQL-графа с глобальными индексами удалены,
обычный SQL AST и `MetricPlan` остались. `bind_export` и чтение редактора
берут Lua-функции из их `CallableKey`/`CallableCode`.

| Проверки прежнего пути | Решение |
|---|---|
| `invalidates semantic-ID transport replies when a runtime source is rebound`, `sends one metric draft with parent IDs and lets Rust inherit state`, `sends source declarations once and refreshes unversioned child mutations and conflicting handles`, `refreshes source snapshots between metadata reads and cleans up failed reads`, `confirms source updates only after a successful metric response` | Удалены проверки изменяемых runtime source и передачи parent IDs. Удалён `child_inherits_nullable_and_unused_metadata_from_immutable_parents`, проверявший неиспользуемый механизм наследования метаданных. План получает nullable из семантики результата. Неизменяемый результат и обновление имени проверяют `saved_types_follow_guards_and_keep_the_exact_falsy_and_null_branches`, `changing_realization_does_not_invalidate_a_logical_member` и приёмка сохранённых физических привязок. |
| Lua `snapshots formula packets…`, `grows the Lua stack…`, `keeps false, Null, empty arrays and transport errors distinct`, `embedded_lua` | Действующий транспорт module save/get, syntax state и callable metadata. Сохранены снимок Lua-таблицы, глубина более 100 элементов wire, JSON-маркеры и отказ от циклических, разреженных, смешанных и нечисловых значений. |
| `failed_write_is_reported_at_its_boundary_and_rolls_back_the_callback`, `oversized_reply_returns_an_error_instead_of_holding_the_session` | Проверяют rollback Names после сбоя записи модуля и предел ответа на действующем `syntax_state`. |
| `arena_transform_tests`, `engine_epoch`, старые `pullback_transforms_only_the_selected_domain_fields`, `rebase_preserves_a_renamed_projection_by_formula_identity`, native view и Explorer formula snapshot | Удалены паритет двух сериализаторов, метрики обхода Arena, runtime aliases и печать Arena-формулы. Проекции, изоляция выборок и pullback проверяются `saved/tests/{application,projection,aggregate}` и SQL-проверками `products`, `imports`, `reverse_sources`. |
| `conditional_construction_dtos_keep_owned_member_contracts_and_literal_fallbacks`, `independent_runs_and_positions_preserve_cell_identity`, `cold_product_construction_publishes_owned_cells_and_survives_view_reset` | Сохранены проверки по CellId, Name и типизированным планам. |
| `ready_rows_use_read_transactions_and_writes_upgrade_only_when_needed`, `rollback_removes_rows_formulas_names_users_and_refcounts`, `changed_code_refreshes_policy_and_an_incompatible_engine_resets_the_cache`, `unrelated_added_modules_preserve_results_but_observed_mid_command_edits_cannot_publish` | Утверждения о готовой модели и rollback перенесены на Cells. Тесты внутренних кодеков `ObjectMap`, native handle, build stamps и read-only audit удалены. Размеры 2k/20k и порог 20% сохранены, staging использует таблицу `files`. |
| `module_output_cutoff_preserves_consumers_but_changed_output_does_not`, `retargeting_a_file_link_invalidates_the_logical_file_dependency`, `byte_reads_of_lua_files_do_not_use_the_source_semantic_fingerprint` | Первые две отсрочки тестировали снятый `module_put`/native cache. Смена обычных входов выполняет модуль и его Lua-потребителей в `f1_ordinary_byte_input_reexecutes_its_module_and_scalar_consumer`. Последняя проверка перенесена на сохраняемые метаданные исполнения и активна. |

На границе `dimensions/set.lua::{prepare,decode,from_key,request}`
и `set_requests::evaluate` обслуживают внутреннюю инспекцию форм и обычное
равенство фактов вне построения. `storage:type_node` регистрирует ключи
объявленных типов. `runtime/definitions.lua` и `lsp/session.lua` передают
наблюдения файлов, Lua-вызовы и module metadata. Отдельный `allocate`
остался для проверок сессии, rollback и allocator smoke, его идентификатор
не принимает ни одно объявление. Остаются JSON-рецепты в `CellFormula`,
`TypeWire` и служебные Scope/Composition/Namespace. Контракт частично
применимой колонки в физическом представлении остаётся отдельной задачей.

Холодный агрегатный сценарий создаёт и сохраняет ровно 87 ячеек. Число записей
уменьшилось с 703 до 633. Удалены 20 в objects, 34 в objects.by_role_key, по четыре
в objects.by_formula и objects.formula_key, четыре записи файлов удалённых
Lua-модулей, по две записи бывших позиций native-объявлений в regions и
regions.by_file. Сохранённые имена, индексы пользователей, ячейки и области
дают прежние счётчики. Четыре правки дают 381/501/416/416 записей вместо
383/503/418/418. Каждая правка теряет ровно две записи objects. Тест проверяет
полные новые таблицы, прежние 29/39/30/31 созданных и 29/35/30/30 удалённых
ячеек и ноль семантических барьеров. Старый разрыв 120/87 не возвращается.

Временной сценарий сохраняет 88 ячеек на холодном запуске. Число записей
уменьшилось с 679 до 639 после удаления native-объектов, их индексов и служебных
наблюдений. Пять правок заменяют прежние ячейки без Lua потребителя и без
барьеров: 257/102/108/108/311 записей вместо 258/103/109/109/312. В каждой правке
исчезла одна запись в objects.

Перенесённая проверка внешних входов различает `io.open` и `loadfile` одного
и того же файла. В метаданных исполнения Lua код записывается и проверяется
по значимым токенам. Буфер, открытый как данные, учитывает все байты.

В Rust остаются три перехода через прежний формат `TypeWire`:

- `module_graph/references.rs::project_type` понижает объявленные формы для
  привязок и аргументов. Перевести вызывающие места на `Type` и `CellId`.
- `module_graph/cell_facades.rs::storage` передаёт объявленный ключ через
  `set_requests::evaluate` для проверки представления родителя. Заменить
  прямой типизированной проверкой вида хранения.
- `module_graph/formulas/members.rs::has_method` читает `temporal_info` через
  `set_requests` и передаёт JSON в `operations::evaluate`. Использовать
  типизированную информацию `temporal::info` и общий реестр методов.

`dimensions/set.lua::syntax` сериализует только объявленную форму. Разбор
shape DTO и `dimensions/set.lua::{prepare,decode,from_key,request}` нужны
проверкам инспекции и фактам. `module_graph::namespace_object` и `sets:fact_equal`
используются через обёртки с переменным методом. Вызовы `file_bytes` и
`lua_code_file` передают наблюдения Rust-хоста; `storage:module_callable` и
`exported_call_*` обслуживают дескрипторы и память обычных Lua-вызовов.

### Удаление синхронных чтений из SDK

SDK передаёт встроенные типы, литералы, уточнения и операции над множествами как
синтаксис объявления. Rust создаёт те же структурные Cells через `Type`.
Ссылки на namespace object содержат `NameKey`. Отсутствующее имя проверяется
при разрешении ссылки в Rust. Lua сохраняет синтаксическую форму аргумента
`tq.returns`, включая `nil`. Сравнение фактов переносится в операции TypeQL,
а представление, каталог, литералы и методы используют общие типизированные
правила. ABI SDK 5 → 6. Кодирование сохранённых ячеек и схема 49 сохраняются.

Удалены обработчики `sets` целиком, `storage:type_node` и
`module_graph:{cell_identity,namespace_exports,namespace_names,namespace_object}`.
Удалены Lua-декодирование наборов, `__eq` для фактов и перечисление namespace
через `pairs`. Остался `storage:namespace_callable` для обычной Lua-функции.
Он возвращает только `CallableKey` или отсутствие callable, учитывает зависимость
от исходной функции и сохраняет код и вызовы через `modules` и `calls`.
Список имён остаётся у сохранённого Rust-редактора. Проверка `f1_ordinary_byte_input_reexecutes_its_module_and_scalar_consumer` запускает оба способа чтения. Прямой `loadfile` учитывает
смысловые токены, `io.open` и `io.lines` учитывают байты.

| Проверки прежнего пути | Решение |
|---|---|
| `rust_core_spec`: `reads the storage kind from the supplied type` | `storage_representation_does_not_create_semantic_inheritance` и `nullable_storage_keeps_the_declared_scalar_kind` проверяют разделение типа и представления. |
| `rust_core_spec`: `returns union shapes for the requesting caller`, `dimensions_spec`: `keeps inferred classification nodes available while decoding native responses` | Удалены пакеты known/nodes и проверка удержания объектов декодером. Сохранённые nullable, точные варианты и поля произведений проверяют `saved_type_aliases_format_exact_nullable_and_shortest_union_covers` и `saved_product_roles_constants_and_nested_projection_types_are_exact`. |
| `rust_core_spec`: `gives a type alias a distinct name without changing its semantic type`, `warmup_spec`: `retains caller-local display aliases for the same static type` | Сохранённые имена и исходные позиции проверяет `saved_visible_type_aliases_choose_shortest_then_lexical_and_share_completion_context`. |
| `warmup_spec`: `reads composite type exports without publishing new cells` | `saved_namespace_objects_share_structural_cells_without_a_lua_catalog_read` сравнивает Cells двух записей, проверяет точное ребро Name и повторное чтение. |
| `warmup_spec`: `reuses known Lua types and decodes new nodes after the owner map was collected` | Удалена проверка Lua-кэша и идентичности декодированных Lua-объектов. Каноническую идентичность формул проверяет `independent_runs_and_positions_preserve_cell_identity`. |
| `warmup_spec`: `reads positive and negative product field paths without a local result cache` | `product_roles_project_without_establishing_inclusion` сохраняет положительный и отрицательный путь, перестановку и непересечение ролей. Счётчики удалённого Lua-кэша сняты. |
| Оставшиеся утверждения `semantic_id`, `S.equal/disjoint/is_empty`, `==` для фактов, `pairs(namespace)` и `absent == nil` | `omitted_nil_and_falsy_arguments_preserve_saved_expression_identity` сверяет Cell тела при опущенных и явных nil и тип аннотации. `saved_namespace_objects_share_structural_cells_without_a_lua_catalog_read` проверяет алиасы, номинальные типы и объединение. `literal_membership_is_total_and_keeps_false_zero_empty_string_and_nominal_facts` проверяет UTC, разные носители, точные числа и перекрывающиеся календарные границы. Lua сохраняет проверки конструктора, ошибок декларации и обычных callable-алиасов. |
| Rust `typed_set_declarations_accept_both_object_key_orders`, `cold_nominal_and_refined_types_keep_canonical_declaration_names` и `core/tests/semantics.rs` | Удалён старый формат объявления type_node и путь `refine_metrics`. Номинальные имена проверяются по точной записи Name/Cell. Типизированные `nullable_carriers_and_literal_identities_are_canonical` и `product_roles_project_without_establishing_inclusion` сохраняют проекции, Null, отсутствие правого операнда и точность больших целых. Вывод типа после ветвления проверяет `saved_types_follow_guards_and_keep_the_exact_falsy_and_null_branches`. Ошибка записи проверяется через опубликованную Rust-модель после rollback. |

SDK оставляет 22 литеральные пары operation/method:

- `module_graph:{append,module_failure,names_begin,names_finish}`.
- `storage:{exported_call_cancel,exported_call_finish,exported_call_start,file,input_versions,module_callable,module_get,module_require,module_save,module_work,namespace_callable,runtime_source,stats,syntax_state}`.
- `transport:{factory_executing,factory_finished,module_executing,module_finished}`.

Rust-хост передаёт `storage:{environment,file_bytes,lua_code_file}` через
перехват обычных входов. Выбор метода наблюдения зависит от операции Lua
`io.open/lines` или `loadfile/dofile`. Отдельные сообщения жизненного цикла
передают начало, завершение и откат транзакции. Тестовый интерфейс
`module_graph:{check,diagnostics,validate}` проверяет диагностику объявлений,
`allocate` проверяет сеансы и rollback. SDK эти методы не вызывает.

После этой порции внутри Rust оставался `TypeWire` в `explorer/{mod,graph}.rs`, сериализация ключей
в `read_model.rs` и `type_presentation.rs`, декодирование вложенного
`$typeql_fact` в `membership::{contains,accepts}`. Вырезаны
`Graph::project_type`, `cell_facades::storage`, `Metadata::semantics`,
JSON-диспетчер методов и общий разбор адресов запросов. На тот момент оставались типизация
рецептов CellFormula и переход на типизированное представление литералов,
доказательство области фильтра по факту и сохранённое пересечение dimension.

Из hover удалено 36 упоминаний неподдерживаемого
`semantic_subtype()` (builtins 12, dimensions 10, reverse 13, schema 1).
Completion-записей с этим именем не было. Позиции, прочие значения и порог 1800 ms
сохраняются. Непустые hover/completion dimensions 336/1044, reverse 194/611,
builtins 358/1234. Исторический v24
`f93976f566824a02efdc4734adef1b406290a0b51c27f69e7ebf8b941d4049f0`;
текущий v24 `c09cf35630c04c452834f3e1dad489f6850e77aacc8efe3d4bffeea5095a26eb`.

Production Rust LOC 47 751 → 46 695, test Rust LOC 24 082 → 24 075,
Lua SDK LOC 2 783 → 2 546, ignore/skip 17 → 17. Файлов с `serde_json` в
`core/src` 73 → 68, вызовов SDK `.request` 32 → 19 и литеральных пар
26 → 22. Сохранены 69 активных Lua-spec и исходная отсрочка шага 6.
153 core unit прошли, одна прежняя отсрочка сохранена, digest проверен.
Debug-приёмка сохранила точные холодные и инкрементальные счётчики агрегатов
и времени, исходное написание `Declared at`, сохранённые SQL-привязки и
поведение `loadfile` и чтения байтов одного Lua-файла.
Все 136 SQL-проверок в 16 группах прошли. Шесть проверок сборки примеров
и куба дали 0 construction barriers.

### Типизированные рецепты ячеек

`cells.formulas` в схеме 50 хранит типизированную операцию с параметрами и
упорядоченные входы. Сохранённый рецепт больше не содержит строкового
классификатора операции и универсального JSON-поля. При несовместимости
действует обычное пересоздание производного кэша. Идентичность ячейки
по-прежнему определяется операцией, семантическими параметрами и входами.
Позиции хранятся отдельно, а хеш типа считается по нормализованному типу.

В этом проходе удалены ветви декодирования JSON из обработки выбора метрики,
проверки циклов, семейства объявлений, агрегации, окон, `:top`, применения,
продуктов и проверок принадлежности. Теги Lua, арифметические операторы и
ключи таблиц аргументов декодируются на границе. Диагностики используют
типизированные причины для дубликатов, несовместимых семейств и неверных
литералов. Устаревшие метки Lua-фасадов и неиспользуемые формы вложенных
аргументов удалены из объявления. Рекурсивные тестовые фикстуры теперь
создают те же типизированные операции в исходных тестах.
`consumed_declaration_packets_reject_unknown_fields` проверяет строгую
десериализацию используемых структур SDK и литерала.

`read_model/cell_formula.rs` сохраняет контракт Explorer и `typeql/inspect`
для имён операций, входов, литералов и текста ошибки. Это одностороннее
представление на выходе. Оставшиеся JSON-значения в типах и SQL-планах
используются для листьев-литералов. Имена SQL-функций и префиксы в
`operations::call_signature` обслуживают описание методов редактора.
Извлечение контекста ошибки Lua в `module_graph/executor.rs` форматирует
диагностику. Выбор операции сохранённой ячейки завершается до этих этапов.

После порции типизированных рецептов оставались обращения к `TypeWire`:

- `explorer/mod.rs::evaluate` вызывает `explorer/graph.rs::graph_nodes`
  и `lattice` для склейки топологии и сравнения типов.
- `read_model.rs::TypePresentation::describe_type` и
  `type_presentation::{wire_type,default_name}` используют
  `semantic_plan/types.rs::Type::wire_key` для ключей и имён в интерфейсе.
- `membership::{contains,accepts}` декодируют тип вложенного
  `$typeql_fact` при проверке литерала.

SDK сохраняет 19 мест запросов и 22 литеральные пары operation/method.
Список пар приведён в разделе «Удаление синхронных чтений из SDK».

При смене ключа в сценарии агрегатов кодирование изменило digest ячеек,
которым упорядочена очередь `Work::ready`. Три независимых запуска дали
`new_cells` 36 вместо 39. Счётчик учитывает вызовы `cell_put` для временных
формул до свёртывания транзакции. Из 70 изменений таблицы `cells.formulas`
35 удаляют старые формулы и 35 записывают новые. Временных созданий стало
одно вместо четырёх. Сохранены точные 501 запись, 35 удалений, разбивка
по таблицам и ноль барьеров. Все счётчики временных сценариев сохранены.

Rust production LOC 46 695 → 47 412, Rust test LOC 24 075 → 23 892,
Lua SDK LOC 2 546 → 2 539, ignore/skip 17 → 17. Рост рабочего Rust приходится
на типы рецептов, вариантов аргументов и диагностик, а также представление
для прежнего формата инспекции. Файлов с `serde_json` в `core/src` 68 → 61.
Из этого набора ушли `module_graph/formulas/calls.rs`,
`semantic_plan/values.rs` и `semantic_plan/saved/{membership,metric_family,
name_cycles,scopes,selection,top,window}.rs`. Добавились
`storage/cells/operation.rs` для преобразований листьев-литералов и
`read_model/cell_formula.rs` для представления клиенту.

Локально прошли `cargo check` для core и app, 154 core unit, пять проверок
слоёв, формата и digest, 229 интеграционных тестов app и 69 Lua-spec.
Сохранена исходная отсрочка шага 6 в Lua. Проверка SQL прошла 136 сценариев
в 16 группах. Во всех шести проверках сборки примеров ноль семантических
барьеров. Эталоны редактора и предел 1800 ms сохранены.

## Проверки шага 2 после перехода на сохранённый граф

База `62f4eb99f20a66f961f08055c5300d3a2a8e5ed0`. Сняты шесть оставшихся
пропусков шага 2. Три проверки снова активны, три прежних тела удалены.

| Тест | Решение |
|---|---|
| `a_dependency_discovered_during_build_keeps_its_prebuild_input_version` | Сохранение модуля `demo.types` по-прежнему меняет поле с `String` на `Bool` через обычный `require`. Исходный тест уже получал новый тип, который hover показывает как `false \| true`. Проверка требует этот точный тип метрики и успешную попытку пересборки. |
| `a_closed_dependency_changed_on_disk_recalculates_without_reopening` | Исходный тест прошёл со снятым ignore. Уведомление наблюдателя диска меняет поле с `String` на `Number` без повторного открытия зависимости. Сохранены ожидание нового hover, исходный срок и проверка чистой диагностики. |
| `saved_user_byte_reads_invalidate_after_function_metadata_scans` | Исходный тест прошёл со снятым ignore. Чтение через `io.open` обновляет тип поля с `String` на `Number` и вызывает ровно ещё одно выполнение модуля. |
| `change_propagation_one_module_legacy_cutoff` | Удалена проверка числа выполнений Lua для прежнего project entrypoint. `change_propagation_one_module` оставляет тот же сценарий редактирования с новым hover и ячейками. `one_of_twenty_saved_modules_executes_and_rebuilds_only_users` проверяет точный список затронутых модулей и счётчики текущего графа. |
| `imported_sdk_values_refresh_through_the_project_factory` | Удалены прежний `p:dimension`, ветвление Lua по `tostring` символического типа и счётчик вызовов project factory. Активные тесты LSP выше сохраняют обновление импортированного SDK-типа через `require` и `Dimension:declare`. |
| `unchanged_module_constructors_preserve_legacy_execution_counters` | Удалён прежний набор счётчиков project factory. `unchanged_module_constructors_reuse_saved_cell_outputs` проверяет обновлённый hover в том же fixture. `c2_anonymous_factory_outputs_follow_graph_rewrites_and_survive_another_memo_hit` проверяет сохранённый результат, повторное попадание в memo и отсутствие повторного выполнения тела вызова. |

`namespace_saved_provider_substitution_repairs_original_errors_without_consumer_lua`
сохраняет проверку распространения по графу имён и ячеек. Изменение
поставщика исправляет downstream-формулы без выполнения Lua потребителя.
Исторические сценарии 2k и 20k и их бюджеты сохранены.

Rust production LOC 47 412, Rust test LOC 23 892 → 23 810, Lua SDK LOC
2 539, ignore/skip 17 → 11. В `core/src` 61 Rust-файл с `serde_json`.
В Lua SDK 19 мест запросов и 22 литеральные пары operation/method.

## Типы Explorer и проверка литералов в Rust

База `69b3f92b`. Топология Explorer использует `Type` как ключ и сравнивает
типы напрямую. `explorer/type_ids.rs` сохраняет формат внешних идентификаторов
типов. Он декодирует входные идентификаторы в обработчиках регистрации Explorer
и кодирует результаты инспекции. Подготовленная регистрация хранится на потоке
владельца, а опубликованный снимок переносит между потоками только готовый граф.
Сохранённый Explorer передаёт готовый `Document` в `open`. Представление
метрик редактора получает тип результата непосредственно из `RankedEntry`.

`Literal`, `TypedLiteral` и значения каталога проверяются как `Datum`.
Номинальная идентичность проверяется на точном типе факта. Листья литералов
в сохранённых типах и выражениях SQL сохраняют прежнее кодирование. Версии
схемы и ABI прежние. Удаление структуры Display из sets.rs меняет консервативный
хеш кодека, поэтому при обновлении производный кэш перестраивается один раз.

- `literal_membership_is_total_and_keeps_false_zero_empty_string_and_nominal_facts`
  проверяет типизированные значения, номинально различные факты, UTC и структуру
  пары и записи. Тесты `saved_conditionals_preserve_false_zero_empty_and_null_else_paths`
  и сохранённого `case` сохраняют проверку значений и понижения в SQL.
- `graph_index_does_not_treat_storage_primitive_names_as_type_edges` и два
  теста редукции решётки работают напрямую с `Type`. Тест публикации и повторного
  чтения Explorer сохраняет проверку внешнего JSON и идентичности ссылок.
- `independent_runs_and_positions_preserve_cell_identity` сравнивает сохранённые
  идентификаторы и типы напрямую. `lua_catalog_registration_is_retired`
  сохраняет проверку отклонения прежнего запроса.
- Интеграционные `typed_literals_keep_their_saved_carrier_and_sql_representation`
  и `h_catalog_*` сохраняют проверку точного числа, Date, null и false,
  а также компиляции физических связей.

Rust production LOC 47 412 → 47 306, Rust test LOC 23 810 → 23 814,
Lua SDK LOC 2 539 → 2 539, ignore/skip 11 → 11. Файлов с `serde_json`
в `core/src` 61 → 60. SDK сохраняет 19 мест запросов и 22 литеральные
пары operation/method.

На итоговом исходнике прошли 154 core unit, 10 проверок интеграции core
и 145 проверок app с соответствующей debug-сборкой. Сохранена исходная
отсрочка core. Lua прошёл 69 сценариев с прежней отсрочкой шага 6, все
шесть сценариев построения дали 0 барьеров. SQL прошёл 136 проверок в
16 группах в изолированных экземплярах тестовых проектов.

Следующая порция типизирует оставшиеся маршруты Rust.

- `app/src/engine_host.rs::State::{dispatch,execute}` читает внешние
  `operation/method`, передаёт `Call.call` в `Engine::{request,notification}`
  и формирует внутренние пакеты `storage/flush` и `storage/stats`.
  Жизненный цикл `begin/commit/abort` проходит через
  `Engine::command`, `CoreContext::command` и `project_stores::Stores::finish`
  со строковым аргументом.
- `core/src/lib.rs::{dispatch,execute_operation}` и
  `project_stores::{control,dispatch}` маршрутизируют по `operation/method`.
  Ветви передают JSON в `storage::Store::evaluate` для файлов, ввода
  и метаданных, в `module_graph/executor.rs::execute` для имён, волны
  и ошибок модулей, а также в `diagnostics::evaluate` и проверку ссылок.
  Формат меток счётчиков `operation:method` используется на обеих сторонах границы.
- `app/src/worker.rs::Worker::{evaluate,query_saved}` маршрутизирует операции
  редактора и CLI, а `engine_host::Host::read_model` передаёт JSON-пакеты
  `kind` в `read_model.rs::PublishedModel::query`. Внутри остаются
  `read_expression` и `owned_metrics::Reader::reference` с JSON-аргументами
  AST, а в Explorer — декодирование `--explorer/--compile` и
  `explorer::{evaluate,navigation::evaluate}` с полем `method`.

## Типизированные запросы к сохранённой модели

- Удалены `PublishedModel::query(&Value)`, `Host::read_model` и одноимённая
  команда владельца, `Worker::evaluate` со строковой операцией и разбор метода
  внутри `explorer::{evaluate,navigation::evaluate}`. В очереди владельца
  `SavedRequest` и `SavedReply`; `Worker::query_saved` выбирает операцию
  исчерпывающим сопоставлением. Сохранённые чтения используют одну публикацию
  и закреплённую транзакцию на запрос.
- Публичные LSP, CLI и HTTP/WS форматы остаются на своих границах. LSP разбирает
  параметры в `lsp.rs` и `requests.rs`, CLI разбирает аргументы
  `inspect/preview/sql` в `cli.rs` и `requests.rs`, HTTP и WS создают
  типизированные операции из проверенных параметров в `web/{mod,code,address}.rs`.
  Владелец сериализует типизированные сообщения только при межпроцессном
  `execute_saved`. Поля offset, source, position и неиспользуемая конфигурация
  Explorer больше не передаются владельцу для редакторской презентации.
- `syntax.rs` передаёт типизированные адреса namespace, литералы и операции AST.
  `read_expression` и `owned_metrics::Reader::reference` используют эти адреса,
  типизированные ссылки на объявления, привязки и временные планы. Компиляция
  SQL использует `DisplayRequest` и возвращает типизированный результат.
  Сохраняются ключи типов, точные ссылки Name/Cell с доменом, диапазоны,
  видимые имена, правила выбора и отмены.
- JSON в сохранённом чтении остаётся в исходных метаданных Name и в проекциях
  ответа. `cell_formula`, `TypePresentation` и `owned_metrics` показывают
  клиенту определение, документацию и описание формулы, `native_lsp`
  формирует подсказку, список и ссылки. `dimension_display` сериализует поля
  прежнего формата плана, выражения и источника для вывода, после понижения
  SQL они не возвращаются в вычислитель. `explorer/{mod,model,navigation,views}`
  сохраняет гибкие поля документов и каталогов в публичной проекции графа.
  Явный скриптовый CLI-вызов сохраняет транспорт Lua и его тайм-аут.
- Тесты сохранённых метрик и Explorer вызывают типизированные методы. Проверка
  неоднозначного адреса перенесена на фактический вход LSP Explorer. Тестовая
  CLI-команда `explorer_fixture --evaluate` разбирает вход один раз и
  использует те же типизированные алгоритмы графа. Тесты отмены и
  переполнения очереди запускают ожидающую пересборку действующим запросом
  `display` сохранённого файла. Их ожидания и условия отмены сохранены.

Следующая порция включает `engine_host::State::{dispatch,execute}`,
`Engine::{request,notification,command}`, `core::dispatch`,
`project_stores::{control,dispatch,Stores::finish}`, `Store::evaluate`,
`module_graph::executor::execute` и `diagnostics::evaluate`. Остаются
внутренние пакеты `storage/flush`, `storage/stats`, команды
`begin/commit/abort`, сериализация метаданных хранилища и метки счётчиков
`operation:method`.

База порции `6ab3bb59`. Rust production LOC 47 306 → 48 834, Rust test LOC
23 814 → 24 989, Lua SDK LOC 2 539 → 2 539, ignore/skip 11 → 11. Рост связан
с типами операций, результирующими DTO и форматированием изменённых участков.
Следующая порция удаляет оставшиеся динамические адаптеры записи и управления.
Файлов с `serde_json` в `core/src` 60 → 60. В Lua SDK остаются 19 мест запросов и
22 литеральные пары operation/method.

Сборка с соответствующим debug-исполнителем сохранила три сценария шага 2,
включая точные типы hover `false | true` и `Number`, чистую диагностику и
однократное повторное выполнение при изменении байтов. Lua прошёл 69 сценариев
с прежней отсрочкой шага 6. Все шесть проверок построения дали 0 барьеров.
SQL прошёл 136 проверок в 16 группах на отдельных копиях тестовых проектов.

Локальные проверки прошли на соответствующей debug-сборке. Core — 154 unit и
4 проверки слоёв и fingerprint. App — 164 проверки итоговой сборки, включая
owner rollback, HTTP, отмену и переполнение очереди. Ранее в этой порции прошли
ещё 117 проверок `declarations_api` и 58 проверок `file_visibility`. Пробный
вызов `explorer_fixture --evaluate` использовал типизированный `Groups`.
Строгая проверка редактора с действующим эталоном остаётся в обычном gate.

JSON-отчёт `ModelBuilder::rebuild/report` передаёт счётчики сборки, имена и
диагностику. Проверка SQL-фикстур использует инвентарь этого отчёта. HTTP
формирует прежнюю проекцию SQL preview для ответа и передачи в адаптер
Snowflake. Эти места относятся к отчётам управляющего контура и к внешней
презентации. Пакеты и семантические методы чтения модели они не выбирают.

## Типизированные команды записи и управления

- База `67271df4`. JSON и MessagePack пакеты Lua распознаются на входе
  `engine_host`. В очередь попадают типизированные операции либо типизированная
  ошибка декодирования. Сопоставление в Rust исчерпывающее. Типы `DeclarationBatch`,
  `CallableKey` и `ModuleOutput` обслуживают те же объявления, возвраты модулей
  и мемо вызовов. Счётчики сохраняют метки `operation:method` для отчётов.
- `Transaction` проходит через владельца, `Engine`, `CoreContext` и временные
  хранилища. Удалены `Engine::{request,notification}`,
  `core::{dispatch,execute_operation}`, `project_stores::{control,dispatch}`,
  `Store::evaluate`, `module_graph::executor::execute` и
  `diagnostics::evaluate`. Удалены неиспользуемые методы пакетов
  `storage/{meta,model_generation,observe_effect}` и `module_graph/cell_wave`.
  Рабочая волна подстановки имён и обычные Lua-зависимости сохранены.
- Файлы, байтовые и смысловые наблюдения Lua, digest переменной и явно
  отсутствующее значение передаются типизированно. Внутренние `flush` и
  `stats` вызывают методы напрямую. Решения о публикации, попадании в мемо
  и валидации используют `RebuildOutcome`, варианты `CallMemo` и
  `CellDiagnostic`. Локальная очередь владельца принимает окружение скрипта
  и имена наблюдаемых переменных типизированно. Удалена пустая передача
  JSON-параметров локальной привязки.
- ABI SDK 6 и версия IPC 3 сохранены. Проверяются поля согласованных входных
  запросов и объявлений. Из описания Lua-кода убран лишний `selector`
  без потребителя. Идентичность функции по `CallableKey.selector`
  по-прежнему передаётся. Форматы строк redb и семантические правила
  прежние. Общий fingerprint образцов сериализуемых объявлений обновляется
  автоматически и при несовпадении перестраивает кэш.
- Оставшийся JSON внутри Rust включает гибкие метаданные Name и
  дополнительных полей диагностик, точную дедупликацию этих полей,
  проекции типов, формул, Explorer и SQL, а также отчёты сборщика,
  статистику IPC и транспорт ввода рабочего процесса. Параметры RPC
  владельца и настройки провайдера внешнего ввода декодируются на
  своих прежних границах. JSON этих проекций не выбирает операции
  семантического движка.

Rust production LOC 48 834 → 49 069, Rust test LOC 24 989 → 24 982,
Lua SDK LOC 2 539 → 2 539, ignore/skip 11 → 11. Рост production на
235 строк приходится на явные варианты запросов, типизированные результаты
и форматирование затронутых маршрутов. Файлов с `serde_json` в `core/src`
60 → 58. В Lua SDK остаются 19 мест запросов и 22 различные литеральные пары
operation/method.

На соответствующих debug-бинарниках core прошёл 154 модульных и 10
интеграционных проверок, включая слои, fingerprint, digest семантических
эталонов и версии входов. Сохранена прежняя отсрочка release-замера.
App прошёл 263 проверки, включая синхронные и асинхронные отказы записи,
отключение владельца и HTTP-клиента, сохранённые LSP-импорты, диагностику,
документацию и дополнение полей. Отклонение лишних полей проверено в JSON
и MessagePack. Lua прошёл 69 сценариев с прежней отсрочкой шага 6 и
0 барьеров в шести сценариях построения. SQL прошёл 136 проверок в
16 группах на отдельных копиях сохранённых проектов. Строгий эталон
редактора и порог 1800 мс проверяет обычный gate.

## Типизированные метаданные имён и диагностик

Схема производного кэша 51 хранит владельца, фазу, документацию, положение объявления,
импортов и места диагностики в полях Rust. При открытии кэш прежней схемы
перестраивается существующим механизмом. Сообщение диагностики остаётся результатом
ячейки. Удаление повторов сравнивает типизированные места и сообщения.

- В `storage/cells/{names,users,wave,storage_tests}.rs`, `storage/{source,bindings}.rs`,
  `storage/calls/{code,outputs}.rs`, `storage.rs` и `project_stores.rs` фикстуры
  `Name` теперь создают метаданные напрямую. Проверки владельца, отката, повторных
  ошибок, алиасов и переноса областей исходника остались в исходных тестах.
- В `discarded_name_publications_and_their_diagnostics_do_not_replace_saved_roots`
  и `executing_a_module_replaces_all_its_errors_and_preserves_other_modules`
  фикстуры диагностик явно задают первую строку. Из фикстуры
  `formula_versions_share_types_but_keep_results_and_names_independent`
  удалены два поля `line` без пути, которые хранилище не читало.
- В `module_graph/{identity_tests,tests}.rs`, `semantic_plan/saved.rs` и
  `semantic_plan/saved/tests/dimension_product.rs` публикации используют типизированные
  фикстуры. В `read_model.rs` и `read_model/owned_metrics.rs` место объявления
  и документация читаются из типизированных полей. Проверки ответов Explorer
  сохраняют внешний JSON. В `app/src/worker.rs` два сценария обновления документации
  читают поле `Name.metadata.doc` напрямую. Тесты остались на прежних местах.
- `file_visibility` проверяет опережающие и взаимные импорты, цепочки циклов,
  происхождение выбранного объявления, повторный запуск владельца и восстановление
  прямых алиасов. `saved_rebuild` проверяет перенос позиций и перезапуск без Lua
  или новых ячеек. `core/tests/responsiveness.rs` сохраняет проверки байтовых
  зависимостей и хешей кода.

При сравнении с базой на одной модели совпали `CellId` и записи по таблицам.
Холодная сборка создала 42 ячейки и записала 281 строку, повторный запрос выполнил
0 записей, а сдвиг строк записал 3 строки без выполнения Lua. Добавление
неизвестной метрики создало 1 ячейку и записало 28 строк. Исправление удалило
1 ячейку и записало 20 строк. Сохранённый кэш схемы 50 пересобрался с прежними
`CellId`. В старом и новом вариантах зафиксировано 0 семантических барьеров.

## Финальное ревью A — удаление мёртвых подсистем

База `a3c45c56`. Объявления Lua поступают прямо в существующее хранилище
workspace. Удалены маршрутизация между временными проектами, поля проекта в
пакетах объявлений и физических ссылках, а также соответствующие Lua-объекты.
SQL по-прежнему использует сохранённые привязки и явный обратный ключ.

Удалены `schema-check`, его механизм сравнения и специализированная проверка.
Сохранённый `schema` по-прежнему читает физические привязки. Удалены
регистрация графа через `register_fixture`, пустой снимок графа владельца,
семь устаревших HTTP-маршрутов и загрузка каталога Angular. Сохранённый
Explorer строит представление из документа текущей ревизии.

Вызовы, подтверждённые ревью:

- `web/server/testing/explorer.ts` передаёт `Resolve`, `Missing`, `Names`,
  `Drawing`, `NamespaceMetrics`, `NamespaceVisibility` и `NamespaceTree` в
  `app/examples/explorer_fixture.rs --evaluate`. Их используют
  `type-resolution.test.ts`, `namespace-resolution.test.ts`,
  `graph-scope.test.ts` и `namespace-tree.test.ts`. `FixtureView` вызывает
  `web/server/explorer-focus.test.ts`. Удалены `Graph`, `Select`,
  `Neighborhood`, `NamespaceEdges`, `Counts`, `Groups`, `Hierarchy` и `Merge`
  после снятия подмен устаревших маршрутов. Алгоритмы, которые вызывает рабочий
  `views::view`, остаются.
- `web/src/app/explorer-state.ts::loadResource/loadNavigation` отправляют
  запросы Resource и Navigation. Ответы этих маршрутов для просмотра без
  сохранённого адреса сохранены. `app/src/web/mod.rs::handle` вызывает
  `App::databases` при `/api/execute`, поэтому удалён только одноимённый GET.
- `web/server/freshness.test.ts::stopOwned` и
  `app/src/main.rs` используют команду `owner stop`. Она вызывает
  `app/src/workspace_owner.rs::stop` через локальный транспорт, включая
  проверку адреса и процесса владельца. Вызовов `/api/service/stop`
  в рабочем коде нет. Проверки сохраняют отказ от HTTP-обнаружения и
  автоматической остановки устаревшего владельца.
- `app/src/worker.rs::read_editor` передаёт `EditorRead.explorer` в
  `native_lsp::render`, что сохраняет ссылки на сохранённые имена в выводе
  LSP и веб-редактора. Снят пустой параметр запуска Lua-процесса.
  `Worker::modules` и `Worker::raw_inner` всё ещё используют список ошибок
  модулей и `retry_modules`. Снят RPC владельца `module_failures`. Планирование
  модулей относится к порции B.
- `lua/typeql/runtime/definitions.lua::invoke` вызывает
  `dimensions/scope.lua::with_origin`, поэтому привязка диагностик к месту
  вызова сохранена. Удалены записи и чтения невостребованных индексов.
  Проверка ссылок в эталоне редактора теперь проверяет строку начала функции
  напрямую. Обычное разрешение локального определения остаётся в
  `app/src/requests.rs::evaluate_request`.
- `lua/typeql/dimensions/core.lua` отправляет вызов выражения из `__call`.
  `core/src/module_graph/formulas/calls.rs::call_recipe` создаёт
  `Method::RemovedApply` при отсутствии метода. `saved/basic.rs::basic`
  сохраняет причину ошибки входа до диагностики удалённого синтаксиса, поэтому
  этот вариант оставлен. `saved/basic.rs::basic` вызывает `infer_formula`
  для `coalesce` и `choose`. Сохранено сужение фактов в достижимых ветвях
  `inference.rs::Analysis::assume`. Сняты неиспользуемые планы альтернатив,
  поля сценариев и выходы guards.

Проверки порядка, отмены и SIGKILL в `app/src/engine_host.rs` используют
реальные `module_get` и `module_save` и читают сохранённый результат после
отката. Проверка блокировки движка использует наблюдение файла и попытку
открыть второе хранилище. Проверка счётчика аллокаций использует чтение
статистики движка. Изоляция команд Lua и потеря рабочего процесса проверяются
через действующие `spec_load` и `spec_run`. Проверка экспортов namespace
использует HTTP-адаптер LSP и опубликованную модель. Проверка CLI
отклоняет неизвестный аргумент и проверяет актуальную подсказку `inspect`.
Удалены 238 предложений дополнения с именами `returns` и `undefined`.
Единая регистрация `@sdk` сохраняет прежние имена типов и использует имя
экспорта для литералов `False` и `True`. Ранее их регистрация зависела
от удалённого пути построения в корневом хранилище. Эталон builtins подтверждает
42 дополнения с обоими литералами и два только с `True`. В других эталонах
добавлены только эти два публичных имени: dimensions 31/31, schema 16/16,
project 7/7 и reverse 19/20 (`False`/`True`). Позиции, остальное содержимое,
минимумы покрытия и порог 1800 мс сохранены. Digest эталонов v24 —
`0821bda4bf1ce5872a5989827220d4cc0a109acde3200986e3301adfe81701f3`.

Холодная загрузка проверок агрегатов и дат после удаления четырёх Lua-модулей
записывает 35 строк `files` вместо 39. Регистрация двух существующих
логических литералов добавляет две клетки и 12 записей: по две формулы,
ссылки и результата, четыре ребра пользователей и два имени. Счётчики
последующих пересборок и семантика литералов сохранены.

Строки Rust рабочего кода 49 108 → 46 632, Rust-тестов 24 986 → 24 066,
Lua SDK 2 539 → 1 933. Файлы `core/src` с `serde_json` 54 → 53.
Статических пропусков 11 → 11.

## Доступ к ключам групп и этапы SQL

| Тест или фикстура | Изменение |
|---|---|
| `filtered_function_keeps_exact_population_guard_and_substitutes_underlying_fields` | Одна диагностика отсутствующего обратимого ключа и один JOIN по номинальному ключу. |
| `nominal_group_and_filter_bodies_bind_the_receiver_without_capturing_query_populations` | JOIN по паре номинального типа и значения с явным ключом справа. |
| `saved_aggregate_family_empty_keys_fact_count_and_original_error_repair` | Тег агрегата проверяется как типизированная операция. |
| `h_execution_local_row_identity_cannot_be_a_user_identity_value` | Чтение через объявленный id и отказ при попытке сгруппировать физические строки по внутреннему ключу. |
| `h_catalog_duplicates_are_preserved_until_an_explicit_grouped_decoder` | Имя обратимого id берётся из проекции ключа явной группировки. |
| `selected_inverse_key_changes_recovered_facts_and_invalid_key_repairs` | Показ выбранного обратимого ключа через явную группировку с прежними значениями 1 и 99. |
| `declared_bot_subtype_keeps_five_inherited_and_two_specific_bindings` | Проверка точных ячеек Bot.id и Bot.name. |
| `membership_filter_keeps_five_inherited_and_two_specific_bindings` | Включён после миграции с fact() на User:is(Bot), проверяются семь колонок и те же ячейки. |
| `saved_type_inspection_preserves_temporal_precision_and_nullable_windows` | Час группы читается из объявленной проекции ключа. |
| `saved_scope_selection_keeps_broad_specific_partial_and_renamed_results` | Идентичность читается через явный обратимый ключ, учитывается nullable результат inverse. |
| `saved_group_and_cube_windows_order_population_keys` | Именованный ключ дня, окно по суммам и отдельная проверка GROUP BY для проекции из другого фильтра. |
| `saved_top_ranks_summed_categories_and_labels_every_original_row` | Проекция именованного ключа bucket сохраняет суммы и кратность. |
| `saved_top_requires_a_compatible_fallback_and_positive_limit` | Источник категории задаётся именованным ключом группировки. |
| `e1_e3_aggregate_observations_keep_zero_null_temporal_types_and_unit` | Тот же набор данных проверяет явный справочник групп и Defined(total). |
| `h_builtin_examples_catalogs_and_typed_sql_keep_original_expected_rows` | Семь запросов dimensions и девять builtins используют прямое is и именованные ключи. |
| `hides the old name from a renamed namespace view` | Проверка принадлежности выполняется прямо над текущим фактом. |
| `uses the embedded worker contract` | Проверяется ABI 9. |
| `sql.compile_contracts.aliases` | Проверка алиаса номинальной метрики через явный обратимый id. |
| `sql.compile_contracts.renamed` | Производитель объявления использует прямой is. |
| `sql.imports.membership` | Сохранённая номинальная ссылка строится явным inverse. |
| `sql.imports.identity_aliases` | Сохранённая номинальная ссылка строится явным inverse. |
| `sql.imports decoded keys` | Физические копии схлопываются по проецируемому исходному ключу. |
| `sql.nominal_identity.actor_values` | ID читается по объявленной метрике соответствующей ветки. |
| `sql.nominal_identity.projected` | Неявный fact заменён чтением того же именованного ID. |
| `sql.nominal_identity.grouped` | Ключ группы с номинальными ветками опубликован в namespace. |
| `sql.nominal_identity.alias_group` | Ключ равных алиасов публикуется как именованная проекция. |
| `sql.finite_actors.actors` | ID читается по метрике ветки User или Bot. |
| `sql.finite_actors.nested` | ID читается по метрике каждой из трёх номинальных веток. |
| `sql.finite_actors.other` | ID читается по метрике каждой ветки Service или Bot. |
| `sql.finite_actors.bot_flags` | Флаг принадлежности использует прямой is. |
| `sql.normalization.actors` | ID читается через объявленные метрики User и Bot. |
| `sql.normalization.nested` | ID читается через объявленные метрики User, Bot и Service. |
| `sql.normalization.filtered` | Принадлежность области Bot сохраняет чтение bot.id. |
| `sql.normalization.actor_names` | ID и имя получены из именованных метрик. |
| `sql.set_union.groups` | Проекция ключа опубликована до объединения повторяющихся схем групп. |
| `reverse_source_copies_fixture` | Две физические копии используют один ключ raw.native_id при декодировании. |
| `reverse_source_model_fixture` | Сгруппированные legacy ID подставляются в явный составной обратимый ключ. |
| `strict editor project` | Снимок без встроенного fact() и с актуальными объявлениями и позициями. |
| `strict editor schema` | Снимок без встроенного fact() и с актуальными объявлениями и позициями. |
| `strict editor dimensions` | Снимок без встроенного fact() и с актуальными объявлениями и позициями. |
| `strict editor builtins` | Снимок без встроенного fact() и с актуальными объявлениями и позициями. |
| `strict editor reverse` | Снимок без встроенного fact() и с актуальными объявлениями и позициями. |

## Проверки, удалённые в `63694da`

| Тест | Решение |
|---|---|
| `callable_source_uses_parsed_method_parameters_and_preserves_comments` | Удалён вместе с AST-извлечением сигнатуры. Строгие снимки редактора проверяют описания SDK и переходы на начало объявления. |
| `module_probes_include_branches_without_claiming_uncalled_function_bodies` | Удалён вместе с пробным выполнением модулей для редактора. |
| `progress_is_rate_limited_and_keeps_the_final_count` | Удалён вместе с отдельным ограничителем частоты уведомлений Worker. |
| `canonical_snapshot_keeps_applications_of_partial_metrics` | Восстановлен на сохранённом документе Explorer. Проверяет направление стрелки, nullable и partial. |
| `graph_index_does_not_treat_storage_primitive_names_as_type_edges` | Удалён вместе с тестовым графом, строившимся из внутренних идентификаторов типов. |
| `lattice_reduces_transitive_edges` | Удалён вместе с тестовой решёткой внутренних идентификаторов типов. |
| `bitset_lattice_crosses_word_boundaries_and_retains_only_immediate_edges` | Удалён вместе с реализацией решётки на битовых масках. |
| `views_are_complete_reconstructible_and_do_not_write_semantic_rows` | Удалён вместе с прежней регистрацией каталога. Открытие сохранённого имени проверяет `saved_explorer_link_uses_selected_name_and_reads_without_lua_or_bindings`. |
| `selected_document_is_graph_root_instead_of_its_parent_context` | Восстановлен на сохранённом документе Explorer. |
| `script_modules_own_independent_project_errors_and_end_with_the_command` | Заменён на `script_module_owns_errors_until_the_command_ends` в `core/src/context.rs`. |
| `Explorer responses are complete and reconstructible without a view session` | Удалён вместе с replay прежнего каталога. Актуальный ответ по сохранённому имени проверяет `HTTP saved Explorer opens the chosen declaration without physical bindings`. |

## Удаление тестового Explorer API

В следующих 22 строках перечислены тесты из `web/server`, удалённые между `cc314abf` и `0e1b26a4`. Rust-тесты Explorer получают документы из опубликованной модели и проверяют граф, дерево и разрешение имён через действующие операции движка.

| Удалённый тест | Замена |
|---|---|
| `explorer-focus.test.ts` — focus and metric context resolve stable declarations and missing anchors fall back to the new root | `saved_graph_focus_and_context_follow_declarations_and_removed_links_fall_back`. |
| `graph-scope.test.ts` — namespace preview excludes unrelated metrics and visible aliases before any toggle | `namespace_preview_excludes_unrelated_exports_and_already_visible_aliases`. |
| `graph-scope.test.ts` — preview follows focus, direction, query, depth and newly reachable enabled metrics | `namespace_preview_obeys_focus_direction_search_and_newly_reachable_edges`. |
| `graph-scope.test.ts` — preview counts only rows that fit the rendered graph limits | `wide_graph_keeps_focused_fields_and_caps_namespace_preview_at_the_drawn_edges`. |
| `graph-scope.test.ts` — the focus keeps its own fields when there are more than eighteen result types | `wide_graph_keeps_focused_fields_and_caps_namespace_preview_at_the_drawn_edges`. |
| `graph-scope.test.ts` — enabled counters show rendered rows once under their selected namespace alias | `namespace_graph_counts_only_drawn_edges_under_the_selected_alias`. |
| `locator.test.ts` — saved locators distinguish equal local names, follow saves and survive client restarts | `saved_metric_links_distinguish_domains_and_never_fall_back_after_removal`. Дополнительно `HTTP saved Explorer opens the chosen declaration without physical bindings` проверяет два сохранённых имени и отклонение прежнего locator. |
| `locator.test.ts` — derived locator URLs retain the generation guard | `http_disconnect_cancels_sql_and_releases_query_limit`. Текущая серверная проверка отклоняет устаревшую ревизию выполнения с HTTP 409. |
| `namespace-resolution.test.ts` — namespace order selects formula aliases, hover preserves other names, conflicts are qualified | `namespace_edges_reorder_aliases_keep_hover_names_and_qualify_conflicts_on_the_same_source`. |
| `namespace-resolution.test.ts` — identical formulas on different sources stay separate | `namespace_edges_keep_same_named_metrics_on_different_sources_separate`. |
| `namespace-resolution.test.ts` — aliases retain each export path and same-namespace formula conflicts remain distinguishable | `namespace_edges_reorder_aliases_keep_hover_names_and_qualify_conflicts_on_the_same_source`. |
| `namespace-resolution.test.ts` — type aliases resolve by namespace order and duplicate names get namespace prefixes | `saved_type_aliases_follow_namespace_order_qualify_names_and_preserve_hover_aliases`. |
| `namespace-resolution.test.ts` — metric name conflicts are scoped to their source dimension | `namespace_edges_keep_same_named_metrics_on_different_sources_separate`. |
| `namespace-tree.test.ts` — internal imports do not enable dependency exports in the explorer | `namespace_navigation_keeps_custom_and_unspecified_sources_once_and_imports_only_selected_members`. |
| `namespace-tree.test.ts` — namespace tree groups dimensions and functions together by domain and counts formula aliases once | `namespace_tree_nests_metrics_by_file_and_deduplicates_aliases_across_exports`. |
| `namespace-tree.test.ts` — hidden counts measure additions to enabled namespaces, including aliases across files | `namespace_tree_nests_metrics_by_file_and_deduplicates_aliases_across_exports`. |
| `namespace-tree.test.ts` — custom and absent layers remain visible exactly once in Other | `namespace_navigation_keeps_custom_and_unspecified_sources_once_and_imports_only_selected_members`. |
| `type-resolution.test.ts` — grouped result names never replace their key types or enable their type declarations | `saved_group_result_name_stays_in_declaration_navigation_without_labeling_its_key_type`. |
| `type-resolution.test.ts` — type resolution uses the enabled declaration files, keeps equal aliases and never defaults to a disabled base | `saved_type_resolution_uses_enabled_files_keeps_aliases_and_shares_ambiguity_choices`. |
| `type-resolution.test.ts` — different semantic types with the same name conflict only among enabled files | `saved_type_resolution_uses_enabled_files_keeps_aliases_and_shares_ambiguity_choices`. |
| `type-resolution.test.ts` — all aliases of an ambiguous type resolve to the same declaration choices | `saved_type_resolution_uses_enabled_files_keeps_aliases_and_shares_ambiguity_choices`. |
| `type-resolution.test.ts` — hidden inclusion endpoints choose namespaces covering the missing types, not every alias | `missing_namespaces_cover_inclusion_endpoints_without_suggesting_every_alias`. |

| Проверка | Решение |
|---|---|
| `web/e2e/benchmark.ts` | Удалён замер снятого маршрута запроса по строковому имени. |
| `runs a saved file query and displays the returned rows` | Браузер вызывает настоящие маршруты `/api/compile` и `/api/execute`. Тестовое хранилище выполняет скомпилированный SQL в SQLite. Проверяются ревизия запроса, исполненный SQL, результат и значение 20 в `.result-card`. |
| `browser_saved_query_server` | Тестовый сервер Rust для браузерного теста использует обычный HTTP-маршрутизатор с тестовым `QueryBackend`. Playwright запускает процесс и завершает его через stdin. |
| `exact_test_verification_rejects_a_successful_run_with_no_matching_tests` | Проверяет, что успешный статус Cargo с нулём выполненных тестов и отсутствующий отчёт считаются ошибкой, а один выполненный тест проходит. |
| `module_build_panic_rolls_back_and_the_next_request_publishes_the_edit` | Вводит панику после выполнения Lua-модуля внутри транзакции пересборки. Проверяет откат, сохранение ожидающего изменения и успешную повторную сборку. |
| `panicking_lsp_job_replies_once_and_the_next_job_runs` | Вводит панику в очереди реальных LSP-заданий, проверяет единственный ответ с кодом `-32603` и успешный ответ на следующее задание. |
| `panicking_owner_handler_does_not_stop_later_requests_or_rebuilds` | Вводит панику в реальном обработчике запроса владельца. Проверяет ответы следующих соединений и публикацию более новой ревизии тем же сборщиком. |
| `knowing_the_http_port_does_not_grant_workspace_access` | Проверка доступа использует действующие session и code/files. |
| `cube_types_keep_named_roles_and_distinguish_levels_from_their_keys` | Удалён вместе с типом встроенного куба, операцией проекции осей и SQL `GROUPING`. Фабрика проверяет типы именованных ролей, явные уровни и исполненные строки в compile-манифесте. |
| `embedded_runtime_preserves_data_debug_and_pure_lua_without_external_tools` | Счётчик аллокаций проверяет `binary_allocator_records_semantic_requests` в Rust. Остальные проверки IPC остаются. |
| `explicit_scripts_keep_scoped_construction_errors_in_independent_namespaces` | Ошибка сборки проверяется публичным `check` на сохранённом файле. |
| `transport_rejects_lossy_lua_values_and_preserves_json_markers` | Дополнительные поля проверяются на действующих пакетах отправки объявлений и чтения версий файлов. |
| `dot_only_api_rejects_named_local_signature_brackets_and_metric_calls` | Проверяет синтаксис Lua и точную диагностику отклонённого вызова в отчёте Rust. |
| `shares registration with export and reports the first binding on every replacement` | Lua проверяет сохранение первого значения, Rust сверяет исходное место объявления. |
| `requires explicit reexports and resolves equal-domain conflicts by renamed file imports` | Lua проверяет выдачу ошибки, Rust сверяет имена и места обоих участников. |

- cold_product_construction_retains_owned_cells_across_commit compare saved typed Datum values for zero, false and the empty string.
- named_argument_keeps_its_exact_name_across_rebind_without_merging_aliases builds the saved fixture with a typed integer.
- storage_representation_does_not_create_semantic_inheritance checks the typed Number carrier and the same disjointness.
- ordered_case_keeps_falsy_values_and_exhaustive_singleton_sets_without_filtering_rows uses the shared Datum for its literal type fixtures.
- compound_function_domain_guards_its_whole_population_on_a_wider_receiver builds its type union directly.
- direct_input_saved_chain_compiles_like_the_flat_owned_plan_with_local_inputs selects the typed table variant and keeps the same SQL and read-count assertions.
- universal_literal_formulas_are_source_free_and_nominal_formulas_retain_their_population checks the typed Unit source.
- The SQL fixture adapter destructures typed table and finite-values plans. Fixture rows and assertions are preserved.
- name_keys_survive_the_compact_formula_codec_in_scopes_and_conflicts asserts the tagged key representation and typed exact domain.
- binary_graph_reopens_with_exact_alias_owners_and_compact_rows uses a typed metric domain and retains the binary row checks.
- namespace_and_metric_ranges_separate_prefixes_domains_and_unicode compares exact variant membership by domain cell ID, without relying on their lexical hash order.
- occupied_metric_key_waits_on_the_existing_names_users_index builds exact domain cells, retains the vacancy and refcount assertions.
- changing_realization_does_not_invalidate_a_logical_member uses the canonical exact population address in the metric key.
- namespace_ranges_keep_actual_owners_without_a_duplicate_export_catalogue resolves the canonical exact population from the saved declaration domain.
- saved_metric_links_distinguish_domains_and_never_fall_back_after_removal uses exact serialized domain cell IDs for the two locators.
- uses the embedded worker contract checks ABI 10 for the tagged Lua name-key representation.

- records arithmetic without synchronous exchanges — Rust checks the same transport delta around the Lua callback.
- records borrowed methods and grouped formulas without construction barriers — Rust checks the same transport delta around the Lua callback.
- keeps the row source and false and null in ordered symbolic cases — Rust checks the same transport delta around the Lua callback.
- shows the narrowed optional metric for its defined facts — Rust checks the same transport delta around the Lua callback.
- constructs one duration without a barrier and reuses it across domains — Rust checks the same transport delta around the Lua callback.
- constructs nullable windows without barriers and validates ordering — Rust checks the same transport delta around the Lua callback.
- constructs top category labels without semantic barriers — Rust checks the same transport delta around the Lua callback.
- records physical representations and one explicit decoder call without barriers — Rust checks the same transport delta around the Lua callback.
- records conversion arguments without construction barriers — Rust checks the same transport delta around the Lua callback.
- records set operators and product projections without synchronous exchanges — Rust checks the same transport delta around the Lua callback.
- records nested formula operators and dotted reads in one notification — Rust checks the same transport delta around the Lua callback.
- constructs public declarations and namespace exports without synchronous exchanges — Rust checks the same transport delta around the Lua callback.
- constructs exact parent dimensions without synchronous exchanges — Rust checks the same transport delta around the Lua callback.
- constructs compound exports and their named fields without a semantic read — Rust checks the same transport delta around the Lua callback.
- matches construction errors only inside the asserted callback — Rust checks captured references from the innermost assertion and preserves nested failure matching.
- examples.project — the construction barrier assertion runs in a fresh Rust test process for this Lua fixture.
- examples.dimensions.schema — the construction barrier assertion runs in a fresh Rust test process for this Lua fixture.
- examples.dimensions.main — the construction barrier assertion runs in a fresh Rust test process for this Lua fixture.
- examples.dimensions.builtins — the construction barrier assertion runs in a fresh Rust test process for this Lua fixture.
- examples.reverse_sources — the construction barrier assertion runs in a fresh Rust test process for this Lua fixture.
- spec.cube_support — the construction barrier assertion runs in a fresh Rust test process for this Lua fixture.
- selected_document_is_graph_root_instead_of_its_parent_context serializes the typed Explorer packet before checking selected root and focus.
- canonical_snapshot_keeps_applications_of_partial_metrics asserts the same partial edge and nullability in the typed packet.
- reopen_restores_declaration_focus_and_falls_back_when_removed serializes the typed Explorer packet for the focus regression.
- saved_revision_zero_and_one_are_presentation_strings_in_a_read_only_context builds the typed Explorer link metadata and keeps the same revision assertions.
- The saved worker fixtures serialize the typed cell result in their JSON comparison helper.

- literals_containers_aliases_and_nil_keep_their_data_shape — uses the shared Datum variants for falsy values and nil.
- scalar_import_changes_consumer_executable_version — uses the shared Literal variant for the saved scalar module output.
- anonymous_module_return_uses_export_users_and_retires_with_its_module — records the shared Literal variant when replacing the returned dimension.
- byte_reads_of_lua_files_do_not_use_the_source_semantic_fingerprint — sends a shared Literal output packet.
- cached_module_returns_still_guard_their_original_file_inputs_at_commit — sends and matches the shared Literal variant.
- disconnected_writer_aborts_and_unblocks_another_session — uses the common Literal packet for both test module outputs.
- batches_preserve_order_and_session_ownership — uses the common Literal packet without changing transaction assertions.
- aborted_sessions_reject_implicit_work_until_explicit_begin — uses the common Literal packet for the aborted module output.
- oversized_reply_returns_an_error_instead_of_holding_the_session — sends the large result in the common Literal packet.
- external_sigkill_rolls_back_an_uncommitted_module_result — uses the common Literal packet for the previous and interrupted module outputs. Fault injection and rollback assertions are preserved.

- rejects_unknown_variants_bad_reference_types_and_unknown_fields — exercises the typed expression deserializer.
- absent_required_references_are_errors_and_optional_metadata_stays_optional — decodes the expression without an intermediate formula map.
- fields_and_call_names_are_not_duplicated_in_metadata_on_reload — exercises typed Serde and retains field precedence.
- one_walk_handles_branches_named_fields_and_source_dimensions — exercises the production reference mapper and visitor instead of a test-only walker.

- c2_anonymous_factory_outputs_follow_graph_rewrites_and_survive_another_memo_hit — asserts the absence of the project CallOutput variant in formula inputs.
- c2_named_factory_outputs_keep_the_original_symbolic_name — checks the exact metric-name variant and excludes the project CallOutput variant.
- namespace_memo_retained_second_caller_does_not_retain_the_first_nominal — finds the retained caller root through the project CallOutput variant.
- saved_namespace_objects_share_structural_cells_without_a_lua_catalog_read — finds the exact first.Product object variant in reverse users.
- d6_new_domain_candidate_reselects_and_disappearance_repairs_without_consumer_lua — checks the typed MetricFamily subscription.
- public_dimension_product_sources_and_projections_rebind_without_consumer_lua — checks the typed object-name inputs for both operands and parent.

- embedded_runtime_preserves_data_debug_and_pure_lua_without_external_tools uses the shared literal and container packet. Pure Lua, native transport, exact values and worker limits remain covered.
- keeps false, Null, empty arrays and transport errors distinct uses the shared literal and container packet. All transport distinctions are preserved.
- explicit_scripts_keep_scoped_construction_errors_in_independent_namespaces moves the original repeated, valid and nested callbacks in both namespaces to a fresh Rust SDK fixture. The executable still checks two explicit script namespaces and a failing project check.
- logical_namespace_expression_documentation_spec runs the same three named specs as a separate fresh fixture in the Rust SDK runner. The complete Lua suite still runs all namespace specs.
- d9_cached_return_keeps_its_live_name_when_a_consumer_is_replayed checks the exact object variant for the source alias.
- h_catalog_lowers_exact_large_integer_ids_and_false keeps the compiled SQL and execution assertions. The CLI decodes the query fields it uses and emits the inspection payload directly from owner IPC.
- HTTP saved Explorer opens the chosen declaration without physical bindings now sends a well-formed absent CellId for the stale domain. The stale-name response assertion is unchanged.

## Ревью II, этап I — точность ссылок и областей

| Проверка | Решение |
|---|---|
| `app/tests/workspace_owner.rs::explorer_is_owned_and_stop_closes_http_and_all_client_sessions` | Проверяет PID в ответе HTTP. Новый владелец другого workspace может занять освободившийся порт сразу после остановки проверяемого владельца. Проверки клиентского сеанса, метаданных и повторного запуска сохранены. |
| `app/tests/workspace_owner.rs::unused_explorer_waits_for_explicit_owner_stop` | Проверяет завершение того же процесса через PID. Повторный запрос к порту может попасть к другому владельцу. |
| `app/tests/support/metric_sql.rs::parameters_in_exact_source_predicates_are_collected` | Добавлена проверка SQL и привязки параметра обычного фильтра, группировки и проверки принадлежности. |
| `app/tests/support/metric_sql.rs::as_type_requires_containment_in_the_exact_target_set` | Добавлена проверка ошибки компиляции при приведении произвольной страны к точному множеству групп по российским сделкам. |
| `app/tests/support/domain_selection.rs::d5_proven_empty_filters_with_disjoint_upper_types_are_duplicate_domains` | Добавлена проверка ошибки регистрации одноимённых метрик на двух доказанно пустых областях. |
| `spec/sql_suite.lua`, `nominal_identity` | Добавлены проверки сравнения, оконного смещения и уникального подсчёта ссылок на факты с совпадающим внешним идентификатором. |


## Ревью II, этап II — именованные ключи и методы

| Проверка или вход | Решение |
|---|---|
| `metrics_and_builder_methods_can_share_filter_and_count` | SQL одновременно читает опубликованные `D.filter` и `deal.buyer.count`, вызывает `D:filter` и считает наблюдения с `deal.buyer:count`. |
| `unnamed_grouping_keys_and_missing_methods_have_precise_diagnostics`, `removed_builder_names_use_the_normal_missing_method_diagnostic` | Проверяются голый, индексный и смешанный ключи, чтение отсутствующей метрики, вызов отсутствующего метода и все шесть удалённых методов. |
| `named_projection_uses_the_computed_group_key` | Два файла публикуют `email` по разным выражениям в своих default namespace. Сохранены суммы и количество сделок по адресам нижнего регистра. |
| `two_reports_share_a_key_name_on_disjoint_domains_in_one_namespace` | Имя `email` разрешается на двух доказанно непересекающихся областях одного default namespace. SQL проверяет оба адреса. |
| `named_group_roles_keep_projected_nominal_facts_under_reordering` | Проверяются `sales.email`, `sales.buyer.id`, идентификаторы деклараций и SQL после перестановки ключей. |
| `aggregate_saved_provider_key_value_changes_and_repair_preserve_consumer_execution` | Меры используют именованные ключи. Счётчики учитывают проекции и перенос ключей деклараций при изменении типа. Сохранены проверки типов, ремонта, записей по таблицам и исполнения только поставщика. |
| `cube_types_keep_named_roles_and_distinguish_levels_from_their_keys`, `saved_aggregates_have_key_domains_pre_group_null_filters_and_direct_named_inputs` (ранее `…direct_pair_inputs`), `aggregate_presentation_preserves_pre_group_filters_named_keys_and_fact_counts` (ранее `…pair_keys_and_fact_counts`) | Сохранены области, фильтры до группировки, порядок входов, отличие уровней, SQL и подсчёт фактов. Прежняя упаковка пары как нескольких позиционных ключей проверяется как ошибка. |
| `saved_aggregate_family_empty_keys_fact_count_and_original_error_repair`, агрегатные сценарии в `core/src/semantic_plan/evaluation/tests/{aggregate,application}.rs` | Пустые ключи, несовместимый источник, домен, условия применения и исходная ошибка проверяются на типизированных рецептах. Входы `by` обёрнуты в таблицу имён. |
| `saved_cube_sql_counts_original_rows_and_keeps_equal_user_keys_in_distinct_roles` | Мера для оплаченных сделок строится в файле со своим default namespace. Куб и SQL сравнивают одинаковые роли на двух популяциях, для которых включение ещё не доказано. |
| `partial_cube_keeps_fixed_axis_and_rename_keeps_grouping_identity`, `nested_cube_counts_seller_groups_at_the_selected_subtotal`, `empty_sql_cube_total_preserves_the_fact_and_has_null_observations` | Именованные оси в default namespace, прежние строки, `GROUPING`, уровни, развёрнутая и фиксированная оси и пустой итог. |
| `three_aggregate_stages_share_buyer_and_country_relations`, `parameters_in_exact_source_predicates_are_collected`, `as_type_requires_containment_in_the_exact_target_set` | Именованные ключи сохраняют этапы SQL, параметры фильтра и отказ привести значение к точному множеству групп. |
| `e1_e3_aggregate_observations_keep_zero_null_temporal_types_and_unit`, `e2_aggregates_published_on_bots_preserve_their_exact_domain` | Именованные ключи сохраняют SQL-наблюдения, пустой итог и частичную применимость к Bot. |
| `durable_restart_rebinds_saved_asof_and_preserves_original_rows`, `asof_uses_calendar_date_buckets_with_date_keys`, `spec/asof_sql_fixtures.lua` | Ключи именуются в файле построения. Подставленный для перезапуска исходник задаёт default namespace на верхнем уровне. |
| `saved_type_inspection_preserves_temporal_precision_and_nullable_windows`, `saved_identity_lookups_aggregate_results_and_inverse_references_keep_exact_returns`, `saved_group_and_cube_windows_order_population_keys` | Метрики дня и часа создаёт группировка. Составной календарный ключ сохраняет тип, чужой ключ фильтрованной выборки скрыт обычным view. |
| `saved_top_ranks_summed_categories_and_labels_every_original_row`, `saved_top_requires_a_compatible_fallback_and_positive_limit` | Ключи `bucket` и `category` публикуются при группировке. Проверки ранжирования, SQL и ошибки `:top` сохранены. |
| `h_execution_local_row_identity_cannot_be_a_user_identity_value`, `h_catalog_duplicates_are_preserved_until_an_explicit_grouped_decoder`, `selected_inverse_key_changes_recovered_facts_and_invalid_key_repairs` | Тот же запрет на использование физической идентичности и те же SQL-строки с автоматически опубликованным именем ключа. |
| `defined_direct_member_removes_null_but_a_self_relation_does_not`, `d5_proven_empty_filters_with_disjoint_upper_types_are_duplicate_domains` и Lua/SQL проверки `Defined` | Метод `:defined()` сохраняет области, фильтр Null, проверку nullable и проверку точного ключа. |
| `fact_is_an_ordinary_metric_name_and_the_old_call_is_rejected`, `model_code_cannot_read_inferred_types_or_semantic_proofs`, `dot_only_api_rejects_named_local_signature_brackets_and_metric_calls` | У `:fact`, `:returns` и `:a` обычная диагностика отсутствия метода. Прямой вызов символической метрики и индекс с метрикой остаются отдельными ошибками. |
| `c2_saved_basic_calls_recompute_without_consumer_lua`, `c2_saved_coalesce_recomputes_without_consumer_lua`, `c2_saved_conditionals_recompute_without_consumer_lua`, `saved_membership_types_are_total_and_nominal_branches_keep_their_carriers`, `records method calls and grouped formulas without construction barriers`, `sql.compile_contracts.borrowed` и `sql.compile_contracts.grouped` | Вызовы `:floor`, `:coalesce`, `:gt`, `:choose`, `:sum` и `:literal` используют лексические ссылки на получателей. Сохранены типы, рецепты, отсутствие барьеров и пересчёт без повторного Lua. |
| `saved_namespace_view_uses_the_same_literal_address` (ранее `saved_namespace_short_alias_uses_the_same_literal_address`), `app/tests/{file_visibility,lsp_inputs}.rs`, `spec/namespaces_spec.lua` | Представления, импорты, реэкспорты, completion и адреса проверяются через `tq.namespace`. Completion SDK сохраняет `hours` и исключает `day`. |
| `spec/{core,rust_core,named_product,dimensions,set_union,constants,nil,logical_checks,warmup,namespaces}_spec.lua` | Проверки формы размерностей и метрик используют внутренний тестовый доступ. Проверка публичного API проверяет отсутствие всех удалённых функций и обычную Lua-ошибку их вызова. |
| `d4_qualified_receivers_and_file_top_level_contract`, `explicit_scripts_keep_independent_namespaces_and_check_reports_semantic_errors` | Alias проверяется через публикацию и чтение, а существование метрики через вызов операции и публикацию результата. |
| `conditional_members_keep_contracts_and_exact_literal_fallbacks` | Рецепты передают имя метода и получатель в одном вызове. Проверки типов `coalesce` и `choose` и точного литерала сохранены. |
| `keeps failed namespace expressions separate from valid file bindings` | Чтение `sub` и публикация метрики как объекта проверяются отдельно. Отложенные чтения в Lua harness ограничены текущим callback. |
| `spec/compile_models/contracts.lua`, `spec/sql_models/{sample,imports,nominal_identity,normalization,set_union}.lua`, `spec/reverse_source_*_fixture.lua` | Именованные ключи, обычные метрики проекций и `:defined()` сохраняют SQL, номинальные ключи и ожидаемые строки. |
| `spec/construction_barriers.lua`, `uses the embedded worker contract` | Куб сохраняет проверку барьеров. Lua harness доводит отложенные чтения до Rust перед проверкой диагностик. Пакет вызова соответствует ABI 11. |
| `examples/dimensions/{main,builtins}.lua`, `h_builtin_examples_catalogs_and_typed_sql_keep_original_expected_rows` | Экспорты и выбор namespace используют обычные выражения. Сохранены семь проверок dimensions и девять builtins. |
| Editor golden `dimensions` / `builtins` | Точечные снимки примеров. Число запросов / непустых hover / непустых completion для `dimensions` 1948 / 334 / 1030 → 2199 / 398 / 1345, для `builtins` 2419 / 356 / 1228 → 2534 / 361 / 1250. Неизменный `builtin_schema.lua` сохраняет позиции, из подсказок исключены 174 устаревших кандидата, из 12 списков методов в hover удалён keys(). |
| Editor golden `project` / `schema` / `reverse` | Позиции и объём покрытия сохранены. Из completion удалены соответственно 109, 250 и 325 кандидатов. Учитывались функции модуля SDK и устаревшие builder-методы, одноимённые метрики сохранены. В списках методов hover удалён keys() в 14 запросах project, 38 schema и 50 reverse. Исправленные ответы совпадают со снимками gate 252 без изменения позиций и диагностик. Контрольная сумма обновлена для семантики 26. |

## Ревью II, этап III — группировка и этапы SQL

| Проверка | Решение |
|---|---|
| `grouped_branches_feed_country_means_from_the_same_buyer_population` | Проверяет среднее по покупателям и странам при разной фильтрации суммы и счётчика, а также следующий этап агрегации. Два покупателя с одним значением в разных странах остаются разными фактами групп. Страна с одними null-суммами сохраняет строку и null-среднее. |
| `aggregates_on_one_filtered_population_share_a_grouped_cte` | Две меры с одним фильтрованным источником и ключом используются в одном верхнем агрегате. Синтаксический разбор подтверждает один CTE с группировкой уже на исходной версии. Ключ кэша не менялся. |
| `totals_with_different_filters_keep_independent_populations` | Сохранены оба значения для `Unit`. Две проверки пустой области результата требуют ноль строк для `Defined` итога и для явного фильтра на `Unit`. Исходный SQL выполнял первую проверку, явному фильтру требовалась идентичность факта `Unit`. |
| `aggregate_stage_diagnostics_distinguish_incompatible_keys_from_missing_planner_state` | Проверяет несовместимость ключей и групп, ограничение на группировки с уровнями, конфликт имени служебной колонки, а также внутренние ошибки отсутствия области и флага группировки. |
| `saved_filters_with_published_or_conjoined_predicates_keep_the_broad_type` | Сверяет сохранённые типы. Прямая проверка принадлежности даёт `Bot`, опубликованный предикат и конъюнкция сохраняют `User`. |
| `saved_group_and_cube_windows_order_population_keys` | Группировка в CTE проверяется через AST Snowflake; проверки проекций, окон и строк сохранены. |

## Ревью II, этап IV — типизированные представления

| Проверка | Решение |
|---|---|
| `app/src/syntax_propagation_tests.rs::a_broken_constructor_invalidates_the_whole_module_without_replay` | Запрашивает диагностику по типизированному модулю. Исходная ошибка и границы инвалидирования сохранены. |
| `app/src/worker.rs::explorer_keeps_sources_when_parent_pwd_is_another_workspace` | Находит публичное имя в типизированном отчёте. Проверки метаданных, ссылок и исходников сохранены. |
| `app/src/worker.rs::saved_name_documentation_keeps_explorer_links_after_metadata_edits` | Находит публичное имя в типизированном отчёте. Проверки метаданных, ссылок и исходников сохранены. |
| `app/src/worker.rs::saved_name_documentation_refreshes_without_executing_modules` | Находит публичное имя в типизированном отчёте. Проверки метаданных, ссылок и исходников сохранены. |
| `app/tests/declarations_api.rs::c4_original_error_and_namespace_diagnostics_disappear_after_repair` | Проверяет типизированные диагностические и служебные имена, прежние объявления и откат ошибок. |
| `app/tests/declarations_api.rs::d9_anonymous_return_preserves_the_exact_set_through_reuse_reopen_and_replacement` | Проверяет типизированные диагностические и служебные имена, прежние объявления и откат ошибок. |
| `app/tests/declarations_api.rs::h_no_recovery_is_discovered_and_duplicate_contracts_are_rejected` | Проверяет типизированные диагностические и служебные имена, прежние объявления и откат ошибок. |
| `app/tests/declarations_api.rs::h_two_named_catalogs_with_one_schema_keep_distinct_stable_physical_keys` | Проверяет типизированные диагностические и служебные имена, прежние объявления и откат ошибок. |
| `app/tests/file_visibility.rs::compound_metric_domains_publish_and_rebind_saved_consumers` | Проверяет объявление, цикл, scope, include или выход вызова через вариант ключа и исходную диагностику. |
| `app/tests/file_visibility.rs::direct_alias_deletion_error_and_cycle_repair_preserve_independent_cells_and_metadata` | Проверяет объявление, цикл, scope, include или выход вызова через вариант ключа и исходную диагностику. |
| `app/tests/file_visibility.rs::editor_completion_reports_ambiguity_with_declarations_and_import_scope` | Проверяет структурированные данные ошибки LSP. Два кандидата, исходные строки объявлений и файл импорта передаются через IPC и доступны в `error.data`. |
| `app/tests/file_visibility.rs::explicit_views_and_include_preserve_the_chosen_object` | Проверяет объявление, цикл, scope, include или выход вызова через вариант ключа и исходную диагностику. |
| `app/tests/file_visibility.rs::memo_returned_actual_namespace_reference_keeps_its_source_after_replay` | Проверяет объявление, цикл, scope, include или выход вызова через вариант ключа и исходную диагностику. |
| `app/tests/file_visibility.rs::name_cycle_cross_module_break_edge_repairs_dependents_and_collects_rejections` | Проверяет объявление, цикл, scope, include или выход вызова через вариант ключа и исходную диагностику. |
| `app/tests/file_visibility.rs::name_cycle_long_and_fanout_components_diagnose_every_metric` | Проверяет объявление, цикл, scope, include или выход вызова через вариант ключа и исходную диагностику. |
| `app/tests/file_visibility.rs::name_cycle_self_and_pair_are_original_operations_with_closed_chains_and_stable_cutoff` | Проверяет объявление, цикл, scope, include или выход вызова через вариант ключа и исходную диагностику. |
| `app/tests/file_visibility.rs::namespace_memo_structural_cse_keeps_both_caller_roots_until_last_removal` | Проверяет объявление, цикл, scope, include или выход вызова через вариант ключа и исходную диагностику. |
| `app/tests/file_visibility.rs::namespace_saved_provider_substitution_repairs_original_errors_without_consumer_lua` | Проверяет объявление, цикл, scope, include или выход вызова через вариант ключа и исходную диагностику. |
| `app/tests/file_visibility.rs::whole_file_use_before_and_after_expression_has_the_same_cell` | Проверяет объявление, цикл, scope, include или выход вызова через вариант ключа и исходную диагностику. |
| `app/tests/saved_syntax.rs::saved_syntax_reaches_graph_users_and_editor_queries_with_the_current_span` | Запрашивает диагностику по модулю и сверяет прежние диапазоны и восстановление. |
| `app/tests/support/aggregates.rs::aggregate_saved_provider_key_value_changes_and_repair_preserve_consumer_execution` | Читает типизированную операцию, домен или сообщение исходной ошибки. Прежние значения и проверки пересчёта сохранены. |
| `app/tests/support/application.rs::application_provider_body_rebinding_and_error_repair_preserve_consumer_lua_and_domain` | Читает типизированную операцию, домен или сообщение исходной ошибки. Прежние значения и проверки пересчёта сохранены. |
| `app/tests/support/case.rs::case_narrowing_keeps_the_receiver_domain_and_repairs_saved_names_without_consumer_lua` | Читает типизированную операцию, домен или сообщение исходной ошибки. Прежние значения и проверки пересчёта сохранены. |
| `app/tests/support/dates.rs::temporal_saved_provider_body_unit_and_type_changes_update_owned_plans_and_hover_without_consumer_lua` | Читает типизированную операцию, домен или сообщение исходной ошибки. Прежние значения и проверки пересчёта сохранены. |
| `app/tests/support/dimension_products.rs::public_dimension_product_sources_and_projections_rebind_without_consumer_lua` | Читает типизированную операцию, домен или сообщение исходной ошибки. Прежние значения и проверки пересчёта сохранены. |
| `app/tests/support/domain_selection.rs::d5_exact_filters_with_the_same_type_keep_separate_registrations` | Проверяет точную область ключа, типизированный scope или исходную диагностику прежнего выбора. |
| `app/tests/support/domain_selection.rs::d5_import_diagnostic_sites_move_and_reopen_without_changing_scope_identity` | Проверяет точную область ключа, типизированный scope или исходную диагностику прежнего выбора. |
| `app/tests/support/domain_selection.rs::d7_selected_name_cycles_keep_the_original_cause_and_repair_without_consumer_lua` | Проверяет точную область ключа, типизированный scope или исходную диагностику прежнего выбора. |
| `app/tests/support/membership.rs::membership_provider_value_target_and_error_repair_recompute_without_consumer_lua` | Читает типизированную операцию, домен или сообщение исходной ошибки. Прежние значения и проверки пересчёта сохранены. |
| `app/tests/support/nil.rs::nil_export_replacement_reopen_and_comparison_error_repair_rebuild_saved_users` | Читает типизированную операцию, домен или сообщение исходной ошибки. Прежние значения и проверки пересчёта сохранены. |
| `app/tests/support/nil.rs::undeclared_module_global_is_owned_error_and_repair_preserves_standards_require_and_external_reads` | Читает типизированную операцию, домен или сообщение исходной ошибки. Прежние значения и проверки пересчёта сохранены. |
| `app/tests/support/projections.rs::public_projection_value_type_name_rebinding_errors_and_repair_use_saved_parent` | Читает типизированную операцию, домен или сообщение исходной ошибки. Прежние значения и проверки пересчёта сохранены. |
| `app/tests/target_acceptance.rs::c2_anonymous_factory_outputs_follow_graph_rewrites_and_survive_another_memo_hit` | Проверяет типизированный рецепт, данные исходной ошибки и адреса имён. Прежние зависимости, значения и пересчёт сохранены. |
| `app/tests/target_acceptance.rs::c2_named_factory_outputs_keep_the_original_symbolic_name` | Проверяет типизированный рецепт, данные исходной ошибки и адреса имён. Прежние зависимости, значения и пересчёт сохранены. |
| `app/tests/target_acceptance.rs::c2_saved_basic_calls_recompute_without_consumer_lua` | Проверяет типизированный рецепт, данные исходной ошибки и адреса имён. Прежние зависимости, значения и пересчёт сохранены. |
| `app/tests/target_acceptance.rs::c2_saved_coalesce_recomputes_without_consumer_lua` | Проверяет типизированный рецепт, данные исходной ошибки и адреса имён. Прежние зависимости, значения и пересчёт сохранены. |
| `app/tests/target_acceptance.rs::c2_saved_conditionals_recompute_without_consumer_lua` | Проверяет типизированный рецепт, данные исходной ошибки и адреса имён. Прежние зависимости, значения и пересчёт сохранены. |
| `app/tests/target_acceptance.rs::c2_saved_products_recompute_without_consumer_lua` | Проверяет типизированный рецепт, данные исходной ошибки и адреса имён. Прежние зависимости, значения и пересчёт сохранены. |
| `app/tests/target_acceptance.rs::c2_saved_unary_recomputes_without_consumer_lua` | Проверяет типизированный рецепт, данные исходной ошибки и адреса имён. Прежние зависимости, значения и пересчёт сохранены. |
| `app/tests/target_acceptance.rs::c3_removing_the_entry_call_retires_its_old_declarations_and_call_roots` | Проверяет типизированный рецепт, данные исходной ошибки и адреса имён. Прежние зависимости, значения и пересчёт сохранены. |
| `app/tests/target_acceptance.rs::c4_graph_only_invalid_result_is_diagnostic_and_cli_failure` | Проверяет типизированный рецепт, данные исходной ошибки и адреса имён. Прежние зависимости, значения и пересчёт сохранены. |
| `app/tests/target_acceptance.rs::c4_provider_name_repair_rebuilds_errors_without_consumer_lua` | Проверяет типизированный рецепт, данные исходной ошибки и адреса имён. Прежние зависимости, значения и пересчёт сохранены. |
| `app/tests/target_acceptance.rs::c4_saved_products_preserve_original_errors_and_repair_independently_without_lua` | Проверяет типизированный рецепт, данные исходной ошибки и адреса имён. Прежние зависимости, значения и пересчёт сохранены. |
| `app/tests/target_acceptance.rs::c4_saved_unary_type_error_keeps_its_cause_and_repairs_without_consumer_lua` | Проверяет типизированный рецепт, данные исходной ошибки и адреса имён. Прежние зависимости, значения и пересчёт сохранены. |
| `app/tests/workspace_owner.rs::semantic_errors_commit_but_executor_failures_roll_back_until_retry` | Обновлено описание диагностического имени. Проверки публикации и отката сохранены. |
| `core/src/context.rs::script_module_owns_errors_until_the_command_ends` | Читает диагностические имена по модулю. Изоляция владельца сохранена. |
| `core/src/explorer/budget.rs::bounds_wide_presentations_deterministically_and_preserves_root` | Строит типизированный Explorer-документ, сохраняя детерминизм, ограничение размера и корень. |
| `core/src/formula.rs::one_walk_handles_branches_named_fields_and_source_dimensions` | Посетитель получает источник SQL как типизированный Source без оболочки. Ветви и ссылки проверяются как раньше. |
| `core/src/lua_boundary.rs::consumed_declaration_packets_reject_unknown_fields` | Использует LuaDatum без повторного тега скаляра. Неизвестные поля по-прежнему отвергаются. |
| `core/src/module_graph/identity_tests.rs::changed_binary_formulas_keep_the_descendants_type_hash` | Конструкторы передают один литерал без тега. Сохранены проверки значения, CellId и статического типа. |
| `core/src/module_graph/identity_tests.rs::conditional_members_keep_contracts_and_exact_literal_fallbacks` | Конструкторы передают один литерал без тега. Сохранены проверки значения, CellId и статического типа. |
| `core/src/module_graph/tests.rs::cold_product_construction_retains_owned_cells_across_commit` | Использует типизированные имена или LuaDatum. Проверки восстановления, выбора и сохранения ячеек остаются. |
| `core/src/module_graph/tests.rs::hidden_specific_declaration_cannot_shadow_visible_general_declaration` | Использует типизированные имена или LuaDatum. Проверки восстановления, выбора и сохранения ячеек остаются. |
| `core/src/module_graph/tests.rs::rejected_records_without_project_keep_the_cause_and_clear_after_repair` | Использует типизированные имена или LuaDatum. Проверки восстановления, выбора и сохранения ячеек остаются. |
| `core/src/read_model.rs::saved_explorer_reads_logical_result_and_exact_current_name_without_bindings` | Проверяет стабильность родного типа ссылки и сериализацию сохранённой операции по выбранному имени. |
| `core/src/read_model.rs::saved_revision_zero_and_one_are_presentation_strings_in_a_read_only_context` | Проверяет стабильность родного типа ссылки и сериализацию сохранённой операции по выбранному имени. |
| `core/src/read_model/metrics.rs::terminal_metric_reads_preserve_current_names_without_writes_or_bindings` | Сохраняет scope типизированным именем. Проверки имени, определения и чтения без записи сохраняются. |
| `core/src/semantic_plan/evaluation.rs::coalesce_null_fallback_retains_domain_and_distinct_formula_hashes` | Проверяет прежние правила с Datum, типизированным SQL-источником или логическим флагом. Значения, типы и точность фактов сохранены. |
| `core/src/semantic_plan/evaluation.rs::literal_operands_are_owned_nodes_without_synthetic_cell_edges` | Проверяет прежние правила с Datum, типизированным SQL-источником или логическим флагом. Значения, типы и точность фактов сохранены. |
| `core/src/semantic_plan/evaluation.rs::saved_basic_operations_share_types_plans_and_primary_errors_with_local_inputs` | Проверяет прежние правила с Datum, типизированным SQL-источником или логическим флагом. Значения, типы и точность фактов сохранены. |
| `core/src/semantic_plan/evaluation.rs::saved_coalesce_uses_ordered_inference_with_local_inputs` | Проверяет прежние правила с Datum, типизированным SQL-источником или логическим флагом. Значения, типы и точность фактов сохранены. |
| `core/src/semantic_plan/evaluation.rs::saved_conditionals_preserve_false_zero_empty_and_null_else_paths` | Проверяет прежние правила с Datum, типизированным SQL-источником или логическим флагом. Значения, типы и точность фактов сохранены. |
| `core/src/semantic_plan/evaluation.rs::saved_product_preserves_exact_literals_and_ordered_shape` | Проверяет прежние правила с Datum, типизированным SQL-источником или логическим флагом. Значения, типы и точность фактов сохранены. |
| `core/src/semantic_plan/evaluation.rs::saved_product_source_guards_and_error_repair_keep_the_original_formula` | Проверяет прежние правила с Datum, типизированным SQL-источником или логическим флагом. Значения, типы и точность фактов сохранены. |
| `core/src/semantic_plan/evaluation/tests/aggregate.rs::saved_aggregate_family_empty_keys_fact_count_and_original_error_repair` | Проверяет прежние правила с Datum, типизированным SQL-источником или логическим флагом. Значения, типы и точность фактов сохранены. |
| `core/src/semantic_plan/evaluation/tests/aggregate.rs::saved_aggregates_have_key_domains_pre_group_null_filters_and_direct_named_inputs` | Проверяет прежние правила с Datum, типизированным SQL-источником или логическим флагом. Значения, типы и точность фактов сохранены. |
| `core/src/semantic_plan/evaluation/tests/application.rs::filtered_function_keeps_exact_population_guard_and_substitutes_underlying_fields` | Проверяет прежние правила с Datum, типизированным SQL-источником или логическим флагом. Значения, типы и точность фактов сохранены. |
| `core/src/semantic_plan/evaluation/tests/application.rs::nominal_group_and_filter_bodies_bind_the_receiver_without_capturing_query_populations` | Проверяет прежние правила с Datum, типизированным SQL-источником или логическим флагом. Значения, типы и точность фактов сохранены. |
| `core/src/semantic_plan/evaluation/tests/dates.rs::saved_temporal_binary_literals_and_cells_reach_the_same_validator` | Проверяет прежние правила с Datum, типизированным SQL-источником или логическим флагом. Значения, типы и точность фактов сохранены. |
| `core/src/semantic_plan/evaluation/tests/dates.rs::saved_temporal_errors_retain_causes_and_repair_and_equal_types_keep_distinct_sources` | Проверяет прежние правила с Datum, типизированным SQL-источником или логическим флагом. Значения, типы и точность фактов сохранены. |
| `core/src/semantic_plan/evaluation/tests/dates.rs::saved_temporal_family_uses_owned_scalar_kernel_for_precision_options_and_nullable_operands` | Проверяет прежние правила с Datum, типизированным SQL-источником или логическим флагом. Значения, типы и точность фактов сохранены. |
| `core/src/semantic_plan/evaluation/tests/membership.rs::metric_as_dimension_uses_nonnullness_and_preserves_target_and_filtered_grouped_sources` | Проверяет прежние правила с Datum, типизированным SQL-источником или логическим флагом. Значения, типы и точность фактов сохранены. |
| `core/src/semantic_plan/evaluation/tests/membership.rs::nullable_symbolic_checks_match_the_initial_kernel_and_have_boolean_types_and_distinct_cells` | Проверяет прежние правила с Datum, типизированным SQL-источником или логическим флагом. Значения, типы и точность фактов сохранены. |
| `core/src/semantic_plan/evaluation/tests/membership.rs::public_is_truth_table_distinguishes_no_arguments_empty_list_explicit_null_and_long_lists` | Проверяет прежние правила с Datum, типизированным SQL-источником или логическим флагом. Значения, типы и точность фактов сохранены. |
| `core/src/semantic_plan/evaluation/tests/membership.rs::public_target_lists_keep_defined_populations_and_always_null_metrics_distinct_from_null_literals` | Проверяет прежние правила с Datum, типизированным SQL-источником или логическим флагом. Значения, типы и точность фактов сохранены. |
| `core/src/semantic_plan/evaluation/tests/union.rs::union_preserves_disjoint_nominal_facts_and_deduplicates_type_without_new_base` | Проверяет прежние правила с Datum, типизированным SQL-источником или логическим флагом. Значения, типы и точность фактов сохранены. |
| `core/src/semantic_plan/inference.rs::existing_case_guard_assumptions_and_unknown_default_feed_coalesce` | Проверяет прежние правила с Datum, типизированным SQL-источником или логическим флагом. Значения, типы и точность фактов сохранены. |
| `core/src/sql.rs::aggregate_stage_diagnostics_distinguish_incompatible_keys_from_missing_planner_state` | Строит типизированный SQL-граф. Сохранены проверки цикла и диагностик этапа агрегации. |
| `core/src/sql.rs::sql_rejects_cyclic_expression_graphs` | Строит типизированный SQL-граф. Сохранены проверки цикла и диагностик этапа агрегации. |
| `core/src/storage.rs::changed_file_imports_preserve_explicit_local_bindings` | Читает область по ключу FileScope. Проверки привязки и замены scope сохранены. |
| `core/src/storage/bindings.rs::changing_physical_storage_creates_zero_logical_cells_and_ordinary_names_own_gc` | Использует типизированные ключи владельца и Datum. Проверки удаления физической реализации и отсутствия записей в логические ячейки сохранены. |
| `core/src/storage/bindings.rs::module_replacement_and_removal_release_owned_implementation_inputs` | Использует типизированные ключи владельца и Datum. Проверки удаления физической реализации и отсутствия записей в логические ячейки сохранены. |
| `core/src/storage/cells.rs::discarded_name_publications_and_their_diagnostics_do_not_replace_saved_roots` | Проверяет явный диагностический ключ при откате публикации. |
| `core/src/storage/cells/names.rs::errors_outside_execution_use_the_matching_candidate_owner_never_a_filepath` | Использует диагностический ключ и явное имя модуля. Проверки владельца и замены всех ошибок модуля сохранены. |
| `core/src/storage/cells/names.rs::executing_a_module_replaces_all_its_errors_and_preserves_other_modules` | Использует диагностический ключ и явное имя модуля. Проверки владельца и замены всех ошибок модуля сохранены. |
| `core/src/storage/cells/storage_tests.rs::binary_graph_reopens_with_exact_alias_owners_and_compact_rows` | Проверяет компактный ID, диапазоны и единый serde адрес после повторного открытия. |
| `core/src/storage/cells/storage_tests.rs::file_scope_is_one_canonical_row_and_keeps_name_subscriptions_on_reopen` | Проверяет компактный ID, диапазоны и единый serde адрес после повторного открытия. |
| `core/src/storage/cells/wave.rs::graph_error_roots_retarget_without_duplicate_references_and_repair_collects_them` | Перечисляет диагностические ключи модуля по типу, сохраняя проверки ремонта и освобождения ячеек. |
| `spec/packaging_spec.lua` | Проверяет ABI 12, соответствующий аргументам LuaDatum. |
| `web/server/grouping.test.ts::cube row identity uses the grouping discriminator, including null-valued detail rows` | Удалена проверка браузерных ветвей: их пакет всегда был пуст. После перехода на Lua-фабрику удалён также `restores_present_axes_before_discarding_transport_columns`. Транспортные колонки и декодирование флагов были частью удалённого примитива. Типизированный Unit и null-компоненты проверяются в строках фабрики. |

## Ревью VI — изоляция сбоев и очередь сохранений

| Тест | Решение и проверяемый контракт |
| --- | --- |
| `app/src/workspace_owner.rs::panicking_owner_handler_does_not_stop_later_requests_or_rebuilds` | Паника в аутентифицированном `wait` происходит внутри callback под `shared.status`. Проверяет ответ с причиной `internal`, последующий отчёт и пересборку. На исходном коде отравлялся mutex и останавливался builder. |
| `app/src/engine_host.rs::tests::engine_planning_panic_aborts_rebuild_and_keeps_owner_available` | Паника планирования возвращает точную ошибку запроса. Тест проверяет откат пересборки, доступность сохранённой модели и следующую пересборку у того же владельца. |
| `app/src/engine_host.rs::tests::a_failed_module_notification_aborts_the_saved_rebuild` | Сохранена проверка отката и следующей пересборки. Добавлены барьер перед планированием, отказ последующего `module_get`, отсутствие исполнения следующих шагов и отдельный отказ уведомления клиента без полномочий builder. Исходный планировщик исполнял следующий шаг. |
| `app/src/lsp.rs::saved_notification_and_report_preserve_order_without_blocking_lsp_reader` | Новый тест гонки на реальном LSP-канале. При занятом статусе builder независимый `initialize` отвечает сразу, а `rebuildReport` после подтверждения сохранения видит pending и не строит модель. На исходном коде ридер ожидал освобождения статуса. |
| `app/src/lua_worker/protected_call.rs::protected_calls_classify_the_vm_memory_status_without_using_error_text` | Новый тест отличает пользовательскую строку от исчерпания памяти в VM и в Rust callback. Сохранены обработчик `xpcall`, результаты с `nil` и возобновление coroutine. Исходный `pcall` считал пользовательскую строку исчерпанием памяти. |
| `core/src/module_graph/executor.rs::error_tests::module_errors_keep_semantic_causes_without_source_prefixes_or_tracebacks` | Удалён прежний тест очистки строк в core. `app/src/model_builder.rs::tests::module_error_preserves_literal_runtime_error_and_traceback_text` проверяет сохранение всех строк пользовательской причины. `error_results_distinguish_causes_and_ignore_declaration_locations` подаёт уже очищенные причины и сравнивает ячейки при разных диагностических местах. `rethrown_lua_error_keeps_its_cell_after_its_source_line_moves` воспроизводит перенос строк в реальном Lua-модуле, проверяет очистку переброшенной ошибки и сравнивает сохранённые идентификаторы ячейки. |
| `app/src/worker.rs::module_failures_preserve_the_boundary_between_diagnostics_and_build_errors` | Передаёт структурированную причину отдельно от текста ошибки запроса, сохраняет проверки кодов внутренних сбоев. |
| `app/src/worker.rs::tests::cancellation_kills_only_the_request_and_preserves_the_saved_engine` | Проверяет `FailureReason::Cancelled` через сохранённый запрос. Проверки ячеек и отсутствия пересборки сохранены. |

## Удаление устаревших путей после шага 6

| Тест | Решение |
|---|---|
| `app/src/engine_host.rs::writes_and_module_reads_require_an_explicit_begin_after_connect_and_abort` | Заменяет aborted_sessions_reject_implicit_work_until_explicit_begin. Дополнительно проверяет отказ до первого Begin. |
| `app/src/engine_host.rs::disconnected_writer_aborts_and_unblocks_another_session` | Ожидающий и читающий клиенты явно открывают команды. Проверка отката и освобождения писателя сохранена. |
| `app/src/engine_host.rs::batches_preserve_order_and_session_ownership` | Повторное чтение начинается явным Begin. Порядок пакета, результат и проверка клиента сохранены. |
| `app/src/syntax_propagation_tests.rs::an_unclosed_comment_replaces_the_previous_module_result_with_an_error` | Проверяет типизированный DiagnosticReport, сохраняя аннулирование модуля и проверку диагностики. |
| `app/src/worker.rs::saved_explorer_link_uses_selected_name_and_reads_without_lua_or_bindings` | Неподдерживаемый locator отклоняет общая проверка сохранённого адреса. Проверки неоднозначного адреса и чтения по Name/Cell сохранены. |
| `protocol/src/engine.rs::messagepack_preserves_order_empty_containers_null_false_and_coded_failures` | Заменяет both_codecs_preserve_order_empty_containers_null_false_and_coded_failures. Порядок, пустые значения, коды ошибок и лишние байты проверяются для единственного формата MessagePack. |
| `core/src/semantic_plan.rs::binary_plan_has_only_its_formal_cell_inputs_and_nested_owned_nodes` | Объединён с binary_semantics_accepts_explicit_operands: проверка оператора и обоих входов осталась в проверке полного пути. |
| `core/src/semantic_plan.rs::binary_semantics_accepts_explicit_operands` | Проверяет оператор и оба формальных входа после прямого понижения из BinaryAction. |
| `app/src/lua_worker/sdk_specs.rs::sdk_specs` | Запускает каждый публичный модуль примера в отдельном процессе и проверяет отсутствие диагностик. Контроль в `spec/rust_core_spec.lua` проверяет полный текст двух отказов и отсутствие обменов и уведомлений для этих запросов. |
| `spec/construction_barriers.lua` | Перенесён в spec/construct_model.lua. Сохраняет построение каждого примера и куба в отдельном процессе в режиме construction_scope. |
| `spec/rust_core_spec.lua::records method calls and grouped formulas without construction barriers` | Удалён оставшийся без утверждений сценарий счётчика. `spec/compile_sql_fixtures.lua` проверяет условие, литерал и результат группировки в запросах `borrowed / grouped`. |
| `spec/rust_core_spec.lua::keeps the row source and false and null in ordered symbolic cases` | Построение остаётся в construction_scope. Убрана проверка старого счётчика. |
| `spec/rust_core_spec.lua::shows the narrowed optional metric for its defined facts` | Удалён оставшийся без утверждений сценарий счётчика. Запрос `defined` в `spec/compile_sql_fixtures.lua` проверяет строку, колонку и ненулевой тип. |
| `spec/warmup_spec.lua::records physical representations and one explicit decoder call without barriers` | Теперь «records physical representations and one explicit decoder call». Построение остаётся в construction_scope. Убрана проверка старого счётчика. |
| `spec/warmup_spec.lua::records conversion arguments without construction barriers` | Удалён оставшийся без утверждений сценарий счётчика. Запрос `conversion` в `spec/compile_sql_fixtures.lua` проверяет переданные параметры и результаты формул. |
| `spec/builtin_dimensions_spec.lua::constructs one duration without a barrier and reuses it across domains` | Удалён оставшийся без утверждений сценарий счётчика. `saved_type_inspection_preserves_temporal_precision_and_nullable_windows` проверяет общий сдвиг на двух разных областях, порядок операндов и итоговую длительность. |
| `spec/builtin_dimensions_spec.lua::constructs nullable windows without barriers and validates ordering` | Теперь «constructs nullable windows and validates ordering». Построение остаётся в construction_scope. Убрана проверка старого счётчика. |
| `spec/builtin_dimensions_spec.lua::constructs top category labels without semantic barriers` | Теперь «constructs top category labels». Построение остаётся в construction_scope. Убрана проверка старого счётчика. |
| `app/tests/file_visibility.rs::saved_namespace_objects_share_structural_cells_without_a_lua_catalog_read` | Убрана проверка счётчика барьеров. Результаты и остальные условия теста сохранены. |
| `app/tests/file_visibility.rs::saved_namespace_functions_remain_callable_and_reuse_memo_after_a_require_hit` | Сохраняет проверку идентичности алиасов, вызова и одного попадания в мемо при cached require. Убран счётчик. |
| `app/tests/declarations_api.rs::typed_literals_keep_their_saved_carrier_and_sql_representation` | Убрана проверка счётчика барьеров. Результаты и остальные условия теста сохранены. |
| `app/tests/declarations_api.rs::f2_saved_list_and_range_parameters_keep_their_binding_contracts` | Убрана проверка счётчика барьеров. Результаты и остальные условия теста сохранены. |
| `app/tests/declarations_api.rs::f2_named_operation_branches_narrow_exact_fields_and_keep_the_wide_union_nullable` | Убрана проверка счётчика барьеров. Результаты и остальные условия теста сохранены. |
| `app/tests/declarations_api.rs::saved_finite_case_cells_supply_the_coalesce_result` | Убрана проверка счётчика барьеров. Результаты и остальные условия теста сохранены. |
| `app/tests/declarations_api.rs::model_code_cannot_read_inferred_types_or_semantic_proofs` | Сохраняет прямую проверку отказа в чтении типов и результатов в режиме построения. Убран счётчик. |
| `app/tests/saved_rebuild.rs::request_without_save_reports_zero_rebuild_work` | Убрана проверка счётчика барьеров. Результаты и остальные условия теста сохранены. |
| `app/tests/saved_rebuild.rs::one_of_twenty_saved_modules_executes_and_rebuilds_only_users` | Убрана проверка счётчика барьеров. Результаты и остальные условия теста сохранены. |
| `app/tests/support/application.rs::application_provider_body_rebinding_and_error_repair_preserve_consumer_lua_and_domain` | Убрана проверка счётчика барьеров. Результаты и остальные условия теста сохранены. |
| `app/tests/support/nil.rs::nil_export_replacement_reopen_and_comparison_error_repair_rebuild_saved_users` | Убрана проверка счётчика барьеров. Результаты и остальные условия теста сохранены. |
| `app/tests/support/nil.rs::omitted_nil_and_falsy_arguments_preserve_saved_expression_identity` | Убрана проверка счётчика барьеров. Результаты и остальные условия теста сохранены. |
| `app/tests/support/aggregates.rs::aggregate_saved_provider_key_value_changes_and_repair_preserve_consumer_execution` | Убрана проверка счётчика барьеров. Результаты и остальные условия теста сохранены. |
| `app/tests/support/aggregates.rs::symbolic_operation_uses_the_method_receiver_without_a_construction_read` | Убрана проверка счётчика барьеров. Результаты и остальные условия теста сохранены. |
| `app/tests/support/saved_lua_contracts.rs::symbolic_support_uses_unit_and_keeps_false_as_an_observation` | Убрана проверка счётчика барьеров. Результаты и остальные условия теста сохранены. |
| `app/tests/support/saved_lua_contracts.rs::defined_direct_member_removes_null_but_a_self_relation_does_not` | Убрана проверка счётчика барьеров. Результаты и остальные условия теста сохранены. |
| `app/tests/support/saved_lua_contracts.rs::one_required_model_has_independent_names_and_rows_in_two_stores` | Убрана проверка счётчика барьеров. Результаты и остальные условия теста сохранены. |
| `app/tests/support/saved_lua_contracts.rs::declared_bot_subtype_keeps_five_inherited_and_two_specific_bindings` | Убрана проверка счётчика барьеров. Результаты и остальные условия теста сохранены. |
| `app/tests/support/saved_lua_contracts.rs::membership_filter_keeps_five_inherited_and_two_specific_bindings` | Убрана проверка счётчика барьеров. Результаты и остальные условия теста сохранены. |
| `app/tests/support/projections.rs::public_projection_value_type_name_rebinding_errors_and_repair_use_saved_parent` | Убрана проверка счётчика барьеров. Результаты и остальные условия теста сохранены. |
| `app/tests/support/case.rs::case_narrowing_keeps_the_receiver_domain_and_repairs_saved_names_without_consumer_lua` | Убрана проверка счётчика барьеров. Результаты и остальные условия теста сохранены. |
| `app/tests/support/membership.rs::membership_provider_value_target_and_error_repair_recompute_without_consumer_lua` | Убрана проверка счётчика барьеров. Результаты и остальные условия теста сохранены. |
| `app/tests/support/membership.rs::shared_static_set_aliases_keep_separate_name_reads_and_retarget_declared_returns_without_lua` | Убрана проверка счётчика барьеров. Результаты и остальные условия теста сохранены. |
| `app/tests/support/saved_types.rs::saved_type_inspection_preserves_temporal_precision_and_nullable_windows` | Убрана проверка счётчика барьеров. Результаты и остальные условия теста сохранены. |
| `app/tests/support/saved_types.rs::saved_types_follow_guards_and_keep_the_exact_falsy_and_null_branches` | Убрана проверка счётчика барьеров. Результаты и остальные условия теста сохранены. |
| `app/tests/support/saved_types.rs::saved_product_roles_constants_and_nested_projection_types_are_exact` | Убрана проверка счётчика барьеров. Результаты и остальные условия теста сохранены. |
| `app/tests/support/saved_types.rs::saved_scope_selection_keeps_broad_specific_partial_and_renamed_results` | Убрана проверка счётчика барьеров. Результаты и остальные условия теста сохранены. |
| `app/tests/support/saved_types.rs::saved_membership_types_are_total_and_nominal_branches_keep_their_carriers` | Убрана проверка счётчика барьеров. Результаты и остальные условия теста сохранены. |
| `app/tests/support/saved_types.rs::saved_identity_lookups_aggregate_results_and_inverse_references_keep_exact_returns` | Убрана проверка счётчика барьеров. Результаты и остальные условия теста сохранены. |
| `app/tests/support/dates.rs::temporal_saved_provider_body_unit_and_type_changes_update_owned_plans_and_hover_without_consumer_lua` | Убрана проверка счётчика барьеров. Результаты и остальные условия теста сохранены. |
| `web/server/saved-explorer.test.ts::HTTP saved Explorer opens the chosen declaration without physical bindings` | Неподдерживаемый locator отклоняется общей проверкой формы селектора. Сохранены проверки авторизации, ссылок Name/Cell и SQL без привязок. |
| `protocol/src/lua.rs::token_diff_keeps_independent_changes_separate_and_ignores_trivia` | Проверяет token_edits_recover на раздельных правках, пробелах и неполном сохранённом коде. |
| `protocol/src/lua.rs::token_diff_handles_insertions_deletions_empty_streams_and_large_rewrites` | Проверяет вставки, удаления и большие правки через используемый token_edits_recover. |
| `core/src/module_graph/identity_tests.rs::inference_shape_reuses_input_types_after_formula_changes` | Тест использует конструктор или тип тестовой рецептуры из storage/test_support.rs. Проверки не менялись. |
| `core/src/read_model.rs::saved_metric_links_distinguish_domains_and_never_fall_back_after_removal` | Тест использует конструктор или тип тестовой рецептуры из storage/test_support.rs. Проверки не менялись. |
| `core/src/read_model.rs::saved_explorer_reads_logical_result_and_exact_current_name_without_bindings` | Тест использует конструктор или тип тестовой рецептуры из storage/test_support.rs. Проверки не менялись. |
| `core/src/read_model/metrics.rs::terminal_metric_reads_preserve_current_names_without_writes_or_bindings` | Тест использует конструктор или тип тестовой рецептуры из storage/test_support.rs. Проверки не менялись. |
| `core/src/semantic_plan/evaluation.rs::saved_product_error_without_an_explicit_return_type_remains_selectable` | Тест использует конструктор или тип тестовой рецептуры из storage/test_support.rs. Проверки не менялись. |
| `core/src/semantic_plan/evaluation.rs::saved_product_source_guards_and_error_repair_keep_the_original_formula` | Тест использует конструктор или тип тестовой рецептуры из storage/test_support.rs. Проверки не менялись. |
| `core/src/semantic_plan/evaluation.rs::coalesce_null_fallback_retains_domain_and_distinct_formula_hashes` | Тест использует конструктор или тип тестовой рецептуры из storage/test_support.rs. Проверки не менялись. |
| `core/src/semantic_plan/evaluation.rs::saved_conditionals_preserve_false_zero_empty_and_null_else_paths` | Тест использует конструктор или тип тестовой рецептуры из storage/test_support.rs. Проверки не менялись. |
| `core/src/semantic_plan/evaluation.rs::unsupported_and_internal_failures_never_become_completed_model_errors` | Тест использует конструктор или тип тестовой рецептуры из storage/test_support.rs. Проверки не менялись. |
| `core/src/semantic_plan/evaluation.rs::direct_input_saved_chain_compiles_like_the_flat_owned_plan_with_local_inputs` | Тест использует конструктор или тип тестовой рецептуры из storage/test_support.rs. Проверки не менялись. |
| `core/src/semantic_plan/evaluation.rs::universal_literal_formulas_are_source_free_and_nominal_formulas_retain_their_population` | Тест использует конструктор или тип тестовой рецептуры из storage/test_support.rs. Проверки не менялись. |
| `core/src/semantic_plan/evaluation.rs::saved_basic_operations_share_types_plans_and_primary_errors_with_local_inputs` | Тест использует конструктор или тип тестовой рецептуры из storage/test_support.rs. Проверки не менялись. |
| `core/src/semantic_plan/evaluation/tests/aggregate.rs::saved_aggregates_have_key_domains_pre_group_null_filters_and_direct_named_inputs` | Тест использует конструктор или тип тестовой рецептуры из storage/test_support.rs. Проверки не менялись. |
| `core/src/semantic_plan/evaluation/tests/aggregate.rs::saved_aggregate_family_empty_keys_fact_count_and_original_error_repair` | Тест использует конструктор или тип тестовой рецептуры из storage/test_support.rs. Проверки не менялись. |
| `core/src/semantic_plan/evaluation/tests/aggregate.rs::aggregate_presentation_preserves_pre_group_filters_named_keys_and_fact_counts` | Тест использует конструктор или тип тестовой рецептуры из storage/test_support.rs. Проверки не менялись. |
| `core/src/semantic_plan/evaluation/tests/application.rs::grouped_filtered_application_preserves_input_and_keys_in_member_and_at` | Тест использует конструктор или тип тестовой рецептуры из storage/test_support.rs. Проверки не менялись. |
| `core/src/semantic_plan/evaluation/tests/application.rs::filtered_function_keeps_exact_population_guard_and_substitutes_underlying_fields` | Тест использует конструктор или тип тестовой рецептуры из storage/test_support.rs. Проверки не менялись. |
| `core/src/semantic_plan/evaluation/tests/application.rs::nominal_group_and_filter_bodies_bind_the_receiver_without_capturing_query_populations` | Тест использует конструктор или тип тестовой рецептуры из storage/test_support.rs. Проверки не менялись. |
| `core/src/semantic_plan/evaluation/tests/dates.rs::saved_date_after_filtered_temporal_max_preserves_owned_group_source_and_arithmetic` | Тест использует конструктор или тип тестовой рецептуры из storage/test_support.rs. Проверки не менялись. |
| `core/src/semantic_plan/evaluation/tests/dimension_product.rs::null_components_remain_tuple_facts_and_false_zero_empty_are_bound_values` | Тест использует конструктор или тип тестовой рецептуры из storage/test_support.rs. Проверки не менялись. |
| `core/src/semantic_plan/evaluation/tests/membership.rs::metric_as_dimension_uses_nonnullness_and_preserves_target_and_filtered_grouped_sources` | Тест использует конструктор или тип тестовой рецептуры из storage/test_support.rs. Проверки не менялись. |
| `core/src/semantic_plan/evaluation/tests/membership.rs::static_namespace_name_reads_reselect_current_cells_with_same_and_different_types` | Тест использует конструктор или тип тестовой рецептуры из storage/test_support.rs. Проверки не менялись. |
| `core/src/storage.rs::rollback_removes_formulas_names_users_and_refcounts` | Тест использует конструктор или тип тестовой рецептуры из storage/test_support.rs. Проверки не менялись. |
| `core/src/storage/bindings.rs::module_replacement_and_removal_release_owned_implementation_inputs` | Тест использует конструктор или тип тестовой рецептуры из storage/test_support.rs. Проверки не менялись. |
| `core/src/storage/bindings.rs::changing_physical_storage_creates_zero_logical_cells_and_ordinary_names_own_gc` | Тест использует конструктор или тип тестовой рецептуры из storage/test_support.rs. Проверки не менялись. |
| `core/src/storage/cells.rs::formula_versions_share_types_but_keep_results_and_names_independent` | Тест использует конструктор или тип тестовой рецептуры из storage/test_support.rs. Проверки не менялись. |
| `core/src/storage/cells/storage_tests.rs::file_scope_is_one_canonical_row_and_keeps_name_subscriptions_on_reopen` | Тест использует конструктор или тип тестовой рецептуры из storage/test_support.rs. Проверки не менялись. |
| `core/src/storage/cells/wave.rs::graph_error_roots_retarget_without_duplicate_references_and_repair_collects_them` | Тест использует конструктор или тип тестовой рецептуры из storage/test_support.rs. Проверки не менялись. |
| `core/src/storage/cells/wave.rs::diamond_substitution_evaluates_each_affected_cell_once` | Тест использует конструктор или тип тестовой рецептуры из storage/test_support.rs. Проверки не менялись. |
| `core/src/storage/modules.rs::anonymous_module_return_uses_export_users_and_retires_with_its_module` | Тест использует конструктор или тип тестовой рецептуры из storage/test_support.rs. Проверки не менялись. |
| `web/server/saved-address.test.ts::saved Cell and exact Name roundtrip independently of source position` | Сняты проверки веток Locator. Сохранены обратимое кодирование, точный адрес, неоднозначность и невалидный Cell. |
| `web/e2e/saved-explorer.spec.ts::saved logical declaration opens without SQL and clears on stale or malformed navigation` | Убран случай /e/. Сохранены открытие Name без SQL, просроченное имя и неверно закодированный адрес. |

Общие вспомогательные функции графовых тестов вызывают конструкторы из `storage/test_support.rs`. Замена псевдонима ExpressionPlan на Expr не меняет входы или условия тестов.

### Порция 1. Базовые dimensions

- `spec/dimensions_spec.lua`, «declares overlapping nominal subtypes with compatible identities», удалён. Опции `parent` и `identity` и требование совпадения представлений больше не существуют. Совместимость дочерних областей проверяет `d5_crossing_and_unknown_domains_fail_registration_even_when_hidden`, условия приведения точной области — `as_type_requires_containment_in_the_exact_target_set`. `dimension_rejects_the_removed_parent_option` проверяет снятую форму конструктора.
- `storage_representation_does_not_create_semantic_inheritance` заменён проверкой непересечения корня с числовой базой и наследования числового носителя у объявленного подмножества.
- Тесты деклараций на производных областях перенесены на публикацию формул. В проверках типизации, case и пересчёта исходные свойства объявлены на конкретных базах. Сохранены проверки точных ключей и конфликтов, типы результата и отсутствие Lua replay.
- В холодных сценариях aggregate и temporal число записей уменьшилось на два и одно соответственно. Убрано по одному ребру `cells.users` на корень, который больше не ссылается на тип представления. Проверки остальных записей и пересборок сохранены.

### Ключ группировки и библиотечный куб

- Проверка `spec.unit_cube_spec` для формы таблицы мер удалена вместе с `tq.cube`. Проверка отдельности Unit перенесена в `spec/unit_spec.lua`. Конструкция куба в отдельных процессах выполняет пользовательскую фабрику над теми же колонками фикстуры.
- Из SQL-проверок удалены утверждения о `GROUPING`, массиве `CubeLevel`, хеше схемы и служебных колонках транспорта. Эти механизмы удалены. Те же наборы входов проверяют значения мер, явные уровни, роли, окна и пустой итог. Частичный и полный куб теперь также проверяют все строки в compile-манифесте.
- Удалены проверки искусственного SQL-адаптера для `CUBE(...)` и флагов `GROUPING`, а также внутренние проверки `Type::Cube` и отличия формы Pair от tuple. Проекции, их точные входы, типы и сохранённые результаты проверяют tuple-фикстуры.
- Технический факт физической строки по-прежнему отклоняется обычными путями. Вариант `by={row=read}` удалён как часть недопустимого синтаксиса. Передачу таблицы вместо метрики-ключа проверяет отдельная точная диагностика.
- Сохранены точные проверки перезаписи графа при смене ключа. Удаление имён ключей, их ячеек и встроенного Pair уменьшило счётчики; все пять этапов сценария сверяются с точными числами записей.
- Транспорт Explorer больше не содержит grouping и groupKey. В примере Daily явно отфильтрованы строки без активности, что сохраняет ожидаемый отчёт. Отдельный SQL-тест проверяет, что кортеж с null-компонентом остаётся фактом.

### Порция 4. Тип итоговой колонки

Проверка полного куба в spec/compile_sql_fixtures.lua сравнивает даты сворачиваемой оси с текстом YYYY-MM-DD, сохраняет все уровни, суммы и строки с Unit. Проверка частичного куба сохраняет исходные даты фиксированной оси. SQL-проверка полного куба проверяет группировку и форматирование даты.

Проверки полного и частичного куба в app/tests/support/cubes.rs задают явную текстовую подпись User.id для колонок User | Unit. Проверки исходных фактов, независимых ролей, мер, уровней и переименования сохранены. Частичный куб сравнивает обе основные оси с текстовой подписью этого же User.

Фикстуры SQL imports и money явно задают строковую подпись для Number | String. Сверки по-прежнему проверяют все строки, их значения и логический тип объединения в описании колонки.

Три Rust-теста кортежей компилируют именованную или позиционную скалярную проекцию. Сохранены проверки SQL, который строит исходный кортеж с точными значениями, и проверка защиты от null всего родительского кортежа.

SQL-фикстура constants показывает компоненты кортежа в отдельных колонках. Она по-прежнему сверяет каждое значение, включая null-компонент, и построение кортежа в SQL.

### Порция 5. Обратный поиск в декодере

Тест явного декодера выполняет SQL для найденного и отсутствующего внешнего ключа. Он проверяет обе строки заказа, выбор именно указанного источника из двух реализаций и применение декодирования ключа. Отдельная проверка отличает допустимый поиск по независимому ключу собственного декодера от цикла в вычислении ключа. Прямые логические свойства и незаявленные чтения по-прежнему отклоняются, прежний тест теперь сравнивает полные сообщения.

Одна фикстура с двумя заказами выполняется в обоих порядках объявления декодеров. Проверка сравнивает CellId поля покупателя, CellId результата сохранённого модуля, SQL и параметры. Отдельные тесты при пересборке проверяют полные диагностики невыбранного источника, двух подходящих реализаций и цикла ключа, а также отсутствие публикации недействительного восстановления.
### Порция 6. Методы, навигация и формулы SQL

- Удалены проверки синтаксических подсказок для `:assign`, `:metrics`, `p:dimension`, `p:metric`, старых полей `project:derive` и имени модели внутри options. Новый тест сохраняет проверки области локального имени и обычной цепочки метрики, а также отсутствие подсказки для буквальных ключей и строк и позицию метода внутри return.
- Большие Rust-модули тестов перенесены вместе с исходными фикстурами. Проверка физического SQL-поля использует новую строку имени колонки вместо обёртки Physical.
- Проверки имён именованных произведений и их размера перешли в Rust. Lua-спека по-прежнему проверяет арность, повтор, недопустимый элемент и недопустимое имя.
- Таблица Rust проверяется для `:defined()` и отсутствия снятых методов `:doc()` и `:rename()` в автодополнении.


### Семантическое ядро

- В `spec/unit_spec.lua`, «keeps unit distinct from null, false, zero and the empty string», убрана проверка конструктора Unit из строки. `unit_literal_rejects_the_string_unit` проверяет полное сообщение публичного метода, а спека сохраняет различие факта Unit и строки.

### Эталоны редактора после порций 0–6

Снимки обновлены по исходникам финальной стопки после исправления навигации
локальных образов. Сравнение, позиции обхода и числовые пороги гейта сохранены.
В каждой модели проверены все UTF-16 позиции исходных файлов. Число запросов ниже
показано после объединения эквивалентных позиций существующим механизмом снимка.

| Модель | Позиций в новом снимке | Различимых запросов до → после | Непустых hover до → после | Непустых completion до → после |
|---|---:|---:|---:|---:|
| project | 488 | 185 → 177 | 44 → 42 | 141 → 135 |
| schema | 768 | 445 → 421 | 98 → 92 | 347 → 329 |
| reverse | 3 149 | 1 549 → 1 541 | 194 → 192 | 611 → 602 |
| builtins | 5 728 | 2 534 → 2 579 | 361 → 380 | 1 250 → 1 295 |
| dimensions | 4 850 | 2 199 → 2 169 | 398 → 398 | 1 345 → 1 338 |

- `project.lua:5`, `dimensions/schema.lua:5–7` и `reverse_sources.lua:5` больше
  не передают примитивный носитель при объявлении корня. Исчезли позиции
  подсказок на старых аргументах. Подмножество Bot использует `tq.dimension(core.User)`.
  `with_namespace` в текущих примерах вызывается через двоеточие.
- Промежуточные снимки гейта 260 содержали неверные ответы на получателях слева
  от присваивания. На `project.lua:5` получатель `example` теперь показывает
  namespace, а на строках 10 и 13 `Item` показывает свою размерность. Тот же
  принцип исправил 5 ответов в schema и 19 в reverse. Доступ к полю назначения
  проверяется отдельно.
- В `dimensions/builtins.lua:14–16` снимок включает запросы на новых
  позициях образа, проекции `value` и экспорта `Values`. Один вызов LSP не
  выбирает конкретное выполнение параметризованного декодера. Hover внутри
  него остаётся пустым, как для прежней группировки, и возвращается без
  ошибки запроса. В `dimensions/main.lua:20–24` нового снимка hover показывает
  тип образа ключа `email`, типы обеих локальных мер и опубликованный объект
  `sales`. Старые позиции группировки именованной таблицей удалены вместе
  с этим синтаксисом.
- Среди неизменённых строк исчезнувшие непустые ответы были подсказками на
  неподходящие позиции: удалённый `cube` на префиксе `tq.c` перед
  `catalog` в `dimensions/builtins.lua:10`, методы после `event.id.` в
  `reverse_sources.lua:53` и имена объектов после `core:` в
  `dimensions/storage.lua:17,25,32`. Новые списки также отражают единую таблицу
  методов. `defined` доступен на dimension, старые `doc` и `rename`
  удалены из списка методов dimension.
- Пороги непустых hover и completion 258/54, 244/69 и 105/29 остаются
  для builtins, dimensions и reverse соответственно. Наблюдаемые пары
  380/1295, 398/1338 и 192/602 выше этих порогов. Снимки не содержат
  диагностик примеров и ошибок запросов.


### Ревью 6. Инвентарь удалённых проверок

| Тест | Решение |
| --- | --- |
| `cube_preserves_null_groups_totals_and_window_partitions` | Снят вместе с прежним SQL-путём `CUBE`. Фикстуры фабрики проверяют строки null-групп, итог на пустом источнике и окна по явным ключам и уровням. |
| `restores_present_axes_before_discarding_transport_columns` | Удалён вместе с декодером `web/cube_rows.rs` и транспортными флагами. Типизированные роли и итог выводятся через обычную SQL-проекцию. |
| `cube_types_keep_named_roles_and_distinguish_levels_from_their_keys` | Удалён вместе с `Type::Cube` и `Type::CubeLevel`. У фабрики проверяются раздельные роли, уровень и ключи в исполненных SQL-фикстурах. |
| `constructor_hovers_read_the_completed_declaration` | Удалён тест выполнения устаревшего конструктора по позиции. Hover использует опубликованную ревизию и синтаксис сохранённого файла. |
| `resolves_declarations_assign_fields_and_visible_bindings` | Удалён путь навигации внутри `:assign`. Обычные присваивания и лексические связи проверяет `resolves_local_bindings_and_ignores_bare_keys_and_strings`. |
| `resolves_metric_fields_in_model_builders` | Удалены конструкторы модели и специальный hover их строковых аргументов. Чтение метрик через точку проверяет обычный hover. |
| `resolves_model_names_but_ignores_ordinary_strings` | Удалён строковый конструктор модели. Отсутствие hover у обычных строк проверяет `rejects_comments_and_all_lua_string_forms`. |

В `resolves_local_bindings_and_ignores_bare_keys_and_strings` убрана проверка
позиции запуска пробы. Проверки лексических связей и ключей таблицы сохранены.
Спека `projects owned named and positional tuple values through selected nullable metrics`
переименована в `rejects a missing role on a named tuple metric` и сравнивает
полное сообщение `no metric left`.

#### Снимки редактора после ревью

- `:declare` предлагается на пользовательских базах. Сняты предложения на
  встроенных базах и вычислимых множествах.
- Rust индексирует публичный `tq.catalog(options)` и показывает параметр
  `name` у `tq.file_namespace`. У `tq.one_of` остался один аргумент
  `values`. Hover ссылается на актуальные определения функций.
- Переименование локальной `pairs` сдвинуло позиции на строке 58
  `dimensions/builtins.lua`. На строках 16 и 36 `dimensions/main.lua`
  сменились получатели квалифицированных обращений. На совпадающих позициях
  ранее непустые ответы сохранились.
- На debug-бинарнике сняты 15 022 позиции и 6 965 запросов без диагностик и
  ошибок. Непустых hover и completion 382/1317, 400/1376 и 192/610 для
  builtins, dimensions и reverse соответственно. Строгое сравнение остаётся
  в серверном гейте с прежними порогами 258/54, 244/69 и 105/29.

### Ревью снимка 1e60438

- `token_diff_keeps_independent_changes_separate_and_ignores_trivia` перенесён в
  `token_diff_keeps_independent_changes_and_tracks_trivia`. Соседние правки
  по-прежнему различаются, комментарии и пробелы учитываются в карте координат.
  Независимость семантического хеша от форматирования проверяется отдельно.
- `invalid_materialized_columns_leave_the_saved_schema_readable` теперь передаёт
  валидный dimension с выбранным столбцом, у которого формула завершилась
  ошибкой. Проверяется полная диагностика столбца; отдельный
  `failed_module_discards_new_binding_before_schema_reads` покрывает отказ
  Lua после объявления физического источника.
- В `reference_display_inherits_a_bound_parent_label_and_rejects_a_nominal_result`
  смешанная скалярная формула `String | Number` проверяется по точным строкам
  SQL-результата согласно §7.8. Проверки полных сообщений для номинальной ссылки
  и кортежа сохранены.

#### Граница Lua

- Из `spec/named_product_spec.lua`, спеки `validates named product field syntax`,
  удалена проверка повторяющейся роли через список пар. Именованное произведение
  теперь принимает таблицу с полями, где Lua хранит один элемент на ключ.
  Проверки арности, типа поля и допустимости имени сохранены.
- `lua_shape_errors_stay_at_the_declaration_and_leave_other_records_intact`
  проверяет полные диагностики форм и сохранение деклараций из того же пакета.
- В `h_catalog_literals_attributes_and_storage_edits_use_typed_owned_bindings`
  проверка прежних `nil` для `source.value`, `source.values` и `source.map`
  перенесена в `lua_shape_errors_stay_at_the_declaration_and_leave_other_records_intact`.
  Каждый ключ проверяется по полной диагностике. Проверки SQL и неизменности
  логических ячеек при правке данных каталога сохранены.
- `top_level_use_checks_the_actual_frame_including_tail_calls_and_aliases`
  сравнивает полные диагностики сохранённого модуля вместо перехвата Lua-ошибки.
  Прямой вызов, вызов через алиас и хвостовые позиции сохраняют покрытие.

#### Алиасы, диагностики и эталоны редактора

- Ранее эталон `dimensions/main.lua` допустил `Null | false | true` для
  `confirmed.confirmed` после перехода на `exports.confirmed`. Тест
  `published_alias_of_defined_dimension_preserves_exact_member_type`
  проверяет исходный `Bool | Null`, сужение на локальном `Defined(f)` и
  сохранение `Bool` через второе опубликованное имя. Hover и completion
  снова показывают `false | true`.
- `exact_diagnostics_reject_additional_errors` ловит дополнительную
  диагностику. Тесты сравнивают полные сообщения, включая списки ошибок
  публикации и ошибки CLI.
- Lua-тест «rejects a missing role on a named tuple metric» заменён на
  «projects named and positional tuple components». Он сохраняет проверку
  отсутствующей роли и проверяет чтение именованных и позиционных проекций.
  Точные строки с разными значениями и порядком компонентов проверяют
  `sql.products.named_tuple_projections` и `sql.products.positional_tuple_projections`.
- `panicking_owner_handler_does_not_stop_later_requests_or_rebuilds` перенесён
  в `app/src/workspace_owner/tests.rs`.
- В Rust inventory 21 отсутствующее имя заменено действующим, 93 отмечены
  как удалённые. Исторические записи о прежних телах сохранены.
- В эталоне изменились 15 ответов алиаса и пять hover с сигнатурой
  `product(fields)` после изменения границы Lua. Набор из 6 965 запросов
  сохранился. JSON записан с отступами и сортировкой ключей. Манифест
  semantic-goldens.json хранит хеш эталонов для семантической версии 32.

#### Явные булевы ветки `Domain:case`

- `metric_case_checks_the_receiver_value_not_its_input_population` заменён
  тестом `case_membership_checks_the_related_fact_not_the_receiver`. Проверка
  теперь явно применяет `is` к связанному факту, как требует semantics §3.2.
- `case_pulls_back_branch_value_on_a_different_domain_with_the_same_static_type`
  заменён тестом `case_reads_a_related_metric_explicitly_on_the_receiver`.
  Тест отдельно проверяет обращение через связь и выбор значения на области
  dimension-получателя. Удалённое неявное применение к факту метрики больше
  не входит в контракт.
- `ordered_case_keeps_falsy_values_and_exhaustive_singleton_sets_without_filtering_rows`
  проверяет конечный набор значений через явные вызовы `is`, сохраняя проверку
  полноты веток, точных типов, falsy-значений и сохранения строк.
- `case_recovers_mixed_native_keys_from_distinct_selected_sources` проверяет
  тип составного ключа и исполняет итоговый SQL на двух одинаковых нативных
  идентификаторах из разных источников.
- `prepared_alias_keeps_the_defined_observation_for_application` сохраняет
  доказательство `Defined(f)` через именованный дескриптор с подготовленными
  полями.
- `typed_literals_keep_their_saved_carrier_and_sql_representation` переводит
  проверку даты в явное `is(tq.value(...))`. Аргумент остаётся одним фактом,
  сохраняя каноническую форму и типизированное сравнение.

- `lua_shape_errors_stay_at_the_declaration_and_leave_other_records_intact`
  сохраняет точный список и позицию диагностики, а также проверку следующей
  декларации. Для таблицы позиционных аргументов `tq.tuple` ожидается
  `use tq.tuple(x, y) for a positional tuple`.
- `only_project_loaders_grant_file_context_to_lua_chunks` проверяет объявление
  после ошибки в каждом случае. Динамический чанк не становится файлом для
  `tq.use` или экспорта функции при совпадении имени чанка с именем файла.
  Отдельно проверен вызов `coroutine.wrap(tq.use)`.

### Повторная проверка диагностик и эталонов редактора

- `typed_literals_keep_their_saved_carrier_and_sql_representation` связывает пять
  диагностик с опубликованными CellId метрик `stamp`, `same`, `same_day`,
  `named` и `classification`. Шестая диагностика указывает на исходный
  литерал `Time`.
- `name_cycle_cross_module_break_edge_repairs_dependents_and_collects_rejections`
  проверяет диагностики `cycle.a`, `cycle.b` и `dependent.value` с обоими
  связанными объявлениями. На родителе `58e0e3ad` тест получил два лишних
  сообщения. Проверки самоссылки, цепочки, разветвлённого цикла и D.7 также
  сверяют точные имена и продолжают проверять исправление после правки.
- `direct_alias_deletion_error_and_cycle_repair_preserve_independent_cells_and_metadata`
  различает пять затронутых имён. Пара `raw.a` и `out.c` может разделять
  CellId и при этом сохраняет две диагностики разных объявлений.
- `h_named_table_and_catalog_handles_keep_false_and_null_and_selected_column_names`
  проверяет исходную диагностику каталога, два самостоятельных каталога с
  одинаковой ошибкой и восстановление. На `58e0e3ad` вместо одной исходной
  диагностики получены шесть копий и ещё две ошибки типа получателя.
- `h_two_named_catalogs_with_one_schema_keep_distinct_stable_physical_keys`
  по-прежнему проверяет раздельные ключи, SQL и изменение строк без новых
  логических ячеек. Для повторного объявления ожидается исходная диагностика
  занятого ключа у второго каталога.
- `inverse_recovery_keeps_firm_ambiguity_after_a_second_lookup` повторно
  запущен на `1e60438` в совпадающей debug-сборке с одним добавленным телом
  теста. `cargo test --locked --manifest-path app/Cargo.toml --features sql-check
  --test integration declarations_api::recovery_rebuild::inverse_recovery_keeps_firm_ambiguity_after_a_second_lookup
  -- --exact --nocapture` завершился кодом 101. Вместо одной диагностики выданы
  две `ambiguous physical implementations for inverse lookup` в
  `demo/a_both.lua:8` и `demo/b_uses_a.lua:7`.
- Генератор эталонов записывает в каталог `TYPEQL_EDITOR_SNAPSHOT` файлы
  `<model>.json` в том же формате, который читает строгое сравнение.
  На `58e0e3ad` проверка формы обнаружила внешнюю обёртку `project`.

### Ревью стопки: типы, агрегаты и SQL

- `aggregate_rows`: колонка `flags = Observation.flag:sum(key)` удалена из
  проверки групповых агрегатов. `sum` и `avg` по Bool теперь ошибка с
  подсказкой `count` по `filter`; точный текст проверяет
  `types_sql::diagnostics_name_the_types_involved`. Проверки `flag_min` и
  `flag_max` (false как значение) сохранены.
- `aggregates`: публикация `flags = Deal.flag:sum{by=Deal.key}` заменена на
  `Deal.flag:max{by=Deal.key}` (та же форма графа и счётчики).
- `cubes::nested_cube_counts_seller_groups_at_the_selected_subtotal`: число
  повторных групп считается `count` по `filter(readings:gte(2))`; группа без
  повторов теперь даёт `null` вместо `0` (агрегат без наблюдений, §6).
- `set_operators_use_metric_populations_and_typed_singletons`: тип
  `tq.Integer & tq.value(tq.Integer,1)` нормализуется до `1`.
- `top`: диагностика `top by` называет тип `String` вместо тега `atom`.
- Именованные ключи окон (`order_by={first=..., second=...}`,
  `order_by={group_hour=hour}`) в `builtin_dimensions_spec` и `saved_types`
  заменены списками в том же порядке. Таблица с именами теперь точная ошибка,
  её проверяют `types_sql::window_keys_reject_named_tables` и новая проверка
  в `builtin_dimensions_spec`.
- Позиционные опции `to_date`/`to_datetime`/`to_time` удалены: в ядровом тесте
  ошибочная единица `week` передаётся таблицей `{unit='week'}`.
- Тексты диагностик с пустыми именами типов (`literal type  is incompatible
  with expected `, `... metric type any|string|atom`) заменены именами типов
  TypeQL в существующих тестах.
- `spec/compile_models/contracts.lua` (запрос `subtotals` в
  `spec.compile_sql_fixtures`): `repeat_sensors` считается
  `selected:filter(rows.readings:at(selected):gte(2)):count()` вместо `sum`
  по Bool. Ожидаемый результат `{sensors=2, repeat_sensors=1}` не изменился;
  при отсутствии повторов значение было бы `null` вместо `0` (§6).

### Ревью стопки: граф модуля и диагностики

- `d2_file_namespaces_defaults_and_definition_file`: повторный
  `tq.set_default_namespace` теперь сообщает пользовательский текст с местом
  первого вызова (§7.2) вместо Debug-формы ключа проекта.
- `d3_use_options_only_transform_metrics_and_include_is_explicit`: поставщик
  объявляет метрику `unused`, потому что `hide={'unused'}` для отсутствующей
  метрики теперь ошибка с именем метрики и namespace. Проверки видимых имён не
  менялись; ошибки опций проверяет
  `module_diagnostics::use_options_name_only_existing_metrics`.
- Свёртка каскадов в `cell_errors` больше не опирается на имена сайтов
  `binding_catalog`/`binding_source`: выражение, чья ошибка унаследована через
  входы от другой диагностированной ячейки того же файла, не даёт второй
  диагностики. Метрика с ошибкой собственной формулы сохраняет свою
  диагностику (правило литерала Time); метрика на ошибочном домене и проверка
  её семейства сворачиваются так же, как выражения. Проверяют `storage::cells::tests::an_inherited_site_error_folds_into_its_diagnosed_origin_in_the_module`,
  `storage::cells::tests::the_error_report_skips_inputs_without_a_formula` и
  `module_diagnostics::one_cause_is_reported_once_at_its_origin`.
- Метрика на домене с ошибкой публикуется с ошибочным значением (имя,
  переход, проверка дубликатов, исходная причина у читателей), но в файле
  домена отдельной диагностики не даёт: причина остаётся одной диагностикой
  у домена.
- `aggregate_saved_provider_key_value_changes_and_repair_preserve_consumer_execution`:
  `tq.use('out',{only={'total'}})` получает ячейку проверки имён опций, поэтому
  первая сборка создаёт 93 ячейки вместо 91 (655 записей вместо 649, 72 имени
  и 53 пользователя имён вместо 71 и 52). Остальные счётчики не менялись.
- `saved_type_aliases_format_exact_nullable_and_shortest_union_covers`: после
  удаления объекта `Good` из namespace он удаляется и из `only`; иначе
  `tq.use` сообщает об отсутствующем имени. Проверки типов не менялись.
- `h_two_named_catalogs_with_one_schema_keep_distinct_stable_physical_keys`:
  `from` над отклонённым каталогом объявляет восстановление с ошибкой
  источника, поэтому при подсчёте ключей каталогов пропускается привязка
  этого `from` (строка 6). Проверка единственного ключа и текста дубликата
  сохранена.
- `saved_syntax_reaches_graph_users_and_editor_queries_with_the_current_span`:
  итоговая проверка ожидает пять копий причины вместо восьми. Каждый файл
  сообщает причину один раз: `bad.lua`, `dynamic.lua`, `forward.lua`,
  `model.lua` и метрика `mirror` в `reader.lua`. Метрика `following` (читает
  `mirror` на том же ошибочном домене) и проверки семейств обеих метрик
  больше не повторяют ту же причину в `reader.lua`. Проверки исходной
  диагностики, читателей по модулям и восстановления не менялись.

### Ревью стопки: хост, привязки, установка

- `module_graph::tests::invalid_materialized_columns_leave_the_saved_schema_readable`
  и `declarations_api::invalid_physical_column_is_diagnosed_reactively_without_hiding_other_tables`:
  `schema` больше не опускает таблицу с ошибкой, а перечисляет её как
  `{"schema","table","skipped":<причина>}` рядом с читаемыми таблицами.
  Ожидания дополнены этой записью; проверки читаемых таблиц и диагностик не
  менялись.

### Ревью стопки: граница Lua и подлинность файла

- `spec/packaging_spec.lua`: проверка `type(debug.getupvalue)` и
  `require('typeql.native').request` описывала доверенный процесс, а не код
  модели. Спецификации SDK остаются доверенными (белый ящик), поэтому эта
  проверка заменена отдельным случаем: окружение модели не видит `debug` и
  `package`, `require` отказывает для `typeql.native`, `typeql._host`,
  `typeql.runtime.*`, `debug`, `package` и `_G`, `load` не принимает байткод.
  Проверки ABI и пустого `package.cpath` сохранены.
- `worker::tests::live_lua_worker_rebuilds_after_a_transient_cli_command`:
  модуль модели больше не может читать `typeql.native.reference_generation`.
  Поколение читает только доверенная CLI-команда: после первой пересборки и
  после второй. Проверяется тот же исполнитель и рост поколения ровно на
  единицу; сравнение поколения пересборки с поколением CLI-команды удалено.
- `declarations_api::only_project_loaders_grant_file_context_to_lua_chunks`:
  дополнительно проверяется строка вызова (5) для всех случаев, включая
  `coroutine.wrap(tq.use)('core')`.

### Ревью стопки: опции `tq.use` называют только метрики

Причина для всех записей: semantics §7.3 — `only`, `hide`, `rename`, `prefix`,
`suffix` действуют только на метрики; имя неметрического объекта в опции
`tq.use` или view — ошибка регистрации. Выбор псевдонима типа через опции
был старым поведением.

- `file_visibility::saved_visible_type_aliases_choose_shortest_then_lexical_and_share_completion_context`:
  `tq.use('demo',{hide={'LongName'}})` заменён на `tq.use('demo')`. Показ `AA`
  (самое короткое, затем лексически первое имя), провенанс, completion и
  отсутствие пересчёта при наведении не изменились. Добавлена точная проверка
  отказа `tq.use option hide: no metric LongName in namespace demo`.
- `file_visibility::saved_type_alias_views_and_provider_edits_read_current_names_without_lua_on_requests`:
  `tq.use('types',{only={'Alias'},rename={Alias='Visible'}})` заменён на
  `tq.use('types')`; шаг «переименование `Alias='V'` не меняет показ» заменён
  точной проверкой отказа (`only` и `rename`: no metric Alias in namespace
  types) и последующим корректным сохранением потребителя. Показ `Alias`, затем
  `LongName` после правки поставщика без Lua сохранены; счётчик запусков
  потребителя теперь `xxx` (начальная загрузка, отклонённое и исправленное
  сохранение).
- `file_visibility::saved_type_aliases_do_not_replace_exact_subtypes_or_use_hidden_exports`:
  `only={'X','Narrow'}` заменён на метрическую опцию `only={'value'}`,
  `only={'Boolean'}` — на `only={'flag'}`; ожидания `Narrow`, домен `X` и
  `Boolean` прежние. Шаг `hide={'Boolean'}` (скрытый экспорт) и прежний
  `only={'X','Narrow'}` заменены точными проверками отказа.
- `file_visibility::saved_type_aliases_format_exact_nullable_and_shortest_union_covers`:
  список объектов `only={'A','B','C','D','N','Good'}` заменён на `tq.use('demo')`,
  «полный» вариант оставляет только метрики `nullable`, `narrow`, `all`.
  Ожидания форматирования (`Good | N`, `A | B`, `A | B | C | N`, `AB | CD`, `AB`,
  completion) прежние. Добавлена точная проверка отказа для объектных имён
  `A`, `B`, `C`, `D`, `Good`, `Input`, `N`.
- `file_visibility::saved_type_aliases_use_executed_include_and_metric_views`:
  `include` больше не применяет `hide{'Hidden'}`/`rename{Text='Word'}` к
  псевдонимам типов, `tq.use('all')` без `only={'p_Word_s'}`; показ `Text` и
  `Hidden` через выполненный `include` с `prefix`/`suffix` прежний. Добавлена
  точная проверка обеих ошибок (`include option hide/rename …` на строке 3 и
  `tq.use option only: no metric p_Word_s in namespace all` на строке 4).

## Тяжёлый SQL Snowflake (2026-11-24): фикстура трёх источников и замеры

- Новая модель `spec/sql_models/three_sources.lua` и группа `three_sources` в
  `spec/sql_suite.lua`: три сырых источника (два с `{inverse=true}` ключом, один
  без ключа), `one_of` + `all:case`, `from(..., {identity='id'})`, фильтр по дате.
  Строки ожидания вычислены вручную. Повтор строки в бесключевом источнике в
  фикстуру не входит: без явной группировки копий он нарушает объявленный
  inverse `Purchase.id` (доверенное ограничение); повторы покрывает
  `reverse_sources` с явной группировкой копий.
- `check_shape` (`app/examples/support/sql.rs`) получил `max_bytes`, точные
  `metrics` (bytes, max_line, fact_joins, semi_joins, variant_joins, windows,
  unions, union_alls) и точные `counts` по фрагментам; каждая проверка формы
  печатает строку `sql-metrics`. Формы `three_sources` фиксируют точные числа.
- Запросам `reverse_sources*` (events, count) добавлена пустая форма `shape={}`
  только ради печати метрик; ожидаемые строки прежние.
- Смена SQL без смены строк: ключевое чтение строит идентичность строки из
  объявленного ключа без окна; чтение без запрошенной идентичности не тянет все
  колонки; непересекающиеся по тегам ветви `one_of` с одной строкой на факт
  соединяются `UNION ALL` без окна конфликта; `x:is(ветвь)` на факте такого
  объединения проверяет тег ключа вместо `IN (SELECT …)`. Существующие фрагменты
  `decoded_union` (в т.ч. `TO_VARIANT(... ) AS "__typeql_fact_identity"`) не
  изменились.
- `spec/compile_sql_fixtures.lua` `manager_case`: точный текст SQL обновлён.
  Идентичность строки чтения там не запрашивается, поэтому CTE чтения больше не
  содержит все колонки и окно `ROW_NUMBER() OVER (PARTITION BY ARRAY_CONSTRUCT(…))`;
  каждый потребитель читает только свои колонки. Ожидаемые строки прежние.
- `declarations_api::h_repeated_reads_of_one_handle_share_one_execution_local_row_identity`
  и `persistent_model::set_union_fact_identity_survives_saved_plan_and_result_restarts`:
  повторные чтения `a`/`b` теперь берутся из бесключевого источника `raw_items`
  и объединяются через `one_of` с ключевым источником `items`, поэтому
  идентичность строки чтения действительно нужна. Проверка «ровно одно
  `ROW_NUMBER() OVER (PARTITION BY ARRAY_CONSTRUCT(`» сохраняет смысл: два чтения
  одного дескриптора делят одну нумерованную идентичность. Ожидаемые строки
  расширены строкой ключевого источника; повторных строк нет.
- `declarations_api::h_author_scope_fixes_physical_names_and_exact_only_survives_new_properties`:
  вид показывает `id` и `quantity`, чтобы проверка физического имени `RAW_ID`
  оставалась содержательной (неиспользуемые колонки больше не читаются).
- `target_acceptance::c6_physical_binding_changes_sql_but_creates_no_logical_cells`:
  вход показывает `id` и `name`; переименование физической колонки `id`
  меняет SQL (`ACCOUNT_ID` вместо `USER_ID`), проверки отсутствия новых
  логических ячеек прежние.

## Ревью 7, исполнитель C (протокол, хост, настройки выполнения)

- `app/src/descriptor.rs` `execution_section_accepts_only_known_integer_limits`
  заменён на `execution_section_is_left_to_execution_and_other_keys_are_unique`:
  форма секции `execution` больше не проверяется при чтении дескриптора (иначе
  ломались все команды). Её ошибки с ключом и источником перенесены в разрешение
  лимитов и проверяются в `execution_doctor::configuration_errors_name_key_and_source_and_affect_only_execution`.
  Повторный ключ вне `execution` — ошибка дескриптора.
- `lsp_security::edits_and_explicit_cancellation_do_not_wait_for_unrelated_explorer_work`:
  наведение на `file:///missing.lua` (вне рабочей области) теперь отвечает
  «Файл выражения находится вне рабочей области» вместо «Файл выражения удалён»;
  удалённый файл внутри области по-прежнему «удалён» (`requests::locator_tests`).
- Новый замер `saved_rebuild::three_thousand_one_line_publications_cold_check`
  (ignored, без порога) дополняет исторические 2k и 20k, которые не менялись.

## Ревью 7, исполнитель E (семантика и типы)

- `declarations_api::saved_types::saved_type_inspection_preserves_temporal_precision_and_nullable_windows`:
  `category` (`Event.category:top{by, other='Other'}` над `String | Null`)
  теперь `Null | String`: `top` строгий, факт с `null` остаётся `null`,
  `other` получает только ненулевые категории вне лидеров (§3, шаг 4.2).
- `declarations_api::types_sql::filter_predicate_must_be_applicable_to_the_receiver`
  и `declarations_api::module_diagnostics::one_cause_is_reported_once_at_its_origin`:
  область получателя в сообщении названа с пространством имён (`t.Row`).
- `declarations_api::types_sql::diagnostics_name_the_types_involved`:
  подсказка ключа агрегата предлагает `D.name` только для именованного
  dimension, на фактах которого определена метрика ключа. Для анонимного
  фильтра (прежняя заглушка `F.buyer`) и для ключа `Gift.buyer` над `Deal`
  (метрики `Deal.buyer` с этим ключом может не быть) — общая подсказка
  «derive the key from the aggregated dimension».
- `declarations_api::images::display_setting_is_reserved_and_unique_on_equivalent_dimensions`
  и строка `Item.x = Item._value + 1` в `declarations_api`: чтение `_value`
  в формуле сообщает правило §7.8 вместо `no metric _value`.
- Строка `tq.one_of{Item}` в `declarations_api`: одна часть допустима
  (это её множество), проверка заменена на `tq.one_of{}` с сообщением
  `tq.one_of expects a non-empty array of dimensions`.
- `declarations_api::aggregate_rows::e1_e3_aggregate_observations_keep_zero_null_temporal_types_and_unit`:
  `Bool` неупорядочен (§3.4), поэтому `flag:min/max` заменены на
  `flag:count` и `flag:uniq`; покрытие «`false` — значение, `null` пропущен»
  сохраняется (в группе 1 `false` и `null` дают 1 и 1).
- `file_visibility` (`support/aggregates.rs`): метрика `flags` считает
  `Deal.flag:count{by}` вместо `max` по `Bool`; проверка перезапуска
  потребителей не зависит от значения.
- `spec/reverse_source_model_fixture.lua`: копия `enabled` берётся не через
  `min` по `Bool`, а через `case` в 1/0, `min` и `eq(1)` — то же «все
  ненулевые значения true», результат `null` без наблюдений.

## Ревью 7, исполнитель A: публикации ключей и тёплая сборка

- `storage::cells::users::tests::one_name_keeps_one_owner_and_reference_on_idempotent_assignment`:
  убрана третья публикация тем же значением из модуля `two`. Точный ключ
  допускает одну публикацию даже того же объекта; публикация другого модуля
  теперь ждёт по адресу `Parked` (покрыто соседним тестом), а не схлопывается.
- `storage::cells::users::tests::rejected_replacement_preserves_users_and_retarget_releases_old_cell`:
  публикация занятого ключа из другого модуля не отвергается, а ждёт ключ с
  `blocked_metric_key`; повтор в том же модуле по-прежнему даёт точный текст
  `duplicate export shared.value`.
- `module_graph::tests::invalid_materialized_columns_leave_the_saved_schema_readable`:
  `skipped` и диагностика показывают исходную причину (`invalid declaration`)
  вместо каскадного `stored column must represent a metric`.
- `support/domain_selection.rs`: проверка равных областей и повтор точного
  ключа дают один текст `duplicate export ns.name`; вариант
  `duplicate metric domain` удалён.
- `storage::cells::tests::a_name_publication_replaces_roots_without_rewriting_retained_names_or_cells`
  и `storage::cells::names::saved_wave_tests::saved_wave_ownership_preserves_other_modules_and_new_top_level_names`:
  объявление, которое выполняемый заново модуль ещё не повторил, больше не
  видно как текущее во время выполнения (холодная сборка его не видит);
  оно остаётся только прежним именем до завершения области модуля.

## Ревью 7, исполнитель D (привязки и SQL)

- `spec/sql_suite.lua`, группа `three_sources`: ветви с разными тегами не
  делят факт, поэтому популяция декодера вычисляется по ветвям рядом с их
  чтением и склеивается `UNION ALL`. Ожидаемые метрики формы изменены с
  `variant_joins=3, fact_joins=3, windows=1` и пяти `ARRAY_CONSTRUCT('read:`
  на нули; пределы размера уменьшены с 11500/6500 до 5500/2500 байт.
- `spec/sql_suite.lua`, `nominal_identity.actor_positions`: у сделки 8 нет
  актёра, ключ `partition_by` равен `null`, поэтому позиция `null`, а не 1
  (semantics.md §3.4).
- `declarations_api::h_named_sources_use_explicit_union_case_and_keep_equal_external_ids_distinct`,
  `declarations_api::h_repeated_reads_of_one_handle_share_one_execution_local_row_identity`
  и `persistent_model::set_union_fact_identity_survives_saved_plan_and_result_restarts`: счётчик
  `ROW_NUMBER() OVER (PARTITION BY ARRAY_CONSTRUCT(` теперь 0, а не 2/1/1 —
  ветви вычисляются рядом с чтением, нумеровать строки не нужно. Проверка
  результатов на SQLite не изменилась.
- Новые: группы `robux` и `inverse_keys` в `spec/sql_suite.lua`, модели
  `spec/sql_models/robux.lua` и `spec/sql_models/inverse_keys.lua`; тесты
  `physical_bindings::decoder_property_of_another_identity_than_its_inverse_is_rejected`,
  `physical_bindings::reference_read_uses_the_single_implementation_of_its_metric`;
  тесты адаптера `raw_division_by_zero_fails_like_snowflake` и
  `default_null_order_matches_snowflake` в `app/examples/support/sql.rs`.
- `semantic_plan::evaluation::tests::case::ordered_case_keeps_falsy_values_and_exhaustive_singleton_sets_without_filtering_rows`:
  вместо «в SQL нет `WHERE`» проверяется, что единственный `WHERE` — это
  исключение строк чтения с `null` в объявленном ключе («Нарушенный ключ»);
  условия ветвей по-прежнему не фильтруют строки.
- `declarations_api::images::display_of_a_tuple_requires_an_explicit_scalar_formula`:
  точный текст ошибки теперь называет колонку — `display column pair requires
  a common SQL scalar type` вместо сообщения без имени (пункт 5.9).

## Ревью 7, исполнитель B (песочница Lua, модули)

Код модели больше не видит `io`, `os`, `loadfile`, `dofile`, `getmetatable`
(semantics.md §3.3), а внешних входов модели больше нет: прочитанный
моделью файл или переменная окружения не являются входом (architecture.md
§4.3). Доверенный код (`typeql --run`, команды спецификаций, `worker --run`
в `engine_host::tests`, `spec_load` в `worker::tests`) сохраняет `io`/`os`;
такие тесты не менялись.

- Счётчики выполнений. Модели больше не дописывают `x` в файлы
  `calls`/`executions`/`builds`/`consumer-executions` и т. п.; число
  выполнений модуля читается из журнала рабочей области
  (`app/tests/support/executions.rs`: `module_executions` — события
  `module` с `executed` или `failed`; `constructor_executions` — сумма
  событий `constructors`, то есть промахов мемо экспортированных функций и
  функций пространства имён). Ожидаемые числа те же, что были длиной
  файла. Затронуты: `target_acceptance` (все тесты со счётчиками
  потребителя и фабрик), `file_visibility` и подмодули `support/{application,
  aggregates,dates,membership,projections,nil,case,dimension_products}`,
  `declarations_api` и `support/domain_selection`, `lsp_inputs`,
  `persistent_model`, `support/saved_lsp` (`builds()`), `cli::ready_explorer_reopens_without_replaying_model_and_preserves_its_description`,
  `worker::tests` (`Fixture::builds`, `saved_failure_before_late_import_keeps_original_cause_and_repairs`).
  Строка со счётчиком в многострочных исходниках заменена пустой строкой,
  чтобы позиции диагностик и определений не сдвинулись. Повторное выполнение
  потребителя, которое раньше вызывалось заменой `write('x')` на
  `write('y')`, вызывается заменой константы `local marker='x'` на `'y'`
  (`d9_cached_return_keeps_its_live_name_when_a_consumer_is_replayed`,
  `d6_symbolic_domain_changes_have_the_same_exact_identity_as_a_fresh_build`).
- «Файл не выполнялся»: маркеры `outside-calls` и `inspection-executed` в
  `file_visibility::outside_model_editor_reads_explicit_saved_names_and_sdk_without_executing_uses`
  и `saved_builtin_inspection_is_read_only_and_callable_aliases_keep_code_metadata`
  заменены проверкой, что в журнале нет выполнения модуля `view`.
- Удалён `declarations_api::f1_ordinary_byte_input_reexecutes_its_module_and_scalar_consumer`:
  модель читала `input.lua` через `io.open` и `loadfile`; байтовых входов
  модели больше нет (architecture.md §4.3). Зависимость от значений и кода
  через `require` проверяет `f1_ordinary_require_values_and_code_reexecute_the_dependent_module`.
- Удалён `worker::tests::saved_user_byte_reads_invalidate_after_function_metadata_scans`:
  модель читала `external.lua` через `io.open`; это больше не вход. Тот же
  файл как `require` проверяет соседний тест с `external.lua`.
- Удалён `declarations_api::symbolic_metatables_are_protected`: модель не
  может получить метатаблицу (`getmetatable` отсутствует, semantics.md
  §3.3); отсутствие глобала проверяет `model_sandbox`.
- `declarations_api::model_code_cannot_reach_sdk_internals_or_load_binary_chunks`:
  убраны случаи `loadfile`/`dofile` двоичного чанка (их нет в модели, а
  записать чанк модель тоже не может); проверка двоичного `load` осталась.
- `declarations_api::only_project_loaders_grant_file_context_to_lua_chunks`:
  корень проекта подставляется в исходник тестом (`local root = [[…]]`)
  вместо `os.getenv('TYPEQL_ROOT')`.
- `nil::undeclared_module_global_is_owned_error_and_repair_preserves_standards_require_and_external_reads`
  переименован в `…_preserves_standards_and_require`: убрано
  `os.getenv('PATH')` — внешнего чтения в модели больше нет.
- `lsp_security::local_projects_use_the_normal_runtime_by_default` заменён
  на `local_projects_keep_the_model_sandbox_by_default`: раньше
  неограниченный режим LSP давал модели запись файла, теперь и в нём
  `io`/`os` недоступны, и тест проверяет именно это.
- `lsp_security::real_editor_worker_blocks_the_metatable_escape_and_host_library_mutation`:
  убран маркер `escaped` (запись файла невозможна); побег через метатаблицу
  по-прежнему ловит `assert` в модели, а ответ hover требует успешной сборки.
- `workspace_owner` (проверка токена веб-API): исходник атаки больше не
  пишет файл; проверяются прежние ответы 403.
- `workspace_owner::semantic_errors_commit_but_executor_failures_roll_back_until_retry`:
  вид сбоя задаётся константой в сохранённом исходнике, а не файлом
  `repair.txt`; число запусков — это начатые выполнения модуля
  (`worker.start` операции `module`), включая оборванные. «Таймаут» — цикл
  копирований по мегабайту (одна инструкция Lua на итерацию), он упирается
  в срок пересборки 3 с задолго до бюджета инструкций. «exit»: модель не
  может завершить свой процесс, поэтому тест убивает исполнителя `SIGKILL`
  снаружи, пока цикл выполняется.
- `saved_rebuild::save_during_rebuild_waits_for_the_next_revision` и
  `failed_rebuild_rolls_back_and_next_request_retries_pending`: модель больше
  не останавливает себя через `os.execute('kill -STOP')`. Ворота — конечный
  цикл (1e8 итераций, ниже бюджета); тест ждёт по журналу начатого
  выполнения модуля (во втором тесте — после выполнения `demo.first`),
  находит процесс исполнителя рабочей области и сам посылает `SIGSTOP`,
  затем проверяет, что выполнение ещё не завершилось.
- `support/saved_lsp::model(delay, …)`: задержка через `os.clock` заменена
  циклом `string.rep('x', 1048576)` (`delay·300` итераций), он держит
  сборку не меньше прежнего и далеко от бюджета инструкций.
- `lsp_security` (три теста занятого сборщика) и `lsp_cancellation`: начало
  пользовательского кода определяется по журналу (`worker.start` операции
  `module` без `worker.stop`), а не по файлу `running`; занятый цикл —
  `local n=0 while true do n=n+1 end`.
- `lsp_cancellation::cancellation_and_shutdown_interrupt_busy_workers_and_queued_requests`:
  прежнее утверждение «сохранённый сборщик продолжает работать после отмены
  всех запросов» (сердцебиение через `os.clock` и файл) заменено обратным по
  semantics.md §3.3 «Отмена запроса прерывает исполнение»: когда отменены
  все ожидающие пересборки, владелец прерывает её Lua — в журнале выполнение
  модуля закрывается `worker.stop` с причиной `TypeQL request cancelled`, а
  следующий запрос начинает выполнение заново. Переменная
  `TYPEQL_LSP_TRUST_PROJECT` (доступ к записи) из теста убрана.
- `storage::tests::changed_code_refreshes_policy_and_an_incompatible_engine_resets_the_cache`:
  консервативность модуля по-прежнему даёт присваивание глобалу;
  `os.getenv` заменён литералом.
- `storage::calls::code::tests::write_only_code_does_not_disable_memo_or_add_output_files_to_its_key`
  переименован в `unrelated_project_files_do_not_enter_an_exported_function_key`:
  функция больше не пишет файл (записи нет в модели); проверяется, что
  посторонний файл проекта не входит в ключ мемо, а непрозрачное состояние
  замыкания по-прежнему отключает мемо.
- Каждый `require` — зависимость модуля, даже без использования результата
  (architecture.md §4.3); разделение `imports`/`value_imports` в политике
  модуля удалено. Поэтому в `declarations_api::physical_bindings::schema_reports_a_table_that_became_invalid_and_keeps_the_others`
  и в общем помощнике `broken_source_reports`
  (`recovery_over_a_source_that_became_invalid_reports_the_same_cause_warm_and_cold`,
  `lookup_over_an_invalid_candidate_keeps_the_same_report_warm_and_cold`)
  после правки `demo/schema.lua` выполняются `demo.schema` и точка входа
  `demo.model`, которая подключает его оператором `require`; модуль хранения
  по-прежнему не выполняется. Диагностики не изменились.
- Опции представления проверяются один раз в вызове, создающем шаг
  представления (`:only`/`:hide`/`:rename` — метка `namespace view`,
  таблица опций `tq.use(ns, {…})` — метка `tq.use`), в том числе для
  неиспользуемых представлений; `tq.use(v)` и `include(v)` больше не проверяют
  уже созданное представление. Каждый шаг даёт свою диагностику.
  `file_visibility::saved_type_aliases_use_executed_include_and_metric_views`:
  прежняя одна ошибка `include option hide…; include option rename…` стала
  двумя диагностиками строки 3 с меткой `namespace view option`.
- Там же (§4.3): после правки провайдера, который точка входа `demo.model`
  подключает оператором `require`, `demo.model` выполняется снова, а
  потребитель — нет. Ожидаемый список модулей стал
  `["demo.provider", "demo.model"]` (или `[<изменённый модуль>, "demo.model"]`),
  `modules_executed` вырос на 1, а `writes` — на 1 (строка модуля
  `demo.model`) в `file_visibility::{module_replacement_keeps_outputs_redeclared_after_a_foreign_reference,
  namespace_include_refreshes_saved_reads_after_exports_and_dependencies_change}`
  и в помощниках `support/{aggregates,application,dates,dimension_products,
  membership,nil,projections}.rs`. В `aggregates` холодная сборка создаёт 92
  ячейки вместо 93 (изменение другого исполнителя, проверка самой ячейки не
  ослаблена).
- `declarations_api::physical_bindings::schema_reports_a_table_that_became_invalid_and_keeps_the_others`:
  модуль хранения и `schema` сообщают исходную причину
  `declare requires a declared base dimension` вместо каскадной
  `stored column must represent a metric` (шаг 5.8).
- Там же (§4.3) в `declarations_api`: `changed_alias_revalidates_base_provenance_without_replaying_the_consumer`,
  `invalid_physical_column_is_diagnosed_reactively_without_hiding_other_tables`,
  `saved_named_dimension_accepts_another_module_field_without_lua_replay` —
  в списке модулей добавлен `demo.model`; `recovery_rebuild::inverse_recovery_retries_unchanged_consumer_after_provider_is_repaired`
  — `modules_executed` 2; `recovery_rebuild::inverse_recovery_reports_removed_provider_during_rebuild`
  — 4 (точка входа выполняется снова, и `demo.storage` теперь первым
  подключает `demo.a`, поэтому выполняются и они).
- `declarations_api::invalid_lua_declaration_keeps_the_rest_of_the_module`:
  случай `tq.set_default_namespace(ns:only{'id'})` заменён на
  `ns:only{'amount'}` — представление проверяется при создании, и
  несуществующая метрика `id` давала бы вторую, верную ошибку; проверяется
  по-прежнему `default requires an original namespace`.
- `declarations_api::module_diagnostics::namespace_view_options_name_only_existing_metrics`:
  ошибка ставится в строку создания представления (3) с меткой
  `namespace view option`, одинаково для `tq.use(view)`, `include(view)` и
  неиспользуемого представления (добавлен третий случай).
- `declarations_api::model_code_cannot_reach_sdk_internals_or_load_binary_chunks`:
  ошибка динамического чанка без позиции `.lua` ставится в строку модели,
  которая его вызвала (3), а не в строку 1.
- `target_acceptance::c4_graph_only_invalid_result_is_diagnostic_and_cli_failure`:
  после удаления метрики `a` представление `p:only{'id','a'}` неверно и
  сообщается в строке его создания (`namespace view option only: no metric a
  in namespace target`); вместо каскадной `stored column is absent from the
  current representation view` декодер сообщает исходную причину
  `no metric a` (шаг 5.8 исполнителя A).
- `saved_rebuild::one_of_twenty_saved_modules_executes_and_rebuilds_only_users`
  (исторический замер 2k, фикстура не менялась): точка входа подключает все
  модули, поэтому после правки `demo.m0` выполняются `demo.m0` и
  `demo.model` (§4.3); `modules_executed` 2, число новых ячеек прежнее.
- `saved_rebuild` (ворота `stopped_executor`): после начала выполнения
  модуля тест ждёт 300 мс, чтобы исполнитель прочитал исходник и вошёл в
  цикл до `SIGSTOP`; иначе сохранение во время остановки меняло исходник до
  его чтения (`module source changed while it was being loaded`).
- `engine_host_lsp::independent_modules_progress_and_cyclic_imports_finish_with_diagnostics`:
  цикл сообщается один раз, в модуле, чей `require` его замыкает
  (`cycle_b.lua`, строка 1 — хвостовой вызов не оставляет кадра), с цепочкой
  `cyclic module dependency: cycle_a -> cycle_b -> cycle_a`.
- `saved_syntax::saved_syntax_reaches_graph_users_and_editor_queries_with_the_current_span`:
  после синтаксической ошибки в `demo.bad` точка входа выполняется снова
  (её `require('demo.bad')` — зависимость, §4.3) и останавливается на нём,
  как холодная сборка; `demo.reader` не выполняется и не имеет своих
  объявлений, поэтому для него ожидается пустой набор ошибок вместо двух
  унаследованных; `check` и `sql` сообщают причину 4 раза вместо 5.
  Отображение `demo/model.lua` сообщает причину сбоя модуля
  (`Invalid Lua syntax in module demo.bad`), а не `saved file has no
  returned dimension`. Остальные модули по-прежнему наследуют исходную причину.
- `syntax_propagation_tests::{a_broken_constructor_invalidates_the_whole_module_without_replay,
  an_unclosed_comment_replaces_the_previous_module_result_with_an_error}`:
  после синтаксической ошибки в `sample.models` модули, которые его
  подключают (`sample.alias`, `sample.project`), выполняются снова (падение
  подключённого модуля требует повторного выполнения, §4.3) и наследуют ту же
  исходную причину; ожидаемый список модулей — эти два вместо пустого.
- `worker::tests::repaired_disk_module_is_not_poisoned_by_previous_wave_failure`
  и `dynamic_require_failure_tracks_the_current_cause_while_other_modules_advance`:
  причина падения `external.lua` сообщается один раз — в `external.lua`;
  требующий модуль второй диагностики с тем же текстом в строке 1 не
  получает (раньше она появлялась, только если Lua сокращал имя источника).
  Второй тест запрашивает диагностику файла `external.lua`.
- Падение подключённого модуля сообщается один раз, в его строке: требующий
  модуль получает ту же ошибку с абсолютной позицией упавшего модуля (Lua
  сокращает длинные имена источников до `...`, такое имя восстанавливается),
  а сохранённая ошибка неисполненного модуля (`module_attempt_error`) теперь
  тоже содержит позицию, поэтому тёплая и холодная сборки совпадают. Ошибка
  без позиции (модуль не найден, цикл) ставится в строку `require`.
- `spec/lsp_sandbox_spec.lua`: модель без `io`/`os`, `getmetatable`,
  `loadfile`, `dofile`; новый случай проверяет собственные копии
  `string`/`table`/`coroutine` и `tq` у каждого окружения модели.
  `spec/packaging_spec.lua`: `require('typeql.json')` в модели — копия
  таблицы SDK (тот же `json.null`), а не она сама.
- `spec/compile_sql_fixtures.lua`, `manager_case`: в эталонный SQL добавлено
  `WHERE "read_…"."ID" IS NOT NULL` в каждом чтении таблицы с объявленным
  ключом `ID`; `constants`: вместо запрета любого `WHERE` проверяется, что
  он единственный и это фильтр ключа. Там же типы `false | true` заменены на
  `Bool` — это показ нормализованного объединения (шаг 4.7 исполнителя E).
- `file_visibility::own_export_without_use_is_not_visible_and_equal_domains_have_no_priority`:
  неоднозначное чтение и публикация его результата в одной строке дают одну
  диагностику `ambiguous metric a` (с related), а не две.
- `declarations_api::saved_top_ranks_summed_categories_and_labels_every_original_row`:
  чтение без `sensor` получает `null`, а не `Other` (строгий `top`), поэтому
  его значение 5 уходит из групп: `Other` = 10, общий итог куба = 50; в
  «category tie and null key» ключ 4 и в «rank on filtered input» ключ 15 имеют `bucket = null`.
- `declarations_api::saved_top_requires_a_compatible_fallback_and_positive_limit`:
  колонка `bucket` над `Sensor | Null` теперь nullable.
- Тип `Bool` показывается как `Bool`, а не `false | true` (шаг 5.9):
  `file_visibility::saved_type_aliases_do_not_replace_exact_subtypes_or_use_hidden_exports`,
  `file_visibility::saved_builtin_inspection_is_read_only_and_callable_aliases_keep_code_metadata`,
  `file_visibility::membership::membership_provider_value_target_and_error_repair_recompute_without_consumer_lua`,
  `saved_rebuild` (hover `**metric:** [\`Bool\`]`), `saved_syntax`, `engine_host_lsp`.
- `target_acceptance::c4_provider_name_repair_rebuilds_errors_without_consumer_lua`:
  каскад `Item.uses = i.total * 2` больше не печатается вторым
  `no metric missing_metric` в отчёте (шаг 5.8: причина показывается один раз
  в файле); проверка, что ячейки зависимых сохраняют исходную причину, осталась.

## Вывод восстановимых метрик (ревью 7, исполнитель G)

`from(source)` без builder, `from(source, {identity = ...})` и частичный
builder выводят поля по правилам семантики §5.4.1. Решения по тестам:

- `declarations_api::h_requires_explicit_builder_inverse_and_a_qualified_complete_decoder`:
  сняты случаи `from(source)` → «from requires an explicit builder function» и
  builder без `amount` → «decoder is missing target metric amount»: теперь оба
  поля выводятся прямым чтением, а ошибки нет. Случай без `identity` ждёт
  ошибку builder (единственная тотальная инъективная `id` выбирается сама).
  Добавлен случай `from(source, 7)` с ошибкой опций.
- Автовывод возвращён для сценария `dimensions_spec`: «selects an explicit
  physical source and recovers projections automatically» — его покрывает
  `recovery_derivation::deals_table_derives_all_three_fields_without_a_builder`
  (переименованные колонки, прямые поля, ссылка через `User.id⁻¹`, висячий
  ключ даёт `null`, объяснение в `typeql schema`).
- `dimensions_spec`: «uses an explicit decoder for a stored normalization»:
  `User:from(source)` больше не требует builder как такового; ожидается
  ошибка поля `email` (LOWER не обращается), явный decoder сохранён.
- Сценарии «does not turn a stored sum into either of its alternatives» и
  «rejects incomplete or lossy formulas atomically» по-прежнему на builder:
  арифметика и прочие функции не обращаются, ошибка называет поле
  (`recovery_derivation::arithmetic_is_not_inverted_and_a_builder_sets_only_that_field`).
- Новые тесты с точным текстом: `recovery_derivation::*` — ссылка без
  выбранной реализации ключа, `User | Bot` с пересекающимися ID без и с
  различителем ветви, nullable-кортеж без и с признаком наличия.

## Ключ строки и SQL без служебной идентичности (ревью 7, исполнитель F)

Источник: semantics §5.4, architecture §3.10, reverse-sources.md «Ключ строки».
Табличный `materialized_as` без выведенного и без явного ключа теперь ошибка
объявления, поэтому фикстуры без сохранённой тотальной инъективной метрики
получили доверенный `key = {...}` по колонке, которая в их данных уникальна;
ожидаемые результаты не менялись.

- `spec/sql_models/robux.lua`: три сырых таблицы получили явные ключи;
  `back_withdrawals` — кортеж `(WITHDRAWAL_ID, METHOD_ID)` (одинаковый
  `withdrawal_id` у двух методов, `method_id` бывает `null`). `spec/sql_models/three_sources.lua`
  (`REFERENCE`), `decoded_union.lua` (`ID`), `inverse_keys.lua` (`AID`, `OID`),
  `spec/reverse_source_model_fixture.lua` и `examples/reverse_sources.lua`
  (`LEGACY_ID`, `EVENT_UUID`). В режиме copies `OldEvents` содержит две
  одинаковые строки `duplicate`: это нарушение доверенного ключа (результат
  контрактом не определён); тест оставлен, потому что декодер явно группирует
  копии по тому же ключу и результат не изменился.
- `spec/sql_suite.lua`: формы `three_sources` и `robux` дополнительно требуют
  `service_windows = 0`; новая группа `row_keys` (переименованные `DEAL_ID`,
  `AMOUNT`, `BUYER_ID`; висячий `BUYER_ID` даёт `null`; строка с `null`
  в скалярном ключе не факт; явный кортежный ключ с `null`-компонентом
  сохраняет строки).
- `app/examples/support/sql.rs`: новая метрика `service_windows`
  (`ROW_NUMBER() OVER (PARTITION BY ARRAY_CONSTRUCT(`), тест метрик дополнен.
- `declarations_api::h_explicit_binding_compiles_the_saved_dimension_on_request`:
  запрет `IS NOT NULL` сужен до колонки `LABEL`: строку фильтрует только
  `null` в скалярном ключе строки (`ID`).
- Явные ключи добавлены в тестовые таблицы без инъективной метрики:
  `declarations_api` (`rows` → `AMOUNT` в проверках формы Lua, `old_events`/
  `current_events` → `NATIVE_ID`, `raw_items` → `RAW_ID`, `unaffected` → `ID`,
  `source` → `ACTOR`), `aggregate_rows::builder_option_typos_have_exact_diagnostics`
  (`AMOUNT`), `dimension_case` (`case_users`, `case_rows` → `ID`; `archive_events`,
  `current_events` → `NATIVE_ID`), `types_sql` (`rows` → `ID`), `physical_bindings`
  (`unaffected`, `source`, `orders` → `ID`), `module_diagnostics` (`items`, `orders` → `ID`),
  `persistent_model::set_union_fact_identity_survives_saved_plan_and_result_restarts`
  (`raw_items` → `RAW_ID`), `warm_cold::a_one_of_decoder_over_a_failed_source_reports_causes_not_cascades`
  (`archive` → `AID`).
- Новые тесты с точным текстом: `declarations_api::row_keys::*` — таблица без
  ключа называет недостающее сведение, `key` принимается, неизвестная и
  повторённая колонка ключа; составной ключ `(day, country)` дневной
  материализации, пустой ключ общего итога (`Unit`), ключ куба из ролей и уровня
  и ошибка без сохранённого уровня.
- `declarations_api::h_nullable_target_requires_an_explicit_decoder_value_and_accepts_null`:
  `label` объявлен после `materialized_as`, поэтому не хранится; вместо
  «decoder is missing target metric label» ожидается ошибка поля
  «Item.label: выбранный источник не хранит это поле; задайте поле вручную».
  Явный `out.label = nil` по-прежнему проходит и даёт `null`.
- `declarations_api::h_aggregate_storage_retains_the_summary_but_requires_original_metrics_to_restore_rows`:
  ошибка поля «Item.amount: ни один выбранный источник не представляет Item;
  задайте поле вручную» вместо «decoder is missing target metric amount».
- `physical_bindings::decoder_property_of_a_logical_fact_not_found_by_inverse_is_rejected`:
  builder задаёт `out.owner = nil`, чтобы новое поле `owner` не выводилось и
  проверка осталась про чтение логического свойства.
- `recovery_rebuild::inverse_recovery_retries_unchanged_consumer_after_provider_is_repaired`:
  неверный provider задаёт `out.email = 1` (ошибка типа) вместо пропуска
  поля, которое теперь выводится прямым чтением.

## Интеграция ревью 7 (исполнитель H)

Остаточные падения после пакетов A–G разобраны так.

- `worker::tests::user_object_cannot_be_published_into_sdk_namespace`: исправлен
  код. Неудачная публикация в зарезервированный `@sdk` больше не пытается занять
  ключ для читателей (`project.rs`), поэтому остаётся диагностикой, а не сбоем
  волны. Тест не менялся.
- Ховеры `false | true` → `Bool` (`syntax_propagation_tests`, `worker::tests::*`,
  решение E 4.7): ожидание стало `**metric:** [`Bool`]`.
- `recovery_rebuild::unchanged_reexecution_keeps_selected_recovery_dependencies`:
  исправлен код. При повторном выполнении модуля прежнее объявление
  восстановления уже помечено как заменяемое, и `cell_get_name` его не видел,
  поэтому создавалась промежуточная ячейка без проверенных зависимостей lookup.
  Восстановление читает сохранённого предшественника (`cell_stored_name`). Тест
  не менялся.
- `storage::cells::…an_inherited_site_error_folds…`, `typed_literals_keep_their_saved_carrier_and_sql_representation`,
  `d5_full_coverage…`, `d5_null_does_not_fall_back…`, `d5_import_diagnostic_sites…`:
  намеренное изменение (пункты 5.3 и 5.8). Публикация, формула которой наследует
  причину, уже показанную в том же файле, её не повторяет. «ambiguous metric
  value» выводится один раз, ошибка литерала — один раз в строке 4. Диагностические
  имена публикаций сохраняются, тест `typed_literals` их по-прежнему проверяет.
- `d5_exact_filters_prove_equal_disjoint_nested_and_crossing_domains`: намеренное
  изменение (1.2, один механизм). Равные домены под разными точными ключами
  остаются двумя регистрациями, а проверка семейства сообщает
  «duplicate export slots.value», как и при несовместимых доменах. Ожидаемое
  число ячеек 1 → 2, текст ошибки прежний.
- `h_catalog_literals_attributes_and_storage_edits_use_typed_owned_bindings`:
  каскады «no metric …» сняты (5.8). Причина выводится дважды, в строке каталога:
  ячейка и падение модуля. Тёплая и холодная сборки при этом расходились: холодная
  дополнительно показывала падение `model.lua`, требующего каталог. Исправлен код
  (`lua/typeql/lsp/session.lua`): модельная ошибка (`invalid-request`) упавшего
  модуля передаётся требующему модулю с позицией упавшего модуля и не повторяется.
- `saved_row_windows_keep_grain_under_display_and_predicate_filters`: решение 3
  шага 7. Факт с `null` в `partition_by` получает `null`: `position` для id 5
  теперь `null`.
- `warm_cold::a_syntax_error_retires_the_modules_a_cold_build_never_reaches`:
  записанная причина синтаксической ошибки передаётся требующему модулю без
  изменений (B, 1.4/1.5). Ожидается «main.lua:2 Invalid Lua syntax in module core»
  без префикса «require 'core' failed:», одинаково в тёплой и холодной сборках.
- `lsp_inputs::large_saved_models_complete_fields…`: из модели убрана строка с
  `io.open` (песочница §3.3), объявление `Item` сдвинулось на строку выше:
  `#L5` → `#L4`, диапазон определения 4 → 3.
- `engine_host_lsp::root_alias_reuses_owner_and_incompatible_peer_cannot_stop_it`:
  исправлен код (`requests.rs`). Путь через символическую ссылку на корень
  рабочей области принимается, если его каноническая форма внутри корня. Любой
  другой путь вне корня, существующий или нет, — «Файл выражения находится вне
  рабочей области». Юнит-тест `locator_tests` дополнен псевдонимом.
- `workspace_owner::*` (веб): падали из-за устаревшей сборки Angular после
  изменения `wire.generated.ts`; после `npm --prefix web run build` проходят.

Удалён мёртвый код входов окружения, недостижимый после песочницы (§3.3):
наблюдение `os.getenv` в ядре (`StorageRequest::Environment`,
`EnvironmentObservation`, `CodeInput::Environment`, `Project.environment`,
`EngineInputs.environment`/`environment_hashes`, проверка конфликта окружения),
провайдер `TYPEQL_INPUT_PROVIDER` (`app/src/input_provider.rs`, `Vm::new`,
запуск владельца, `model_inputs` построителя), окружение скрипта
(`ScriptEnvironment`, `environment_names`, `environment_projection`,
`bind_script_environment`) и окружение процесса Lua у `Worker`. Тест
`engine_host::tests::saved_script_restores_engine_inputs_after_commit_abort_and_disconnect`
удалён: он наблюдал утечку переменной окружения скрипта, а модель окружение
больше не читает. `workspace_owner::tests::client_sends_only_observed_environment_digests…`
заменён на `client_sends_no_environment_after_peer_verification`: запрос `script`
несёт только сессию.

Ключ строки объединения баз (semantics §5.4): ключ `(различитель ветви, ID)`
выводится, если сохранены общий ID (`case` по ветвям с тотальной инъективной
метрикой каждой ветви) и `fact:is(Ветвь)` для всех ветвей, кроме одной. Иначе
ошибка «ключ строки actors не выведен: Bot | User имеют пересекающиеся ID; нужен
различитель ветви или key»; явный `key = {"KIND", "ID"}` принимается. Тест
`row_keys::a_union_of_bases_is_keyed_by_a_branch_discriminator_and_its_id`.
Остальные ошибки вывода ключа строки переведены на русский по образцу
reverse-sources.md («ключ строки … не выведен: …; … или укажите key»), тексты
в `row_keys::*` обновлены.

Копии одного факта в одной таблице (решение владельца, semantics §5.4): ключ
строки различает строки, а не факты. `OldEvents` в режиме copies
(`spec/reverse_source_model_fixture.lua`) и `EventCopies`
(`spec/reverse_source_copies_fixture.lua`) теперь представляют строковую базу
(`OldRow`, `EventRow`) с колонкой номера загрузки `LOAD_ID`, указанной в
`key = {'LOAD_ID'}`. Данные фикстур (`spec/sql_suite.lua`,
`declarations_api::h_grouped_copies…`, `h_explicit_grouped_decoder…`) получили
`load_id`; декодер по-прежнему сводит копии по идентичности события, ожидаемые
результаты не изменились.

Отрицательный тест `recovery_derivation::a_reference_without_a_selected_key_implementation_names_the_field`
(только `DealsTable`) уже проверяет точный текст «Deal.buyer: нет физической
реализации User.id среди выбранных источников».

Эталоны редактора `spec/golden/editor/*.json` перезаписаны снимками текущей
сборки. Отличия проверены построчно: `false | true` → `Bool`,
`Null | false | true` → `Bool | Null` (E 4.7) и в `builtins` ключ
`{ active: Bool, day: Day }` без `Null` после `filter(event.active:is_not())`
(сужение по доказанному предикату фильтра, E 4.9). Других изменений нет.

Восстановление образа (решение владельца 4, semantics §5.4, правила 2 и 3):
`from` без builder и без `identity` для образа или результата по ключу
выбирает идентичность сам — кортеж сохранённых проекций ключа (для скалярного
образа — проекция идентичности). Она живёт только в реализации
(`Recovery.fact_value`): логических ячеек не добавляется. SQL собирает значение
ключа из декодированных проекций с теми же ролями, что у вычисленного ключа, и
сравнивает факты по типизированному ключу, поэтому метрика, вычисленная из
сделок, соединяется с восстановленными строками. Тест
`recovery_derivation::a_daily_image_is_recovered_by_its_key_without_a_builder_or_identity`
(точный SQL-результат, отсутствие `ROW_NUMBER()`, объяснение `typeql schema`
с `"identity": "(country, day)"`, правилом, колонками и ключом строки
`COUNTRY, DAY`). Ошибка «в контракте нет тотальной инъективной метрики;
identity не выбирается» для образа больше не возникает.
`SEMANTICS_VERSION` поднят до 36, в `spec/semantic-goldens.json` добавлен новый
хэш эталонов редактора (`core/tests/semantic_version.rs`).

Правила 5–7 и `with_inverse` (reverse-sources.md «Правила вывода», «Явная
обратная формула», «Части и посторонние строки»). Новый модуль
`app/tests/support/inverse_rules.rs` (точный текст ошибок и выполненный SQL):
`rule_five_inverts_multiplication_by_a_literal`,
`rule_five_inverts_offsets_negation_and_their_composition`,
`division_names_the_operation_and_with_inverse_recovers_it` (тексты «колонка
AMOUNT хранит amount / 100; у деления нет обратной, задайте :with_inverse» и
«… хранит round(amount); у round нет обратной …»),
`an_explicit_inverse_composes_with_rule_five`,
`with_inverse_checks_its_input_and_result_types`,
`a_key_with_an_explicit_inverse_stays_a_row_key`,
`rule_six_recovers_a_union_reference_from_a_case_discriminator`,
`rule_six_case_column_discriminates_the_row_key_of_a_union_table`,
`rule_seven_assembles_three_parts_and_derives_the_row_condition`,
`rule_seven_uses_the_table_inverse_for_an_underivable_row_condition`,
`rule_seven_reports_overlapping_and_non_covering_parts`,
`a_table_inverse_cannot_read_an_unused_column`,
`changing_an_inverse_or_a_table_keeps_the_logical_cells`.
Прежний текст «обращение арифметики не выводится, задайте поле вручную»
заменён текстом документа с именем колонки и операции и подсказкой
`:with_inverse`; «нужен сохранённый различитель ветви» — на «нужна
колонка-различитель ветви» (reverse-sources.md). Объединение в тексте
выводится в нормализованном порядке типа (`Bot | User`), а не в порядке
примера документа (`User | Bot`). Модульные тесты правила 5:
`invertibility::tests::rule_five_*`.

## Таблицы как локальные объекты и `from` со списком (ревью 7, исполнитель T1)

> В ревью 7 и 8 встречается прежний вызов `D:from{...}`. Сейчас все
> опубликованные материализации участвуют в выборе. Список
> `D:require_storage{from = {a, b}}` ограничивает только одну статическую
> проверку. См. [восстановление](reverse-sources.md).

Новая запись (reverse-sources.md, semantics §5.3–5.4): `D:materialized_as{...}`
и `tq.catalog{...}` возвращают локальную таблицу; колонки — формулы над фактом
строки или `tq.unused`; `ns.NAME = t` публикует таблицу атомарно как объект
`(namespace, name)`; `D:from{ таблицы }` принимает только список опубликованных
таблиц. Служебный namespace колонок (`NameNamespace::Columns`,
`NameProvenance::ImplementationColumn`), `source.columns`, `binding_source`,
`binding_catalog`, `binding_read`, builder/`identity`/decoded-view в `from`,
чтение свойства факта, найденного `inverse`, в декодере (`DecoderLookup::Property`)
и передача таблицы через `return`/`require` (`LuaValue::Physical`,
`ModuleRecord::binding_addresses`) удалены без моста. Имя колонки — физическое
имя (верхний регистр больше не подставляется).

Новые тесты с точным текстом — `app/tests/support/tables.rs`
(`declarations_api::tables::*`): DEALS (ключ `DEAL_ID`, восстановление `id`,
`amount`, `buyer` с проверкой SQL-результата, `RAW_FLAG` не читается, объяснение
`typeql schema` с ключом строки и предпосылками), ошибка про `User.id` без USERS,
сужение обещания view, `t:declare`, чтение `tq.unused`, запись колонки
в опубликованную таблицу, неопубликованная таблица и builder/опции в `from`,
таблица без ключа и `tq.unused` в `key`, два `from` одного свойства, DAILY
(ключ `(DAY, COUNTRY)`, образ и `revenue`), объединение `User | Bot`
с колонкой-различителем, переименование колонки без повторного выполнения
модуля с `from` (логические ячейки не меняются, SQL меняется).

Изменённые модульные тесты ядра:
- `module_graph::tests::invalid_materialized_columns_leave_the_saved_schema_readable`
  → `a_failed_column_fails_its_table_once_and_leaves_the_schema_readable`:
  таблица над ошибочной колонкой публикуется с ошибкой (схема показывает её как
  `skipped`), причина сообщается один раз — у колонки.
- `module_graph::tests::schema_skips_each_broken_table_and_reads_the_others`:
  случай «выборка колонок устарела после нового имени» снят — колонки больше не
  выбираются из namespace; случай «домен стал значением» сохранён.
- `failed_module_discards_new_binding_before_schema_reads`,
  `changing_realization_does_not_invalidate_a_logical_member`: таблицы
  публикуются записью `export` с `table`.
- `module_graph::bindings::tests::selected_recovery_is_a_user_of_the_exact_binding_name`
  снят: он строил builder-восстановление; подписка восстановления на имя
  таблицы проверяется сквозным тестом переименования колонки.
- `semantic_plan::evaluation::tests::case::ordered_case…`: колонка ключа в SQL
  называется `fixture_id` (физическое имя без перевода в верхний регистр).
- `semantic_plan::evaluation::tests::sql_fixture`: восстановление задаётся
  выведенными полями (`FieldDerivation`), а не decoded-view.

Старые тесты и фикстуры в прежней записи (служебный namespace колонок,
`materialized_as` на квалифицированном получателе, `from(source, builder,
{identity})`, таблицы через `return`) ломаются и переписываются исполнителем T3.

Доработки T1: `from` читает таблицы через имена объектов и выводится после
волны (порядок модулей не влияет; тест
`tables::from_executed_before_the_table_module_derives_once_the_table_appears`
сравнивает тёплую и холодную сборку). Ошибочная колонка и таблица в `from`
не повторяют причину: тексты `inverse_rules::with_inverse_checks_its_input_and_result_types`,
`inverse_rules::a_table_inverse_cannot_read_an_unused_column` и модульного теста
`a_failed_column_rejects_the_whole_table…` содержат одну диагностику.
`typeql schema` показывает каталоги (`schema: "catalog"`, `rows`, ключ `catalog ordinal`).

### T3a: app/tests верхнего уровня (declarations_api.rs, target_acceptance, warm_cold, persistent_model, saved_rebuild, saved_syntax)

Все сценарии переписаны на таблицы с формулами колонок, публикацию `ns.NAME = t` и `D:from { таблицы }`.
Строки и значения результатов сохранены, кроме оговорённых ниже случаев.

Общие решения:
- Имена колонок сохраняют регистр. Где SQL-фикстура использовала строчные имена (`id`, `amount`, `label`), колонка названа так же: `t.id = t.id`.
- Файл с `from` и с таблицей делает `tq.use` своего namespace, потому что обещание `from` — видимые базовые свойства.
- Несколько источников одного множества выражены частями (правило 7): объявлено свойство-различитель с литеральным типом (`tq.value(tq.String,'old')|tq.value(tq.String,'current')`), и каждая таблица хранит фильтр по нему. Префикс идентичности (`'old/'..id`) задан колонкой `t.id:substring(5):with_inverse(...)`.
- Если колонка должна хранить ссылку, у целевой базы объявлен ключ `id` с `inverse = true` и выбрана таблица этой базы (правило 4). Поэтому в `d9_binding_runtime_keeps_relation_references_direct_and_nullable_rows_present` добавлены база `User.id` и таблица `users`.
- Проверку `new_cells == 0` после правки строк каталога заменила проверка, что логические ячейки namespace `core` не изменились. Новые ячейки теперь бывают только у таблицы и каталога, то есть у привязки.

Переименованные и изменённые тесты:
- `h_requires_explicit_builder_inverse_and_a_qualified_complete_decoder` → `h_from_accepts_only_a_nonempty_list_of_published_tables`. Builder, опции, `identity` и неопубликованная таблица проверяются точными текстами новых ошибок. Случаи `identity='amount'` и несовместимого типа значения декодера сняты: этих форм больше нет.
- `h_repeated_reads_of_one_handle_share_one_execution_local_row_identity` → `h_repeated_table_in_from_is_read_once_without_row_identity`. Одна таблица указана в `from` дважды, читается один раз и не порождает `ROW_NUMBER`.
- `physical_table_rejects_colliding_column_names` → `physical_table_rejects_a_repeated_column_name`. `Code` и `code` теперь разные колонки. Ошибкой остаётся повторное имя: `колонка code уже задана на этой таблице`.
- `h_nullable_target_requires_an_explicit_decoder_value_and_accepts_null` → `h_unstored_nullable_property_is_an_error_until_narrowed_or_stored`. Ручного `null` в декодере больше нет. Случай заменён тремя: несохранённое свойство — ошибка; сужение view — ошибка SQL `metric label has no explicitly selected physical binding`; колонка с формулой — значения читаются.
- `h_catalog_duplicates_are_preserved_until_an_explicit_grouped_decoder` → `h_catalog_copies_are_their_own_base_and_group_by_the_copied_id`. Копии стали отдельной базой с ключом `LOAD_ID`, а позиции — образом скопированного `id`. Результат прежний: `same` — 2, `""` — 1.
- `hidden_union_identity_still_uses_its_parameter_and_preserves_equal_labels`: параметр не может входить в `with_inverse` (вне входа допускаются только литералы). Сдвиг на параметр перенесён в вычисляемую метрику фильтров ветвей. Параметр и две равные метки сохранены.
- `h_named_sources_use_explicit_union_case_and_keep_equal_external_ids_distinct`, `h_named_table_and_catalog_handles_keep_false_and_null_and_selected_column_names`, `h_two_named_catalogs_with_one_schema_keep_distinct_stable_physical_keys`: источники стали частями. Ошибки каталога теперь: `catalog record names no column id` и `duplicate export dwh.LEFT`. Вторая ошибка второго случая — непокрытие частей.
- `h_catalog_literals_attributes_and_storage_edits_use_typed_owned_bindings`: тексты ошибок каталога называют колонку (`AMOUNT`, `TITLE`, `UNKNOWN`). Каждая ошибка сообщается один раз, а не дважды (каталог и from).
- `h_catalog_columns_and_same_name_namespace_objects_use_explicit_views`: фильтр `amount > 0` в builder снят. Данные этого сценария (одна строка с `amount = 3`) его не проверяли; суть — колонка `source.raw` читает метрику, а не объект `core.raw`.
- `h_aggregate_storage_retains_the_summary_but_requires_original_metrics_to_restore_rows`: вместо отдельной базы `Summary` с константным `id='total'` восстанавливается само множество итога (`from` на опубликованном `SummaryRows`). Ожидается строка `{total: 13}`. Для `Item` ошибка: `Item: ни одна выбранная таблица не хранит Item`. Тест падает до исправления bug 4 (logs/T3a/bugs.md).
- `h_inverse_reader_*`: ссылка `Order.buyer` хранится колонкой `fk = buyer.uid` (правило 4). Нижний регистр `uid` задан `with_inverse` на колонке. Проверка ячейки декодера `orders::buyer` снята, ячейки декодера больше нет; сравниваются ячейка возврата и SQL при раннем и позднем `from`. Ошибка невыбранной таблицы: `Order.buyer: нет физической реализации Person.uid среди выбранных источников`. Для двух выбранных реализаций ожидается новая ошибка, тест падает до исправления bug 3.
- `h_inverse_reader_can_use_its_own_anchored_key`: `manager` стал вычисляемой метрикой `Person.uid:inverse(Person.uid:lower())`. Строки прежние.
- `h_inverse_reader_rejects_a_key_cycle_without_a_terminal_read` снят: цикл строился внутри builder. Формула колонки не может сослаться на себя.
- `h_rejects_unselected_terminal_reads_and_logical_recovery_cycles` снят: захват `read` из чужого builder и чтение логических свойств внутри декодера существовали только в builder.
- `h_execution_local_row_identity_cannot_be_a_user_identity_value` снят: значения `read` как идентичности нет без builder.
- `h_multiple_implementations_are_ambiguous_instead_of_ordered_fallback`: ошибка возникает при сборке, а не при SQL. Два `from` дают по ошибке `Item.amount: несколько from …` на каждый вызов. Две полные таблицы в одном `from` дают `Item: несколько выбранных таблиц хранят Item (dwh.ITEMS, dwh.OTHER)`.
- `h_no_recovery_is_discovered_and_duplicate_contracts_are_rejected`: повторный одинаковый `from` по-прежнему даёт `duplicate export binding <key>`.
- `d9_sql_rejects_ambiguous_visible_columns`: таблица и `from` вынесены в `demo/storage.lua`. Иначе файловый `tq.use(alternative)` делает формулу колонки `amount` неоднозначной уже при сборке.
- `schema_reads_only_saved_table_bindings_in_the_authors_view`: имена колонок явные, вид автора проявляется в чтении `alpha.total` (переименованный `amount`). В выводе появился каталог (`schema: catalog`, ключ `catalog ordinal`) и `row_key`. У колонки нет `doc` (вопрос в bugs.md, п. 2).
- `invalid_physical_column_is_diagnosed_reactively_without_hiding_other_tables`: колонка `ACTOR` с явным ключом даёт ошибку дважды; тест ждёт одну (bug 1).
- `saved_relation_union_and_metric_relation_sql_are_stable_across_independent_builds`: в `join` и `pullback` по 4 `LEFT JOIN` (2 поиска ссылки по ключу, правило 4). `pullback` читает `fixture.sensors` ровно один раз: висячий ключ даёт `null`.
- `saved_views_reject_hidden_metrics_and_incomplete_product_decoders`: неполный кортеж — `Row.price.currency: ни одна колонка выбранных таблиц не хранит это свойство; добавьте колонку с его формулой`.
- `lua_shape_errors_stay_at_the_declaration_and_leave_other_records_intact`: `#t` — `cannot take the Lua length of a symbolic table`. `t.colums` и подобные читают метрику множества: `no metric colums`.
- `invalid_lua_declaration_keeps_the_rest_of_the_module`: каталог с `math.huge` публикуется, иначе локальную таблицу никто не проверяет.
- `dynamic_chunks_report_file_api_diagnostics_at_the_calling_line` не изменён: прежняя диагностика по-прежнему верна, тест падает до исправления bug 5.
- `target_acceptance::c4_*`: причина — формула колонки (`no metric a`), текст прежний. `c6_*`: колонки `USER_ID` → `ACCOUNT_ID` явными именами.
- `warm_cold::a_repaired_recovery_source_leaves_no_recovery_error`, `a_one_of_decoder_over_a_failed_source_reports_causes_not_cascades`: цель собирается из частей. Ожидается одна причина без каскада; каскад `with_fields_in requires a local result` существовал только в builder.
- `persistent_model::set_union_fact_identity_survives_saved_plan_and_result_restarts`: части `raw` и `keyed` по литеральному `kind`, таблица `raw` указана дважды.
- `file_visibility::{dates,aggregates}`: счётчики записей SDK-файлов выросли на 1 (`files` 34 → 35, `writes` 655 → 656), потому что добавлен файл `lua/typeql/table_inverse.lua` (`source.lua` заменён на `table.lua`, это счёт не меняет). Ожидания в support/ уже поправлены T3b.

### T3b: app/tests/support (кроме tables.rs и inverse_rules.rs) на таблицы с колонками и `from` со списком

> Устарело (ревью 8, исполнитель R): таблица ключа больше не добавляется в
> `from` ссылающегося множества — ссылка читает `from` своего множества, а
> таблица другого множества в списке является ошибкой. Ссылки на
> `tables::without_the_users_table_the_buyer_names_the_missing_user_id` ниже
> ведут к `tables::without_a_from_of_users_the_buyer_names_the_missing_from`.
> См. раздел «Ревью 8, исполнитель R».

Общее правило переноса: служебный namespace колонок, `materialized_as` на
квалифицированном получателе, `from(source, builder, {identity})` и таблицы
через `return` заменены на `D:materialized_as{...}` с формулами колонок, публикацию
`ns.NAME = t` и `D:from{ns.NAME, ...}` (через view, если обещание уже). Ссылка
хранится как `ref.id` (правило 4), и таблица ключа добавлена в список `from`.
Фикстуры данных, ожидаемые строки и значения не менялись, кроме указанного ниже.
Отдельная сырая база колонок (`raw.Row` в `types_sql`, `dimension_case`) убрана:
колонки — формулы над самой базой.

- Общие преамбулы без изменения сценариев: `types_sql` (ROWS), `cubes`
  (CUBE_SOURCE; `bind` принимает сам dimension, ссылки — отдельным списком),
  `aggregate_rows` (AGGREGATE_SOURCE с таблицей групп для `Observation.group`,
  `sums_generalize…`, `asof_uses_calendar…`), `metric_sql` (DEALS и каталог стран),
  `windows`, `domain_selection::d5_one_proven_inclusion…` (каталог с двумя колонками),
  `module_diagnostics` (ITEMS), `saved_lua_contracts::{symbolic_support…,
  defined_direct_member…, one_required_model…}`, `dimension_case::{case_membership…,
  case_narrows_its_tested_relation…}` и NARROWED_ROWS.
- `aggregate_rows::e2_aggregates_published_on_bots…`: Bot — подмножество User,
  его строки — строки `users` с `is_bot = true`; прежний `read:filter` в builder
  заменён на `bots:with_inverse(function(rows) return rows:filter(rows.is_bot:eq(true)) end)`.
- `aggregate_rows::builder_option_typos_have_exact_diagnostics`: неизвестные опции
  `materialized_as`/`tq.catalog` диагностируются при публикации, поэтому формулы
  публикуют таблицу. Случай `from(..., {identiy=...})` теперь ждёт
  «from принимает только список опубликованных таблиц; builder и опции не поддерживаются».
- `top::saved_top_requires_a_compatible_fallback_and_positive_limit`: у `Sensor`
  не было свойств, факт задавался сырым значением колонки. Добавлены
  `Sensor.id` (inverse) и таблица `sensors` с тремя ID в фикстуре; ожидаемые
  строки прежние. Тест падает из-за ошибки продукта B2 (T3b bugs.md).
- `cubes::{reference_display_inherits…, reference_display_uses_exact_union…}`:
  членство в `Member`/`Guest` раньше утверждал builder; теперь у подмножеств
  свои таблицы над `users`. Тесты падают из-за ошибки B1.
- `dimension_case::case_recovers_mixed_native_keys…`: две таблицы — части
  `Event` по литералу `id.source` (правило 7), тип `source` —
  `tq.value(tq.String,'archive') | tq.value(tq.String,'current')`, чтобы покрытие
  доказывалось. Снята проверка типа поля `id` в decoded-view: decoded-view нет.
  Ожидаемые строки прежние.
- `aggregates::aggregate_saved_provider…`, `dates::temporal_saved_provider…`:
  холодная сборка читает на один файл SDK больше (`table.lua` и
  `table_inverse.lua` вместо `source.lua`): `files` 34→35, `writes` 655→656 и 640→641.
- `saved_lua_contracts::selected_inverse_key_changes_recovered_facts_and_invalid_key_repairs`
  → `inverse_key_recovers_catalog_facts_and_an_invalid_key_repairs`: выбора
  `identity` больше нет. Идентичность меняется сменой хранимого свойства
  (каталог хранит `id`, затем только `account`); без `inverse = true` у `account`
  точные ошибки «Item: from не восстанавливает идентичность: …» и «metric is not
  invertible»; восстановление возвращает тот же SQL.
- `recovery_derivation`:
  - `deals_table_derives_all_three_fields_without_a_builder` снят: его покрывает
    `tables::deals_table_is_keyed_by_deal_id_and_from_recovers_id_amount_and_buyer`
    (переименованные колонки, висячий `BUYER_ID` даёт `null`, объяснения).
  - `a_reference_without_a_selected_key_implementation_names_the_field` снят:
    `tables::without_the_users_table_the_buyer_names_the_missing_user_id`.
  - `a_union_reference_with_overlapping_ids_needs_a_branch_discriminator` снят:
    `tables::a_union_reference_with_overlapping_ids_needs_a_branch_discriminator_column`
    (те же данные и ожидания).
  - `arithmetic_is_not_inverted_and_a_builder_sets_only_that_field` →
    `multiplication_by_a_literal_is_inverted_and_division_needs_an_explicit_inverse`:
    `amount * 100` обращается сам (правило 5, объяснение с тремя полями),
    `amount / 100` даёт ошибку с операцией, с `with_inverse` восстанавливается.
  - `a_daily_image_is_recovered_by_its_key_without_a_builder_or_identity` →
    `…_without_an_identity`; `a_nullable_tuple_needs_a_presence_flag` сохранён.
- `row_keys`: все четыре сценария в новой записи. В `a_union_of_bases…` случай
  колонки `KIND` (case с литералами) без `key` теперь принимается по правилу 6.
  `a_cube_is_keyed_by_its_roles_and_level` падает из-за ошибки B4. Добавлен
  `null_scalar_keys_tuple_keys_with_a_null_component_and_copies_by_load_id`:
  строка с `null` в скалярном ключе не факт, явный кортежный ключ
  `(SOURCE, NATIVE)` с `null`-компонентом, копии с `LOAD_ID` схлопываются
  образом по `native_id`.
- `physical_bindings`:
  - `schema_reports_a_table_that_became_invalid…`: таблицы публикуются, у схемы
    есть `row_key`; ошибка домена стоит на строках `materialized_as` и публикации.
  - P4: декодеры заменены формулами колонок (`people.actor = actor.email`).
    Поломка — `actor` становится `tq.String`. `lookup_over_an_invalid_candidate…`:
    вторая реализация email — второй `from` (r_archive), исходно это ошибка
    «несколько from» и каскад «нет физической реализации User.email». Оба теста
    сравнивают тёплый и холодный отчёт и падают из-за B6.
  - `decoder_reads_a_property_of_a_fact_found_by_inverse` →
    `a_property_of_a_fact_found_by_key_is_read_from_its_recovery`: `party_label`
    стал вычисляемой метрикой `Order.party.label`; строки прежние.
  - `decoder_property_ignores_an_implementation_over_an_unselected_source` →
    `a_property_of_a_fact_found_by_key_ignores_an_unselected_table`.
  - `decoder_property_of_an_inverse_fact_needs_its_selected_source` →
    `a_reference_needs_its_key_table_among_the_selected_sources`
    («Order.party: нет физической реализации Party.id среди выбранных источников»).
  - `decoder_property_of_an_inverse_fact_rejects_two_implementations` →
    `two_from_recovering_the_label_are_ambiguous` («Party.label: несколько from …»
    на обоих `from` и каскад на `Order.party`).
  - `decoder_property_of_another_identity_than_its_inverse_is_rejected` →
    `a_property_recovered_by_another_identity_shares_its_key_with_two_from`:
    связать `id` и `code` можно только таблицей с обоими, тогда `code` обещают два
    `from` — ошибка «Party.code: несколько from …».
  - `reference_read_uses_the_single_implementation_of_its_metric` сохранён
    (таблица `parties` хранит только `id`).
  - Сняты `decoder_property_of_a_logical_fact_not_found_by_inverse_is_rejected`
    и `decoder_property_of_its_own_inverse_fact_is_a_cycle`: чтения свойства
    найденного факта внутри декодера больше нет, колонка — формула над метриками.
- `recovery_rebuild`: провайдер — `User:with_namespace(ns:only{'email'}):from{…}`,
  потребитель — `Order:from{ORDERS, PEOPLE, ARCHIVE}`. Неверный провайдер выбирает
  таблицу без User («User: ни одна выбранная таблица не хранит User»), недоступный —
  «Order.buyer: нет физической реализации User.email среди выбранных источников».
  `inverse_recovery_excludes_invalid_candidate…`: отвергнутый кандидат — `from`
  над таблицей Unrelated. `inverse_recovery_excludes_candidate_whose_own_lookup_lacks_a_provider`
  → `a_second_recovery_whose_own_lookup_lacks_a_provider_is_still_ambiguous`:
  второй `from` для `User.email` — ошибка неоднозначности при любом порядке модулей.
  `inverse_recovery_keeps_firm_ambiguity_after_a_second_lookup`: два `from` для
  `Firm.id` остаются ошибкой, ссылки `A.z_firm` и `B.uses_a` называют
  недостающую реализацию. `unchanged_reexecution_keeps_selected_recovery_dependencies`
  падает из-за B7.
- Не тронуты (T3c): `aggregate_rows::durable_restart_rebinds_saved_asof…` читает
  `spec/asof_sql_fixtures.lua`.

### T3c: spec, examples и SQL-манифесты в записи таблиц

Все фикстуры `spec/`, примеры `examples/` и SQL-манифесты (`spec.sql_suite`,
`spec.dimension_sql_fixtures`, `spec.compile_sql_fixtures`) переписаны на
локальные таблицы с формулами колонок, публикацию `ns.NAME = t` и
`D:from { таблицы }`. Ожидаемые строки и значения прежние, кроме оговорённых
ниже. Найденные дефекты продукта — `logs/T3c/bugs.md` ревью 7 (T3c-1…T3c-8).

Общие решения:
- `spec/sql_models/support.lua`: `bind`/`storage` заменены на `table` и `rows`
  (таблица или каталог, колонки — формулы, метрики читаются через
  квалифицированный view, поэтому помощнику не нужен `tq.use`) и `catalog`
  (база с `id` и свойствами, восстановленная из каталога).
- `spec/saved_support.lua`: `bind(dimension, view, fields, table, rows?)`.
  `materialized_as` вызывается на самом dimension (на view — ошибка), поэтому
  помощник получает оба. Колонки названы полями в верхнем регистре, как
  физические имена прежней записи; так сохранены проверки `"ID"`, `"PROPERTY"`,
  `"_RUNTIME"` в `spec.compile_sql_fixtures`.
- Несколько источников одной базы — части (правило 7) по литералу компонента
  идентичности: тип `source` в кортеже `id` стал объединением литералов, а
  `source`/`native_id` — формулами `id.source`/`id.native_id` (robux,
  three_sources, inverse_keys, reverse_source_model_fixture, reverse_sources).
- Ключ части выводится из сохранённого компонента идентичности и литерала
  фильтра (после исправления T3c-1): у `superpasses`, `gift_cards` (robux) и
  `gift_cards`, `superpasses` (three_sources) явного `key` нет. Явными остались
  ключ `(WITHDRAWAL_ID, METHOD_ID)` частей `back_withdrawals` (кортеж с
  nullable методом; выведенный скалярный ключ добавляет фильтры `IS NOT NULL`, и
  запрос gamepass превышает границу формы 6000 байт — 6025) и `REFERENCE`
  (сценарий «явный ключ» three_sources).
- Копии одного факта (`ImportAStorage`, `OldEvents` в режиме copies,
  `EventCopies`) — собственная база строк с `load_id` (`inverse = true`), факты —
  образ скопированного id с агрегатами `min`, как в прежнем декодере. В данные
  `ImportAStorage` добавлен `load_id`.
- Сдвиг на параметр (`score - offset`, `id + identity_salt`) не обращается:
  `with_inverse` принимает только литералы (T3c-5). Хранимое значение стало
  базовым свойством (`stored_score`, `stored_id`), прежнее свойство — формулой.

Файлы и сценарии:
- `row_keys`: DEALS (ключ `DEAL_ID`, `BUYER_ID = buyer.id`, `RAW_FLAG = tq.unused`),
  USERS, DAILY над опубликованным образом `(day, country)` и ENTRIES с явным
  ключом `(SOURCE, NATIVE_ID)`. Добавлен запрос `daily` (строка JP без сделок
  доказывает чтение из таблицы); формы проверяют отсутствие `ROW_NUMBER()`,
  `ARRAY_CONSTRUCT('read:` и `RAW_FLAG`. Сырая база `Event` не нужна: `Entry`
  восстанавливается из таблицы прямо.
- `robux`: четыре части; две части таблицы `back_withdrawals` задают условие
  строк `w:with_inverse(rows.METHOD_ID:is(...))` (строки с методом 3 и `null` —
  посторонние). `method_id` объявлен, но не обещан (`from` через view без него).
  Формы проверяют, что `W_NOTE`, `W_WALLET`, `MONTHS`, `CODE` не читаются.
- `three_sources`: три части, неиспользуемые колонки `tq.unused`.
- `inverse_keys`: части `PARTIES`/`ARCHIVE`. Ссылка `Order.party`, хранимая
  компонентами кортежного ключа, не восстанавливается (T3c-2): заказ объявляет
  `party_src`, `party_nid`, а `party = Party.id:inverse(tuple)` и `party_label`
  — формулы.
- `decoded_union`: акторы — каталоги; колонка-различитель `base` (правило 6) и
  `actor_id = Buyer.key` над опубликованным объединением `Buyer` (пример правила 6
  из документации не компилируется, T3c-3).
- `money`: ссылка хранится id валюты (правило 4), кортежи собираются из колонок
  (правило 2). Компонент `currency` у `RequiredPrice` стал nullable: ненулевая
  ссылка внутри восстановленного кортежа по-прежнему nullable (T3c-4, скалярная
  ссылка исправлена).
- `sample`: ссылки по id (правило 4), `ingestion = tq.unused`;
  `Reading:from{readings, sensors}` (лишний `sites` снят после исправления T3c-6).
- `imports`: `A` — образ копий `ARow` (см. выше).
- `constants`, `products`, `set_union`, `nominal_identity`, `normalization`,
  `finite_actors`: прямые таблицы и каталоги без изменения сценариев.
- `reverse_source_model_fixture(label, mode, copies)`: сигнатура и пространства
  `label.output` прежние. plain/filtered без копий — части с `units = amount * 100`
  (правило 5); filtered задаёт условия строк `with_inverse` на таблицах. archive
  (условие читает другую таблицу, T3c-7) и режим copies — базы строк и формулы.
- `reverse_source_copies_fixture`: база `EventRow`, `Event` — образ `native_id`.
- `readings_fixture`, `asof_sql_fixtures`: таблицы с колонками свойств; разбиение
  `asof_sql_fixtures` на `model`/`return {` для `aggregate_rows.rs` сохранено.
- `compile_models/contracts.lua`: `product_recovery` — payload из колонок, `optional`
  — формула над `optional_currency` и суммой payload (одна физическая сумма не
  может быть двумя колонками); `normalized_user` — `lower(email):with_inverse(v→v)`;
  `buyer_emails` — показ ссылки по раньше объявленной инъективной метрике
  `id` (B3, T3c-8), явный `_value` не нужен; `literal_decoder_type` — `status` формула;
  `reverse_builder` — правило 5 вместо деления в builder.
- `spec.compile_sql_fixtures` `manager_case`: точный SQL обновлён. Причины:
  хэш чтения — привязка таблицы `(модуль, namespace, имя)`, псевдонимы колонок —
  физические имена (`"MANAGER_ID" AS "MANAGER_ID"`), порядок колонок чтения.
  Остальной текст совпадает.
- `examples/dimensions/storage.lua`: USERS, DEALS (`buyer_id = buyer.id`) и BOTS —
  та же таблица `Users` с условием строк `kind = 'bot'` (`with_inverse`).
  `examples/dimensions/schema.lua`: `Bot.name` — формула `'Automated agent'`
  вместо базового свойства, заполнявшегося константой в декодере. Модуль
  `storage` возвращает `true` (таблицы не передаются через `return`).
- `examples/dimensions/builtins.lua`: каталоги `Europe`, `Asia`, `Channels` и таблица
  `Events`. Повтор `'DE'` в каталоге `Europe` снят: запись каталога — один факт,
  две записи с одним значением инъективного `value` нарушают ключ (строки
  `countries` и прежние — без повтора).
- `examples/reverse_sources.lua`: запись из reverse-sources.md (части, правило 5,
  `from` со списком).
- Lua-спеки: `rust_core_spec` «diagnoses a builder in from…» — точный текст
  `from принимает только список опубликованных таблиц; builder и опции не
  поддерживаются`. `dimensions_spec` «uses an explicit inverse for a stored
  normalization»: ошибка вывода не бросается в Lua (диагностика сборки), её текст
  `User.email: колонка NORMALIZED хранит lower(email); у lower нет обратной,
  задайте :with_inverse` записан в комментарии; тест проверяет путь с
  `with_inverse`. `warmup_spec` «records physical representations and one explicit
  inverse call»: вместо счётчика вызовов builder — счётчик вызовов функции
  `with_inverse` (ровно один). `named_product_spec`, `set_union_spec`: как
  `contracts.lua`. `namespaces_spec`: комментарий про `source.columns` заменён.
- Эталоны редактора `spec/golden/editor/{reverse,schema,dimensions,builtins}.json`
  сняты заново: изменились исходные файлы примеров (позиции, наведение,
  дополнение); диагностики пусты, минимумы наведения/дополнения выполнены.

### Исправления T1 по ошибкам T3a/T3b/T3c

- Правило 4 считает выбранные таблицы, хранящие ключ на его точном домене, а не
  `from`-контракты (B5, T3a-3): найденная таблица читается как собственная
  реализация ключа (идентичность и ключ; `Recovery.lookups`). Две такие таблицы —
  ошибка «{свойство}: несколько физических реализаций {K} среди выбранных
  источников (…)»; таблица без своего `from` тоже считается. Каскад «нет
  физической реализации» за неоднозначными `from` исчезает.
  Изменённые ожидания: `physical_bindings::{two_from_recovering_the_label_are_ambiguous,
  a_property_recovered_by_another_identity_shares_its_key_with_two_from}` (без каскада),
  `physical_bindings::lookup_over_an_invalid_candidate_keeps_the_same_report_warm_and_cold`
  (начальный отчёт: две таблицы ключа), `recovery_rebuild::*`: `a.lua` выбирает
  ORDERS и PEOPLE (вместе с ARCHIVE ключ неоднозначен по B5); поиск не зависит от
  `from` поставщика, поэтому `retries_unchanged_consumer…` и `reports_removed_provider…`
  публикуют поиск без ошибки «нет реализации», `firm_ambiguity` сообщает только
  неоднозначность Firm.id.
- Ссылка на объявленное подмножество восстанавливается через ключ родителя,
  ограниченный подмножеством (B1); ссылка без `nil` не расширяется висячим ключом (B2);
  слово «decoder» убрано из сообщений.
- Идентичность восстановленного факта и его стандартный показ — первая по месту
  объявления тотальная инъективная метрика (B3); выбор не зависит от имён.
- Ключ строки: роли и уровень куба через структурную проекцию `rows.role` (B4);
  кортежный инъективный ключ, сохранённый покомпонентно или заданный фильтром части (B8, T3c-1).
- Unit-сводка восстанавливается без идентифицирующей метрики (T3a-4); производное
  множество обещает видимые поля, сохранённые прямо.
- Одна причина — одна диагностика: таблица над ошибочной колонкой публикуется
  с ошибкой и не повторяет причину; ошибка колонки сообщается у колонки и в тёплой
  сборке (B6, T3a-1). `physical_bindings::schema_reports_a_table_that_became_invalid…`
  ждёт одну строку `storage.lua:13` вместо 12 и 14. Все `from` одного множества
  перепроверяются вместе, устаревшая «несколько from» не остаётся.
- Неизменённый модуль с `from` повторно не создаёт ячеек (B7).
- `tq.catalog` и `materialized_as` в динамическом чанке снова требуют файл
  проекта; `tq.catalog` без `schema` — одна диагностика «catalog requires a dimension schema» (T3a-5).
- `typeql schema` снова показывает `doc` прямо читаемого свойства (T3a-2);
  ожидание `schema_reads_only_saved_table_bindings_in_the_authors_view` обновлено.
- Ссылка через кортежный ключ, сохранённый покомпонентно, собирается по правилу 2
  и обращается по правилу 4 (T3c-2, для таблицы всего множества).
- `SEMANTICS_VERSION` поднят 36 → 37 (`core/src/storage.rs`, единственная правка
  T3c в core): эталоны редактора `spec/golden/editor/{reverse,schema,dimensions,
  builtins}.json` сняты заново после переписывания примеров. В
  `spec/semantic-goldens.json` добавлен дайджест 37
  `3ea8d8c3017ef945eb243a7a61f9ed473ddfbb837f1cdefb8bd768ad957a67f5`
  (`core/tests/semantic_version.rs`); `project.json` не изменился, все пять
  моделей проходят строгое сравнение.
- T3c-4 (компонент кортежа): ссылка без `nil` внутри кортежного свойства
  восстанавливается так же, как скалярная — висячий ключ не расширяет тип
  компонента (`trusted_subtype`). `spec/sql_models/money.lua`: `B.price` снова
  `{amount=Number, currency=Currency}` без обхода; 6 проверок money прежние.
  Тест `tables::a_non_null_reference_inside_a_tuple_is_recovered_through_its_key`.

## Ревью 8, исполнитель D (редактор, LSP, настройки выполнения)

- `app/src/web/execution.rs` `environment_files_and_process_override_typeql_json_in_order`:
  убран случай `SNOWFLAKE_ATTEMPTS=" "` с ожиданием «пустое значение оставляет
  typeql.json». Правило едино для всех источников: отсутствие выбирает следующий
  источник, любое присутствующее значение (пустое, с пробелами, со знаком,
  `null`, `1e400`) — ошибка с именем ключа и источника. Новый тест
  `every_present_value_follows_one_rule_and_the_error_names_the_key`;
  `app/tests/execution_doctor.rs` дополнен случаями `1e400`, `"execution": null`
  и пустым значением в `.env.local`.
- `app/src/lsp.rs`: тесты `panicking_lsp_job_replies_once_and_the_next_job_runs`,
  `saved_notification_and_report_preserve_order_without_blocking_lsp_reader`,
  `malformed_json_rpc_gets_spec_replies_and_the_server_continues` сначала
  отправляют `initialize`: запрос до него получает -32002, уведомление
  отбрасывается. Новые тесты `requests_before_initialize_get_32002_and_ids_are_echoed_exactly`
  и `oversized_frames_get_a_parse_error_before_the_connection_closes`.
- `app/src/worker/editor_snapshot_tests.rs`: кроме минимумов непустых ответов
  снимок проверяет точное содержимое позиций таблиц (`old.amount`,
  `current.id.native_id`, `local old`, дополнение после `old.` и `dwh.`, hover
  `dwh.OLD`, hover и дополнение `bots:with_inverse`). Эталоны
  `spec/golden/editor/{reverse,dimensions,builtins}.json` сняты заново
  (меняются только позиции таблиц; `project` и `schema` таблиц не содержат).

## Ревью 8, исполнитель R (восстановление и `from`)

Новая запись `from` (reverse-sources.md «Восстановление», «Несколько таблиц
одного множества»): ссылка восстанавливается через `from` множества, на
которое она идёт; в `from` только таблицы самого множества и его частей; у
множества один `from`; несколько таблиц одного множества соединяются по
идентичности. Тесты, закреплявшие прежнюю запись, переписаны:

- `app/tests/support/tables.rs`:
  `without_the_users_table_the_buyer_names_the_missing_user_id` →
  `without_a_from_of_users_the_buyer_names_the_missing_from` («Deal.buyer: у
  User нет from»); `two_from_for_one_set_and_property_are_ambiguous` →
  `two_from_for_one_set_are_an_error_at_each`;
  `rule_four_counts_the_selected_tables_that_store_the_key` →
  `rule_four_reads_the_key_through_the_from_of_its_set` (таблица другого
  множества в `from` — ошибка; архив без собственного `from` больше не
  реализует ключ). Во всех тестах файла `from` перечисляет только таблицы
  своего множества; посылка ссылки в объяснении — «User.id восстанавливает
  from у User» вместо «единственная реализация … среди выбранных источников».
  `from_accepts_neither_a_builder_nor_options` дополнен формами
  `from{dwh.DEALS, identity='id'}` и `from(function ...)`.
- `app/tests/support/recovery_rebuild.rs`: поиск по ключу зависит от `from`
  поставщика. `inverse_recovery_retries_unchanged_consumer_after_provider_is_repaired`
  и `inverse_recovery_reports_removed_provider_during_rebuild` ожидают ошибку
  ссылки, пока поставщик неверен или удалён;
  `inverse_recovery_excludes_invalid_candidate_regardless_of_rebuild_history` →
  `two_from_of_the_referenced_set_are_reported_regardless_of_rebuild_history`;
  `a_second_recovery_whose_own_lookup_lacks_a_provider_is_still_ambiguous` →
  `a_second_recovery_reports_both_the_second_from_and_its_own_cause` (обе
  причины в одном сообщении); тест «firm» ожидает второй `from` у Firm и ошибку
  ссылки `A.z_firm: у Firm несколько from`.
- `app/tests/support/physical_bindings.rs`:
  `a_reference_needs_its_key_table_among_the_selected_sources` →
  `a_reference_needs_a_from_of_its_set`; три теста двух `from` с разными view
  (`two_from_recovering_the_label_are_ambiguous`,
  `a_property_recovered_by_another_identity_shares_its_key_with_two_from`,
  `reference_read_uses_the_single_implementation_of_its_metric`) заменены одним
  `two_from_of_the_referenced_set_are_reported_with_the_reference`: второй
  `from` — ошибка при любом view, вертикальное хранение свойств теперь
  проверяет `from_sets::several_tables_of_one_set_join_by_identity`.
- `app/tests/declarations_api.rs`:
  `h_multiple_implementations_are_ambiguous_instead_of_ordered_fallback`
  ожидает «у множества несколько from» и «свойство хранится в нескольких
  таблицах»; `h_inverse_reader_rejects_an_unselected_source` →
  `h_inverse_reader_rejects_a_set_without_from`;
  `h_inverse_reader_rejects_two_implementations_without_selection` →
  `h_inverse_reader_rejects_tables_of_another_set`.
- `from` других тестов (`aggregate_rows`, `module_diagnostics`, `top`,
  `inverse_rules`, `declarations_api`) больше не перечисляет таблицы множеств,
  на которые идут ссылки.

- Идентичность среди нескольких инъективных метрик выбирается по наименьшей
  ячейке (шаг 3.2), а не по месту объявления: показ ссылки в
  `tables::{rule_four_reads…, a_subset_and_a_non_null_reference…}` стал `id`
  (было `uid`), в `declarations_api::h_inverse_reader_can_use_its_own_anchored_key`
  — `uid` (было `id`). `tables::reading_an_unused_column_is_an_error` →
  `reading_a_name_through_the_table_reads_a_metric`: `t.NAME` читает метрику
  (шаг 1.8), недоступность колонки `tq.unused` проверяет
  `inverse_rules::a_table_inverse_cannot_read_an_unused_column`.

- Шаг 2.3: `from` над объединением баз (`Actor = one_of{User, Bot}`, колонки
  `KIND`/`ID`) восстанавливает факт объединения ссылкой через ключи ветвей
  (правила 4 и 6); имена, неоднозначные на объединении (`id` у User и Bot), не
  обещаются; выбор view хранится целиком, поэтому изменение view доходит до
  восстановления по Name. Тесты
  `from_sets::a_table_of_a_union_of_bases_recovers_its_facts_through_the_branch_keys`,
  `warm_cold::a_union_from_follows_a_changed_view_like_a_cold_build`.

Новые тесты: `app/tests/support/from_sets.rs` (шаги 7.1, 7.2, 1.1–1.4, 1.8,
1.9, 2.4–2.6, 3.2, 3.5, 6.1, 6.3).

## Ревью 8, исполнитель H (состояние пересборки, гигиена тестов)

- `app/tests/warm_cold.rs`: каждый шаг сравнивает с холодной сборкой не только
  ошибки, но и `cells`, `names` отчёта, полный вывод `typeql sql` и
  `typeql schema` (статус, stdout, stderr). Корень проекта пишется `ROOT`;
  хеши места в ключах диагностики (`<cell>:<site>`) и хеши функций мемо
  вызова (`"call"`) содержат абсолютный путь и нормализуются.
  Холодная сборка идёт в свежем каталоге со своим файлом хранилища.
- `equal_domains_from_a_changed_dimension_are_one_duplicate_check` сравнивает
  всё: вторая публикация того же модуля на другом получателе с доказанно равной
  областью ждёт на парковочном адресе (с диагностикой дубликата) и в холодной,
  и в тёплой сборке и следует своей области.
- Новые тесты: `moving_table_publications_between_modules_matches_a_cold_build`
  (3.1), `namespace_entries_follow_their_declarations_not_the_executed_modules`
  и `a_syntax_error_leaves_the_names_of_a_cold_build` (3.3),
  `swapping_declarations_keeps_the_identity_of_a_cold_build` (3.2, исправляет R),
  `a_deleted_and_restored_module_matches_a_cold_build` (последовательности
  `del` и `vD` ревью 7).
- `execution_doctor.rs`, `cli.rs::ready_explorer_…` и `warm_cold.rs` создают
  каталоги через `support/temp_project.rs` (`TempProject`): `Drop`
  останавливает владельца, в том числе при падении теста.

## Ревью 8, исполнитель Q (SQL и обратные)

- `core/src/semantic_plan/evaluation/tests/case.rs::ordered_case_keeps_falsy_values_and_exhaustive_singleton_sets_without_filtering_rows`:
  псевдоним чтения таблицы теперь задаётся физической таблицей
  (`read_<12 hex sha256("one.items")>`), а не ключом привязки: две части
  одной таблицы читают её одним CTE. Ожидаемый текст `WHERE` обновлён.
- `core/src/semantic_plan/evaluation/tests/application.rs::assert_exact_fact_join`:
  соединение с метрикой по ключу-факту одной базы сравнивает сами
  идентичности, а не `ARRAY_CONSTRUCT('base:…', id)` (шаг 5.3). Для
  `__key` проверка требует сравнения без `ARRAY_CONSTRUCT`; соединения по
  `__typeql_fact_identity` проверяются как прежде.
- `spec/sql_suite.lua`, группа `robux`: запрос `gamepass` читает одну часть
  (ветви с противоречащим литералом выброшены, шаг 5.2): ожидание
  `union_alls=3` заменено на точные числа чтений и байт; добавлен запрос
  `range` (цепочка фильтров, шаг 5.1).
- Новые тесты: `core/src/sql/tests.rs::indentation_keeps_quoted_literals_byte_for_byte`
  (1.7); `app/tests/support/recovered_values.rs` (2.1, 6.3: Integer `* c`,
  `* 0`, дробное смещение, объяснение ключа строки с шагом правила 5, null не
  из поиска по ключу в свойстве и в компоненте кортежа); SQL-манифест
  `spec/sql_shapes_fixtures.lua` над `spec/sql_models/shapes.lua`
  (группа `shapes` в `spec/sql_suite.lua`: 1.5, 1.6, 1.7, 2.1, 5.1–5.3).

## Ревью 8, F: примеры, фикстуры и манифесты на `from` целевого множества

> Порядок переноса ниже относится к старому API. Действующие правила
> восстановления ссылок приведены в [семантике, §5.4.1](semantics.md).

Шаг 7.1 (docs/reverse-sources.md «Восстановление»): ссылка восстанавливается
через `from` множества, на которое она указывает; в списке `from` только
таблицы самого множества или его частей. Старая запись, где таблица цели
повторялась в `from` ссылающегося множества, теперь даёт ошибку
`X: from перечисляет только таблицы X и его частей; T хранит Y`. Сценарии,
строки и значения сохранены; изменена только запись объявлений.

- `spec/sql_models/row_keys.lua`: `Deal:from{dwh.DEALS, dwh.USERS}` →
  `Deal:from{dwh.DEALS}` (у `User` уже есть `User:from{dwh.USERS}`).
- `spec/sql_models/sample.lua`: `Sensor:from{sensors, sites}` →
  `Sensor:from{sensors}`; `Reading:from{readings, sensors}` →
  `Reading:from{readings}` (ссылки на `Site` и `Sensor` читаются через их
  собственные `from`).
- `spec/sql_models/money.lua`: из `A:from` и `B:from` убрана таблица
  `Currencies` (у `Currency` свой `from`).
- `spec/sql_models/decoded_union.lua`: `Order:from{orders, people, bots}` →
  `Order:from{orders}`; ссылка на объединение `User | Bot` восстанавливается
  через `from` у `User` и у `Bot`.
- `examples/dimensions/storage.lua`: `Deal:…:from{dwh.DEALS,dwh.USERS}` →
  `from{dwh.DEALS}`.
- `app/tests/support/cubes.rs` (`CUBE_SOURCE`): `bind` передавал в `from`
  все ранее опубликованные таблицы (`Deal:from{T1,T2}`, а в вариантах с
  `Member`/`Bot` — три таблицы); теперь каждое множество получает только
  свою таблицу (`view:from{tables[published]}`).
- `app/tests/project_layout.rs::separate_project_runtime` (ignored, layout-check):
  модель использовала удалённую форму `Item:from(items, function … end,
  {identity='id'})`; заменена на таблицу с колонками `id`, `label` и
  `Item:from{tables.ITEMS}`. Проверка (`sql` содержит `"inventory"."items"`)
  не менялась. Локально не запускался: требует собранного Angular.
- `app/tests/declarations_api.rs::saved_relation_union_and_metric_relation_sql_are_stable_across_independent_builds`,
  запрос `pullback`: число `LEFT JOIN` 4 → 3. Раньше ключ датчика
  восстанавливался дважды (таблица `sensors` стояла в `from` у `Reading`);
  теперь один поиск через `from` у `Sensor` общий для обеих метрик. Таблица
  `sensors` по-прежнему читается один раз; строки и значения `pullback`
  проверены манифестом `spec.sql_suite` (группа `sample`).

Запись до правки на текущем коде (`typeql-check` над копией
`spec/sql_models` со старыми файлами) давала ровно ошибки
`A/B: … sql.money.tables.Currencies хранит Currency`,
`Deal: … sql.row_keys.dwh.USERS хранит User`,
`Order: … sql.decoded_union.tables.Bot хранит Bot`,
`Reading: … sql.sample.tables.Sensors хранит Sensor`,
`Sensor: … sql.sample.tables.Sites хранит Site`.
- `support/aggregates.rs` и `support/dates.rs`: счётчики записей обновлены.
  Потребитель тоже объявляет `core` через `tq.namespace`, его запись namespace
  паркуется (+1 Name, +1 names.users, +1 cells.users в холодной сборке);
  перевыполненный поставщик больше не переписывает Names, у которых менялся
  только узел транспорта прогона (`declaration_ref`), поэтому правки пишут на
  5–7 строк меньше.
- `spec/compile_sql_fixtures.lua`, запрос `manager_case`: точный текст SQL
  обновлён: `case_users` читается одним CTE с объединением колонок всех
  использований (13 → 6 CTE), псевдоним чтения — по физической таблице.

## Ревью 8, исполнитель B (бюджеты и зависания, шаг 4)

- `app/tests/cli.rs::deep_formula_chains_build_or_report_a_nesting_diagnostic`
  (и игнорируемый замер 50000): ожидаемая диагностика глубины получила
  `"code": "module_failure"`. Цепочка глубже 1024 теперь останавливает модуль
  в Lua на строке цикла (пункт 4.5), а не сохраняет ячейку ошибки на каждое
  звено; текст и строка прежние.
- Новые тесты: `app/tests/build_limits.rs` (4.2–4.6),
  `core/src/semantic_plan/evaluation/tests/case_sharing.rs` (4.1, 4.2).
- `spec/compile_models/contracts.lua:33` (`collectgarbage('collect')`) не
  менялся: полная сборка мусора в песочнице разрешена и возвращает 0, запрещены
  только режимы, сообщающие состояние кучи (`count`, `step`, …).
- Требование владельца «подзапросы через join и CTE»: `app/examples/support/sql.rs::check`
  отвергает `IN (SELECT` и `EXISTS (` в SQL каждого запроса манифестов и
  интеграционных фикстур. `semantic_plan/evaluation/tests/application.rs`
  (`filtered_function_keeps_exact_population_guard…`,
  `nominal_group_and_filter_bodies_bind_the_receiver…`): проверка `IN (`
  заменена проверкой соединения с CTE `members`; `assert_exact_fact_join`
  считает соединения с фактами без соединений с `members`. Точный SQL
  `manager_case` в `spec/compile_sql_fixtures.lua` обновлён снова.
- `support/domain_selection.rs`: в `d6_exact_domain_rekey_…` и
  `d6_symbolic_domain_changes_…` столкновение после смены области теперь
  сравнивается с холодной сборкой тех же файлов: одна диагностика
  «duplicate export …» (позднейшая публикация ждёт на парковочном адресе), а не
  две и «ambiguous metric value», которые давал устаревший кандидат.
- `core/src/storage/cells/wave.rs`:
  `occupied_metric_key_waits_on_the_existing_names_users_index` →
  `occupied_metric_key_is_ordered_like_a_cold_build`: занятый ключ после смены
  области упорядочивается по имени модуля, как в холодной сборке; второй ждёт
  на парковочном адресе и занимает ключ, когда тот освобождается.
- Новый тест `warm_cold::a_reader_of_a_failed_module_reports_only_the_cause`:
  модуль, упавший после сброса записей, — читатель его публикации без
  `tq.use` наследует причину, без «no namespace export A.X».

## Ревью 8, интеграция

- `SEMANTICS_VERSION` поднят 37 → 38 (`core/src/storage.rs`): эталоны редактора
  `spec/golden/editor/*` сняты заново после переписывания примеров на `from`
  целевого множества. В `spec/semantic-goldens.json` добавлен дайджест 38
  `7eafb37febe32b4373f8a5f0ba3089cf4a8a9b8ed094fb3a5e78985449f8141e`
  (`core/tests/semantic_version.rs`); строгое сравнение всех пяти моделей проходит.
- `collectgarbage('collect')` (и вызов без аргумента) в песочнице разрешён и
  результата не меняет; `collectgarbage('count')` и прочие опции отвергаются
  (`build_limits.rs`). `spec/compile_models/contracts.lua` собирается как есть.
- Ожидания тестов при интеграции не менялись.
## Проверка чисел и времени на Snowflake

Здесь зафиксированы эталоны аналитического SQL.
[Результаты миграции генератора](sql-migration-validation.md) и
[проверки обновления материализаций](materialization-refresh-snowflake.md)
имеют разные критерии приёмки.

- В `spec/sql_suite.lua` эталоны размера `gamepass` и `range` учитывают
  перевод физической временной колонки в момент UTC с точностью до
  наносекунды. Проверки строк, фильтров, количества чтений и соединений
  сохранены. В `spec/sql_shapes_fixtures.lua` точный размер `orders`
  сократился с 3662 до 3587 байт после сокращения имён служебных колонок.
  Имя поменялось и в полном SQL-эталоне `manager_case`.

- `probe_f_arith7` сохраняет шесть вложенных уровней целочисленной
  формулы. Входы 0–4 дают результаты в пределах `NUMBER(38,0)`. Вход 5
  давал 45 цифр и ошибку диапазона в Snowflake. По semantics §3.4
  переполнение следует правилам базы. Проверка сравнивает все цифры
  целочисленного результата.
- Эталоны `cases.json` сравнивают календарный `Date` как дату, `Bool` как
  Boolean и результат деления по всем ожидаемым цифрам. Для `DateTime`
  сравнивается тот же момент с точностью до наносекунды. Текстовые значения
  времени сравниваются посимвольно. Проверка `probe_h05_img_num` требует
  разные значения для `0.3` и `0.30000000000000004`.
- `lookup_keys_in_later_case_conditions_keep_their_sql_guard` проверяет
  отдельно приведение хранимого листа под проверкой вида и проекцию ключа
  под двумя предшествующими ветвями `case`. Прежнее утверждение требовало
  приведение внутри проекции ключа. Теперь оно выполняется однократно в
  чтении, а в проекцию приходит готовая целочисленная колонка. Проверка
  двух соединений, всех четырёх результатов и чужих строковых значений
  сохранена.

