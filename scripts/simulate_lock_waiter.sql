-- Run while simulate_lock_holder.sql is active: this update blocks on the
-- table lock and shows up in the waiting view (2) with the holder's PID in
-- the BLOCKED BY column.

UPDATE sim_accounts
SET balance = balance + 1
WHERE id = (1 + random() * 9999)::int;
