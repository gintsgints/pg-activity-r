//! Local system metrics via sysinfo. Only meaningful when the PostgreSQL
//! server runs on the same machine as this tool.

use sysinfo::{Pid, ProcessesToUpdate, System};

use crate::models::SysStats;

pub struct SysMon {
    sys: System,
}

impl Default for SysMon {
    fn default() -> Self {
        Self::new()
    }
}

impl SysMon {
    pub fn new() -> Self {
        let mut sys = System::new();
        sys.refresh_memory();
        sys.refresh_processes(ProcessesToUpdate::All, true);
        SysMon { sys }
    }

    pub fn refresh(&mut self) {
        self.sys.refresh_memory();
        self.sys.refresh_processes(ProcessesToUpdate::All, true);
    }

    pub fn has_pid(&self, pid: u32) -> bool {
        self.sys.process(Pid::from_u32(pid)).is_some()
    }

    /// (cpu%, mem% of total RAM) for a process, if visible.
    pub fn proc_metrics(&self, pid: u32) -> Option<(f32, f32)> {
        let proc = self.sys.process(Pid::from_u32(pid))?;
        let total = self.sys.total_memory();
        let mem_pct = if total > 0 {
            proc.memory() as f32 / total as f32 * 100.0
        } else {
            0.0
        };
        Some((proc.cpu_usage(), mem_pct))
    }

    pub fn stats(&self) -> SysStats {
        let load = System::load_average();
        SysStats {
            mem_total: self.sys.total_memory(),
            mem_used: self.sys.used_memory(),
            swap_total: self.sys.total_swap(),
            swap_used: self.sys.used_swap(),
            load: (load.one, load.five, load.fifteen),
        }
    }
}
