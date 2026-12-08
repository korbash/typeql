WITH
gamma AS (
  SELECT 7 AS ID, 1 AS AMOUNT
),
alpha AS (
  SELECT 1 AS ID, 10 AS AMOUNT
  UNION ALL
  SELECT 2 AS ID, 20 AS AMOUNT
),
beta AS (
  SELECT 1 AS ID, 5 AS AMOUNT
),
events AS (
  SELECT 'gamma' AS source, ID AS event_id, AMOUNT AS amount FROM gamma
  UNION ALL
  SELECT 'alpha' AS source, ID AS event_id, AMOUNT AS amount FROM alpha
  UNION ALL
  SELECT 'beta' AS source, ID AS event_id, AMOUNT AS amount FROM beta
)
SELECT
  source = 'alpha' AS alpha,
  MAX(amount) AS amount,
  event_id,
  source
FROM events
GROUP BY event_id, source
