#!/usr/bin/env bash
# Generate PostgreSQL activity for pg-activity-r to watch.
#
# Spawns parallel psql sessions producing:
#   - 4 OLTP workers (short transactions -> TPS + tuple rates in the header)
#   - a recurring ~20s slow query (climbs the running view, goes red)
#   - a lock holder + two blocked writers every cycle (waiting/blocking views)
#   - an idle-in-transaction session (magenta in the running view)
#
# Usage:
#   scripts/simulate.sh [duration_seconds]        # default 60
#
# Connection is taken from the usual libpq env vars (PGHOST, PGPORT, PGUSER,
# PGDATABASE, PGPASSWORD), e.g.:
#   PGPORT=5432 PGDATABASE=postgres scripts/simulate.sh 120

set -euo pipefail

DIR=$(cd "$(dirname "$0")" && pwd)
DURATION=${1:-60}

# -w: never prompt for a password; workers run in the background where a
# prompt would hang. The password is asked for once below and exported.
run_psql() { psql -X -q -w -v ON_ERROR_STOP=0 "$@"; }

if ! run_psql -c "SELECT 1" >/dev/null 2>&1; then
    read -rs -p "Password for user ${PGUSER:-$USER}: " PGPASSWORD
    echo
    export PGPASSWORD
    if ! run_psql -c "SELECT 1" >/dev/null 2>&1; then
        echo "error: could not connect (check PGHOST/PGPORT/PGUSER/PGDATABASE and password)" >&2
        exit 1
    fi
fi

echo "setting up simulation schema (sim_accounts, sim_orders)..."
run_psql -v ON_ERROR_STOP=1 -f "$DIR/simulate_setup.sql" >/dev/null

pids=()
cleanup() {
    kill "${pids[@]}" 2>/dev/null || true
    wait 2>/dev/null || true
    echo "simulation stopped"
}
trap cleanup EXIT INT TERM

end=$((SECONDS + DURATION))

# OLTP churn
for _ in 1 2 3 4; do
    (
        while ((SECONDS < end)); do
            run_psql -f "$DIR/simulate_oltp.sql" >/dev/null 2>&1
        done
    ) &
    pids+=($!)
done

# Slow analytics query, back to back
(
    while ((SECONDS < end)); do
        run_psql -f "$DIR/simulate_slow.sql" >/dev/null 2>&1
    done
) &
pids+=($!)

# Lock contention: holder grabs the table, two writers pile up behind it
(
    while ((SECONDS < end)); do
        run_psql -f "$DIR/simulate_lock_holder.sql" >/dev/null 2>&1 &
        holder=$!
        sleep 1
        run_psql -f "$DIR/simulate_lock_waiter.sql" >/dev/null 2>&1 &
        run_psql -f "$DIR/simulate_lock_waiter.sql" >/dev/null 2>&1 &
        wait "$holder" 2>/dev/null || true
        sleep 3
    done
) &
pids+=($!)

# Idle-in-transaction session, on and off
(
    while ((SECONDS < end)); do
        run_psql -f "$DIR/simulate_idle_txn.sql" >/dev/null 2>&1
        sleep 5
    done
) &
pids+=($!)

echo "simulating for ${DURATION}s — watch it with: cargo run --release"
echo "(Ctrl-C stops the workers; in-flight sleeps drain within ~20s)"
wait "${pids[@]}" 2>/dev/null || true
trap - EXIT INT TERM
echo "simulation finished"
