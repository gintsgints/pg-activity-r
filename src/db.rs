//! PostgreSQL polling worker. Owns the blocking connection so a slow server
//! never freezes the UI; talks to the UI thread over mpsc channels.

use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender};
use std::time::{Duration, Instant};

use anyhow::Result;
use postgres::{Client, Config, NoTls, Row};

use crate::models::{Activity, HeaderStats, Snapshot, ViewMode};
use crate::sysmon::SysMon;

/// Commands from the UI thread to the worker.
pub enum WorkerCmd {
    SetInterval(Duration),
    SetView(ViewMode),
    SetShowIdle(bool),
    SetPaused(bool),
    RefreshNow,
    Cancel(i32),
    Terminate(i32),
    Quit,
}

/// Messages from the worker to the UI thread.
pub enum WorkerMsg {
    Snapshot(Box<Snapshot>),
    Info(String),
    Error(String),
}

const ACTIVITY_COLS: &str = "
    a.pid,
    COALESCE(a.datname, '') AS database,
    COALESCE(a.usename, '') AS usename,
    COALESCE(a.application_name, '') AS appname,
    CASE WHEN a.client_addr IS NULL THEN 'local' ELSE host(a.client_addr) END AS client,
    EXTRACT(EPOCH FROM (clock_timestamp() - a.query_start))::float8 AS duration,
    CASE WHEN a.wait_event IS NULL THEN NULL
         ELSE COALESCE(a.wait_event_type || ':', '') || a.wait_event END AS wait,
    COALESCE(a.state, '') AS state,
    COALESCE(a.query, '') AS query,
    COALESCE(a.backend_type, 'unknown') AS backend_type";

const INFO_SQL: &str = "
    SELECT current_setting('server_version') AS version,
           EXTRACT(EPOCH FROM (now() - pg_postmaster_start_time()))::float8 AS uptime,
           current_setting('max_connections')::int8 AS max_conn";

const COUNTERS_SQL: &str = "
    SELECT (COALESCE(SUM(xact_commit), 0) + COALESCE(SUM(xact_rollback), 0))::int8 AS xact,
           COALESCE(SUM(tup_inserted), 0)::int8 AS ins,
           COALESCE(SUM(tup_updated), 0)::int8 AS upd,
           COALESCE(SUM(tup_deleted), 0)::int8 AS del
    FROM pg_stat_database";

const SIZE_SQL: &str =
    "SELECT COALESCE(SUM(pg_database_size(datname)), 0)::int8 FROM pg_database";

const CONN_SQL: &str = "
    SELECT count(*)::int8 AS total,
           (count(*) FILTER (WHERE state = 'active'))::int8 AS active,
           (count(*) FILTER (WHERE state = 'idle'))::int8 AS idle,
           (count(*) FILTER (WHERE state LIKE 'idle in transaction%'))::int8 AS idle_xact
    FROM pg_stat_activity
    WHERE backend_type = 'client backend'";

fn running_sql() -> String {
    format!(
        "SELECT {ACTIVITY_COLS}
         FROM pg_stat_activity a
         WHERE a.pid <> pg_backend_pid()
           AND COALESCE(a.backend_type, 'client backend') = 'client backend'
           AND ($1::bool OR COALESCE(a.state, '') <> 'idle')
         ORDER BY duration DESC NULLS LAST"
    )
}

fn waiting_sql() -> String {
    format!(
        "SELECT {ACTIVITY_COLS}, pg_blocking_pids(a.pid) AS blocked_by
         FROM pg_stat_activity a
         WHERE a.pid <> pg_backend_pid()
           AND cardinality(pg_blocking_pids(a.pid)) > 0
         ORDER BY duration DESC NULLS LAST"
    )
}

fn blocking_sql() -> String {
    format!(
        "SELECT {ACTIVITY_COLS}
         FROM pg_stat_activity a
         WHERE a.pid IN (
             SELECT unnest(pg_blocking_pids(pid)) FROM pg_stat_activity
         )
         ORDER BY duration DESC NULLS LAST"
    )
}

#[derive(Clone, Copy)]
struct Counters {
    xact: i64,
    ins: i64,
    upd: i64,
    del: i64,
    size: Option<i64>,
}

struct WorkerState {
    interval: Duration,
    view: ViewMode,
    show_idle: bool,
    paused: bool,
    prev: Option<(Instant, Counters)>,
    sysmon: SysMon,
    /// True when the server's backend processes are visible on this machine.
    local: bool,
}

pub fn worker(
    client: Client,
    config: Config,
    interval: Duration,
    show_idle: bool,
    cmd_rx: Receiver<WorkerCmd>,
    msg_tx: Sender<WorkerMsg>,
) {
    let mut st = WorkerState {
        interval,
        view: ViewMode::Running,
        show_idle,
        paused: false,
        prev: None,
        sysmon: SysMon::new(),
        local: false,
    };
    let mut client = Some(client);
    if let Some(c) = client.as_mut() {
        st.local = detect_local(c, &mut st.sysmon);
    }

    let mut next_tick = Instant::now();
    loop {
        let timeout = next_tick.saturating_duration_since(Instant::now());
        match cmd_rx.recv_timeout(timeout) {
            Ok(WorkerCmd::Quit) => return,
            Ok(cmd) => {
                if apply_cmd(cmd, &mut st, &mut client, &msg_tx) {
                    next_tick = Instant::now();
                }
            }
            Err(RecvTimeoutError::Timeout) => {
                if !st.paused {
                    tick(&mut client, &config, &mut st, &msg_tx);
                }
                next_tick = Instant::now() + st.interval;
            }
            Err(RecvTimeoutError::Disconnected) => return,
        }
    }
}

/// Returns true when the command should trigger an immediate refresh.
fn apply_cmd(
    cmd: WorkerCmd,
    st: &mut WorkerState,
    client: &mut Option<Client>,
    msg_tx: &Sender<WorkerMsg>,
) -> bool {
    match cmd {
        WorkerCmd::SetInterval(i) => {
            st.interval = i;
            false
        }
        WorkerCmd::SetView(v) => {
            st.view = v;
            true
        }
        WorkerCmd::SetShowIdle(b) => {
            st.show_idle = b;
            true
        }
        WorkerCmd::SetPaused(b) => {
            st.paused = b;
            !b
        }
        WorkerCmd::RefreshNow => true,
        WorkerCmd::Cancel(pid) => {
            signal_backend(client, msg_tx, pid, false);
            true
        }
        WorkerCmd::Terminate(pid) => {
            signal_backend(client, msg_tx, pid, true);
            true
        }
        WorkerCmd::Quit => unreachable!(),
    }
}

fn signal_backend(
    client: &mut Option<Client>,
    msg_tx: &Sender<WorkerMsg>,
    pid: i32,
    terminate: bool,
) {
    let (sql, verb) = if terminate {
        ("SELECT pg_terminate_backend($1)", "terminate")
    } else {
        ("SELECT pg_cancel_backend($1)", "cancel")
    };
    let Some(c) = client.as_mut() else {
        let _ = msg_tx.send(WorkerMsg::Error("not connected".into()));
        return;
    };
    match c.query_one(sql, &[&pid]) {
        Ok(row) => {
            let ok: bool = row.get(0);
            let msg = if ok {
                format!("{verb} signal sent to backend {pid}")
            } else {
                format!("could not {verb} backend {pid} (already gone?)")
            };
            let _ = msg_tx.send(WorkerMsg::Info(msg));
        }
        Err(e) => {
            let _ = msg_tx.send(WorkerMsg::Error(format!("{verb} backend {pid}: {e}")));
        }
    }
}

fn tick(
    client: &mut Option<Client>,
    config: &Config,
    st: &mut WorkerState,
    msg_tx: &Sender<WorkerMsg>,
) {
    if client.is_none() {
        match config.connect(NoTls) {
            Ok(mut c) => {
                st.local = detect_local(&mut c, &mut st.sysmon);
                st.prev = None;
                *client = Some(c);
                let _ = msg_tx.send(WorkerMsg::Info("reconnected".into()));
            }
            Err(e) => {
                let _ = msg_tx.send(WorkerMsg::Error(format!("reconnect failed: {e}")));
                return;
            }
        }
    }
    let c = client.as_mut().unwrap();
    match fetch_snapshot(c, st) {
        Ok(snap) => {
            let _ = msg_tx.send(WorkerMsg::Snapshot(Box::new(snap)));
        }
        Err(e) => {
            let _ = msg_tx.send(WorkerMsg::Error(format!("query failed: {e}")));
            if c.is_closed() {
                *client = None;
            }
        }
    }
}

fn detect_local(client: &mut Client, sysmon: &mut SysMon) -> bool {
    let Ok(row) = client.query_one("SELECT pg_backend_pid()", &[]) else {
        return false;
    };
    let pid: i32 = row.get(0);
    sysmon.refresh();
    sysmon.has_pid(pid as u32)
}

fn fetch_snapshot(client: &mut Client, st: &mut WorkerState) -> Result<Snapshot> {
    let mut header = fetch_header(client, st)?;
    let mut activities = fetch_activities(client, st.view, st.show_idle)?;

    st.sysmon.refresh();
    if st.local {
        for a in &mut activities {
            if let Some((cpu, mem)) = st.sysmon.proc_metrics(a.pid as u32) {
                a.cpu_pct = Some(cpu);
                a.mem_pct = Some(mem);
            }
        }
        header.sys = Some(st.sysmon.stats());
    }

    Ok(Snapshot {
        view: st.view,
        header,
        activities,
    })
}

fn fetch_activities(client: &mut Client, view: ViewMode, show_idle: bool) -> Result<Vec<Activity>> {
    let rows = match view {
        ViewMode::Running => client.query(&running_sql(), &[&show_idle])?,
        ViewMode::Waiting => client.query(&waiting_sql(), &[])?,
        ViewMode::Blocking => client.query(&blocking_sql(), &[])?,
    };
    let has_blocked_by = matches!(view, ViewMode::Waiting);
    Ok(rows
        .iter()
        .map(|r| parse_activity(r, has_blocked_by))
        .collect())
}

fn parse_activity(row: &Row, has_blocked_by: bool) -> Activity {
    Activity {
        pid: row.get("pid"),
        database: row.get("database"),
        user: row.get("usename"),
        appname: row.get("appname"),
        client: row.get("client"),
        duration: row.get("duration"),
        wait: row.get("wait"),
        state: row.get("state"),
        query: row.get("query"),
        backend_type: row.get("backend_type"),
        blocked_by: if has_blocked_by {
            row.get("blocked_by")
        } else {
            Vec::new()
        },
        cpu_pct: None,
        mem_pct: None,
    }
}

fn fetch_header(client: &mut Client, st: &mut WorkerState) -> Result<HeaderStats> {
    let info = client.query_one(INFO_SQL, &[])?;
    let counters = client.query_one(COUNTERS_SQL, &[])?;
    // Size can fail for restricted roles; treat it as optional.
    let size: Option<i64> = client.query_one(SIZE_SQL, &[]).ok().map(|r| r.get(0));
    let conn = client.query_one(CONN_SQL, &[])?;

    let mut header = HeaderStats {
        version: info.get("version"),
        uptime_secs: info.get("uptime"),
        total_size: size,
        max_conn: info.get("max_conn"),
        total_conn: conn.get("total"),
        active: conn.get("active"),
        idle: conn.get("idle"),
        idle_in_xact: conn.get("idle_xact"),
        ..Default::default()
    };

    let now = Instant::now();
    let cur = Counters {
        xact: counters.get("xact"),
        ins: counters.get("ins"),
        upd: counters.get("upd"),
        del: counters.get("del"),
        size,
    };
    if let Some((prev_at, prev)) = st.prev {
        let dt = now.duration_since(prev_at).as_secs_f64();
        if dt > 0.0 {
            let rate = |a: i64, b: i64| ((a - b) as f64 / dt).max(0.0);
            header.tps = Some(rate(cur.xact, prev.xact));
            header.ins_per_s = Some(rate(cur.ins, prev.ins));
            header.upd_per_s = Some(rate(cur.upd, prev.upd));
            header.del_per_s = Some(rate(cur.del, prev.del));
            if let (Some(a), Some(b)) = (cur.size, prev.size) {
                header.size_growth = Some((a - b) as f64 / dt);
            }
        }
    }
    st.prev = Some((now, cur));

    Ok(header)
}
