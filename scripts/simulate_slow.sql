-- A deliberately slow "analytics" query (~20s): pg_sleep is evaluated per
-- scanned row, so it burns wall-clock time and climbs to the top of the
-- running view, turning yellow and then red as it passes the thresholds.

SELECT account_id,
       count(*)    AS orders,
       sum(amount) AS total
FROM sim_orders
WHERE id <= 10000
  AND pg_sleep(0.002) IS NULL
GROUP BY account_id
ORDER BY total DESC
LIMIT 10;
