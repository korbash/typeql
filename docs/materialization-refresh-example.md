# От изменений сделок до записи итогов по покупателям

В [целевой модели](fact-contracts.md) из истории `history.Deal` получаем
актуальные сделки `shop.Deal`. Для каждого покупателя хотя бы с одной
оплаченной сделкой в `dwh.BUYER_TOTALS` храним сумму непустых значений
`TOTAL` и количество оплаченных сделок `DEALS`, включая сделки с пустой
суммой. Семь новых состояний изменят четыре строки этой таблицы.

[Запрос SQLite](#запрос-для-проверки) можно выполнить без сборки SDK.
Он показывает, как получить обе стороны [инкрементального расчёта](materialization-refresh.md).
[Практическое руководство](materialization-refresh-history.md)
показывает приём состояний и обновление текущего среза в SQLite.

## Что изменилось

В первой поставке у сделок 17–23 версия V1 и ревизия 1. Во второй
пришли новые состояния сделок 17 и 19–23 в V1 с ревизией 2, а также
первая ревизия сделки 24 в V2. В обеих версиях `buyer` указывает на
`identity.User`. Для простоты у покупателя один целочисленный ключ
`BUYER_ID`. Сделка 18 по-прежнему присутствует в `shop.Deal`, хотя
во второй поставке её нет. `∅` обозначает отсутствие факта на срезе.

| ID | BUYER_ID | До | После |
|---:|---:|---|---|
| 17 | 7 | pending, 100 | paid, 100 |
| 18 | 7 | paid, 40 | paid, 40. Строки в поставке нет |
| 19 | 8 | paid, 50 | refunded, 50 |
| 20 | 9 | paid, 60 | paid, 70 |
| 21 | 10 | cancelled, 5 | cancelled, 9 |
| 22 | 11 | paid, 20 | paid, 30 |
| 23 | 11 | paid, 40 | paid, 30 |
| 24 | 12 | ∅ | paid, NULL |

Сначала разделим изменение состава и изменение значения на общих фактах.
В таблице для метрик приведены только общие факты. Новые факты получают
значения всех слотов при вставке.

| Выражение | Факты | Причина |
|---|---|---|
| `Added(Deal)` | 24 | Новый ключ |
| `Changed(Deal.status)` | 17, 19 | Изменился статус |
| `Changed(Deal.amount)` | 20, 21, 22, 23 | Изменилась сумма |
| `Added(Paid)` | 17, 24 | Стали членами фильтра |
| `Removed(Paid)` | 19 | Перестал проходить фильтр |
| `Changed(Paid.amount)` | 20, 22, 23 | Сделка 21 с обеих сторон вне фильтра |

Теперь меняется единица расчёта. Проецируем ключи затронутых **сделок** в
старом и новом `Paid` на ключи **покупателей**.

| Что вычисляем | Кандидаты BUYER_ID | Точный результат |
|---|---|---|
| Принадлежность образу покупателей | 7, 8, 12 | Добавлен 12, удалён 8. У 7 была сделка 18 |
| Число сделок | 7, 8, 12 | У 7 значение стало 2, у 12 стало 1, у 8 строка исчезла |
| Сумма | 7, 8, 9, 11, 12 | У 7 стало 140, у 9 стало 70. У 11 сохранилось 60. Появилась группа 12 с `null`, исчезла 8 |

Для покупателя 7 прочитать **обе** сделки 17 и 18. Вклад 18 равен 40, хотя
поставщик о нём ничего не сообщил. У 9 требуется посчитать только сумму. У 11
изменения +10 и −10 взаимно погашаются. Для сделки 21 работа заканчивается
на фильтре. Получателю изменений итогов достанутся ровно четыре строки.

## Запрос для проверки

`input` повторяет [таблицу входа](history-input.md#2-таблица-входа)
`DEALS (_batch_id, id, revision, version, params)`, `history` извлекает
из документа нужные для отчёта поля. Предполагаем, что при приёме уже
выполнено декодирование и проверена однозначность состояния для пары
`(id, revision)`. Каждая пара хранится один раз. `batch_id` обозначает
единственную поставку состояния. Удалений в примере нет, их строки
имели бы `version = -1` и `params = NULL`.

Для каждого среза `latest` выбирает максимальную ревизию по всем ветвям.
Только затем `live` исключает удаления. Если применить `status = 'paid'`
до выбора максимума, в итогах останется возвращённая сделка 19.
В примере старые итоги вычисляются из начальных сделок. В плане обновления
их можно прочитать из уже опубликованной таблицы.

```sql
WITH
input(batch_id, id, revision, version, params) AS (
  VALUES (1,17,1,1,'{"buyer":7,"amount":100,"status":"pending"}'),
         (1,18,1,1,'{"buyer":7,"amount":40,"status":"paid"}'),
         (1,19,1,1,'{"buyer":8,"amount":50,"status":"paid"}'),
         (1,20,1,1,'{"buyer":9,"amount":60,"status":"paid"}'),
         (1,21,1,1,'{"buyer":10,"amount":5,"status":"cancelled"}'),
         (1,22,1,1,'{"buyer":11,"amount":20,"status":"paid"}'),
         (1,23,1,1,'{"buyer":11,"amount":40,"status":"paid"}'),
         (2,17,2,1,'{"buyer":7,"amount":100,"status":"paid"}'),
         (2,19,2,1,'{"buyer":8,"amount":50,"status":"refunded"}'),
         (2,20,2,1,'{"buyer":9,"amount":70,"status":"paid"}'),
         (2,21,2,1,'{"buyer":10,"amount":9,"status":"cancelled"}'),
         (2,22,2,1,'{"buyer":11,"amount":30,"status":"paid"}'),
         (2,23,2,1,'{"buyer":11,"amount":30,"status":"paid"}'),
         (2,24,1,2,'{"buyer":12,"amount":null,"status":"paid"}')
),
history(batch_id, id, revision, version, buyer_id, amount, status) AS (
  SELECT batch_id, id, revision, version,
         json_extract(params, '$.buyer'), json_extract(params, '$.amount'),
         json_extract(params, '$.status')
  FROM input
),
cuts(cut) AS (VALUES (1), (2)),
latest AS (
  SELECT c.cut, h.id, MAX(h.revision) AS revision
  FROM cuts c JOIN history h ON h.batch_id <= c.cut
  GROUP BY c.cut, h.id
),
live AS (
  SELECT l.cut, h.id, h.buyer_id, h.amount, h.status
  FROM latest l JOIN history h ON h.id = l.id AND h.revision = l.revision
  WHERE h.version > 0
),
old_deals AS (SELECT * FROM live WHERE cut = 1),
new_deals AS (SELECT * FROM live WHERE cut = 2),
old_totals AS (
  SELECT buyer_id, SUM(amount) AS total, COUNT(*) AS deals
  FROM old_deals WHERE status = 'paid' AND buyer_id IS NOT NULL
  GROUP BY buyer_id
),
-- Для изменённых ID получить вклад в группу с обеих сторон.
pairs AS (
  SELECT x.id,
         CASE WHEN o.status = 'paid' THEN o.buyer_id END AS k0,
         CASE WHEN n.status = 'paid' THEN n.buyer_id END AS k1,
         o.amount AS v0, n.amount AS v1
  FROM (SELECT DISTINCT id FROM history WHERE batch_id = 2) x
  LEFT JOIN old_deals o ON o.id = x.id
  LEFT JOIN new_deals n ON n.id = x.id
),
sides AS (
  SELECT k0 AS buyer_id, k0, k1, v0, v1 FROM pairs
  UNION ALL
  SELECT k1 AS buyer_id, k0, k1, v0, v1 FROM pairs
),
candidates AS (
  SELECT buyer_id,
         MAX(CASE WHEN k0 IS DISTINCT FROM k1 THEN 1 ELSE 0 END) AS need_count
  FROM sides
  WHERE buyer_id IS NOT NULL
    AND (k0 IS DISTINCT FROM k1 OR v0 IS DISTINCT FROM v1)
  GROUP BY buyer_id
),
-- Вход агрегатов включает все текущие сделки ключей-кандидатов.
members AS (
  SELECT d.buyer_id, d.amount, c.need_count
  FROM new_deals d JOIN candidates c ON c.buyer_id = d.buyer_id
  WHERE d.status = 'paid'
),
sums AS (
  SELECT buyer_id, SUM(amount) AS total FROM members GROUP BY buyer_id
),
counts AS (
  SELECT buyer_id, COUNT(*) AS deals FROM members
  WHERE need_count = 1 GROUP BY buyer_id
),
compared AS (
  SELECT c.buyer_id, o.buyer_id IS NOT NULL AS was_present,
         s.buyer_id IS NOT NULL AS is_present,
         o.total AS old_total, s.total AS new_total, o.deals AS old_deals_count,
         CASE WHEN c.need_count = 1 THEN n.deals ELSE o.deals END AS new_deals_count
  FROM candidates c
  LEFT JOIN old_totals o ON o.buyer_id = c.buyer_id
  LEFT JOIN sums s ON s.buyer_id = c.buyer_id
  LEFT JOIN counts n ON n.buyer_id = c.buyer_id
),
patch AS (
  SELECT CASE WHEN is_present THEN 'update' ELSE 'delete' END AS op,
         buyer_id, old_total, new_total, old_deals_count, new_deals_count
  FROM compared
  WHERE was_present <> is_present
     OR (was_present AND is_present AND
         (old_total IS DISTINCT FROM new_total
          OR old_deals_count IS DISTINCT FROM new_deals_count))
)
SELECT * FROM patch ORDER BY buyer_id
```

Выполните из корня репозитория. Нужен SQLite с JSON и поддержкой `IS DISTINCT FROM`.

```sh
awk '/^```sql$/ {p=1; next} /^```$/ {p=0} p' docs/materialization-refresh-example.md |
  sqlite3 -bail -header -nullvalue NULL :memory:
```

В результате `update` означает запись новой строки или замену прежней,
`delete` — удаление строки итогов. Эти команды возникают при сравнении
срезов, во входных строках их нет.

```text
op|buyer_id|old_total|new_total|old_deals_count|new_deals_count
update|7|40|140|1|2
delete|8|50|NULL|1|NULL
update|9|60|70|1|1
update|12|NULL|NULL|NULL|1
```

У покупателя 12 суммы с обеих сторон равны `NULL`. Вставку определяет присутствие
группы `s.buyer_id`. У покупателя 8 отсутствие группы в `sums` означает удаление.
Если бы метрика была колонкой таблицы всего `User`, при сохранившемся пользователе
8 следовало бы записать `null`. Для 9 значение `DEALS` берётся из прежней строки,
маска логических изменений содержит только `TOTAL`.

## Как применить результат

Внутри одной публикации сохранить `patch` со старой и новой стороной. Из старой
таблицы убрать ключи всех операций, добавить новые стороны `update`, у записанных
строк выставить время этой публикации. Конкретный адаптер может применить операции
по ключу без копирования остальных строк. На выходе ожидаются

| BUYER_ID | TOTAL | DEALS |
|---:|---:|---:|
| 7 | 140 | 2 |
| 9 | 70 | 1 |
| 11 | 60 | 2 |
| 12 | NULL | 1 |

Было четыре строки, одна появилась, одна исчезла, две изменились. Осталось
`4 + 1 − 1 = 4`. Сделок стало восемь вместо семи. Для независимой сверки
применить разницу к `old_totals` и сравнить с полной группировкой `new_deals`
в обоих направлениях, проверяя также уникальность ключа. Повтор принятой
поставки не меняет ни строки, ни их время записи, ни счётчики.

## Следующая поставка исправляет покупателя

Пришла новая ревизия сделки 17 в V1 с `revision = 3`. Покупатель изменился
с 7 на 9. Оба ключа принадлежат `identity.User`. Изменение ссылки обычной
новой ревизией затрагивает прежнюю и новую группы.

```text
17    before = (7, 100, paid)     after = (9, 100, paid)
 7    before = (140, 2)           after = (40, 1)
 9    before = (70, 1)            after = (170, 2)
```

Обе группы сохранились. Сумма по всем покупателям осталась прежней. Если
следующая материализация хранит только эту общую сумму, после её сравнения
журнал пуст, а позиция по `BUYER_TOTALS` продвинута.

Если затем придёт `Deleted` с ревизией 5, у покупателя 9 останется одна
сделка на 70. Поздняя живая ревизия 4 дополнит `history.Deal`, но в
`shop.Deal` сделка 17 не вернётся. Повторно менять итоги не потребуется.

В [протоколе операций](materialization-refresh-history.md)
для примера с неизменяемым `BUYER_ID` исправление по-прежнему требует
новой поставки с `breaking = 1`.

[Вернуться к архитектуре](materialization-refresh.md) · [План реализации](materialization-refresh-plan.md)
