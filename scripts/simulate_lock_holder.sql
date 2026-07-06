-- Holds an exclusive lock on sim_accounts for ~15s. Any concurrent write to
-- the table blocks on it, so this session appears in the blocking view (3)
-- while the victims appear in the waiting view (2).

BEGIN;
LOCK TABLE sim_accounts IN ACCESS EXCLUSIVE MODE;
SELECT pg_sleep(15) /* holding lock on sim_accounts */;
COMMIT;
