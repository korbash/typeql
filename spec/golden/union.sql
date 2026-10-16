WITH
"__typeql_1_storedreadings" AS (
  SELECT
    "storedreadings"."SENSOR" AS "sensor",
    "storedreadings"."VALUE" AS "value"
  FROM "fixture"."readings" AS "storedreadings"
),

"__typeql_2_storedreadings" AS (
  SELECT
    "p1"."sensor" AS "sensor",
    "p1"."value" AS "value"
  FROM "__typeql_1_storedreadings" AS "p1"
),

"__typeql_3_reading" AS (
  SELECT
    "p2"."sensor" AS "sensor",
    "p2"."value" AS "value"
  FROM "__typeql_2_storedreadings" AS "p2"
),

"__typeql_4_reading" AS (
  SELECT
    "p3"."sensor" AS "sensor",
    "p3"."value" AS "value"
  FROM "__typeql_3_reading" AS "p3"
),

"__typeql_5_storedreadings" AS (
  SELECT
    "storedreadings"."SENSOR" AS "sensor"
  FROM "fixture"."readings" AS "storedreadings"
),

"__typeql_6_storedreadings" AS (
  SELECT
    "p1"."sensor" AS "sensor"
  FROM "__typeql_5_storedreadings" AS "p1"
),

"__typeql_7_reading" AS (
  SELECT
    "p2"."sensor" AS "sensor"
  FROM "__typeql_6_storedreadings" AS "p2"
),

"__typeql_8_reading" AS (
  SELECT
    "p3"."sensor" AS "sensor"
  FROM "__typeql_7_reading" AS "p3"
)

SELECT
  "u4"."sensor" AS "sensor",
  "u4"."value" AS "value"
FROM "__typeql_4_reading" AS "u4"
UNION ALL
SELECT
  "u5"."sensor" AS "sensor",
  CAST(NULL AS NUMBER) AS "value"
FROM "__typeql_8_reading" AS "u5"
