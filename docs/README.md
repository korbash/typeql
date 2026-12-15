# Документация TypeQL

[Запуск и команды SDK](../README.md#commands) · [Настройка Zed](../STARTUP.md) ·
[История сделки в SQLite](materialization-refresh-history.md)

## Первичные факты

Начните с [одного примера пользователя и сделки](fact-contracts.md#как-объявить-свойства).
Свойства и ссылки объявляются в вариантах истории. Текущее состояние и его
тип выводятся автоматически. Для всех трёх представлений удобно оставить
имя `User`. Пространства имён в примере можно свободно переименовать.

| Задача | Выражение |
|---|---|
| Увидеть все принятые состояния, включая удаление | `history.User` |
| Сохранить ссылку на пользователя после удаления | `identity.User = history.User.key:image()` |
| Показать живых пользователей и их поля | `shop.User = history.User:current()` |

В [руководстве SQLite](materialization-refresh-history.md) после каждой
поставки сравниваем историю, образ ключей и текущий срез с расчётом
по исходным строкам. Для прежних поставок `_op` и `_seq` см.
[пример с операциями](materialization-refresh-guide.md) и
[порядок перехода на ревизии](fact-contracts.md#миграция).

## Язык и движок

| Что нужно выяснить | Где читать |
|---|---|
| Правила языка и идентичность фактов | [Семантика](semantics.md), в том числе [§4.4 об истории](semantics.md#44-первичные-факты-и-история) |
| Как задать значения и получить множество | [Значения Lua](lua-values.md), [встроенные типы](builtin_dimensions.md), [измерения и образы](dimensions-and-images.md) |
| Как связать формулы и таблицы | [Уравнения и восстановление](reverse-sources.md), [выбор материализаций](materialization-planning.md) |
| Как устроено вычисление | [Архитектура](architecture.md), [граница Lua и Rust](lua-rust-boundary.md), [план и печать SQL](sql-generation.md) |

При расхождениях язык определяет семантика, устройство движка — архитектура
с уточнениями в документе о генерации SQL. Планы и журналы фиксируют этапы
работы. В них могут встречаться старые API и результаты конкретных сборок.

## Обновление материализаций

- [Инструкция для внешнего загрузчика](materialization-refresh-producer.md)
  объясняет, как подготовить и проверить строки, опубликовать батч и
  продолжить работу после сбоя.
- [Хэш строк батча](materialization-refresh.md#хэш-строк-батча) задаёт формулу
  `BATCHES.content_hash` и контрольные значения для поставщика и исполнителя.
- [Контракт refresh](materialization-refresh.md) описывает поставки, расчёт
  изменений, публикацию, восстановление и смену определений.
- [От сделок до итогов](materialization-refresh-example.md) показывает два
  среза и содержит самостоятельный запрос SQLite.
- [Настройка исполнителя Snowflake](materialization-refresh-snowflake-adapter.md).
  Для `typeql refresh` выберите `--dialect snowflake`. По умолчанию используется
  SQLite независимо от настроек Explorer. Сквозная проверка обновлений
  на настоящем Snowflake остаётся открытой.
- [План R1–R9](materialization-refresh-plan.md) и [задание по Snowflake](materialization-refresh-snowflake.md)
  задают порядок реализации и критерии приёмки.
- [Оценка объёма](materialization-refresh-volume.md) и [замеры](materialization-refresh-benchmarks.md)
  относятся к указанным в них версиям исполнителя.

## Проверки и выпуск

- [Контракты данных](data-contract-tests.md), [запуск проверок](data-validation.md)
  и [цепочки сверок](verification-history.md) описывают разные стороны проверки.
  История сверок хранит результаты запусков. История факта хранит его состояния.
- [Оценки и стоимость](data-tests-and-query-cost-draft.md) описывают
  экспериментальный поиск плана. [Наборы данных](../app/tests/fixtures/data_cost/README.md)
  помогают воспроизвести сравнения.
- [Проверки перед слиянием](merge-gate.md), [SQL-пробы](../spec/probes/README.md),
  [сверка запросов на Snowflake](../spec/snowflake_conformance/README.md)
  и [локальное хранилище SDK](../README.md#local-sdk-store) описывают выпуск.
  Сверка запросов не проверяет исполнение refresh.

## Планы и история проекта

- [Проверка архитектуры](architecture-review-plan.md), [план генерации SQL](sql-generation-plan.md)
  и [консолидация](consolidation-plan.md).
- [Миграция](migration-plan.md), [решения по тестам](migration-test-decisions.md),
  [сверка SQL](sql-migration-validation.md) и [журнал решений](decisions.md).
- Материалы ранних этапов движка включают [проектирование](engine-design.md),
  [планирование](engine-planning.md), [передачу работ](engine-handoff.md)
  и [порядок внедрения](engine-rollout.md).
