WITH
"__typeql_1_storedreadings" AS (
  SELECT
    "storedreadings"."AT" AS "at",
    "storedreadings"."VALUE" AS "value"
  FROM "fixture"."readings" AS "storedreadings"
),

"__typeql_2_storedreadings" AS (
  SELECT
    "p1"."at" AS "at",
    "p1"."value" AS "value"
  FROM "__typeql_1_storedreadings" AS "p1"
),

"__typeql_3_reading" AS (
  SELECT
    "p2"."at" AS "at",
    "p2"."value" AS "value"
  FROM "__typeql_2_storedreadings" AS "p2"
),

"__typeql_4_reading" AS (
  SELECT
    "p3"."at" AS "at",
    "p3"."value" AS "value"
  FROM "__typeql_3_reading" AS "p3"
  WHERE (("p3"."at" >= :time_range_from) AND ("p3"."at" < :time_range_to)) AND ("p3"."value" > 0)
)

SELECT
  DATE_TRUNC('day', CONVERT_TIMEZONE('UTC', "q4"."at")) AS "day",
  COUNT(1) AS "readings",
  SUM("q4"."value") AS "value",
  (SUM("q4"."value") / COUNT(1)) AS "average"
FROM "__typeql_4_reading" AS "q4"
GROUP BY DATE_TRUNC('day', CONVERT_TIMEZONE('UTC', "q4"."at"))
