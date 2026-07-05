//! UI-side application state and key handling.

use std::sync::mpsc::Sender;
use std::time::{Duration, Instant};

use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::widgets::TableState;

use crate::db::{WorkerCmd, WorkerMsg};
use crate::models::{Activity, Snapshot, SortKey, ViewMode};

pub enum Overlay {
    None,
    Help,
    Detail(Box<Activity>),
    Confirm { pid: i32, terminate: bool },
}

pub struct App {
    pub view: ViewMode,
    pub sort: SortKey,
    pub show_idle: bool,
    pub paused: bool,
    pub interval: Duration,
    pub snapshot: Option<Snapshot>,
    /// Sorted copy of the latest snapshot's activities, as displayed.
    pub rows: Vec<Activity>,
    pub table_state: TableState,
    pub overlay: Overlay,
    pub message: Option<(String, Instant, bool)>,
    pub should_quit: bool,
    pub server_label: String,
}

const MESSAGE_TTL: Duration = Duration::from_secs(6);
const MIN_INTERVAL: Duration = Duration::from_millis(500);
const MAX_INTERVAL: Duration = Duration::from_secs(60);

impl App {
    pub fn new(interval: Duration, show_idle: bool, server_label: String) -> Self {
        App {
            view: ViewMode::Running,
            sort: SortKey::Duration,
            show_idle,
            paused: false,
            interval,
            snapshot: None,
            rows: Vec::new(),
            table_state: TableState::default(),
            overlay: Overlay::None,
            message: None,
            should_quit: false,
            server_label,
        }
    }

    pub fn on_msg(&mut self, msg: WorkerMsg) {
        match msg {
            WorkerMsg::Snapshot(snap) => {
                self.snapshot = Some(*snap);
                self.resort();
            }
            WorkerMsg::Info(s) => self.message = Some((s, Instant::now(), false)),
            WorkerMsg::Error(s) => self.message = Some((s, Instant::now(), true)),
        }
    }

    pub fn current_message(&self) -> Option<(&str, bool)> {
        let (msg, at, is_err) = self.message.as_ref()?;
        (at.elapsed() < MESSAGE_TTL).then_some((msg.as_str(), *is_err))
    }

    pub fn selected(&self) -> Option<&Activity> {
        self.rows.get(self.table_state.selected()?)
    }

    fn resort(&mut self) {
        let selected_pid = self.selected().map(|a| a.pid);
        self.rows = self
            .snapshot
            .as_ref()
            .map(|s| s.activities.clone())
            .unwrap_or_default();
        let key = self.sort;
        self.rows.sort_by(|a, b| match key {
            SortKey::Duration => b
                .duration
                .unwrap_or(-1.0)
                .total_cmp(&a.duration.unwrap_or(-1.0)),
            SortKey::Cpu => b
                .cpu_pct
                .unwrap_or(-1.0)
                .total_cmp(&a.cpu_pct.unwrap_or(-1.0)),
            SortKey::Mem => b
                .mem_pct
                .unwrap_or(-1.0)
                .total_cmp(&a.mem_pct.unwrap_or(-1.0)),
            SortKey::Pid => a.pid.cmp(&b.pid),
        });

        if self.rows.is_empty() {
            self.table_state.select(None);
        } else {
            let idx = selected_pid
                .and_then(|pid| self.rows.iter().position(|a| a.pid == pid))
                .unwrap_or_else(|| {
                    self.table_state
                        .selected()
                        .unwrap_or(0)
                        .min(self.rows.len() - 1)
                });
            self.table_state.select(Some(idx));
        }
    }

    pub fn on_key(&mut self, key: KeyEvent, tx: &Sender<WorkerCmd>) {
        if key.code == KeyCode::Char('c') && key.modifiers.contains(KeyModifiers::CONTROL) {
            self.should_quit = true;
            return;
        }

        match &self.overlay {
            Overlay::Confirm { pid, terminate } => {
                let (pid, terminate) = (*pid, *terminate);
                match key.code {
                    KeyCode::Char('y') | KeyCode::Char('Y') => {
                        let cmd = if terminate {
                            WorkerCmd::Terminate(pid)
                        } else {
                            WorkerCmd::Cancel(pid)
                        };
                        let _ = tx.send(cmd);
                        self.overlay = Overlay::None;
                    }
                    KeyCode::Char('n') | KeyCode::Char('N') | KeyCode::Esc => {
                        self.overlay = Overlay::None;
                    }
                    _ => {}
                }
                return;
            }
            Overlay::Help | Overlay::Detail(_) => {
                if matches!(
                    key.code,
                    KeyCode::Esc | KeyCode::Char('q') | KeyCode::Enter | KeyCode::Char('h')
                ) {
                    self.overlay = Overlay::None;
                }
                return;
            }
            Overlay::None => {}
        }

        match key.code {
            KeyCode::Char('q') => self.should_quit = true,

            KeyCode::Char('1') | KeyCode::F(1) => self.set_view(ViewMode::Running, tx),
            KeyCode::Char('2') | KeyCode::F(2) => self.set_view(ViewMode::Waiting, tx),
            KeyCode::Char('3') | KeyCode::F(3) => self.set_view(ViewMode::Blocking, tx),

            KeyCode::Char(' ') => {
                self.paused = !self.paused;
                let _ = tx.send(WorkerCmd::SetPaused(self.paused));
            }
            KeyCode::Char('i') => {
                self.show_idle = !self.show_idle;
                let _ = tx.send(WorkerCmd::SetShowIdle(self.show_idle));
            }
            KeyCode::Char('r') => {
                let _ = tx.send(WorkerCmd::RefreshNow);
            }
            KeyCode::Char('+') | KeyCode::Char('=') => self.change_interval(true, tx),
            KeyCode::Char('-') => self.change_interval(false, tx),

            KeyCode::Char('t') => self.set_sort(SortKey::Duration),
            KeyCode::Char('c') => self.set_sort(SortKey::Cpu),
            KeyCode::Char('m') => self.set_sort(SortKey::Mem),
            KeyCode::Char('p') => self.set_sort(SortKey::Pid),

            KeyCode::Up | KeyCode::Char('k') => self.move_selection(-1),
            KeyCode::Down | KeyCode::Char('j') => self.move_selection(1),
            KeyCode::PageUp => self.move_selection(-10),
            KeyCode::PageDown => self.move_selection(10),
            KeyCode::Home | KeyCode::Char('g') => self.select_index(0),
            KeyCode::End | KeyCode::Char('G') => {
                self.select_index(self.rows.len().saturating_sub(1))
            }

            KeyCode::Enter => {
                if let Some(a) = self.selected() {
                    self.overlay = Overlay::Detail(Box::new(a.clone()));
                }
            }
            KeyCode::Char('x') => {
                if let Some(a) = self.selected() {
                    self.overlay = Overlay::Confirm {
                        pid: a.pid,
                        terminate: false,
                    };
                }
            }
            KeyCode::Char('X') => {
                if let Some(a) = self.selected() {
                    self.overlay = Overlay::Confirm {
                        pid: a.pid,
                        terminate: true,
                    };
                }
            }
            KeyCode::Char('h') | KeyCode::Char('?') => self.overlay = Overlay::Help,
            _ => {}
        }
    }

    fn set_view(&mut self, view: ViewMode, tx: &Sender<WorkerCmd>) {
        if self.view != view {
            self.view = view;
            self.table_state.select(None);
            let _ = tx.send(WorkerCmd::SetView(view));
        }
    }

    fn set_sort(&mut self, key: SortKey) {
        self.sort = key;
        self.resort();
    }

    fn change_interval(&mut self, up: bool, tx: &Sender<WorkerCmd>) {
        let step = Duration::from_millis(500);
        self.interval = if up {
            (self.interval + step).min(MAX_INTERVAL)
        } else {
            self.interval.saturating_sub(step).max(MIN_INTERVAL)
        };
        let _ = tx.send(WorkerCmd::SetInterval(self.interval));
    }

    fn move_selection(&mut self, delta: i64) {
        if self.rows.is_empty() {
            return;
        }
        let cur = self.table_state.selected().unwrap_or(0) as i64;
        let idx = (cur + delta).clamp(0, self.rows.len() as i64 - 1);
        self.table_state.select(Some(idx as usize));
    }

    fn select_index(&mut self, idx: usize) {
        if !self.rows.is_empty() {
            self.table_state.select(Some(idx.min(self.rows.len() - 1)));
        }
    }
}
