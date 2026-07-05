//! Command-line interface, mirroring psql/pg_activity connection options.

use std::time::Duration;

use anyhow::{Context, Result};
use clap::Parser;
use postgres::config::Host;
use postgres::Config;

#[derive(Parser, Debug)]
#[command(
    name = "pg-activity-r",
    version,
    about = "A top-like activity monitor for PostgreSQL (Rust + ratatui)",
    disable_help_flag = true
)]
pub struct Cli {
    /// Connection string or URI, e.g. "postgres://user@host:5432/db" or "host=... dbname=..."
    pub dsn: Option<String>,

    /// Database server host or socket directory
    #[arg(short = 'h', long, env = "PGHOST")]
    pub host: Option<String>,

    /// Database server port
    #[arg(short = 'p', long, env = "PGPORT")]
    pub port: Option<u16>,

    /// Database user name
    #[arg(short = 'U', long, env = "PGUSER")]
    pub username: Option<String>,

    /// Database name
    #[arg(short = 'd', long, env = "PGDATABASE")]
    pub dbname: Option<String>,

    /// Prompt for the password
    #[arg(short = 'W', long)]
    pub password: bool,

    /// Refresh interval in seconds
    #[arg(long, default_value_t = 2.0)]
    pub refresh: f64,

    /// Show idle client backends on start
    #[arg(long)]
    pub idle: bool,

    /// Print help
    #[arg(long, action = clap::ArgAction::Help)]
    help: Option<bool>,
}

/// Build a postgres Config plus a human-readable "user@host:port/db" label.
pub fn build_config(cli: &Cli) -> Result<(Config, String)> {
    let mut config = match &cli.dsn {
        Some(dsn) => dsn
            .parse::<Config>()
            .with_context(|| format!("invalid connection string: {dsn}"))?,
        None => {
            let user = cli
                .username
                .clone()
                .or_else(|| std::env::var("USER").ok())
                .unwrap_or_else(|| "postgres".into());
            let mut c = Config::new();
            c.host(cli.host.as_deref().unwrap_or("localhost"));
            c.port(cli.port.unwrap_or(5432));
            c.dbname(cli.dbname.as_deref().unwrap_or(&user));
            c.user(&user);
            if let Ok(pw) = std::env::var("PGPASSWORD") {
                c.password(&pw);
            }
            c
        }
    };

    if cli.password {
        let pw = rpassword::prompt_password("Password: ").context("reading password")?;
        config.password(&pw);
    }
    config.application_name("pg-activity-r");
    config.connect_timeout(Duration::from_secs(10));

    let host = match config.get_hosts().first() {
        Some(Host::Tcp(h)) => h.clone(),
        Some(Host::Unix(p)) => p.display().to_string(),
        None => "localhost".into(),
    };
    let port = config.get_ports().first().copied().unwrap_or(5432);
    let label = format!(
        "{}@{}:{}/{}",
        config.get_user().unwrap_or("?"),
        host,
        port,
        config.get_dbname().unwrap_or("?"),
    );
    Ok((config, label))
}
