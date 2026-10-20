WITH
"__typeql_1_storedreadings" AS (
  SELECT
    "storedreadings"."AT" AS "at",
    "storedreadings"."ID" AS "id",
    "storedreadings"."SENSOR" AS "sensor",
    "storedreadings"."VALUE" AS "value"
  FROM "fixture"."readings" AS "storedreadings"
),

"__typeql_2_storedreadings" AS (
  SELECT
    "p1"."at" AS "at",
    "p1"."id" AS "id",
    "p1"."sensor" AS "sensor",
    "p1"."value" AS "value"
  FROM "__typeql_1_storedreadings" AS "p1"
),

"__typeql_3_reading" AS (
  SELECT
    "p2"."at" AS "at",
    "p2"."id" AS "id",
    "p2"."sensor" AS "sensor",
    "p2"."value" AS "value"
  FROM "__typeql_2_storedreadings" AS "p2"
),

"__typeql_4_rows" AS (
  SELECT
    "f3"."sensor" AS "sensor",
    "f3"."value" AS "value",
    ARRAY_CONSTRUCT('fact1', "f3"."at", "f3"."id", "f3"."sensor", "f3"."value") AS "__typeql_fact_identity"
  FROM "__typeql_3_reading" AS "f3"
),

"__typeql_5_rows" AS (
  SELECT
    "f3"."sensor" AS "sensor",
    "f3"."value" AS "value",
    "f3"."__typeql_fact_identity" AS "__typeql_fact_identity"
  FROM "__typeql_4_rows" AS "f3"
),

"__typeql_6_rows" AS (
  SELECT
    "f3"."sensor" AS "sensor",
    ARRAY_CONSTRUCT('fact1', "f3"."at", "f3"."id", "f3"."sensor", "f3"."value") AS "__typeql_fact_identity"
  FROM "__typeql_3_reading" AS "f3"
),

"__typeql_7_rows" AS (
  SELECT
    "f3"."sensor" AS "sensor",
    "f3"."__typeql_fact_identity" AS "__typeql_fact_identity"
  FROM "__typeql_6_rows" AS "f3"
),

"__typeql_8_rows" AS (
  SELECT
    "u4"."sensor" AS "sensor",
    "u4"."value" AS "value",
    "u4"."__typeql_fact_identity" AS "__typeql_fact_identity"
  FROM "__typeql_5_rows" AS "u4"
  UNION
  SELECT
    "u5"."sensor" AS "sensor",
    CAST(NULL AS NUMBER) AS "value",
    "u5"."__typeql_fact_identity" AS "__typeql_fact_identity"
  FROM "__typeql_7_rows" AS "u5"
),

"__typeql_9_rows" AS (
  SELECT
    "u6"."sensor" AS "sensor",
    "u6"."value" AS "value",
    "u6"."__typeql_fact_identity" AS "__typeql_fact_identity",
    COUNT(*) OVER (PARTITION BY "u6"."__typeql_fact_identity") AS "__typeql_fact_variants"
  FROM "__typeql_8_rows" AS "u6"
)

SELECT
  "u6"."sensor" AS "sensor",
  "u6"."value" AS "value"
FROM "__typeql_9_rows" AS "u6"
WHERE CASE WHEN "u6"."__typeql_fact_variants" = 1 THEN 1 ELSE TO_DOUBLE('TypeQL one_of: conflicting metric values for one fact; variants=' || TO_VARCHAR("u6"."__typeql_fact_variants")) END = 1
