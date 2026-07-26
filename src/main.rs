use std::sync::mpsc;
use std::thread;
use std::time::Duration;

use anyhow::{Context, Result};
use clap::Parser;
use postgres::NoTls;
use ratatui::crossterm::event::{self, Event, KeyEventKind};
use ratatui::DefaultTerminal;

use pg_activity_r::app::App;
use pg_activity_r::db::{self, WorkerCmd, WorkerMsg};
use pg_activity_r::profile::Profile;
use pg_activity_r::{cli, ui};

fn main() -> Result<()> {
    let cli = cli::Cli::parse();
    let (config, label) = cli::build_config(&cli)?;
    let interval = Duration::from_secs_f64(cli.refresh.clamp(0.5, 300.0));
    let profile = match &cli.profile {
        Some(name) => Profile::load(name)?,
        None => Profile::default(),
    };

    eprintln!("Connecting to {label} ...");
    let client = config
        .connect(NoTls)
        .with_context(|| format!("could not connect to {label}"))?;

    let (cmd_tx, cmd_rx) = mpsc::channel::<WorkerCmd>();
    let (msg_tx, msg_rx) = mpsc::channel::<WorkerMsg>();
    let worker_config = config.clone();
    let show_idle = cli.idle;
    let worker = thread::spawn(move || {
        db::worker(client, worker_config, interval, show_idle, cmd_rx, msg_tx)
    });

    let mut terminal = ratatui::init();
    let mut app = App::new(interval, show_idle, label);
    app.profile = profile;
    let result = run(&mut terminal, &mut app, &cmd_tx, &msg_rx);
    ratatui::restore();

    let _ = cmd_tx.send(WorkerCmd::Quit);
    drop(cmd_tx);
    let _ = worker.join();

    result
}

fn run(
    terminal: &mut DefaultTerminal,
    app: &mut App,
    cmd_tx: &mpsc::Sender<WorkerCmd>,
    msg_rx: &mpsc::Receiver<WorkerMsg>,
) -> Result<()> {
    loop {
        while let Ok(msg) = msg_rx.try_recv() {
            app.on_msg(msg);
        }

        terminal.draw(|f| ui::draw(f, app))?;

        if event::poll(Duration::from_millis(100))? {
            match event::read()? {
                Event::Key(key) if key.kind == KeyEventKind::Press => {
                    app.on_key(key, cmd_tx);
                }
                _ => {}
            }
        }

        if app.should_quit {
            return Ok(());
        }
    }
}
