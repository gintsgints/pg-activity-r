//! UI-side application state and key handling.

use std::sync::mpsc::Sender;
use std::time::{Duration, Instant};

use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::widgets::TableState;

use crate::db::{WorkerCmd, WorkerMsg};
use crate::models::{Activity, Snapshot, SortKey, ViewMode};
use crate::profile::Profile;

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
    /// Which columns and header sections are shown.
    pub profile: Profile,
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
            profile: Profile::default(),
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::HeaderStats;
    use std::sync::mpsc::{self, Receiver};

    fn act(pid: i32, duration: Option<f64>) -> Activity {
        Activity {
            pid,
            duration,
            query: format!("query {pid}"),
            ..Default::default()
        }
    }

    fn snapshot(activities: Vec<Activity>) -> WorkerMsg {
        WorkerMsg::Snapshot(Box::new(Snapshot {
            view: ViewMode::Running,
            header: HeaderStats::default(),
            activities,
        }))
    }

    fn mk_app() -> (App, mpsc::Sender<WorkerCmd>, Receiver<WorkerCmd>) {
        let (tx, rx) = mpsc::channel();
        let app = App::new(Duration::from_secs(2), false, "test".into());
        (app, tx, rx)
    }

    fn key(c: char) -> KeyEvent {
        KeyEvent::from(KeyCode::Char(c))
    }

    #[test]
    fn sorts_by_duration_desc_by_default() {
        let (mut app, _tx, _rx) = mk_app();
        app.on_msg(snapshot(vec![
            act(1, Some(0.5)),
            act(2, Some(9.0)),
            act(3, None),
            act(4, Some(3.0)),
        ]));
        let pids: Vec<i32> = app.rows.iter().map(|a| a.pid).collect();
        assert_eq!(pids, vec![2, 4, 1, 3]);
    }

    #[test]
    fn sort_key_switches_to_pid_ascending() {
        let (mut app, tx, _rx) = mk_app();
        app.on_msg(snapshot(vec![act(30, Some(1.0)), act(10, Some(2.0)), act(20, None)]));
        app.on_key(key('p'), &tx);
        let pids: Vec<i32> = app.rows.iter().map(|a| a.pid).collect();
        assert_eq!(pids, vec![10, 20, 30]);
        assert_eq!(app.sort, SortKey::Pid);
    }

    #[test]
    fn first_row_auto_selected_and_selection_follows_pid() {
        let (mut app, tx, _rx) = mk_app();
        app.on_msg(snapshot(vec![act(1, Some(3.0)), act(2, Some(2.0)), act(3, Some(1.0))]));
        assert_eq!(app.selected().map(|a| a.pid), Some(1));

        app.on_key(KeyEvent::from(KeyCode::Down), &tx);
        assert_eq!(app.selected().map(|a| a.pid), Some(2));

        // pid 2 jumps to the top in the next snapshot; selection must follow it
        app.on_msg(snapshot(vec![act(1, Some(3.0)), act(2, Some(99.0)), act(3, Some(1.0))]));
        assert_eq!(app.selected().map(|a| a.pid), Some(2));
        assert_eq!(app.table_state.selected(), Some(0));
    }

    #[test]
    fn selection_cleared_when_no_rows() {
        let (mut app, _tx, _rx) = mk_app();
        app.on_msg(snapshot(vec![act(1, Some(1.0))]));
        app.on_msg(snapshot(vec![]));
        assert!(app.selected().is_none());
    }

    #[test]
    fn space_toggles_pause_and_notifies_worker() {
        let (mut app, tx, rx) = mk_app();
        app.on_key(key(' '), &tx);
        assert!(app.paused);
        assert!(matches!(rx.try_recv(), Ok(WorkerCmd::SetPaused(true))));
        app.on_key(key(' '), &tx);
        assert!(!app.paused);
        assert!(matches!(rx.try_recv(), Ok(WorkerCmd::SetPaused(false))));
    }

    #[test]
    fn view_switch_sends_command_once() {
        let (mut app, tx, rx) = mk_app();
        app.on_key(key('2'), &tx);
        assert_eq!(app.view, ViewMode::Waiting);
        assert!(matches!(rx.try_recv(), Ok(WorkerCmd::SetView(ViewMode::Waiting))));
        // pressing the same view key again is a no-op
        app.on_key(key('2'), &tx);
        assert!(rx.try_recv().is_err());
    }

    #[test]
    fn interval_is_clamped() {
        let (mut app, tx, _rx) = mk_app();
        for _ in 0..200 {
            app.on_key(key('-'), &tx);
        }
        assert_eq!(app.interval, Duration::from_millis(500));
        for _ in 0..200 {
            app.on_key(key('+'), &tx);
        }
        assert_eq!(app.interval, Duration::from_secs(60));
    }

    #[test]
    fn cancel_flow_requires_confirmation() {
        let (mut app, tx, rx) = mk_app();
        app.on_msg(snapshot(vec![act(42, Some(1.0))]));

        app.on_key(key('x'), &tx);
        assert!(matches!(
            app.overlay,
            Overlay::Confirm { pid: 42, terminate: false }
        ));
        // saying no sends nothing
        app.on_key(key('n'), &tx);
        assert!(matches!(app.overlay, Overlay::None));
        assert!(rx.try_recv().is_err());

        // saying yes sends the cancel command
        app.on_key(key('x'), &tx);
        app.on_key(key('y'), &tx);
        assert!(matches!(rx.try_recv(), Ok(WorkerCmd::Cancel(42))));
        assert!(matches!(app.overlay, Overlay::None));
    }

    #[test]
    fn terminate_uses_uppercase_x() {
        let (mut app, tx, rx) = mk_app();
        app.on_msg(snapshot(vec![act(7, Some(1.0))]));
        app.on_key(key('X'), &tx);
        assert!(matches!(
            app.overlay,
            Overlay::Confirm { pid: 7, terminate: true }
        ));
        app.on_key(key('y'), &tx);
        assert!(matches!(rx.try_recv(), Ok(WorkerCmd::Terminate(7))));
    }

    #[test]
    fn actions_do_nothing_without_selection() {
        let (mut app, tx, _rx) = mk_app();
        app.on_key(key('x'), &tx);
        assert!(matches!(app.overlay, Overlay::None));
        app.on_key(KeyCode::Enter.into(), &tx);
        assert!(matches!(app.overlay, Overlay::None));
    }

    #[test]
    fn help_overlay_opens_and_closes() {
        let (mut app, tx, _rx) = mk_app();
        app.on_key(key('h'), &tx);
        assert!(matches!(app.overlay, Overlay::Help));
        // 'q' closes the overlay instead of quitting
        app.on_key(key('q'), &tx);
        assert!(matches!(app.overlay, Overlay::None));
        assert!(!app.should_quit);
    }

    #[test]
    fn quit_keys() {
        let (mut app, tx, _rx) = mk_app();
        app.on_key(key('q'), &tx);
        assert!(app.should_quit);

        let (mut app, tx, _rx) = mk_app();
        app.on_key(
            KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL),
            &tx,
        );
        assert!(app.should_quit);
    }

    #[test]
    fn error_messages_are_flagged() {
        let (mut app, _tx, _rx) = mk_app();
        app.on_msg(WorkerMsg::Error("boom".into()));
        assert_eq!(app.current_message(), Some(("boom", true)));
        app.on_msg(WorkerMsg::Info("ok".into()));
        assert_eq!(app.current_message(), Some(("ok", false)));
    }
}
