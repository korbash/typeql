# Обновление итогов по покупателям в SQLite

Возьмём [модель из §1](materialization-refresh.md#1-контракт-lua) и
[два среза сделок](materialization-refresh-example.md). Сначала загрузим
пользователей и сделки, затем пересчитаем итог по каждому покупателю с
оплаченными сделками. После семи операций во второй поставке в журнал итогов
должны попасть четыре покупателя.

## Подготовка

Понадобятся [собранный из этих же исходников CLI](../README.md#build-from-source),
Cargo, `sqlite3`, `awk` и `jq`. Начните в корне SDK и выполняйте блоки
по порядку в одной оболочке. При ошибке остановитесь и проверьте диагностику.
Команды создадут отдельный проект во временной папке. В `model.lua` попадут
оба фрагмента Lua из §1, как в [сквозном тесте](../app/tests/refresh_e2e.rs).

```sh
cargo build --manifest-path app/Cargo.toml --example refresh_sqlite
sdk="$PWD"
adapter="$sdk/app/target/debug/examples/refresh_sqlite"
export PATH="$sdk/bin:$PATH"
unset TYPEQL_ROOT TYPEQL_REFRESH_FAIL
work=$(mktemp -d) || exit 1
cd "$work" || exit 1
jq -n --arg library "$sdk" '{library: $library}' > typeql.json
awk '/^```lua$/ {p=1; next} /^```$/ {p=0} p' "$sdk/docs/materialization-refresh.md" > model.lua

export TYPEQL_REFRESH_SQLITE="$work/managed.db"
export TYPEQL_REFRESH_RAW="$work/raw.db"
export TYPEQL_REFRESH_BATCHES=raw.BATCHES
export TYPEQL_REFRESH_DELIVERY=coordinated
export TYPEQL_REFRESH_SCOPE='{"connection":"sqlite","role":"writer","policy":"all"}'
printf '%s\n' "$TYPEQL_REFRESH_SCOPE" > scope.json
sqlite3 -bail "$TYPEQL_REFRESH_SQLITE" 'VACUUM;'
typeql refresh dwh.BUYER_TOTALS --plan > static.json
jq '{action: .plan.action, discovery: .plan.request.discovery, receipt}' static.json
```

Команда принимает **имя публикации** `пространство.имя`. В этом примере оно
совпадает с физическим адресом. Без адаптера `--plan` использует только
сохранённую модель. У такого плана `discovery` и `receipt` равны `null`.
Сохранение Lua, `check`, LSP и `sql` данные не обновляют.

В переменной `TYPEQL_REFRESH_SCOPE` адаптер получает **текст JSON**,
а CLI через `--scope` получает **путь к файлу**. Идентификаторы подключения,
роли и политики должны совпадать. Секреты в файл не помещают. Параметр
`--run` указывает на доверенный исполняемый файл без аргументов.

В этом примере поставщик согласовал состояния пользователей и сделок.
`TYPEQL_REFRESH_DELIVERY=coordinated` подтверждает договорённость потребителя
с поставщиком, что видимые границы независимых входов можно читать вместе.
Устанавливайте переменную только для поставок с такой гарантией. Иначе адаптер
откажет в совмещении независимых срезов, в том числе для проверки ссылок.
Для одного среза и его предков подтверждение не требуется. Общие предки всё
равно должны иметь одинаковые версии. Перед записью адаптер заново проверяет
границы и подтверждение. Номера поставок и время публикации такой гарантии не дают.

## Начальные снимки

`changes` связывает каждую управляемую таблицу со своим входом. Приложение
поставщика публикует операции в `raw.db`, а затем строку реестра `raw.BATCHES`
для каждого входа. У обоих входов нумерация начинается с 1.
Пока записи в реестре нет, операции невидимы. В `snapshot` перечисляют
все ключи, каждый ровно один раз с операцией `update`. Если существующий
ключ пропущен, это удаление. В модели примера обычные удаления запрещены.

```sh
sqlite3 -bail "$TYPEQL_REFRESH_RAW" <<'SQL'
CREATE TABLE BATCHES(source TEXT, batch_id INTEGER, kind TEXT, breaking INTEGER,
                     rows INTEGER, published_at INTEGER, PRIMARY KEY(source, batch_id));
CREATE TABLE USERS(_batch_id INTEGER, _seq INTEGER, _op TEXT, ID INTEGER,
                   PRIMARY KEY(_batch_id, _seq));
CREATE TABLE DEALS(_batch_id INTEGER, _seq INTEGER, _op TEXT, ID INTEGER,
                   BUYER_ID INTEGER, AMOUNT REAL, STATUS TEXT, PRIMARY KEY(_batch_id, _seq));
BEGIN;
INSERT INTO USERS VALUES
 (1,1,'update',7), (1,2,'update',8), (1,3,'update',9),
 (1,4,'update',10), (1,5,'update',11), (1,6,'update',12);
INSERT INTO DEALS VALUES
 (1,1,'update',17,7,100,'pending'), (1,2,'update',18,7,40,'paid'),
 (1,3,'update',19,8,50,'paid'),     (1,4,'update',20,9,60,'paid'),
 (1,5,'update',21,10,5,'cancelled'),
 (1,6,'update',22,11,20,'paid'),    (1,7,'update',23,11,40,'paid');
INSERT INTO BATCHES VALUES
 ('raw.USERS',1,'snapshot',0,6,1700000001),
 ('raw.DEALS',1,'snapshot',0,7,1700000001);
COMMIT;
SQL

refresh_table() {
  typeql refresh "$@" --run "$adapter" --scope scope.json
}
refresh_table dwh.USERS > users.json
refresh_table dwh.DEALS > deals-1.json
refresh_table dwh.BUYER_TOTALS > totals-1.json
jq '{action: .plan.action, publication: .receipt.publication, rows: .receipt.counters.rows_after}' totals-1.json
```

Каждый вызов обновляет одну цель. Сначала нужны пользователи, чтобы проверить
ссылки из сделок. Оба источника выполняют `ingest`. Для `BUYER_TOTALS`
объявлено `refresh = {mode = "incremental", every = tq.hours(1)}`. При первом
запуске `action` будет `initial`, а после полного заполнения в таблице будет
четыре строки.

## Дельта и предварительный план

В `delta` пропущенный ключ сохраняется, как у сделки 18. Операция `update`
передаёт всю строку, `delete` требует полный ключ. Для сделки 24 значение
`NULL` означает отсутствие суммы. Поставщик указывает число операций до
свёртки и присваивает им уникальные номера `_seq` от 1 до `rows`.

```sh
sqlite3 -bail "$TYPEQL_REFRESH_RAW" <<'SQL'
BEGIN;
INSERT INTO DEALS VALUES
 (2,1,'update',17,7,100,'paid'),  (2,2,'update',19,8,50,'refunded'),
 (2,3,'update',20,9,70,'paid'),   (2,4,'update',21,10,9,'cancelled'),
 (2,5,'update',22,11,30,'paid'),  (2,6,'update',23,11,30,'paid'),
 (2,7,'update',24,12,NULL,'paid');
INSERT INTO BATCHES VALUES ('raw.DEALS',2,'delta',0,7,1700000002);
COMMIT;
SQL

refresh_table dwh.DEALS > deals-2.json
refresh_table dwh.BUYER_TOTALS --plan > preview.json
jq '.plan | {action, reads, intervals: .request.discovery.intervals,
             schedule, migration, diagnostics, estimates}' preview.json
```

С адаптером `--plan` запрашивает доступные версии и последнее подтверждение,
затем строит план на конкретных входах без записи. Проверьте `action` и
`diagnostics` даже при нулевом коде выхода просмотра. Здесь ожидается
`incremental`. Интервал начинается **после** `from` и включает `to`.
Каждая зависимая таблица хранит собственные позиции.

## Применение и сверка

```sh
refresh_table dwh.BUYER_TOTALS > totals-2.json
jq '{planning_us, action: .plan.action, positions: .receipt.positions,
     counters: .receipt.counters, candidates: [
       .plan.jobs[] as $j | select($j.role | type == "object" and has("candidates")) |
       .receipt.results[] | select(.id == $j.id) |
       {slot: ($j.role.candidates.slot // "domain"), rows}
     ]}' totals-2.json
version=$(jq -er '.receipt.publication.version' totals-2.json)
sqlite3 -bail -header -nullvalue NULL "$TYPEQL_REFRESH_SQLITE" "
  SELECT BUYER_ID, TOTAL, DEALS FROM BUYER_TOTALS ORDER BY BUYER_ID;
  SELECT key_BUYER_ID, was_present, is_present, old_TOTAL, new_TOTAL,
         old_DEALS, new_DEALS, changed_TOTAL, changed_DEALS
    FROM BUYER_TOTALS_CHANGES WHERE version=$version ORDER BY key_BUYER_ID;"
```

CLI строит план заново. В JSON есть `plan`, подтверждение `receipt` и
время планирования `planning_us` в микросекундах. Идентификатор задания
связывает `plan.jobs` с `receipt.results`. Поле `rows` показывает число
выходных строк задания. Для состава и `DEALS` ожидаем по три ключа-кандидата,
для `TOTAL` пять. Число прочитанных сделок из этого вывести нельзя.

| Покупатель | TOTAL после | DEALS после | Что попало в журнал |
|---:|---:|---:|---|
| 7 | 140 | 2 | Изменились обе меры. В сумму входит и сделка 18 |
| 8 | — | — | После возврата исчезла вся группа |
| 9 | 70 | 1 | Изменилась только сумма |
| 11 | 60 | 2 | Изменения погасили друг друга, записи нет |
| 12 | NULL | 1 | Вставка. Присутствие группы видно по `is_present` |

В `receipt.counters` ожидаются `inserted = 1`, `updated = 2`, `deleted = 1`,
`rows_before = rows_after = 4`. Колонка `updated_at` хранит время записи в
микросекундах Unix. Для полной перезаписи равного результата время может
измениться у всех строк, а журнал логических изменений останется пустым.

## Повтор, сбои и смена определения

```sh
refresh_table dwh.BUYER_TOTALS > retry.json
jq '.plan.action' retry.json
refresh_table dwh.BUYER_TOTALS --full --plan > full-plan.json
jq '.plan | {action, diagnostics}' full-plan.json
```

При прежнем определении и неизменных входах ожидается `verify`.
Если поступила новая пустая дельта, позиция по входу продвинется,
а строки и их время записи сохранятся.
Чтобы один раз пересчитать производную таблицу целиком, уберите `--plan` из
последнего вызова `refresh_table`. Флаг `--full` действует на один запуск.

| Ситуация | Действие |
|---|---|
| Обрыв до ответа или ошибка `stale:` | Проверьте `_tq_runs(plan_id, plan, receipt)` в управляемой базе и снова вызовите CLI. При повторе того же идентификатора адаптер может вернуть сохранённое подтверждение. Новый вызов CLI заново узнает границы |
| `registry:` | Сверьте адрес с учётом регистра, непрерывность `batch_id`, число операций и видимость всех строк. Дождитесь полной видимости. Сохраните принятые пакеты без изменений |
| `check:` | Проверьте ключи, типы, ссылки и разрешённые переходы. Для дельты проверяется каждый шаг, даже если итоговое значение совпало с прежним. Для снимка проверяется достижимость |
| `migration_required` | Сравните `plan.migration` с последним успешным определением. Перед сменой правил переходов примите оставшиеся пакеты по прежним правилам |
| `full_required` | Проверьте причину в `diagnostics` и план с `--full`. При несовместимой схеме или смене поколения возможен `reset` производной таблицы |
| `unavailable` или `budget_exceeded` | Проверьте доступность независимых входов, согласованность версий общих предков или ограничение планирования. Без исполнимого плана публикации нет |

Новая колонка производной цели появляется в `migration.added`. В
`migration.backfill` видны колонки, требующие заполнения на существующих
фактах, в том числе при изменении формулы. Изменение домена отражается в
`membership`, правил переходов в `transitions`. Сравнение идёт с определением
из последней успешной публикации, даже если Lua успели сохранить несколько раз.

Для исправления неизменяемого `BUYER_ID` поставщик может опубликовать
**новый** пакет с `breaking = 1`. Ключи, типы и ссылки остаются обязательными.
Если история источника утрачена, задайте новый адрес `changes.input`, например
`raw.DEALS_V2`, и опубликуйте там подтверждённый `snapshot` с номером 1.
Для уже существующей цели посмотрите `refresh_table dwh.DEALS --reset --plan`,
затем примените `refresh_table dwh.DEALS --reset`. Заново проверьте планы
зависимых целей. События пропущенного интервала остаются непроверенными.

## Границы примера

- В [протоколе обновления](../protocol/src/refresh.rs) CLI запускает
  адаптер отдельно для `discover` и `execute`. На stdin приходит один JSON,
  на stdout ожидается `discovered`, `published` или `error`. Для исполнения
  сверяются идентификатор плана, область доступа, версии и результаты заданий.
- В одной области доступа SQLite использует один файл управляемых таблиц
  с именем базы из определения цели (`dwh`) и отдельный файл для входов и
  реестра (`raw`). Чтение через разные имена управляемой базы не поддерживается.
  Адаптер сам создаёт цели при первой публикации. Данные, журнал и метаданные
  (`_tq_heads`, `_tq_publications`, `_tq_batches`, `_tq_runs`) меняются
  в одной транзакции. Адаптер должен быть единственным писателем состояния,
  журналов и метаданных. Внешнее изменение значения с сохранением числа строк
  нарушает договорённость и может остаться незамеченным. Все потребители
  одного физического входа в одной области доступа сверяют отпечатки уже
  принятых пакетов. Позиции у каждой цели свои.
- Для проверки ссылок применяется последнее опубликованное определение
  управляемой таблицы. Незарегистрированная копия или устаревшее определение
  блокирует исполнение. При первой загрузке пользователей ещё не созданная
  таблица ссылающихся сделок считается пустой. При смене поколения адаптер
  отменит операцию, если SQLite перенаправит представление, триггер или
  внешний ключ на архивную таблицу.
- Схема входа содержит поля примера и, по желанию, `_updated_at`.
  Порядок задают номера поставки и операции. Время публикации в реестре
  задаётся секундами Unix или строкой RFC 3339. Используйте сопоставление
  `BINARY`. Для целей оставьте свободными имена с префиксами `_tq_`, `sqlite_`
  и суффиксом `_CHANGES`, для баз имена `main` и `temp`.
- Для записи нужны стабильный ключ, одна строка на факт и краткие привязки
  всех колонок. Действуют [ограничения §1](materialization-refresh.md#граница-первой-реализации).
  Пример использует числа и строки. В SQLite для обновления не поддерживаются
  столбцы дат, времени и значений с вариантами типов.
- Периодический вызов организует потребитель. `plan.schedule.deadline`
  задаёт срок завершения в секундах Unix, `due` и `overdue` показывают
  наступление срока и просрочку. `every` не задаёт `max_lag`.
  Наблюдаемый возраст входа считается от `published_at` и переносится
  по цепочке публикаций. Это не время исходного события. Перед фиксацией
  производной цели с `max_lag` адаптер учитывает также время с момента
  обнаружения поставки, включая ожидание и выполнение SQL. Если возраст
  неизвестен или превышает предел, фиксация запрещена.
  Неизвестная задержка или [оценка объёма работы](materialization-refresh-volume.md)
  остаётся `null`.
- Для независимой сверки используйте [`data-tests --history`](verification-history.md)
  с полной исходной проверкой и непрерывной историей. Квитанции обновления
  могут подтвердить физический размер таблицы. Из частичной проверки
  логический размер множества не выводится. См. также
  [сравнение полного и инкрементального расчётов](materialization-refresh-benchmarks.md).
