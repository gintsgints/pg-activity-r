# pg-activity-r

A `top`-like activity monitor for PostgreSQL, written in Rust with
[ratatui](https://ratatui.rs). A port of the core feature set of
[dalibo/pg_activity](https://github.com/dalibo/pg_activity).

```
 pg-activity-r PostgreSQL 14.20  —  postgres@127.0.0.1:5432/postgres  —  up 02:42
 Size: 25.3 MB (+0 B/s)   TPS: 5.9   Tuples: +0.0/s  ~0.0/s  -0.0/s
 Conns: 4/100   active: 4   idle: 0   idle in xact: 0
 Mem: 12.3 GB / 16.0 GB   Swap: 2.8 GB / 4.0 GB   Load: 2.87 2.43 2.16
  1 Running queries   2 Waiting queries   3 Blocking queries    every 2.0s  sort: TIME
PID     DATABASE    USER      CLIENT      CPU%  MEM%  TIME+     WAIT           STATE   QUERY
 19716  postgres    postgres  127.0.0.1    0.0   0.0  1:17.82   Timeout:PgSlee active  BEGIN; LOCK TABLE t ...
 19732  postgres    postgres  127.0.0.1    0.0   0.0  1:16.81   Lock:relation  active  UPDATE t SET id = 2;
```

## Features

- **Three views**: running queries, waiting queries (with the PIDs blocking
  them, via `pg_blocking_pids()`), and blocking queries.
- **Server header**: version, uptime, total database size and growth rate,
  TPS, tuple insert/update/delete rates, connection counts vs `max_connections`.
- **Local process metrics**: when the server runs on the same machine, per-backend
  CPU% and MEM% plus host memory / swap / load average (via `sysinfo`).
- **Actions**: cancel a query (`pg_cancel_backend`) or terminate a backend
  (`pg_terminate_backend`), both behind a y/n confirmation.
- **Query detail** popup, with copy-to-clipboard of the statement (optionally
  with its session context) that works over SSH too.
- Pause, adjustable refresh interval, idle-backend toggle, sorting by
  time / CPU / MEM / PID.
- The database is polled from a dedicated worker thread, so a slow or
  unreachable server never freezes the UI; lost connections are retried
  automatically.

## Build & run

```sh
cargo build --release

# connection string / URI …
./target/release/pg-activity-r "postgres://user:pass@host:5432/dbname"

# … or psql-style options (PGHOST/PGPORT/PGUSER/PGDATABASE/PGPASSWORD are honored)
./target/release/pg-activity-r -h localhost -p 5432 -U postgres -d postgres -W
```

Options: `--refresh <secs>` (default 2), `--idle` (show idle backends on
start), `-P/--profile <name>` (display profile, see below), `-W` (prompt for
password), `--help`.

### Display profiles

`-P/--profile <name>` picks which table columns and header sections are shown.
`<name>` resolves to a `<name>.conf` file in
`${XDG_CONFIG_HOME:-~/.config}/pg_activity/`, then `/etc/pg_activity/`, then a
built-in profile:

- `wide` — every column (the default).
- `narrow` — hides `database`, `user`, `client`, `cpu`, `mem`.
- `minimal` — `narrow` plus the instance and system header lines hidden.

A `.conf` file is INI-ish: a `[section]` per column (`pid`, `database`, `user`,
`client`, `cpu`, `mem`, `time`, `blocked_by`, `wait`, `state`, `query`) or
header block (`header.instance`, `header.system`, `header.workers`), with
`hidden = true|false` and, for columns, `width = <int>`:

```ini
[database]
hidden = true
[query]
width = 60
[header.system]
hidden = true
```

Requires PostgreSQL 9.6+ (10+ recommended); the user needs to see
`pg_stat_activity` (superuser or `pg_monitor` role for other users' queries).

## Keys

| Key | Action |
| --- | --- |
| `1` / `2` / `3` (or F1–F3) | running / waiting / blocking view |
| `↑`/`↓`, `j`/`k`, PgUp/PgDn, `g`/`G` | navigate |
| `Enter` | query detail popup |
| `y` / `Y` | in the detail popup: copy the query / the query with its session context |
| `x` / `X` | cancel query / terminate backend (with confirmation) |
| `t` / `c` / `m` / `p` | sort by time / CPU% / MEM% / PID |
| `Space` | pause/resume |
| `r` | refresh now |
| `+` / `-` | change refresh interval |
| `i` | toggle idle backends |
| `h` / `?` | help |
| `q` / Ctrl-C | quit |

### Copying a query

In the detail popup (`Enter`), `y` copies the statement as shown and `Y` copies
it with the session it came from prepended as SQL comments:

```sql
-- pid: 19732  database: postgres  user: postgres
-- application: psql  client: 127.0.0.1
-- state: active  wait: Lock:relation  duration: 1:16.81  backend: client backend
-- blocked by: 19716
UPDATE t SET id = 2;
```

Copying uses the OSC 52 escape sequence, so it also works when pg-activity-r
runs on a remote database host over SSH. It needs a terminal that supports
OSC 52 (iTerm2, kitty, WezTerm, Alacritty, Ghostty, Windows Terminal, foot --
macOS Terminal.app does not), and inside tmux `set-clipboard` must not be
`off`. For a local terminal without OSC 52 support, build with
`--features os-clipboard` to write the OS clipboard as well.

Statements sent over the extended protocol appear in `pg_stat_activity.query`
with `$1` placeholders. PostgreSQL exposes the bound values in no catalog --
only in the server log, via `log_min_duration_statement` together with
`log_parameter_max_length` -- so the copy carries the placeholders, not the
parameter values.

## Simulating activity

`scripts/` contains SQL to exercise every part of the monitor against a
scratch database: OLTP churn for the TPS/tuple rates, a ~20s slow query,
recurring lock contention for the waiting/blocking views, and an
idle-in-transaction session. The driver spawns them all in parallel psql
sessions:

```sh
PGHOST=localhost PGDATABASE=postgres scripts/simulate.sh 120   # seconds
```

It creates two tables (`sim_accounts`, `sim_orders`) via
`simulate_setup.sql`; the individual `simulate_*.sql` files can also be run
by hand in separate psql sessions.

## Differences from pg_activity

- No per-process disk read/write columns (not portable without root on macOS).
- No TLS support yet (`NoTls`); connect locally or over a trusted network.
- CPU%/MEM% columns show `-` when the server is remote.
