-- Schema and seed data for the activity simulation.
-- Run once (simulate.sh does this automatically): psql -f simulate_setup.sql

DROP TABLE IF EXISTS sim_orders, sim_accounts CASCADE;

CREATE TABLE sim_accounts (
    id      serial PRIMARY KEY,
    owner   text NOT NULL,
    balance numeric(12, 2) NOT NULL DEFAULT 0
);

CREATE TABLE sim_orders (
    id         serial PRIMARY KEY,
    account_id int NOT NULL REFERENCES sim_accounts (id),
    amount     numeric(12, 2) NOT NULL,
    note       text,
    created_at timestamptz NOT NULL DEFAULT now()
);

INSERT INTO sim_accounts (owner, balance)
SELECT 'user_' || i, round((random() * 1000)::numeric, 2)
FROM generate_series(1, 10000) AS i;

INSERT INTO sim_orders (account_id, amount, note)
SELECT (1 + random() * 9999)::int, round((random() * 100)::numeric, 2), md5(i::text)
FROM generate_series(1, 50000) AS i;

CREATE INDEX ON sim_orders (account_id);
CREATE INDEX ON sim_orders (note);

ANALYZE sim_accounts, sim_orders;
