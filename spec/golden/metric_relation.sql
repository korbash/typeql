WITH
"__typeql_1_storedreadings" AS (
  SELECT
    "storedreadings"."ID" AS "id",
    "storedreadings"."SENSOR" AS "sensor",
    "storedreadings"."VALUE" AS "value"
  FROM "fixture"."readings" AS "storedreadings"
),

"__typeql_2_storedreadings" AS (
  SELECT
    "p1"."id" AS "id",
    "p1"."sensor" AS "sensor",
    "p1"."value" AS "value"
  FROM "__typeql_1_storedreadings" AS "p1"
),

"__typeql_3_storedreadings" AS (
  SELECT
    "storedreadings"."SENSOR" AS "sensor",
    "storedreadings"."VALUE" AS "value"
  FROM "fixture"."readings" AS "storedreadings"
),

"__typeql_4_storedreadings" AS (
  SELECT
    "p1"."sensor" AS "sensor",
    "p1"."value" AS "value"
  FROM "__typeql_3_storedreadings" AS "p1"
),

"__typeql_5_reading" AS (
  SELECT
    "p2"."sensor" AS "sensor",
    "p2"."value" AS "value"
  FROM "__typeql_4_storedreadings" AS "p2"
),

"__typeql_6_at" AS (
  SELECT
    "q3"."sensor" AS "__key",
    SUM("q3"."value") AS "__value"
  FROM "__typeql_5_reading" AS "q3"
  WHERE ("q3"."sensor" IS NOT NULL)
  GROUP BY "q3"."sensor"
),

"__typeql_7_at" AS (
  SELECT
    "q3"."sensor" AS "__key",
    AVG("q3"."value") AS "__value"
  FROM "__typeql_5_reading" AS "q3"
  WHERE ("q3"."sensor" IS NOT NULL)
  GROUP BY "q3"."sensor"
),

"__typeql_8_reading" AS (
  SELECT
    "p2"."id" AS "id",
    "p2"."sensor" AS "sensor",
    "p2"."value" AS "value"
  FROM "__typeql_2_storedreadings" AS "p2"
)

SELECT
  "q3"."id" AS "id",
  "q3"."sensor" AS "sensor",
  CASE WHEN ("q3"."sensor" IS NOT NULL) THEN "at_1"."__value" ELSE NULL END AS "total_value",
  ("q3"."value" / CASE WHEN ("q3"."sensor" IS NOT NULL) THEN "at_2"."__value" ELSE NULL END) AS "relative_value"
FROM "__typeql_8_reading" AS "q3"
LEFT JOIN "__typeql_6_at" AS "at_1" ON "q3"."sensor" = "at_1"."__key"
LEFT JOIN "__typeql_7_at" AS "at_2" ON "q3"."sensor" = "at_2"."__key"
