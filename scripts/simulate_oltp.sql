-- One batch of short OLTP-style transactions: point reads, balance updates,
-- inserts and cleanup deletes. Loop it (simulate.sh runs several copies in
-- parallel) to produce steady TPS and tuple rates in the header.

SELECT count(*), coalesce(sum(amount), 0)
FROM sim_orders
WHERE account_id = (1 + random() * 9999)::int;

SELECT o.id, o.amount, a.owner
FROM sim_orders o
JOIN sim_accounts a ON a.id = o.account_id
WHERE o.account_id = (1 + random() * 9999)::int
ORDER BY o.created_at DESC
LIMIT 20;

BEGIN;
UPDATE sim_accounts
SET balance = balance + round((random() * 10 - 5)::numeric, 2)
WHERE id = (1 + random() * 9999)::int;

INSERT INTO sim_orders (account_id, amount, note)
VALUES ((1 + random() * 9999)::int, round((random() * 100)::numeric, 2), 'sim-oltp');

SELECT pg_sleep(0.05 + random() * 0.2);  -- a transaction that isn't instant
COMMIT;

UPDATE sim_orders
SET amount = amount * 1.01
WHERE id IN (SELECT id FROM sim_orders ORDER BY random() LIMIT 5);

DELETE FROM sim_orders
WHERE id IN (SELECT id FROM sim_orders WHERE note = 'sim-oltp' ORDER BY id LIMIT 3);

SELECT pg_sleep(0.1 + random() * 0.3);
