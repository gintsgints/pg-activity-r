//! Display profiles: which table columns and header sections are shown (and at
//! what width), loaded from a built-in preset or a `<name>.conf` file in the
//! user or system config directory.
//!
//! Config files use a small INI-ish format: `[section]` headers with `key = value`
//! lines. Sections name a column (`[database]`, `[cpu]`, …) or a header block
//! (`[header.instance]`, `[header.system]`, `[header.workers]`). Keys are
//! `hidden = true|false` and, for columns, `width = <int>`.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;

use anyhow::{bail, Context, Result};

/// A table column. The ordering here is the display order.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Column {
    Pid,
    Database,
    User,
    Client,
    Cpu,
    Mem,
    Time,
    BlockedBy,
    Wait,
    State,
    Query,
}

impl Column {
    /// Columns in display order (BlockedBy only appears in the waiting view).
    pub const ALL: [Column; 11] = [
        Column::Pid,
        Column::Database,
        Column::User,
        Column::Client,
        Column::Cpu,
        Column::Mem,
        Column::Time,
        Column::BlockedBy,
        Column::Wait,
        Column::State,
        Column::Query,
    ];

    /// Section name used in `.conf` files.
    pub fn key(self) -> &'static str {
        match self {
            Column::Pid => "pid",
            Column::Database => "database",
            Column::User => "user",
            Column::Client => "client",
            Column::Cpu => "cpu",
            Column::Mem => "mem",
            Column::Time => "time",
            Column::BlockedBy => "blocked_by",
            Column::Wait => "wait",
            Column::State => "state",
            Column::Query => "query",
        }
    }

    fn from_key(s: &str) -> Option<Column> {
        Column::ALL.into_iter().find(|c| c.key() == s)
    }
}

/// A toggleable block of the header area.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum HeaderSection {
    /// Server version, label and uptime line.
    Instance,
    /// Host memory / swap / load line (local servers only).
    System,
    /// Background-worker line (not yet rendered; accepted for compatibility).
    Workers,
}

impl HeaderSection {
    fn key(self) -> &'static str {
        match self {
            HeaderSection::Instance => "header.instance",
            HeaderSection::System => "header.system",
            HeaderSection::Workers => "header.workers",
        }
    }

    fn from_key(s: &str) -> Option<HeaderSection> {
        [
            HeaderSection::Instance,
            HeaderSection::System,
            HeaderSection::Workers,
        ]
        .into_iter()
        .find(|h| h.key() == s)
    }
}

/// Resolved display configuration. The default shows everything.
#[derive(Clone, Debug, Default)]
pub struct Profile {
    /// Name of the loaded profile, for display in the status bar.
    pub name: Option<String>,
    hidden_cols: HashSet<Column>,
    widths: HashMap<Column, u16>,
    hidden_headers: HashSet<HeaderSection>,
}

impl Profile {
    pub fn is_hidden(&self, col: Column) -> bool {
        self.hidden_cols.contains(&col)
    }

    pub fn width(&self, col: Column) -> Option<u16> {
        self.widths.get(&col).copied()
    }

    pub fn header_hidden(&self, section: HeaderSection) -> bool {
        self.hidden_headers.contains(&section)
    }

    /// Load a profile by name: a `<name>.conf` in the user config dir, then the
    /// system dir, then a built-in preset. Errors if none match.
    pub fn load(name: &str) -> Result<Profile> {
        for path in config_paths(name) {
            match std::fs::read_to_string(&path) {
                Ok(text) => {
                    let mut p = parse(&text)
                        .with_context(|| format!("parsing profile {}", path.display()))?;
                    p.name = Some(name.to_string());
                    return Ok(p);
                }
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
                Err(e) => {
                    return Err(e).with_context(|| format!("reading {}", path.display()));
                }
            }
        }

        if let Some(text) = builtin(name) {
            let mut p = parse(text).expect("built-in profile is valid");
            p.name = Some(name.to_string());
            return Ok(p);
        }

        bail!(
            "unknown profile '{name}': no {name}.conf in config dirs and no built-in \
             profile by that name (built-ins: narrow, wide, minimal)"
        )
    }
}

/// Candidate `<name>.conf` paths, most specific first.
fn config_paths(name: &str) -> Vec<PathBuf> {
    let file = format!("{name}.conf");
    let mut paths = Vec::new();

    let user_dir = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")));
    if let Some(dir) = user_dir {
        paths.push(dir.join("pg_activity").join(&file));
    }
    paths.push(PathBuf::from("/etc/pg_activity").join(&file));
    paths
}

fn builtin(name: &str) -> Option<&'static str> {
    match name {
        "narrow" => Some(NARROW),
        "wide" => Some(WIDE),
        "minimal" => Some(MINIMAL),
        _ => None,
    }
}

/// Non-essential columns hidden, keeping the view compact.
const NARROW: &str = "\
[database]
hidden = true
[user]
hidden = true
[client]
hidden = true
[cpu]
hidden = true
[mem]
hidden = true
";

/// Every column visible; the same as the default.
const WIDE: &str = "";

/// Narrow columns plus the instance and system header lines hidden.
const MINIMAL: &str = "\
[header.instance]
hidden = true
[header.system]
hidden = true
[header.workers]
hidden = true
[database]
hidden = true
[user]
hidden = true
[client]
hidden = true
[cpu]
hidden = true
[mem]
hidden = true
";

/// Parse the INI-ish profile format. Unknown sections/keys are an error so typos
/// surface instead of silently doing nothing.
fn parse(text: &str) -> Result<Profile> {
    #[derive(Clone, Copy)]
    enum Section {
        Column(Column),
        Header(HeaderSection),
    }

    let mut profile = Profile::default();
    let mut section: Option<Section> = None;

    for (i, raw) in text.lines().enumerate() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') || line.starts_with(';') {
            continue;
        }

        let lineno = i + 1;
        if let Some(inner) = line.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
            let name = inner.trim();
            section = Some(if let Some(col) = Column::from_key(name) {
                Section::Column(col)
            } else if let Some(hdr) = HeaderSection::from_key(name) {
                Section::Header(hdr)
            } else {
                bail!("line {lineno}: unknown section [{name}]");
            });
            continue;
        }

        let (key, value) = line
            .split_once('=')
            .with_context(|| format!("line {lineno}: expected 'key = value', got '{line}'"))?;
        let key = key.trim();
        let value = value.trim();
        let section = section
            .with_context(|| format!("line {lineno}: '{key}' outside of any [section]"))?;

        match (section, key) {
            (Section::Column(col), "hidden") => {
                if parse_bool(value).with_context(|| format!("line {lineno}"))? {
                    profile.hidden_cols.insert(col);
                }
            }
            (Section::Column(col), "width") => {
                let w: u16 = value
                    .parse()
                    .with_context(|| format!("line {lineno}: invalid width '{value}'"))?;
                profile.widths.insert(col, w);
            }
            (Section::Header(hdr), "hidden") => {
                if parse_bool(value).with_context(|| format!("line {lineno}"))? {
                    profile.hidden_headers.insert(hdr);
                }
            }
            (_, other) => bail!("line {lineno}: unknown key '{other}'"),
        }
    }

    Ok(profile)
}

fn parse_bool(v: &str) -> Result<bool> {
    match v.to_ascii_lowercase().as_str() {
        "true" | "yes" | "on" | "1" => Ok(true),
        "false" | "no" | "off" | "0" => Ok(false),
        other => bail!("invalid boolean '{other}'"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_shows_everything() {
        let p = Profile::default();
        assert!(!p.is_hidden(Column::Database));
        assert!(p.width(Column::Query).is_none());
        assert!(!p.header_hidden(HeaderSection::System));
    }

    #[test]
    fn parses_hidden_and_width() {
        let p = parse(
            "\
[database]
hidden = true
[query]
width = 40
[header.system]
hidden = yes
",
        )
        .unwrap();
        assert!(p.is_hidden(Column::Database));
        assert!(!p.is_hidden(Column::User));
        assert_eq!(p.width(Column::Query), Some(40));
        assert!(p.header_hidden(HeaderSection::System));
    }

    #[test]
    fn comments_and_blank_lines_ignored() {
        let p = parse(
            "\
# a comment
; another

[user]
hidden = true
",
        )
        .unwrap();
        assert!(p.is_hidden(Column::User));
    }

    #[test]
    fn unknown_section_is_error() {
        assert!(parse("[bogus]\nhidden = true\n").is_err());
    }

    #[test]
    fn unknown_key_is_error() {
        assert!(parse("[cpu]\ncolor = red\n").is_err());
    }

    #[test]
    fn key_without_section_is_error() {
        assert!(parse("hidden = true\n").is_err());
    }

    #[test]
    fn bad_bool_and_width_are_errors() {
        assert!(parse("[cpu]\nhidden = maybe\n").is_err());
        assert!(parse("[query]\nwidth = wide\n").is_err());
    }

    #[test]
    fn builtin_narrow_hides_expected_columns() {
        let p = Profile::load("narrow").unwrap();
        assert_eq!(p.name.as_deref(), Some("narrow"));
        for col in [
            Column::Database,
            Column::User,
            Column::Client,
            Column::Cpu,
            Column::Mem,
        ] {
            assert!(p.is_hidden(col), "{col:?} should be hidden");
        }
        assert!(!p.is_hidden(Column::Pid));
        assert!(!p.is_hidden(Column::Query));
    }

    #[test]
    fn builtin_wide_shows_everything() {
        let p = Profile::load("wide").unwrap();
        for col in Column::ALL {
            assert!(!p.is_hidden(col));
        }
    }

    #[test]
    fn builtin_minimal_hides_headers_and_columns() {
        let p = Profile::load("minimal").unwrap();
        assert!(p.header_hidden(HeaderSection::Instance));
        assert!(p.header_hidden(HeaderSection::System));
        assert!(p.is_hidden(Column::Database));
    }

    #[test]
    fn unknown_profile_name_errors() {
        assert!(Profile::load("does-not-exist-xyz").is_err());
    }
}
