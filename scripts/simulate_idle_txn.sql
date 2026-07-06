-- Opens a transaction and then goes idle for 20s (\! runs a shell command
-- while the session sits in the open transaction). The backend shows up as
-- "idle in transaction", highlighted in magenta in the running view.

BEGIN;
SELECT * FROM sim_accounts WHERE id = 1;
\! sleep 20
COMMIT;
