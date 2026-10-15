WITH
"__typeql_1_storedsales" AS (
  SELECT
    "storedsales"."AMOUNT" AS "amount",
    "storedsales"."USER" AS "user"
  FROM "fixture"."sales" AS "storedsales"
),

"__typeql_2_storedsales" AS (
  SELECT
    "p1"."amount" AS "amount",
    "p1"."user" AS "user"
  FROM "__typeql_1_storedsales" AS "p1"
),

"__typeql_3_sale" AS (
  SELECT
    "p2"."amount" AS "amount",
    "p2"."user" AS "user"
  FROM "__typeql_2_storedsales" AS "p2"
),

"__typeql_4_sale" AS (
  SELECT
    "p3"."user" AS "user",
    "p3"."amount" AS "amount"
  FROM "__typeql_3_sale" AS "p3"
),

"__typeql_5_storedsales" AS (
  SELECT
    "storedsales"."USER" AS "user"
  FROM "fixture"."sales" AS "storedsales"
),

"__typeql_6_storedsales" AS (
  SELECT
    "p1"."user" AS "user"
  FROM "__typeql_5_storedsales" AS "p1"
),

"__typeql_7_sale" AS (
  SELECT
    "p2"."user" AS "user"
  FROM "__typeql_6_storedsales" AS "p2"
),

"__typeql_8_sale" AS (
  SELECT
    "p3"."user" AS "user"
  FROM "__typeql_7_sale" AS "p3"
)

SELECT
  "u4"."user" AS "user",
  "u4"."amount" AS "amount"
FROM "__typeql_4_sale" AS "u4"
UNION ALL
SELECT
  "u5"."user" AS "user",
  CAST(NULL AS NUMBER) AS "amount"
FROM "__typeql_8_sale" AS "u5"
