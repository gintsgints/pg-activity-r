//! All ratatui rendering: header, activity table, footer and overlays.

use ratatui::layout::{Alignment, Constraint, Layout, Rect};
use ratatui::style::{Color, Modifier, Style, Stylize};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Cell, Clear, Paragraph, Row, Table, Wrap};
use ratatui::Frame;

use crate::app::{App, Overlay};
use crate::models::{Activity, SortKey, ViewMode};
use crate::profile::{Column, HeaderSection, Profile};

pub fn draw(f: &mut Frame, app: &mut App) {
    let header = header_lines(app);
    let [header_area, status_area, table_area, footer_area] = Layout::vertical([
        Constraint::Length(header.len() as u16),
        Constraint::Length(1),
        Constraint::Min(3),
        Constraint::Length(1),
    ])
    .areas(f.area());

    f.render_widget(Paragraph::new(header), header_area);
    draw_status(f, app, status_area);
    draw_table(f, app, table_area);
    draw_footer(f, app, footer_area);

    match &app.overlay {
        Overlay::None => {}
        Overlay::Help => draw_help(f),
        Overlay::Detail(a) => draw_detail(f, a),
        Overlay::Confirm { pid, terminate } => draw_confirm(f, *pid, *terminate),
    }
}

fn header_lines(app: &App) -> Vec<Line<'static>> {
    let dim = Style::default().fg(Color::DarkGray);
    let label = Style::default().fg(Color::Cyan);
    let p = &app.profile;

    let mut lines: Vec<Line> = Vec::with_capacity(4);
    if let Some(snap) = &app.snapshot {
        let h = &snap.header;
        if !p.header_hidden(HeaderSection::Instance) {
            lines.push(Line::from(vec![
                Span::styled(" pg-activity-r ", Style::default().bold().fg(Color::Green)),
                Span::styled(format!("PostgreSQL {}", h.version), Style::default().bold()),
                Span::styled("  —  ", dim),
                Span::raw(app.server_label.clone()),
                Span::styled("  —  up ", dim),
                Span::raw(fmt_uptime(h.uptime_secs)),
            ]));
        }
        lines.push(Line::from(vec![
            Span::styled(" Size: ", label),
            Span::raw(match h.total_size {
                Some(s) => fmt_bytes(s as u64),
                None => "n/a".into(),
            }),
            Span::raw(match h.size_growth {
                Some(g) => format!(" ({}{}/s)", if g >= 0.0 { "+" } else { "-" }, fmt_bytes(g.abs() as u64)),
                None => String::new(),
            }),
            Span::styled("   TPS: ", label),
            Span::raw(fmt_rate(h.tps)),
            Span::styled("   Tuples: ", label),
            Span::raw(format!(
                "{} ins/s  {} upd/s  {} del/s",
                fmt_rate(h.ins_per_s),
                fmt_rate(h.upd_per_s),
                fmt_rate(h.del_per_s)
            )),
        ]));
        lines.push(Line::from(vec![
            Span::styled(" Conns: ", label),
            Span::raw(format!("{}/{}", h.total_conn, h.max_conn)),
            Span::styled("   active: ", label),
            Span::raw(h.active.to_string()),
            Span::styled("   idle: ", label),
            Span::raw(h.idle.to_string()),
            Span::styled("   idle in xact: ", label),
            Span::styled(
                h.idle_in_xact.to_string(),
                if h.idle_in_xact > 0 {
                    Style::default().fg(Color::Yellow)
                } else {
                    Style::default()
                },
            ),
        ]));
        if !p.header_hidden(HeaderSection::System) {
            match &h.sys {
                Some(s) => lines.push(Line::from(vec![
                    Span::styled(" Mem: ", label),
                    Span::raw(format!("{} / {}", fmt_bytes(s.mem_used), fmt_bytes(s.mem_total))),
                    Span::styled("   Swap: ", label),
                    Span::raw(format!("{} / {}", fmt_bytes(s.swap_used), fmt_bytes(s.swap_total))),
                    Span::styled("   Load: ", label),
                    Span::raw(format!("{:.2} {:.2} {:.2}", s.load.0, s.load.1, s.load.2)),
                ])),
                None => lines.push(Line::from(Span::styled(
                    " system stats: n/a (server is not local)",
                    dim,
                ))),
            }
        }
    } else {
        lines.push(Line::from(vec![
            Span::styled(" pg-activity-r ", Style::default().bold().fg(Color::Green)),
            Span::raw(app.server_label.clone()),
        ]));
        lines.push(Line::from(Span::styled(" waiting for first snapshot…", dim)));
    }

    lines
}

fn draw_status(f: &mut Frame, app: &App, area: Rect) {
    let mut spans: Vec<Span> = vec![Span::raw(" ")];
    for (view, key) in [
        (ViewMode::Running, "1"),
        (ViewMode::Waiting, "2"),
        (ViewMode::Blocking, "3"),
    ] {
        let style = if app.view == view {
            Style::default().bg(Color::Green).fg(Color::Black).bold()
        } else {
            Style::default().fg(Color::DarkGray)
        };
        spans.push(Span::styled(format!(" {key} {} ", view.title()), style));
        spans.push(Span::raw(" "));
    }
    spans.push(Span::styled(
        format!("  every {:.1}s", app.interval.as_secs_f64()),
        Style::default().fg(Color::DarkGray),
    ));
    spans.push(Span::styled(
        format!("  sort: {}", app.sort.label()),
        Style::default().fg(Color::DarkGray),
    ));
    spans.push(Span::styled(
        format!("  idle: {}", if app.show_idle { "on" } else { "off" }),
        Style::default().fg(Color::DarkGray),
    ));
    if let Some(name) = &app.profile.name {
        spans.push(Span::styled(
            format!("  profile: {name}"),
            Style::default().fg(Color::DarkGray),
        ));
    }
    if app.paused {
        spans.push(Span::styled(
            "  PAUSED",
            Style::default().fg(Color::Black).bg(Color::Yellow).bold(),
        ));
    }
    f.render_widget(Paragraph::new(Line::from(spans)), area);
}

/// Header title for a column.
fn col_title(col: Column) -> &'static str {
    match col {
        Column::Pid => "PID",
        Column::Database => "DATABASE",
        Column::User => "USER",
        Column::Client => "CLIENT",
        Column::Cpu => "CPU%",
        Column::Mem => "MEM%",
        Column::Time => "TIME+",
        Column::BlockedBy => "BLOCKED BY",
        Column::Wait => "WAIT",
        Column::State => "STATE",
        Column::Query => "QUERY",
    }
}

/// Default width for a column when the profile does not override it.
fn col_constraint(col: Column) -> Constraint {
    match col {
        Column::Pid => Constraint::Length(7),
        Column::Database => Constraint::Length(11),
        Column::User => Constraint::Length(9),
        Column::Client => Constraint::Length(11),
        Column::Cpu => Constraint::Length(5),
        Column::Mem => Constraint::Length(5),
        Column::Time => Constraint::Length(9),
        Column::BlockedBy => Constraint::Length(11),
        Column::Wait => Constraint::Length(14),
        Column::State => Constraint::Length(11),
        Column::Query => Constraint::Min(20),
    }
}

/// Which column the current sort key highlights.
fn sort_column(sort: SortKey) -> Column {
    match sort {
        SortKey::Pid => Column::Pid,
        SortKey::Cpu => Column::Cpu,
        SortKey::Mem => Column::Mem,
        SortKey::Duration => Column::Time,
    }
}

/// Visible columns in display order: profile-hidden ones drop out, and BlockedBy
/// only appears in the waiting view.
fn visible_columns(profile: &Profile, waiting: bool) -> Vec<Column> {
    Column::ALL
        .into_iter()
        .filter(|&c| c != Column::BlockedBy || waiting)
        .filter(|&c| !profile.is_hidden(c))
        .collect()
}

fn draw_table(f: &mut Frame, app: &mut App, area: Rect) {
    // Rows always come from the latest snapshot, which may still belong to the
    // previous view right after switching — pick columns to match the data.
    let waiting = app.snapshot.as_ref().map(|s| s.view) == Some(ViewMode::Waiting);

    let cols = visible_columns(&app.profile, waiting);
    let widths: Vec<Constraint> = cols
        .iter()
        .map(|&c| app.profile.width(c).map_or_else(|| col_constraint(c), Constraint::Length))
        .collect();

    let sort_col = sort_column(app.sort);
    let header_row = Row::new(cols.iter().map(|&c| {
        let mut style = Style::default().fg(Color::Black).bg(Color::Cyan);
        if c == sort_col {
            style = style.add_modifier(Modifier::BOLD | Modifier::UNDERLINED);
        }
        Cell::from(col_title(c)).style(style)
    }));

    let rows: Vec<Row> = app
        .rows
        .iter()
        .map(|a| activity_row(a, &cols))
        .collect();

    let table = Table::new(rows, widths)
        .header(header_row)
        .row_highlight_style(Style::default().add_modifier(Modifier::REVERSED))
        .highlight_symbol("");

    f.render_stateful_widget(table, area, &mut app.table_state);

    if app.rows.is_empty() {
        let msg = match app.view {
            ViewMode::Running => "no running queries",
            ViewMode::Waiting => "no waiting queries",
            ViewMode::Blocking => "no blocking queries",
        };
        let inner = Rect {
            y: area.y + 2,
            height: 1,
            ..area
        };
        f.render_widget(
            Paragraph::new(msg).style(Style::default().fg(Color::DarkGray)).alignment(Alignment::Center),
            inner,
        );
    }
}

fn activity_row(a: &Activity, cols: &[Column]) -> Row<'static> {
    let style = row_style(a);
    let pct = |v: Option<f32>| match v {
        Some(x) => format!("{x:>4.1}"),
        None => "   -".into(),
    };

    let cells: Vec<Cell> = cols
        .iter()
        .map(|&c| match c {
            Column::Pid => Cell::from(format!("{:>6}", a.pid)),
            Column::Database => Cell::from(a.database.clone()),
            Column::User => Cell::from(a.user.clone()),
            Column::Client => Cell::from(a.client.clone()),
            Column::Cpu => Cell::from(pct(a.cpu_pct)),
            Column::Mem => Cell::from(pct(a.mem_pct)),
            Column::Time => {
                Cell::from(fmt_query_time(a.duration)).style(duration_style(a.duration))
            }
            Column::BlockedBy => {
                let blockers = a
                    .blocked_by
                    .iter()
                    .map(|p| p.to_string())
                    .collect::<Vec<_>>()
                    .join(",");
                Cell::from(blockers).style(Style::default().fg(Color::Red))
            }
            Column::Wait => Cell::from(a.wait.clone().unwrap_or_else(|| "-".into())),
            Column::State => Cell::from(a.state.clone()),
            Column::Query => Cell::from(collapse_ws(&a.query)),
        })
        .collect();

    Row::new(cells).style(style)
}

fn row_style(a: &Activity) -> Style {
    if a.state == "idle" {
        Style::default().fg(Color::DarkGray)
    } else if a.state.starts_with("idle in transaction") {
        Style::default().fg(Color::Magenta)
    } else {
        Style::default()
    }
}

fn duration_style(d: Option<f64>) -> Style {
    match d {
        Some(d) if d >= 3.0 => Style::default().fg(Color::Red).bold(),
        Some(d) if d >= 1.0 => Style::default().fg(Color::Yellow),
        _ => Style::default().fg(Color::Green),
    }
}

fn draw_footer(f: &mut Frame, app: &App, area: Rect) {
    if let Some((msg, is_err)) = app.current_message() {
        let style = if is_err {
            Style::default().fg(Color::White).bg(Color::Red)
        } else {
            Style::default().fg(Color::Black).bg(Color::Green)
        };
        f.render_widget(Paragraph::new(format!(" {msg}")).style(style), area);
        return;
    }
    let hints = " q Quit  h Help  Space Pause  +/- Interval  Enter Detail  x Cancel  X Kill  i Idle  t/c/m/p Sort  1/2/3 View";
    f.render_widget(
        Paragraph::new(hints).style(Style::default().fg(Color::DarkGray)),
        area,
    );
}

fn draw_help(f: &mut Frame) {
    let area = centered_rect(f.area(), 58, 26);
    let text = vec![
        Line::from(Span::styled("Navigation", Style::default().bold().fg(Color::Cyan))),
        Line::from("  ↑/↓, k/j        select row"),
        Line::from("  PgUp/PgDn       page up / down"),
        Line::from("  g / G           top / bottom"),
        Line::from("  Enter           query details"),
        Line::from("  y / Y           in details: copy query / with context"),
        Line::from(""),
        Line::from(Span::styled("Views", Style::default().bold().fg(Color::Cyan))),
        Line::from("  1 / F1          running queries"),
        Line::from("  2 / F2          waiting queries"),
        Line::from("  3 / F3          blocking queries"),
        Line::from("  i               toggle idle backends"),
        Line::from(""),
        Line::from(Span::styled("Sorting", Style::default().bold().fg(Color::Cyan))),
        Line::from("  t / c / m / p   time / CPU% / MEM% / PID"),
        Line::from(""),
        Line::from(Span::styled("Actions", Style::default().bold().fg(Color::Cyan))),
        Line::from("  x               cancel selected query"),
        Line::from("  X               terminate selected backend"),
        Line::from("  Space           pause / resume"),
        Line::from("  r               refresh now"),
        Line::from("  + / -           change refresh interval"),
        Line::from("  q / Ctrl-C      quit"),
    ];
    let block = Block::default()
        .borders(Borders::ALL)
        .title(" Help (Esc to close) ")
        .border_style(Style::default().fg(Color::Cyan));
    f.render_widget(Clear, area);
    f.render_widget(Paragraph::new(text).block(block), area);
}

fn draw_detail(f: &mut Frame, a: &Activity) {
    let w = (f.area().width as f32 * 0.85) as u16;
    let h = (f.area().height as f32 * 0.7) as u16;
    let area = centered_rect(f.area(), w.max(40), h.max(10));

    let label = Style::default().fg(Color::Cyan);
    let mut lines = vec![
        Line::from(vec![
            Span::styled("database: ", label),
            Span::raw(a.database.clone()),
            Span::styled("   user: ", label),
            Span::raw(a.user.clone()),
            Span::styled("   app: ", label),
            Span::raw(a.appname.clone()),
            Span::styled("   client: ", label),
            Span::raw(a.client.clone()),
        ]),
        Line::from(vec![
            Span::styled("state: ", label),
            Span::raw(a.state.clone()),
            Span::styled("   wait: ", label),
            Span::raw(a.wait.clone().unwrap_or_else(|| "-".into())),
            Span::styled("   duration: ", label),
            Span::raw(fmt_query_time(a.duration)),
            Span::styled("   backend: ", label),
            Span::raw(a.backend_type.clone()),
        ]),
    ];
    if !a.blocked_by.is_empty() {
        lines.push(Line::from(vec![
            Span::styled("blocked by: ", label),
            Span::styled(
                a.blocked_by
                    .iter()
                    .map(|p| p.to_string())
                    .collect::<Vec<_>>()
                    .join(", "),
                Style::default().fg(Color::Red),
            ),
        ]));
    }
    lines.push(Line::from(""));
    for l in a.query.lines() {
        lines.push(Line::from(l.to_string()));
    }

    let block = Block::default()
        .borders(Borders::ALL)
        .title(format!(" PID {} (y copy, Y copy+context, Esc to close) ", a.pid))
        .border_style(Style::default().fg(Color::Cyan));
    f.render_widget(Clear, area);
    f.render_widget(
        Paragraph::new(lines).block(block).wrap(Wrap { trim: false }),
        area,
    );
}

fn draw_confirm(f: &mut Frame, pid: i32, terminate: bool) {
    let area = centered_rect(f.area(), 52, 5);
    let (verb, color) = if terminate {
        ("Terminate backend", Color::Red)
    } else {
        ("Cancel query of backend", Color::Yellow)
    };
    let block = Block::default()
        .borders(Borders::ALL)
        .title(" Confirm ")
        .border_style(Style::default().fg(color));
    let text = vec![
        Line::from(""),
        Line::from(vec![
            Span::raw(format!("{verb} ")),
            Span::styled(pid.to_string(), Style::default().bold()),
            Span::raw("?  (y/n)"),
        ]),
    ];
    f.render_widget(Clear, area);
    f.render_widget(
        Paragraph::new(text).block(block).alignment(Alignment::Center),
        area,
    );
}

fn centered_rect(area: Rect, width: u16, height: u16) -> Rect {
    let width = width.min(area.width);
    let height = height.min(area.height);
    Rect {
        x: area.x + (area.width - width) / 2,
        y: area.y + (area.height - height) / 2,
        width,
        height,
    }
}

fn collapse_ws(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

pub fn fmt_bytes(bytes: u64) -> String {
    const UNITS: [&str; 6] = ["B", "KB", "MB", "GB", "TB", "PB"];
    let mut v = bytes as f64;
    let mut unit = 0;
    while v >= 1024.0 && unit < UNITS.len() - 1 {
        v /= 1024.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{bytes} B")
    } else {
        format!("{v:.1} {}", UNITS[unit])
    }
}

fn fmt_rate(r: Option<f64>) -> String {
    match r {
        Some(r) if r >= 100.0 => format!("{r:.0}"),
        Some(r) => format!("{r:.1}"),
        None => "-".into(),
    }
}

fn fmt_uptime(secs: Option<f64>) -> String {
    let Some(secs) = secs else { return "n/a".into() };
    let s = secs as u64;
    let (d, h, m) = (s / 86400, (s % 86400) / 3600, (s % 3600) / 60);
    if d > 0 {
        format!("{d}d {h:02}:{m:02}")
    } else {
        format!("{h:02}:{m:02}:{:02}", s % 60)
    }
}

/// Format a query duration like top's TIME+ column: M:SS.cc, or H:MM:SS above an hour.
pub fn fmt_query_time(d: Option<f64>) -> String {
    let Some(d) = d else { return "-".into() };
    let d = d.max(0.0);
    if d < 3600.0 {
        let m = (d / 60.0) as u64;
        let s = d % 60.0;
        format!("{m}:{s:05.2}")
    } else {
        let h = (d / 3600.0) as u64;
        let m = ((d % 3600.0) / 60.0) as u64;
        let s = (d % 60.0) as u64;
        format!("{h}:{m:02}:{s:02}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::App;
    use crate::db::WorkerMsg;
    use crate::models::{HeaderStats, Snapshot, SysStats};
    use ratatui::backend::TestBackend;
    use ratatui::buffer::Buffer;
    use ratatui::Terminal;
    use std::time::Duration;

    #[test]
    fn bytes_formatting() {
        assert_eq!(fmt_bytes(0), "0 B");
        assert_eq!(fmt_bytes(999), "999 B");
        assert_eq!(fmt_bytes(1024), "1.0 KB");
        assert_eq!(fmt_bytes(1536), "1.5 KB");
        assert_eq!(fmt_bytes(3 * 1024 * 1024), "3.0 MB");
        assert_eq!(fmt_bytes(5 * 1024 * 1024 * 1024), "5.0 GB");
    }

    #[test]
    fn query_time_formatting() {
        assert_eq!(fmt_query_time(None), "-");
        assert_eq!(fmt_query_time(Some(0.0)), "0:00.00");
        assert_eq!(fmt_query_time(Some(3.5)), "0:03.50");
        assert_eq!(fmt_query_time(Some(65.0)), "1:05.00");
        assert_eq!(fmt_query_time(Some(3661.0)), "1:01:01");
        // negative clock skew must not panic or render garbage
        assert_eq!(fmt_query_time(Some(-2.0)), "0:00.00");
    }

    #[test]
    fn uptime_formatting() {
        assert_eq!(fmt_uptime(None), "n/a");
        assert_eq!(fmt_uptime(Some(3661.0)), "01:01:01");
        assert_eq!(fmt_uptime(Some(90061.0)), "1d 01:01");
    }

    #[test]
    fn whitespace_collapse() {
        assert_eq!(collapse_ws("SELECT\n   1,\t2"), "SELECT 1, 2");
    }

    fn buffer_text(buf: &Buffer) -> String {
        let mut s = String::new();
        for y in 0..buf.area.height {
            for x in 0..buf.area.width {
                s.push_str(buf.cell((x, y)).unwrap().symbol());
            }
            s.push('\n');
        }
        s
    }

    fn test_snapshot(view: ViewMode, activities: Vec<Activity>) -> WorkerMsg {
        WorkerMsg::Snapshot(Box::new(Snapshot {
            view,
            header: HeaderStats {
                version: "16.1".into(),
                uptime_secs: Some(3600.0),
                total_size: Some(25 * 1024 * 1024),
                tps: Some(5.9),
                active: 2,
                total_conn: 3,
                max_conn: 100,
                sys: Some(SysStats {
                    mem_total: 16 * 1024 * 1024 * 1024,
                    mem_used: 8 * 1024 * 1024 * 1024,
                    ..Default::default()
                }),
                ..Default::default()
            },
            activities,
        }))
    }

    fn render(app: &mut App) -> String {
        let mut terminal = Terminal::new(TestBackend::new(140, 30)).unwrap();
        terminal.draw(|f| draw(f, app)).unwrap();
        buffer_text(terminal.backend().buffer())
    }

    #[test]
    fn renders_running_view() {
        let mut app = App::new(Duration::from_secs(2), false, "alice@db:5432/app".into());
        app.on_msg(test_snapshot(
            ViewMode::Running,
            vec![Activity {
                pid: 4242,
                database: "app".into(),
                user: "alice".into(),
                client: "10.0.0.1".into(),
                duration: Some(3.5),
                state: "active".into(),
                query: "SELECT *\n  FROM orders".into(),
                ..Default::default()
            }],
        ));
        let text = render(&mut app);
        assert!(text.contains("PostgreSQL 16.1"));
        assert!(text.contains("alice@db:5432/app"));
        assert!(text.contains("TPS: 5.9"));
        assert!(text.contains("Conns: 3/100"));
        assert!(text.contains("4242"));
        // multi-line query is collapsed to one line in the table
        assert!(text.contains("SELECT * FROM orders"));
        assert!(text.contains("0:03.50"));
        assert!(text.contains("q Quit"));
        assert!(!text.contains("BLOCKED BY"));
    }

    #[test]
    fn waiting_view_has_blocked_by_column() {
        let mut app = App::new(Duration::from_secs(2), false, "t".into());
        app.on_msg(test_snapshot(
            ViewMode::Waiting,
            vec![Activity {
                pid: 2,
                blocked_by: vec![1, 3],
                state: "active".into(),
                query: "UPDATE t SET id = 2".into(),
                ..Default::default()
            }],
        ));
        let text = render(&mut app);
        assert!(text.contains("BLOCKED BY"));
        assert!(text.contains("1,3"));
    }

    #[test]
    fn narrow_profile_hides_columns() {
        use crate::profile::Profile;
        let mut app = App::new(Duration::from_secs(2), false, "alice@db:5432/app".into());
        app.profile = Profile::load("narrow").unwrap();
        app.on_msg(test_snapshot(
            ViewMode::Running,
            vec![Activity {
                pid: 4242,
                database: "app".into(),
                user: "alice".into(),
                state: "active".into(),
                query: "SELECT 1".into(),
                ..Default::default()
            }],
        ));
        let text = render(&mut app);
        // hidden headers gone, kept ones remain
        assert!(!text.contains("DATABASE"));
        assert!(!text.contains("CPU%"));
        assert!(text.contains("PID"));
        assert!(text.contains("QUERY"));
        // profile name shown in the status bar
        assert!(text.contains("profile: narrow"));
    }

    #[test]
    fn minimal_profile_hides_instance_and_system_header() {
        use crate::profile::Profile;
        let mut app = App::new(Duration::from_secs(2), false, "alice@db:5432/app".into());
        app.profile = Profile::load("minimal").unwrap();
        app.on_msg(test_snapshot(ViewMode::Running, vec![]));
        let text = render(&mut app);
        // instance line (server label / version) and system line hidden
        assert!(!text.contains("PostgreSQL 16.1"));
        assert!(!text.contains("Mem:"));
        // summary lines still present
        assert!(text.contains("TPS:"));
        assert!(text.contains("Conns:"));
    }

    #[test]
    fn empty_view_shows_placeholder() {
        let mut app = App::new(Duration::from_secs(2), false, "t".into());
        app.on_msg(test_snapshot(ViewMode::Running, vec![]));
        let text = render(&mut app);
        assert!(text.contains("no running queries"));
    }

    #[test]
    fn remote_server_hides_system_stats() {
        let mut app = App::new(Duration::from_secs(2), false, "t".into());
        let WorkerMsg::Snapshot(mut snap) = test_snapshot(ViewMode::Running, vec![]) else {
            unreachable!()
        };
        snap.header.sys = None;
        app.on_msg(WorkerMsg::Snapshot(snap));
        let text = render(&mut app);
        assert!(text.contains("system stats: n/a"));
    }

    #[test]
    fn footer_shows_worker_errors() {
        let mut app = App::new(Duration::from_secs(2), false, "t".into());
        app.on_msg(test_snapshot(ViewMode::Running, vec![]));
        app.on_msg(WorkerMsg::Error("connection lost".into()));
        let text = render(&mut app);
        assert!(text.contains("connection lost"));
    }

    #[test]
    fn detail_overlay_shows_copy_keys() {
        let mut app = App::new(Duration::from_secs(2), false, "t".into());
        app.on_msg(test_snapshot(
            ViewMode::Running,
            vec![Activity {
                pid: 4242,
                state: "active".into(),
                query: "SELECT 1".into(),
                ..Default::default()
            }],
        ));
        app.overlay = Overlay::Detail(Box::new(app.rows[0].clone()));
        let text = render(&mut app);
        assert!(text.contains("y copy, Y copy+context"));
    }

    #[test]
    fn help_overlay_lists_copy_keys() {
        let mut app = App::new(Duration::from_secs(2), false, "t".into());
        app.overlay = Overlay::Help;
        let text = render(&mut app);
        assert!(text.contains("copy query / with context"));
        // the last help line still fits inside the box
        assert!(text.contains("q / Ctrl-C"));
    }

    #[test]
    fn draw_without_snapshot_does_not_panic() {
        let mut app = App::new(Duration::from_secs(2), false, "t".into());
        let text = render(&mut app);
        assert!(text.contains("waiting for first snapshot"));
    }
}
