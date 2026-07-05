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

/// Integration tests against a real PostgreSQL server. A throwaway cluster is
/// created with initdb/pg_ctl (must be on PATH) in a temp directory and torn
/// down afterwards; the test is skipped when the binaries are missing.
#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;
    use std::path::PathBuf;
    use std::process::Command;
    use std::sync::mpsc;
    use std::thread;
    use std::time::SystemTime;

    struct TestCluster {
        dir: PathBuf,
        data: PathBuf,
        port: u16,
    }

    impl TestCluster {
        fn start() -> Option<TestCluster> {
            if Command::new("initdb").arg("--version").output().is_err() {
                eprintln!("SKIPPED: initdb not found on PATH");
                return None;
            }
            let nanos = SystemTime::now()
                .duration_since(SystemTime::UNIX_EPOCH)
                .unwrap()
                .as_nanos();
            let dir = std::env::temp_dir().join(format!("pgar-test-{}-{nanos}", std::process::id()));
            let data = dir.join("data");
            std::fs::create_dir_all(&data).unwrap();

            let out = Command::new("initdb")
                .args(["-D", data.to_str().unwrap(), "-U", "postgres", "--auth=trust", "-E", "UTF8"])
                .output()
                .unwrap();
            assert!(
                out.status.success(),
                "initdb failed: {}",
                String::from_utf8_lossy(&out.stderr)
            );

            // Bind to port 0 to find a free port, then hand it to postgres.
            let port = TcpListener::bind("127.0.0.1:0")
                .unwrap()
                .local_addr()
                .unwrap()
                .port();

            let out = Command::new("pg_ctl")
                .args([
                    "-D",
                    data.to_str().unwrap(),
                    "-o",
                    &format!("-p {port} -c unix_socket_directories='' -c listen_addresses=127.0.0.1"),
                    "-l",
                    dir.join("pg.log").to_str().unwrap(),
                    "-w",
                    "start",
                ])
                .output()
                .unwrap();
            assert!(
                out.status.success(),
                "pg_ctl start failed: {}",
                String::from_utf8_lossy(&out.stderr)
            );

            Some(TestCluster { dir, data, port })
        }

        fn config(&self) -> Config {
            let mut c = Config::new();
            c.host("127.0.0.1")
                .port(self.port)
                .user("postgres")
                .dbname("postgres")
                .connect_timeout(Duration::from_secs(5));
            c
        }

        fn connect(&self) -> Client {
            for _ in 0..50 {
                if let Ok(c) = self.config().connect(NoTls) {
                    return c;
                }
                thread::sleep(Duration::from_millis(200));
            }
            panic!("could not connect to test cluster on port {}", self.port);
        }
    }

    impl Drop for TestCluster {
        fn drop(&mut self) {
            let _ = Command::new("pg_ctl")
                .args(["-D", self.data.to_str().unwrap(), "stop", "-m", "immediate"])
                .output();
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    fn worker_state() -> WorkerState {
        WorkerState {
            interval: Duration::from_secs(1),
            view: ViewMode::Running,
            show_idle: false,
            paused: false,
            prev: None,
            sysmon: SysMon::new(),
            local: false,
        }
    }

    fn wait_for<T>(mut probe: impl FnMut() -> Option<T>, what: &str) -> T {
        let deadline = Instant::now() + Duration::from_secs(15);
        loop {
            if let Some(v) = probe() {
                return v;
            }
            assert!(Instant::now() < deadline, "timed out waiting for {what}");
            thread::sleep(Duration::from_millis(200));
        }
    }

    #[test]
    fn live_postgres_end_to_end() {
        let Some(cluster) = TestCluster::start() else {
            return;
        };
        let mut client = Some(cluster.connect());
        let c = client.as_mut().unwrap();

        // --- header stats: first call has no rates, second one does
        let mut st = worker_state();
        let h1 = fetch_header(c, &mut st).unwrap();
        assert!(!h1.version.is_empty());
        assert!(h1.max_conn > 0);
        assert!(h1.total_conn >= 1);
        assert!(h1.total_size.unwrap_or(0) > 0);
        assert!(h1.tps.is_none());
        let h2 = fetch_header(c, &mut st).unwrap();
        assert!(h2.tps.is_some());

        // --- running view sees another session's active query
        let sleeper_cfg = cluster.config();
        let sleeper = thread::spawn(move || {
            let mut s = sleeper_cfg.connect(NoTls).unwrap();
            let _ = s.batch_execute("SELECT pg_sleep(60) /* sleeper */");
        });
        let sleeper_act = wait_for(
            || {
                fetch_activities(client.as_mut().unwrap(), ViewMode::Running, false)
                    .unwrap()
                    .into_iter()
                    .find(|a| a.query.contains("sleeper"))
            },
            "sleeper query in running view",
        );
        assert_eq!(sleeper_act.state, "active");
        assert_eq!(sleeper_act.user, "postgres");
        assert!(sleeper_act.duration.is_some());

        // --- idle backends only appear with show_idle
        // (the sleeper session is active; our own backend is excluded)
        let c = client.as_mut().unwrap();
        c.batch_execute("CREATE TABLE t(id int); INSERT INTO t VALUES (1)")
            .unwrap();

        // --- lock waits: locker holds an exclusive lock, updater blocks on it
        let mut locker = cluster.connect();
        locker
            .batch_execute("BEGIN; LOCK TABLE t IN ACCESS EXCLUSIVE MODE")
            .unwrap();
        let locker_pid: i32 = locker.query_one("SELECT pg_backend_pid()", &[]).unwrap().get(0);

        let (pid_tx, pid_rx) = mpsc::channel();
        let updater_cfg = cluster.config();
        let updater = thread::spawn(move || {
            let mut u = updater_cfg.connect(NoTls).unwrap();
            let pid: i32 = u.query_one("SELECT pg_backend_pid()", &[]).unwrap().get(0);
            pid_tx.send(pid).unwrap();
            u.execute("UPDATE t SET id = 2", &[]) // blocks until cancelled
        });
        let updater_pid = pid_rx.recv().unwrap();

        let blocked = wait_for(
            || {
                fetch_activities(client.as_mut().unwrap(), ViewMode::Waiting, false)
                    .unwrap()
                    .into_iter()
                    .find(|a| a.pid == updater_pid)
            },
            "updater in waiting view",
        );
        assert!(blocked.blocked_by.contains(&locker_pid));

        let blockers = fetch_activities(client.as_mut().unwrap(), ViewMode::Blocking, false).unwrap();
        assert!(blockers.iter().any(|a| a.pid == locker_pid));

        // --- cancelling the blocked updater unblocks the thread with an error
        let (msg_tx, msg_rx) = mpsc::channel();
        signal_backend(&mut client, &msg_tx, updater_pid, false);
        match msg_rx.recv().unwrap() {
            WorkerMsg::Info(m) => assert!(m.contains("cancel signal sent"), "got: {m}"),
            _ => panic!("expected Info message"),
        }
        assert!(updater.join().unwrap().is_err());
        locker.batch_execute("ROLLBACK").unwrap();

        // --- terminating the sleeper backend ends its session
        signal_backend(&mut client, &msg_tx, sleeper_act.pid, true);
        match msg_rx.recv().unwrap() {
            WorkerMsg::Info(m) => assert!(m.contains("terminate signal sent"), "got: {m}"),
            _ => panic!("expected Info message"),
        }
        sleeper.join().unwrap();

        // --- signalling a nonexistent backend reports failure, not a crash
        signal_backend(&mut client, &msg_tx, 999_999, false);
        match msg_rx.recv().unwrap() {
            WorkerMsg::Info(m) => assert!(m.contains("could not"), "got: {m}"),
            WorkerMsg::Error(_) => {} // also acceptable: server may raise instead
            _ => panic!("expected Info or Error message"),
        }

        // --- the worker loop delivers snapshots and honors Quit
        let wclient = cluster.connect();
        let (cmd_tx, cmd_rx) = mpsc::channel();
        let (wmsg_tx, wmsg_rx) = mpsc::channel();
        let wcfg = cluster.config();
        let handle = thread::spawn(move || {
            worker(wclient, wcfg, Duration::from_millis(300), false, cmd_rx, wmsg_tx)
        });
        let deadline = Instant::now() + Duration::from_secs(10);
        let snap = loop {
            match wmsg_rx.recv_timeout(Duration::from_secs(1)) {
                Ok(WorkerMsg::Snapshot(s)) => break s,
                Ok(_) => {}
                Err(_) => assert!(Instant::now() < deadline, "no snapshot from worker"),
            }
        };
        assert_eq!(snap.view, ViewMode::Running);
        assert!(!snap.header.version.is_empty());
        cmd_tx.send(WorkerCmd::Quit).unwrap();
        handle.join().unwrap();
    }
}
