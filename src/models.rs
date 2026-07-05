//! Shared data types passed between the DB worker thread and the UI.

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ViewMode {
    /// All running (non-idle) client backends.
    Running,
    /// Backends blocked on a lock held by another backend.
    Waiting,
    /// Backends holding locks that block someone else.
    Blocking,
}

impl ViewMode {
    pub fn title(self) -> &'static str {
        match self {
            ViewMode::Running => "Running queries",
            ViewMode::Waiting => "Waiting queries",
            ViewMode::Blocking => "Blocking queries",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum SortKey {
    Duration,
    Cpu,
    Mem,
    Pid,
}

impl SortKey {
    pub fn label(self) -> &'static str {
        match self {
            SortKey::Duration => "TIME",
            SortKey::Cpu => "CPU%",
            SortKey::Mem => "MEM%",
            SortKey::Pid => "PID",
        }
    }
}

/// One row of pg_stat_activity, enriched with local process metrics when available.
#[derive(Clone, Debug, Default)]
pub struct Activity {
    pub pid: i32,
    pub database: String,
    pub user: String,
    pub appname: String,
    pub client: String,
    /// Seconds since query_start, if a query ever ran on this backend.
    pub duration: Option<f64>,
    /// "WaitEventType:WaitEvent" when the backend is waiting.
    pub wait: Option<String>,
    pub state: String,
    pub query: String,
    pub backend_type: String,
    /// PIDs blocking this backend (waiting view only).
    pub blocked_by: Vec<i32>,
    /// CPU% of the backend process (local servers only).
    pub cpu_pct: Option<f32>,
    /// Share of total RAM used by the backend process (local servers only).
    pub mem_pct: Option<f32>,
}

/// Host-level metrics, only filled in when the PostgreSQL server is local.
#[derive(Clone, Debug, Default)]
pub struct SysStats {
    pub mem_total: u64,
    pub mem_used: u64,
    pub swap_total: u64,
    pub swap_used: u64,
    pub load: (f64, f64, f64),
}

#[derive(Clone, Debug, Default)]
pub struct HeaderStats {
    pub version: String,
    pub uptime_secs: Option<f64>,
    /// Total size of all databases in bytes (None if not readable).
    pub total_size: Option<i64>,
    /// Bytes per second of size growth since the previous snapshot.
    pub size_growth: Option<f64>,
    /// Transactions (commit + rollback) per second since the previous snapshot.
    pub tps: Option<f64>,
    pub ins_per_s: Option<f64>,
    pub upd_per_s: Option<f64>,
    pub del_per_s: Option<f64>,
    pub active: i64,
    pub idle: i64,
    pub idle_in_xact: i64,
    pub total_conn: i64,
    pub max_conn: i64,
    pub sys: Option<SysStats>,
}

#[derive(Clone, Debug)]
pub struct Snapshot {
    pub view: ViewMode,
    pub header: HeaderStats,
    pub activities: Vec<Activity>,
}
