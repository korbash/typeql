WITH
points AS (
  SELECT 1 AS ID, 1 AS X
  UNION ALL
  SELECT 2 AS ID, -2 AS X
  UNION ALL
  SELECT 3 AS ID, CAST(NULL AS NUMBER(38,0)) AS X
)
SELECT
  X * 2 + 1 AS a,
  a * a + a AS b,
  b * 3 - a AS c,
  ID AS identifier
FROM points
WHERE b > 0
