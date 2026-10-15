WITH
"__typeql_1_storedsales" AS (
  SELECT
    "storedsales"."AMOUNT" AS "amount",
    "storedsales"."AT" AS "at"
  FROM "fixture"."sales" AS "storedsales"
),

"__typeql_2_storedsales" AS (
  SELECT
    "p1"."amount" AS "amount",
    "p1"."at" AS "at"
  FROM "__typeql_1_storedsales" AS "p1"
),

"__typeql_3_sale" AS (
  SELECT
    "p2"."amount" AS "amount",
    "p2"."at" AS "at"
  FROM "__typeql_2_storedsales" AS "p2"
),

"__typeql_4_sale" AS (
  SELECT
    "p3"."amount" AS "amount",
    "p3"."at" AS "at"
  FROM "__typeql_3_sale" AS "p3"
  WHERE (("p3"."at" >= :event_period_from) AND ("p3"."at" < :event_period_to)) AND ("p3"."amount" > 0)
)

SELECT
  DATE_TRUNC('day', CONVERT_TIMEZONE('UTC', "q4"."at")) AS "day",
  COUNT(1) AS "events",
  SUM("q4"."amount") AS "amount",
  (SUM("q4"."amount") / COUNT(1)) AS "average"
FROM "__typeql_4_sale" AS "q4"
GROUP BY DATE_TRUNC('day', CONVERT_TIMEZONE('UTC', "q4"."at"))
