# От изменений сделок до записи итогов по покупателям

Разбор [контракта Lua и алгоритма обновления](materialization-refresh.md) на двух
срезах. Один покупатель в результате означает, что у него есть хотя бы одна
оплаченная сделка. `TOTAL` — сумма непустых сумм. `DEALS` — количество оплаченных
сделок, включая сделки с пустой суммой. Задание исполнителю — обновить
`dwh.BUYER_TOTALS` инкрементально.

## Что изменилось

Пусть снимок содержит сделки 17–23 версии 1 с `REV = 1` и явные
пустые части V2 и `Deleted`. Дельта без `breaking` содержит две части.
В V1 у сделок 17, 19–23 `REV = 2`, покупатель сохранён. Новый формат
этой таблицы переименовал `ID` в `DEAL_ID` с точным отображением в
`SCHEMAS`. В части V2 появилась сделка 24 с `REV = 1`.
Её версия известна из таблицы и подтверждена в `BATCHES`. Отсутствие
сделки 18 в дельте сохраняет её состояние. `∅` обозначает отсутствие факта.

[Руководство для действующего SDK](materialization-refresh-guide.md#дельта-и-предварительный-план)
воспроизводит те же видимые срезы через прежний протокол операций.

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

Это исполнимый пример на SQLite с `IS DISTINCT FROM`. Он показывает реляционные
операции над одним скалярным ключом. В промышленном плане вместо `VALUES` будут
закреплённые версии таблиц, а `old_totals` читается из прежней цели.
`ops` — внутренняя разница видимых срезов после проверки и выбора
актуальной ревизии для каждого ключа. Операции `update` и `delete`
выводятся движком. Здесь меры независимы от ревизии и версии.
В тесте `old_totals` получен полным запросом для
независимого воспроизведения исходного состояния.

```sql
WITH
old_deals(id, buyer_id, amount, status) AS (
  VALUES (17,7,100,'pending'), (18,7,40,'paid'), (19,8,50,'paid'),
         (20,9,60,'paid'), (21,10,5,'cancelled'),
         (22,11,20,'paid'), (23,11,40,'paid')
),
ops(op, id, buyer_id, amount, status) AS (
  VALUES ('update',17,7,100,'paid'), ('update',19,8,50,'refunded'),
         ('update',20,9,70,'paid'), ('update',21,10,9,'cancelled'),
         ('update',22,11,30,'paid'), ('update',23,11,30,'paid'),
         ('update',24,12,NULL,'paid')
),
new_deals AS (
  SELECT d.* FROM old_deals d
  WHERE NOT EXISTS (SELECT 1 FROM ops x WHERE x.id = d.id)
  UNION ALL
  SELECT id, buyer_id, amount, status FROM ops WHERE op = 'update'
),
old_totals AS (
  SELECT buyer_id, SUM(amount) AS total, COUNT(*) AS deals
  FROM old_deals WHERE status = 'paid' AND buyer_id IS NOT NULL
  GROUP BY buyer_id
),
-- Для изменённых ID получить вклад в группу с обеих сторон.
pairs AS (
  SELECT x.id,
         CASE WHEN d.status = 'paid' THEN d.buyer_id END AS k0,
         CASE WHEN x.op = 'update' AND x.status = 'paid'
              THEN x.buyer_id END AS k1,
         d.amount AS v0, x.amount AS v1
  FROM ops x LEFT JOIN old_deals d ON d.id = x.id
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

Для запуска из корня репозитория в памяти SQLite

```sh
awk '/^```sql$/ {p=1; next} /^```$/ {p=0} p' docs/materialization-refresh-example.md |
  sqlite3 -bail -header -nullvalue NULL :memory:
```

Ожидаемая разница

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

При обычной дельте замена `BUYER_ID` у 17 с 7 на 9 нарушила бы неизменность.
В дельте V1 с `REV = 3` и `breaking = true` она допустима. Из одной сделки получаем две группы

```text
17    before = (7, 100, paid)     after = (9, 100, paid)
 7    before = (140, 2)           after = (40, 1)
 9    before = (70, 1)            after = (170, 2)
```

Обе группы сохранились. Сумма по всем покупателям осталась прежней. Если
следующая материализация хранит только эту общую сумму, после её сравнения
журнал пуст, а позиция по `BUYER_TOTALS` продвинута. Замена этой же дельты
полным подтверждённым снимком с тем же новым состоянием и `breaking = true`
даст тот же итог. В обоих случаях у сделки 17 сохраняется V1
и максимальной становится ревизия 3. Снимок для такого сравнения должен
содержать все версии, включая пустую часть `Deleted`.

[Вернуться к архитектуре](materialization-refresh.md) · [План реализации](materialization-refresh-plan.md)
