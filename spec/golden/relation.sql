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

"__typeql_3_reading" AS (
  SELECT
    "p2"."id" AS "id",
    "p2"."sensor" AS "sensor",
    "p2"."value" AS "value"
  FROM "__typeql_2_storedreadings" AS "p2"
),

"__typeql_4_storedsensors" AS (
  SELECT
    "storedsensors"."LABEL" AS "label",
    "storedsensors"."SENSOR_KEY" AS "sensor_key",
    "storedsensors"."SITE" AS "site"
  FROM "fixture"."sensors" AS "storedsensors"
),

"__typeql_5_storedsensors" AS (
  SELECT
    "p4"."sensor_key" AS "id",
    "p4"."label" AS "label",
    "p4"."site" AS "site"
  FROM "__typeql_4_storedsensors" AS "p4"
),

"__typeql_6_sensor" AS (
  SELECT
    "p5"."id" AS "id",
    "p5"."label" AS "label",
    "p5"."site" AS "site"
  FROM "__typeql_5_storedsensors" AS "p5"
),

"__typeql_7_storedsites" AS (
  SELECT
    "storedsites"."REGION" AS "region",
    "storedsites"."SITE_KEY" AS "site_key"
  FROM "fixture"."sites" AS "storedsites"
),

"__typeql_8_storedsites" AS (
  SELECT
    "p6"."site_key" AS "id",
    "p6"."region" AS "region"
  FROM "__typeql_7_storedsites" AS "p6"
),

"__typeql_9_site" AS (
  SELECT
    "p7"."id" AS "id",
    "p7"."region" AS "region"
  FROM "__typeql_8_storedsites" AS "p7"
)

SELECT
  "q3"."id" AS "id",
  "q3"."sensor" AS "sensor",
  "sensor_1"."label" AS "label",
  "site_2"."region" AS "region",
  "q3"."value" AS "value"
FROM "__typeql_3_reading" AS "q3"
LEFT JOIN "__typeql_6_sensor" AS "sensor_1" ON "q3"."sensor" = "sensor_1"."id"
LEFT JOIN "__typeql_9_site" AS "site_2" ON "sensor_1"."site" = "site_2"."id"
