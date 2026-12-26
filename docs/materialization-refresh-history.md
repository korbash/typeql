# История сделки в SQLite

Примем [состояния сделки 17](fact-contracts.md#что-сохраняется-при-загрузке).
У неё две живые версии. Только во второй есть скидка. После удаления
придёт запоздалое состояние со скидкой 0. Проверим, что оно пополнит
историю и сделка останется удалённой до появления большей ревизии.

| Батч | Состояние | Ревизия | Скидка | Строк в истории | Текущая сделка |
|---:|---|---:|---:|---:|---|
| 1 | V1 | 10 | — | 1 | V1 |
| 2 | V2 | 15 | 5 | 2 | V2 |
| 3 | Deleted | 20 | — | 3 | Нет |
| 4 | V2 | 18 | 0 | 4 | Нет |
| 5 | V1 | 25 | — | 5 | V1 |
| 6 | Deleted | 20 | — | 5 | V1, поставка отклонена |
| 6 после исправления | Пустая поставка | — | — | 5 | V1 |
| 7 | V2 | 15 | 6 | 5 | V1, поставка отклонена |

После каждой принятой поставки сравним три материализации с расчётом
по исходным строкам. Для простоты у нас один источник, один ключ и целые
числа. В конце восстановим первую квитанцию и проверим релиз.

## Подготовка

В корне исходников [соберите SDK](../README.md#build-from-source).
Понадобятся Bash, Cargo со стандартным каталогом сборки, SQLite с JSON,
`jq` и `diff`. Выполняйте блоки `sh` по порядку в одной
новой оболочке Bash. При ошибке оболочка завершится. Файлы останутся
в отдельном временном каталоге. Его путь выведет `pwd`.

```sh
set -euo pipefail
sdk=$PWD
cargo build --locked --manifest-path app/Cargo.toml --example refresh_sqlite
adapter="$sdk/app/target/debug/examples/refresh_sqlite"
unset TYPEQL_ROOT TYPEQL_STORE_FILE TYPEQL_REFRESH_PAUSED_AT
unset TYPEQL_REFRESH_DELIVERY
work=$(mktemp -d /tmp/tqh.XXXXXXXX)
cd "$work"
pwd
jq -n --arg library "$sdk" '{library: $library}' > typeql.json

export TYPEQL_REFRESH_SQLITE="$work/managed.db"
export TYPEQL_REFRESH_RAW="$work/raw.db"
export TYPEQL_REFRESH_BATCHES=raw.BATCHES
export TYPEQL_REFRESH_SCOPE='{"connection":"sqlite","role":"writer","policy":"all"}'
printf '%s\n' "$TYPEQL_REFRESH_SCOPE" > scope.json
sqlite3 -bail managed.db 'VACUUM;'

refresh_local() {
    "$sdk/bin/typeql" refresh "$@" --dialect sqlite --run "$adapter" --scope scope.json
}
```

[Исполнитель SQLite](../app/src/connectors/sqlite/mod.rs) читает
`raw.db` и пишет в `managed.db`. Идентификаторы подключения, роли и
политики он получает в переменной окружения. CLI получает тот же JSON
через файл. Данные для подключения в этот файл не входят.

## Одна история и две производные таблицы

`changes` принадлежит полной истории. Для образа ключей и текущего среза
запросим расчёт по формулам через `refresh`. Эти таблицы можно обновлять
отдельно. Во всех трёх случаях передаём команде имя публикации в `dwh`.

```sh
cat > model.lua <<'LUA'
local history = tq.namespace("history")
local identity = tq.namespace("identity")
local shop = tq.namespace("shop")
local dwh = tq.namespace("dwh")
tq.set_default_namespace(shop)
tq.use(shop)

local State = tq.history{id = tq.Integer, revision = tq.Integer}
local V1, V2 = State(1), State(2)
V1:declare("amount", tq.Integer)
V2:declare("amount", tq.Integer)
V2:declare("discount", tq.Integer)
history.Deal = tq.one_of{V1, V2, State("deleted")}
local H = history.Deal
identity.Deal = H.key:image()
shop.Deal = H:current()

local states = H:materialized_as {
    database = "dwh", table = "DEAL_HISTORY",
    changes = {input = {database = "raw", table = "DEALS"}},
}
states.id = H.key.id.key[1]
states.revision = H.revision
states.VERSION = H.version
states.GENERATION = H.batch.generation
states.BATCH_ID = H.batch.batch_id
states.AMOUNT = H.amount
states.DISCOUNT = H.discount
dwh.DEAL_HISTORY = states

local known = identity.Deal:materialized_as {
    database = "dwh", table = "KNOWN_DEALS",
    refresh = {mode = "incremental"},
}
known.ID = identity.Deal.id.key[1]
dwh.KNOWN_DEALS = known

local current = shop.Deal:materialized_as {
    database = "dwh", table = "DEALS",
    refresh = {mode = "incremental"},
}
current.ID = shop.Deal.id.key[1]
current.VERSION = shop.Deal.version
current.AMOUNT = shop.Deal.amount
current.DISCOUNT = shop.Deal.discount
dwh.DEALS = current
LUA

"$sdk/bin/typeql" refresh dwh.DEAL_HISTORY --dialect sqlite --plan > static.json
jq -e '.plan.request.discovery == null and .receipt == null' static.json
```

Без исполнителя `--plan` работает с сохранённой моделью. Границы поставок
пока неизвестны. В модели нет номера батча у текущей сделки. Поставка
определяется однозначно для каждой пары `(id, revision)`.

## Таблица входа и первый батч

У семьи старого формата `tq.history` одна таблица входа `DEALS`.
Колонки `_batch_id`, `id`, `revision` и `version` обязательны, поля
варианта лежат в документе `params`. У удаления `version = -1`, а
`params` равен `NULL`. Физические колонки `id` и `revision` с таким же
регистром обязательны также в `DEAL_HISTORY`. У `KNOWN_DEALS` и `DEALS`
в `dwh` остаётся собственный ключ `ID`.

```sh
sqlite3 -bail raw.db <<'SQL'
CREATE TABLE BATCHES(
    source TEXT, batch_id INTEGER, breaking INTEGER, published_at INTEGER,
    rows INTEGER, PRIMARY KEY(source, batch_id));
CREATE TABLE _TQ_DRAFTS AS SELECT * FROM BATCHES WHERE 0;
CREATE UNIQUE INDEX draft_key ON _TQ_DRAFTS(source,batch_id);
CREATE TABLE DEALS(
    _batch_id INTEGER NOT NULL, id INTEGER NOT NULL, revision INTEGER NOT NULL,
    version INTEGER NOT NULL, params JSON);
SQL
```

Первая поставка содержит одну строку V1. Заявка в `_TQ_DRAFTS` указывает
число строк батча.

```sh
sqlite3 -bail raw.db <<'SQL'
BEGIN;
INSERT INTO DEALS VALUES (1,17,10,1,'{"amount":100}');
INSERT INTO _TQ_DRAFTS VALUES ('raw.DEALS',1,0,1700000001,1);
COMMIT;
SQL

refresh_local dwh.DEAL_HISTORY --plan > preview.json
jq -e '.plan.request.discovery != null and .receipt == null' preview.json
```

Автономный исполнитель получает заявку из `_TQ_DRAFTS`. После успешного
запуска ей соответствует одна строка в `BATCHES`. Для согласованной записи в два файла SQLite
используйте журналы отката и оставьте каталог базы доступным для записи.
В самой истории у удалённого состояния `version` равна `null`.

## Сверка на каждой границе

Построим эталон из всех строк поставщика. Каждая строка даёт одно состояние.
Сохраним все строки и номера их поставок без группировки.
Найдём наибольшую ревизию с учётом удалений и только затем исключим
`Deleted`. Сравним упорядоченные строки через `diff`, чтобы увидеть
также пропуски и повторы. Техническое время записи в сравнение не входит.

```sh
cat > expected.sql <<'SQL'
CREATE TEMP VIEW states AS
WITH incoming(id, revision, version, amount, discount, batch) AS (
    SELECT id, revision, CASE WHEN version > 0 THEN version END,
           json_extract(params, '$.amount'), json_extract(params, '$.discount'),
           _batch_id
    FROM DEALS
)
SELECT id, revision, version, amount, discount, batch FROM incoming;

SELECT 'history', * FROM states ORDER BY id, revision;
SELECT 'identity', id FROM states GROUP BY id ORDER BY id;
WITH latest AS (SELECT id, max(revision) AS revision FROM states GROUP BY id)
SELECT 'shop', id, version, amount, discount
FROM states JOIN latest USING (id, revision)
WHERE version IS NOT NULL ORDER BY id;
SQL

cat > actual.sql <<'SQL'
SELECT 'history', id, revision, VERSION, AMOUNT, DISCOUNT, BATCH_ID
FROM DEAL_HISTORY ORDER BY id, revision;
SELECT 'identity', ID FROM KNOWN_DEALS ORDER BY ID;
SELECT 'shop', ID, VERSION, AMOUNT, DISCOUNT FROM DEALS ORDER BY ID;
SQL

apply_and_compare() {
    refresh_local dwh.DEAL_HISTORY > "history-$1.json" 2> "history-$1.log" ||
        { cat "history-$1.log" >&2; return 1; }
    refresh_local dwh.KNOWN_DEALS > "identity-$1.json"
    refresh_local dwh.DEALS > "current-$1.json"
    sqlite3 -bail -nullvalue NULL raw.db < expected.sql > "expected-$1.txt"
    sqlite3 -bail -nullvalue NULL managed.db < actual.sql > "actual-$1.txt"
    diff -u "expected-$1.txt" "actual-$1.txt"
    cat "actual-$1.txt"
}

apply_and_compare 1
```

Первая строка показывает ID, ревизию, версию, сумму, скидку и номер
батча поставки. Вторая подтверждает существование ключа. Третья содержит
текущую версию и её поля.

```text
history|17|10|1|100|NULL|1
identity|17
shop|17|1|100|NULL
```

## Удаление, запоздалая ревизия и возврат

Каждая следующая поставка состоит из одной строки. Запишем строку
и заявку вместе. Второй аргумент — метка `version`.

```sh
deliver_delta() {
    local batch=$1 version=$2 revision=$3 params
    case "$version" in
        -1) params="NULL" ;;
        1) params="'{\"amount\":100}'" ;;
        2) params="'{\"amount\":100,\"discount\":$4}'" ;;
        *) return 1 ;;
    esac
    sqlite3 -bail raw.db <<SQL
BEGIN;
INSERT INTO DEALS VALUES ($batch,17,$revision,$version,$params);
INSERT INTO _TQ_DRAFTS VALUES ('raw.DEALS',$batch,0,1700000000 + $batch,1);
COMMIT;
SQL
}

deliver_delta 2 2 15 5
apply_and_compare 2
deliver_delta 3 -1 20
apply_and_compare 3
deliver_delta 4 2 18 0
apply_and_compare 4
```

На четвёртой границе ожидаем четыре записи истории и один известный
ключ. Строки `shop` нет. У удаления ревизия 20, у позднего состояния
ревизия 18. Номер поставки на этот порядок не влияет.

```text
history|17|10|1|100|NULL|1
history|17|15|2|100|5|2
history|17|18|2|100|0|4
history|17|20|NULL|NULL|NULL|3
identity|17
```

Вернём сделку в версии V1. Затем повторим удаление с прежней
ревизией 20. Тот же ключ жив благодаря ревизии 25. Удаление по-прежнему
связано с батчем 3. Батч 6 отклоняется даже при совпадении всех значений.
В этом локальном примере исполнитель остановлен и больше никто не читает
реестр. После подтверждённого отказа исправим непринятую поставку под тем же
номером, оставив её пустой.

```sh
deliver_delta 5 1 25
apply_and_compare 5
deliver_delta 6 -1 20
if refresh_local dwh.DEAL_HISTORY > repeat.json 2> repeat.log; then
    echo 'Ошибочно принят равный повтор' >&2
    exit 1
fi
grep -i 'repeated history pair' repeat.log
sqlite3 -bail -nullvalue NULL managed.db < actual.sql > after-repeat.txt
diff -u actual-5.txt after-repeat.txt
sqlite3 -bail raw.db <<SQL
BEGIN;
DELETE FROM DEALS WHERE _batch_id=6;
UPDATE _TQ_DRAFTS SET rows=0 WHERE batch_id=6;
COMMIT;
SQL
apply_and_compare 6
diff -u actual-5.txt actual-6.txt
```

## Квитанция и релиз

После исправления в шестой квитанции позиция входа продвинулась до 6 без добавления
состояний. По идентификатору первой попытки восстановим её
квитанцию после пяти следующих публикаций. Сверим релиз дважды.
Во время обеих проверок никто больше не меняет модель и базы. В рабочей системе потребитель
[удерживает проверенный срез](materialization-refresh.md#сбой-и-повтор)
до открытия читателям.

```sh
jq -e '.receipt | .positions[0].version == 6 and .counters.inserted == 0' history-6.json
plan_id=$(sed -n 's/^refresh plan_id=//p' history-1.log)
test -n "$plan_id"
refresh_local dwh.DEAL_HISTORY --recover "$plan_id" > recovered.json
jq -se '.[0].receipt != null and .[0].receipt == .[1].receipt' history-1.json recovered.json
refresh_local --verify-release > verified.json
release_id=$(jq -er '.release_id' verified.json)
refresh_local --verify-release --expect "$release_id" > checked.json
```

## Конфликт под максимумом

В батче 2 уже принята ревизия 15 со скидкой 5. Попытка записать
ту же ревизию со скидкой 6 должна остановить приём. Сверим диагностику
и убедимся, что у читателя остались те же данные.

```sh
deliver_delta 7 2 15 6
if refresh_local dwh.DEAL_HISTORY > rejected.json 2> rejected.log; then
    echo 'Ошибочно принята противоречивая поставка' >&2
    exit 1
fi
grep -i 'repeated history pair' rejected.log
sqlite3 -bail -nullvalue NULL managed.db < actual.sql > after-error.txt
diff -u actual-6.txt after-error.txt
```

Здесь завершается тестовая серия. Пропускать отклонённую поставку
нельзя. Для исправления принятого значения поставщик назначает новую ревизию.
[Правила нормализации](materialization-refresh.md#нормализация) действуют
и для состояний, которые уже не могут стать текущими на этом срезе.

## Одна поставка двух семей

Первый пример использовал прежний формат `tq.history`. Для этого опыта
создайте ещё один временный каталог по разделу «Подготовка». Сохраните
следующий текст в `model.lua`. У [двух семей](history-input.md#взаимные-ссылки-без-ожидания)
каждая ссылка требует собственной ревизии цели. Ни одна семья не разрешает
ожидание.

```lua families
local demo = tq.namespace("demo")
local dwh = tq.namespace("dwh")
tq.set_default_namespace(demo)
tq.use(demo)
local A = tq.family{name = "demo.A", key = tq.Integer, revision = tq.Integer}
local B = tq.family{name = "demo.B", key = tq.Integer, revision = tq.Integer}
A.states:declare("peer", B.objects)
B.states:declare("peer", A.objects)

local function store(H, name)
    local t = H:materialized_as{
        database = "dwh", table = name,
        changes = {input = {database = "raw", table = name}},
    }
    t.id = H.key.id.key[1]
    t.revision = H.revision
    t.VERSION = H.version
    t.GENERATION = H.batch.generation
    t.BATCH_ID = H.batch.batch_id
    t.PEER_ID = H.peer.id.key[1]
    dwh[name] = t
end
store(A.states, "A")
store(B.states, "B")
```

Для обеих таблиц подготовим по одной строке. Загрузчик задаёт состав
поставки явно. В каждой очереди участвует только ближайший непринятый
батч. Следующие заявки останутся в `_TQ_DRAFTS`.

```sh
sqlite3 -bail raw.db <<'SQL'
CREATE TABLE BATCHES(source TEXT, batch_id INTEGER, breaking INTEGER,
    published_at INTEGER, rows INTEGER, PRIMARY KEY(source, batch_id));
CREATE TABLE _TQ_DRAFTS AS SELECT * FROM BATCHES WHERE 0;
CREATE UNIQUE INDEX draft_key ON _TQ_DRAFTS(source, batch_id);
CREATE TABLE A(_batch_id INTEGER NOT NULL, id INTEGER NOT NULL,
    revision INTEGER NOT NULL, params JSON NOT NULL);
CREATE TABLE B(_batch_id INTEGER NOT NULL, id INTEGER NOT NULL,
    revision INTEGER NOT NULL, params JSON NOT NULL);
BEGIN;
INSERT INTO A VALUES(1,10,3,'{"peer":20}');
INSERT INTO B VALUES(1,20,8,'{"peer":10}');
INSERT INTO _TQ_DRAFTS VALUES ('raw.A',1,0,1700000001,1),('raw.B',1,0,1700000002,1);
COMMIT;
SQL
export TYPEQL_REFRESH_DELIVERY=coordinated
refresh_local dwh.A --with dwh.B --plan > preview.json
refresh_local dwh.A --with dwh.B > joint.json
jq -e '(.receipts | length) == 2 and all(.receipts[]; .counters.inserted == 1)' joint.json
sqlite3 -bail managed.db 'SELECT A.id, B.id FROM A JOIN B ON A.PEER_ID=B.id AND B.PEER_ID=A.id;'
```

Запрос возвращает `10|20`. Без `--with` каждая из первых двух поставок
отклоняется из-за отсутствующей цели. На свежей базе порядок
`refresh_local dwh.B --with dwh.A` даёт те же строки. При ошибке любой
семьи откатываются обе истории, записи реестра, позиции и квитанции.
Для восстановления ответа используйте `--recover` отдельно для каждого
идентификатора плана. В каждом идентификаторе учтён весь состав поставки.
Групповой запуск поддержан автономным исполнителем SQLite с общим файлом
источников и общим файлом истории. Параметр `--with` несовместим с
`--full`, `--reset`, `--recover` и профилем Snowflake.
