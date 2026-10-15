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

"__typeql_3_sale" AS (
  SELECT
    "p2"."amount" AS "amount",
    "p2"."id" AS "id",
    "p2"."user" AS "user"
  FROM "__typeql_2_storedsales" AS "p2"
),

"__typeql_4_storedusers" AS (
  SELECT
    "storedusers"."COUNTRY" AS "country",
    "storedusers"."EMAIL" AS "email",
    "storedusers"."UID" AS "uid"
  FROM "fixture"."users" AS "storedusers"
),

"__typeql_5_storedusers" AS (
  SELECT
    "p4"."uid" AS "id",
    "p4"."country" AS "country",
    "p4"."email" AS "email"
  FROM "__typeql_4_storedusers" AS "p4"
),

"__typeql_6_user" AS (
  SELECT
    "p5"."id" AS "id",
    "p5"."country" AS "country",
    "p5"."email" AS "email"
  FROM "__typeql_5_storedusers" AS "p5"
),

"__typeql_7_storedcountries" AS (
  SELECT
    "storedcountries"."CODE" AS "code",
    "storedcountries"."ZONE" AS "zone"
  FROM "fixture"."countries" AS "storedcountries"
),

"__typeql_8_storedcountries" AS (
  SELECT
    "p6"."code" AS "id",
    "p6"."zone" AS "zone"
  FROM "__typeql_7_storedcountries" AS "p6"
),

"__typeql_9_country" AS (
  SELECT
    "p7"."id" AS "id",
    "p7"."zone" AS "zone"
  FROM "__typeql_8_storedcountries" AS "p7"
)

SELECT
  "q3"."id" AS "id",
  "q3"."user" AS "user",
  "user_1"."email" AS "email",
  "country_2"."zone" AS "zone",
  "q3"."amount" AS "amount"
FROM "__typeql_3_sale" AS "q3"
LEFT JOIN "__typeql_6_user" AS "user_1" ON "q3"."user" = "user_1"."id"
LEFT JOIN "__typeql_9_country" AS "country_2" ON "user_1"."country" = "country_2"."id"
