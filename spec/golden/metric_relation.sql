WITH
"__typeql_1_storedsales" AS (
  SELECT
    "storedsales"."AMOUNT" AS "amount",
    "storedsales"."ID" AS "id",
    "storedsales"."USER" AS "user"
  FROM "fixture"."sales" AS "storedsales"
),

"__typeql_2_storedsales" AS (
  SELECT
    "p1"."amount" AS "amount",
    "p1"."id" AS "id",
    "p1"."user" AS "user"
  FROM "__typeql_1_storedsales" AS "p1"
),

"__typeql_3_storedsales" AS (
  SELECT
    "storedsales"."AMOUNT" AS "amount",
    "storedsales"."USER" AS "user"
  FROM "fixture"."sales" AS "storedsales"
),

"__typeql_4_storedsales" AS (
  SELECT
    "p1"."amount" AS "amount",
    "p1"."user" AS "user"
  FROM "__typeql_3_storedsales" AS "p1"
),

"__typeql_5_sale" AS (
  SELECT
    "p2"."amount" AS "amount",
    "p2"."user" AS "user"
  FROM "__typeql_4_storedsales" AS "p2"
),

"__typeql_6_at" AS (
  SELECT
    "q3"."user" AS "__key",
    SUM("q3"."amount") AS "__value"
  FROM "__typeql_5_sale" AS "q3"
  WHERE ("q3"."user" IS NOT NULL)
  GROUP BY "q3"."user"
),

"__typeql_7_at" AS (
  SELECT
    "q3"."user" AS "__key",
    AVG("q3"."amount") AS "__value"
  FROM "__typeql_5_sale" AS "q3"
  WHERE ("q3"."user" IS NOT NULL)
  GROUP BY "q3"."user"
),

"__typeql_8_sale" AS (
  SELECT
    "p2"."amount" AS "amount",
    "p2"."id" AS "id",
    "p2"."user" AS "user"
  FROM "__typeql_2_storedsales" AS "p2"
)

SELECT
  "q3"."id" AS "id",
  "q3"."user" AS "user",
  CASE WHEN ("q3"."user" IS NOT NULL) THEN "at_1"."__value" ELSE NULL END AS "gmv",
  ("q3"."amount" / CASE WHEN ("q3"."user" IS NOT NULL) THEN "at_2"."__value" ELSE NULL END) AS "relative_bill"
FROM "__typeql_8_sale" AS "q3"
LEFT JOIN "__typeql_6_at" AS "at_1" ON "q3"."user" = "at_1"."__key"
LEFT JOIN "__typeql_7_at" AS "at_2" ON "q3"."user" = "at_2"."__key"
