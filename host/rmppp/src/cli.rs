//! Top-level grammar for `rmppp`.
//!
//! The first argument is a verb (`sh`, `push`, `wifi`, `list`, `upload`,
//! `download`, `mkdir`, `books`, `version`, `help`). Options after the verb
//! keep the `--` prefix.

use crate::sh::{ssh, Mode, WifiAction};
use std::env;
use std::path::PathBuf;

pub const DEFAULT_HOST: &str = "http://10.11.99.1";
/// Seconds a loaded folder stays fresh in `rmppp books` unless overridden.
pub const DEFAULT_BOOKS_TTL: u64 = 30;
/// Local book library used when neither the argument nor the environment sets one.
pub const BOOKS_ROOT_ENV: &str = "RMPPP_BOOKS_ROOT";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sort {
    Modified,
    Name,
    Type,
    Id,
}

impl Sort {
    pub fn parse(value: &str) -> Result<Self, String> {
        match value {
            "modified" => Ok(Self::Modified),
            "name" => Ok(Self::Name),
            "type" => Ok(Self::Type),
            "id" => Ok(Self::Id),
            other => Err(format!(
                "unknown --sort {other:?} (expected modified, name, type or id)"
            )),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    Pdf,
    Rmdoc,
}

impl Format {
    pub fn parse(value: &str) -> Result<Self, String> {
        match value {
            "pdf" => Ok(Self::Pdf),
            "rmdoc" => Ok(Self::Rmdoc),
            other => Err(format!(
                "unknown --format {other:?} (expected pdf or rmdoc)"
            )),
        }
    }

    pub fn endpoint(self) -> &'static str {
        match self {
            Self::Pdf => "pdf",
            Self::Rmdoc => "rmdoc",
        }
    }

    pub fn extension(self) -> &'static str {
        match self {
            Self::Pdf => "pdf",
            Self::Rmdoc => "rmdoc",
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum Command {
    Sh {
        mode: Mode,
        host: Option<String>,
        scan: Option<bool>,
        command: Option<String>,
    },
    Push {
        mode: Mode,
        host: Option<String>,
        source: PathBuf,
        destination: String,
        delete: bool,
        dry_run: bool,
    },
    Wifi {
        action: WifiAction,
    },
    List {
        target: Option<String>,
        host: String,
        json: bool,
        recursive: bool,
        sort: Sort,
    },
    Upload {
        local: PathBuf,
        target: Option<String>,
        host: String,
    },
    Download {
        target: String,
        local: Option<PathBuf>,
        format: Format,
        host: String,
    },
    Mkdir {
        target: String,
        host: Option<String>,
        dry_run: bool,
    },
    Books {
        root: PathBuf,
        host: String,
        device: Option<String>,
        indent: usize,
        cache_ttl: u64,
    },
    Help,
    Version,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Cli {
    pub command: Command,
}

pub fn parse(args: &[String]) -> Result<Cli, String> {
    if args.is_empty() {
        return Err("missing command; try `rmppp help`".to_owned());
    }
    let verb = args[0].as_str();
    let rest = &args[1..];

    let command = match verb {
        "help" | "--help" | "-h" => Command::Help,
        "version" | "--version" | "-V" => Command::Version,
        "sh" => parse_sh(rest)?,
        "push" => parse_push(rest)?,
        "wifi" => parse_wifi(rest)?,
        "list" => parse_list(rest)?,
        "upload" => parse_upload(rest)?,
        "download" => parse_download(rest)?,
        "mkdir" => parse_mkdir(rest)?,
        "books" => parse_books(rest)?,
        other => {
            return Err(format!(
                "unknown command {other:?} (expected sh, push, wifi, list, upload, \
                 download, mkdir, books, version or help)"
            ))
        }
    };
    Ok(Cli { command })
}

fn parse_sh(args: &[String]) -> Result<Command, String> {
    let mut mode = None;
    let mut host = None;
    let mut scan: Option<bool> = None;
    let mut parts: Vec<String> = Vec::new();
    let mut only_positional = false;

    let mut i = 0;
    while i < args.len() {
        let arg = args[i].as_str();
        if only_positional {
            parts.push(arg.to_owned());
            i += 1;
            continue;
        }
        if arg == "--" {
            only_positional = true;
            i += 1;
            continue;
        }
        // `rmppp sh uname -a`: after the first command word, the rest is the
        // remote command, including words that start with '-'.
        if !parts.is_empty() {
            parts.push(arg.to_owned());
            i += 1;
            continue;
        }
        let (flag, inline) = split_flag(arg);
        match flag {
            "--help" => return Ok(Command::Help),
            "--host" => host = Some(value(args, &mut i, inline, "--host")?.to_owned()),
            "--through" => {
                mode = Some(ssh::parse_through(value(
                    args,
                    &mut i,
                    inline,
                    "--through",
                )?)?)
            }
            "--scan" => {
                let value = match inline {
                    Some(value) => Some(value),
                    None => match args.get(i + 1) {
                        Some(next) if next == "rmppp" || next == "all" => {
                            i += 1;
                            Some(args[i].as_str())
                        }
                        _ => None,
                    },
                };
                scan = Some(match value {
                    None | Some("rmppp") => false,
                    Some("all") => true,
                    Some(other) => {
                        return Err(format!(
                            "unknown --scan value {other:?} (expected rmppp or all)"
                        ))
                    }
                });
            }
            flag if flag.starts_with('-') => return Err(format!("unknown flag {arg:?}")),
            _ => parts.push(arg.to_owned()),
        }
        i += 1;
    }

    if mode.is_some() && host.is_some() {
        return Err("--through and --host are alternatives: keep one".to_owned());
    }
    if scan.is_some() && !parts.is_empty() {
        return Err("--scan takes no remote command".to_owned());
    }
    let command = if parts.is_empty() {
        None
    } else {
        Some(parts.join(" "))
    };
    Ok(Command::Sh {
        mode: mode.unwrap_or(Mode::Auto),
        host,
        scan,
        command,
    })
}

fn parse_push(args: &[String]) -> Result<Command, String> {
    let mut mode = None;
    let mut host = None;
    let mut delete = false;
    let mut dry_run = false;
    let mut positionals: Vec<String> = Vec::new();
    let mut only_positional = false;

    let mut i = 0;
    while i < args.len() {
        let arg = args[i].as_str();
        if only_positional {
            positionals.push(arg.to_owned());
            i += 1;
            continue;
        }
        if arg == "--" {
            only_positional = true;
            i += 1;
            continue;
        }
        let (flag, inline) = split_flag(arg);
        match flag {
            "--help" => return Ok(Command::Help),
            "--host" => host = Some(value(args, &mut i, inline, "--host")?.to_owned()),
            "--through" => {
                mode = Some(ssh::parse_through(value(
                    args,
                    &mut i,
                    inline,
                    "--through",
                )?)?)
            }
            "--delete" => {
                no_value(arg, inline)?;
                delete = true;
            }
            "--dry-run" => {
                no_value(arg, inline)?;
                dry_run = true;
            }
            flag if flag.starts_with('-') => return Err(format!("unknown flag {arg:?}")),
            _ => positionals.push(arg.to_owned()),
        }
        i += 1;
    }

    if mode.is_some() && host.is_some() {
        return Err("--through and --host are alternatives: keep one".to_owned());
    }
    if positionals.len() != 2 {
        return Err(
            "push needs a local path and a remote directory: rmppp push LOCAL REMOTE".to_owned(),
        );
    }
    Ok(Command::Push {
        mode: mode.unwrap_or(Mode::Auto),
        host,
        source: PathBuf::from(&positionals[0]),
        destination: positionals[1].clone(),
        delete,
        dry_run,
    })
}

fn parse_wifi(args: &[String]) -> Result<Command, String> {
    if args.len() != 1 {
        return Err("wifi needs --on or --off: rmppp wifi --on|--off".to_owned());
    }
    let action = match args[0].as_str() {
        "--on" | "on" => WifiAction::On,
        "--off" | "off" => WifiAction::Off,
        "--help" => return Ok(Command::Help),
        other => {
            return Err(format!(
                "unknown wifi action {other:?} (expected --on or --off)"
            ))
        }
    };
    Ok(Command::Wifi { action })
}

fn parse_list(args: &[String]) -> Result<Command, String> {
    let mut host = DEFAULT_HOST.to_owned();
    let mut json = false;
    let mut recursive = false;
    let mut sort = Sort::Modified;
    let mut positionals = Vec::new();
    let mut only_positional = false;

    let mut i = 0;
    while i < args.len() {
        let arg = args[i].as_str();
        if only_positional {
            positionals.push(arg.to_owned());
            i += 1;
            continue;
        }
        if arg == "--" {
            only_positional = true;
            i += 1;
            continue;
        }
        let (flag, inline) = split_flag(arg);
        match flag {
            "--help" => return Ok(Command::Help),
            "--host" => host = value(args, &mut i, inline, "--host")?.to_owned(),
            "--json" => {
                no_value(arg, inline)?;
                json = true;
            }
            "--recursive" => {
                no_value(arg, inline)?;
                recursive = true;
            }
            "--sort" => sort = Sort::parse(value(args, &mut i, inline, "--sort")?)?,
            flag if flag.starts_with('-') => return Err(format!("unknown flag {arg:?}")),
            _ => positionals.push(arg.to_owned()),
        }
        i += 1;
    }
    if positionals.len() > 1 {
        return Err(format!(
            "list takes one device path or GUID, got {:?}",
            positionals
        ));
    }
    let target = positionals.into_iter().next();
    Ok(Command::List {
        target,
        host: normalize_web_host(&host),
        json,
        recursive,
        sort,
    })
}

fn parse_upload(args: &[String]) -> Result<Command, String> {
    let mut host = DEFAULT_HOST.to_owned();
    let mut positionals = Vec::new();
    let mut only_positional = false;

    let mut i = 0;
    while i < args.len() {
        let arg = args[i].as_str();
        if only_positional {
            positionals.push(arg.to_owned());
            i += 1;
            continue;
        }
        if arg == "--" {
            only_positional = true;
            i += 1;
            continue;
        }
        let (flag, inline) = split_flag(arg);
        match flag {
            "--help" => return Ok(Command::Help),
            "--host" => host = value(args, &mut i, inline, "--host")?.to_owned(),
            flag if flag.starts_with('-') => return Err(format!("unknown flag {arg:?}")),
            _ => positionals.push(arg.to_owned()),
        }
        i += 1;
    }
    if positionals.is_empty() || positionals.len() > 2 {
        return Err(
            "upload needs a local path and optional device directory: rmppp upload LOCAL [DEVICE_DIR]"
                .to_owned(),
        );
    }
    let local = PathBuf::from(&positionals[0]);
    let target = positionals.get(1).cloned();
    Ok(Command::Upload {
        local,
        target,
        host: normalize_web_host(&host),
    })
}

fn parse_download(args: &[String]) -> Result<Command, String> {
    let mut host = DEFAULT_HOST.to_owned();
    let mut format = None;
    let mut positionals = Vec::new();
    let mut only_positional = false;

    let mut i = 0;
    while i < args.len() {
        let arg = args[i].as_str();
        if only_positional {
            positionals.push(arg.to_owned());
            i += 1;
            continue;
        }
        if arg == "--" {
            only_positional = true;
            i += 1;
            continue;
        }
        let (flag, inline) = split_flag(arg);
        match flag {
            "--help" => return Ok(Command::Help),
            "--host" => host = value(args, &mut i, inline, "--host")?.to_owned(),
            "--format" => format = Some(Format::parse(value(args, &mut i, inline, "--format")?)?),
            flag if flag.starts_with('-') => return Err(format!("unknown flag {arg:?}")),
            _ => positionals.push(arg.to_owned()),
        }
        i += 1;
    }
    if positionals.is_empty() || positionals.len() > 2 {
        return Err(
            "download needs a device path and optional local path: rmppp download DEVICE_PATH [LOCAL_PATH]"
                .to_owned(),
        );
    }
    Ok(Command::Download {
        target: positionals[0].clone(),
        local: positionals.get(1).map(PathBuf::from),
        format: format.unwrap_or(Format::Pdf),
        host: normalize_web_host(&host),
    })
}

fn parse_mkdir(args: &[String]) -> Result<Command, String> {
    let mut host = None;
    let mut dry_run = false;
    let mut positionals = Vec::new();
    let mut only_positional = false;

    let mut i = 0;
    while i < args.len() {
        let arg = args[i].as_str();
        if only_positional {
            positionals.push(arg.to_owned());
            i += 1;
            continue;
        }
        if arg == "--" {
            only_positional = true;
            i += 1;
            continue;
        }
        let (flag, inline) = split_flag(arg);
        match flag {
            "--help" => return Ok(Command::Help),
            "--host" => host = Some(value(args, &mut i, inline, "--host")?.to_owned()),
            "--dry-run" => {
                no_value(arg, inline)?;
                dry_run = true;
            }
            flag if flag.starts_with('-') => return Err(format!("unknown flag {arg:?}")),
            _ => positionals.push(arg.to_owned()),
        }
        i += 1;
    }
    if positionals.len() != 1 {
        return Err("mkdir needs one device path: rmppp mkdir DEVICE_PATH".to_owned());
    }
    Ok(Command::Mkdir {
        target: positionals.remove(0),
        host,
        dry_run,
    })
}

fn parse_books(args: &[String]) -> Result<Command, String> {
    let mut host = DEFAULT_HOST.to_owned();
    let mut device = None;
    let mut indent = 1usize;
    let mut cache_ttl = DEFAULT_BOOKS_TTL;
    let mut positionals = Vec::new();
    let mut only_positional = false;

    let mut i = 0;
    while i < args.len() {
        let arg = args[i].as_str();
        if only_positional {
            positionals.push(arg.to_owned());
            i += 1;
            continue;
        }
        if arg == "--" {
            only_positional = true;
            i += 1;
            continue;
        }
        let (flag, inline) = split_flag(arg);
        match flag {
            "--help" => return Ok(Command::Help),
            "--host" => host = value(args, &mut i, inline, "--host")?.to_owned(),
            "--device" => {
                let path = normalize_target(value(args, &mut i, inline, "--device")?);
                if path.is_empty() {
                    return Err("--device must be a folder below the root".to_owned());
                }
                device = Some(path);
            }
            "--indent" => {
                let raw = value(args, &mut i, inline, "--indent")?;
                indent = raw
                    .parse::<usize>()
                    .ok()
                    .filter(|width| *width <= 8)
                    .ok_or_else(|| format!("--indent expects a number from 0 to 8, got {raw:?}"))?;
            }
            "--cache-ttl" => {
                let raw = value(args, &mut i, inline, "--cache-ttl")?;
                cache_ttl = raw
                    .parse::<u64>()
                    .map_err(|_| format!("--cache-ttl expects a number of seconds, got {raw:?}"))?;
            }
            flag if flag.starts_with('-') => return Err(format!("unknown flag {arg:?}")),
            _ => positionals.push(arg.to_owned()),
        }
        i += 1;
    }

    if positionals.len() > 1 {
        return Err(format!("books takes one local root, got {:?}", positionals));
    }
    let root = positionals
        .pop()
        .or_else(|| {
            env::var(BOOKS_ROOT_ENV)
                .ok()
                .filter(|value| !value.trim().is_empty())
        })
        .or_else(|| {
            env::var("BOOKS_ROOT")
                .ok()
                .filter(|value| !value.trim().is_empty())
        })
        .ok_or_else(|| {
            format!("books needs a local root: rmppp books LOCAL_ROOT (or set {BOOKS_ROOT_ENV})")
        })?;
    Ok(Command::Books {
        root: expand_tilde(&root),
        host: normalize_web_host(&host),
        device,
        indent,
        cache_ttl,
    })
}

/// Expand a leading `~` (a shell normally does this; an environment value or
/// an argument read from a config file may not have been expanded).
fn expand_tilde(path: &str) -> PathBuf {
    if path == "~" {
        if let Some(home) = env::var_os("HOME") {
            return PathBuf::from(home);
        }
    }
    if let Some(rest) = path.strip_prefix("~/") {
        if let Some(home) = env::var_os("HOME") {
            return PathBuf::from(home).join(rest);
        }
    }
    PathBuf::from(path)
}

fn normalize_target(target: &str) -> String {
    target
        .trim()
        .split('/')
        .filter(|part| !part.is_empty() && *part != ".")
        .collect::<Vec<_>>()
        .join("/")
}

fn normalize_web_host(host: &str) -> String {
    if host.starts_with("http://") || host.starts_with("https://") {
        host.to_owned()
    } else {
        format!("http://{host}")
    }
}

/// Strip `http(s)://` and any path/port so a web host can be used for SSH.
pub fn ssh_host_from(web_host: &str) -> String {
    let without_scheme = web_host
        .trim()
        .split_once("://")
        .map(|(_, rest)| rest)
        .unwrap_or(web_host);
    without_scheme
        .split('/')
        .next()
        .unwrap_or(without_scheme)
        .rsplit_once(':')
        .filter(|(_, port)| port.chars().all(|c| c.is_ascii_digit()))
        .map(|(host, _)| host)
        .unwrap_or(without_scheme)
        .to_owned()
}

fn split_flag(arg: &str) -> (&str, Option<&str>) {
    match arg.split_once('=') {
        Some((flag, value)) => (flag, Some(value)),
        None => (arg, None),
    }
}

fn no_value(arg: &str, inline: Option<&str>) -> Result<(), String> {
    match inline {
        Some(_) => Err(format!("{arg:?} does not take a value")),
        None => Ok(()),
    }
}

fn value<'a>(
    args: &'a [String],
    i: &mut usize,
    inline: Option<&'a str>,
    flag: &str,
) -> Result<&'a str, String> {
    match inline {
        Some(value) => Ok(value),
        None => {
            *i += 1;
            args.get(*i)
                .map(String::as_str)
                .ok_or_else(|| format!("{flag} needs a value"))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(items: &[&str]) -> Vec<String> {
        items.iter().map(|s| (*s).to_owned()).collect()
    }

    fn parse_args(items: &[&str]) -> Result<Cli, String> {
        super::parse(&args(items))
    }

    #[test]
    fn sh_defaults_to_auto_and_interactive() {
        let cli = parse_args(&["sh"]).unwrap();
        assert_eq!(
            cli.command,
            Command::Sh {
                mode: Mode::Auto,
                host: None,
                scan: None,
                command: None,
            }
        );
    }

    #[test]
    fn sh_joins_positional_commands_and_parses_host() {
        let cli = parse_args(&["sh", "--host", "192.0.2.2", "uname", "-a"]).unwrap();
        match cli.command {
            Command::Sh { host, command, .. } => {
                assert_eq!(host.as_deref(), Some("192.0.2.2"));
                assert_eq!(command.as_deref(), Some("uname -a"));
            }
            other => panic!("expected sh, got {other:?}"),
        }
    }

    #[test]
    fn sh_scan_is_a_suboption() {
        assert_eq!(
            parse_args(&["sh", "--scan"]).unwrap().command,
            Command::Sh {
                mode: Mode::Auto,
                host: None,
                scan: Some(false),
                command: None,
            }
        );
        assert_eq!(
            parse_args(&["sh", "--scan=all"]).unwrap().command,
            Command::Sh {
                mode: Mode::Auto,
                host: None,
                scan: Some(true),
                command: None,
            }
        );
        assert!(parse_args(&["sh", "--scan", "uname"]).is_err());
    }

    #[test]
    fn push_takes_paths_and_modifiers() {
        let cli =
            parse_args(&["push", "./app/", "/home/root/app/", "--delete", "--dry-run"]).unwrap();
        assert_eq!(
            cli.command,
            Command::Push {
                mode: Mode::Auto,
                host: None,
                source: PathBuf::from("./app/"),
                destination: "/home/root/app/".to_owned(),
                delete: true,
                dry_run: true,
            }
        );
    }

    #[test]
    fn push_requires_two_paths() {
        assert!(parse_args(&["push", "./app/"]).is_err());
        assert!(parse_args(&["push"]).is_err());
    }

    #[test]
    fn wifi_accepts_on_and_off() {
        assert_eq!(
            parse_args(&["wifi", "--on"]).unwrap().command,
            Command::Wifi {
                action: WifiAction::On
            }
        );
        assert_eq!(
            parse_args(&["wifi", "off"]).unwrap().command,
            Command::Wifi {
                action: WifiAction::Off
            }
        );
        assert!(parse_args(&["wifi"]).is_err());
        assert!(parse_args(&["wifi", "--maybe"]).is_err());
    }

    #[test]
    fn list_defaults_to_root_and_takes_a_positional_path() {
        assert_eq!(
            parse_args(&["list"]).unwrap().command,
            Command::List {
                target: None,
                host: DEFAULT_HOST.to_owned(),
                json: false,
                recursive: false,
                sort: Sort::Modified,
            }
        );
        assert_eq!(
            parse_args(&["list", "_books_epub"]).unwrap().command,
            Command::List {
                target: Some("_books_epub".to_owned()),
                host: DEFAULT_HOST.to_owned(),
                json: false,
                recursive: false,
                sort: Sort::Modified,
            }
        );
        assert!(parse_args(&["list", "a", "b"]).is_err());
    }

    #[test]
    fn list_recursive_is_opt_in() {
        assert_eq!(
            parse_args(&["list", "--recursive"]).unwrap().command,
            Command::List {
                target: None,
                host: DEFAULT_HOST.to_owned(),
                json: false,
                recursive: true,
                sort: Sort::Modified,
            }
        );
        assert_eq!(
            parse_args(&["list", "--json", "--recursive"])
                .unwrap()
                .command,
            Command::List {
                target: None,
                host: DEFAULT_HOST.to_owned(),
                json: true,
                recursive: true,
                sort: Sort::Modified,
            }
        );
    }

    #[test]
    fn list_sort_defaults_to_modified_and_accepts_fields() {
        let cli = parse_args(&["list", "--sort", "name"]).unwrap();
        match cli.command {
            Command::List { sort, .. } => assert_eq!(sort, Sort::Name),
            other => panic!("expected list, got {other:?}"),
        }
        assert_eq!(
            parse_args(&["list", "--sort=id"]).unwrap().command,
            Command::List {
                target: None,
                host: DEFAULT_HOST.to_owned(),
                json: false,
                recursive: false,
                sort: Sort::Id,
            }
        );
        assert!(parse_args(&["list", "--sort=size"]).is_err());
    }

    #[test]
    fn upload_and_download_defaults() {
        let cli = parse_args(&["upload", "book.pdf"]).unwrap();
        assert_eq!(
            cli.command,
            Command::Upload {
                local: PathBuf::from("book.pdf"),
                target: None,
                host: DEFAULT_HOST.to_owned(),
            }
        );
        let cli = parse_args(&["upload", "book.pdf", "Books", "--host", "192.0.2.50"]).unwrap();
        match cli.command {
            Command::Upload { target, host, .. } => {
                assert_eq!(target.as_deref(), Some("Books"));
                assert_eq!(host, "http://192.0.2.50");
            }
            other => panic!("expected upload, got {other:?}"),
        }

        let cli = parse_args(&["download", DOC_ID]).unwrap();
        match cli.command {
            Command::Download {
                target,
                local,
                format,
                host,
            } => {
                assert_eq!(target, DOC_ID);
                assert_eq!(local, None);
                assert_eq!(format, Format::Pdf);
                assert_eq!(host, DEFAULT_HOST);
            }
            other => panic!("expected download, got {other:?}"),
        }
    }

    #[test]
    fn download_accepts_local_path_and_format() {
        let cli =
            parse_args(&["download", "Books/七杀简史", "out.pdf", "--format", "rmdoc"]).unwrap();
        match cli.command {
            Command::Download {
                target,
                local,
                format,
                ..
            } => {
                assert_eq!(target, "Books/七杀简史");
                assert_eq!(local, Some(PathBuf::from("out.pdf")));
                assert_eq!(format, Format::Rmdoc);
            }
            other => panic!("expected download, got {other:?}"),
        }
    }

    #[test]
    fn mkdir_takes_one_path_and_dry_run() {
        let cli = parse_args(&["mkdir", "Books/子目录", "--dry-run"]).unwrap();
        assert_eq!(
            cli.command,
            Command::Mkdir {
                target: "Books/子目录".to_owned(),
                host: None,
                dry_run: true,
            }
        );
        assert!(parse_args(&["mkdir"]).is_err());
    }

    #[test]
    fn books_takes_a_local_root_and_view_options() {
        let cli = parse_args(&[
            "books",
            "/tmp/library",
            "--device",
            "/_books_epub/",
            "--indent",
            "3",
            "--cache-ttl",
            "5",
            "--host",
            "192.0.2.50",
        ])
        .unwrap();
        assert_eq!(
            cli.command,
            Command::Books {
                root: PathBuf::from("/tmp/library"),
                host: "http://192.0.2.50".to_owned(),
                device: Some("_books_epub".to_owned()),
                indent: 3,
                cache_ttl: 5,
            }
        );
    }

    #[test]
    fn books_defaults_and_limits() {
        let cli = parse_args(&["books", "~/Books"]).unwrap();
        match cli.command {
            Command::Books {
                indent,
                cache_ttl,
                device,
                ..
            } => {
                assert_eq!(indent, 1);
                assert_eq!(cache_ttl, DEFAULT_BOOKS_TTL);
                assert_eq!(device, None);
            }
            other => panic!("expected books, got {other:?}"),
        }
        assert_eq!(
            expand_tilde("~"),
            PathBuf::from(env::var_os("HOME").unwrap())
        );
        assert!(parse_args(&["books", "a", "b"]).is_err());
        assert!(parse_args(&["books", "a", "--indent", "9"]).is_err());
        assert!(parse_args(&["books", "a", "--cache-ttl", "soon"]).is_err());
    }

    #[test]
    fn web_host_normalization_and_ssh_host_extraction() {
        assert_eq!(normalize_web_host("10.11.99.1"), "http://10.11.99.1");
        assert_eq!(
            normalize_web_host("https://tablet:8443"),
            "https://tablet:8443"
        );
        assert_eq!(ssh_host_from("http://10.11.99.1"), "10.11.99.1");
        assert_eq!(ssh_host_from("https://tablet:8443/x"), "tablet");
    }

    const DOC_ID: &str = "0f386ed6-709b-4375-90e4-521e1857ec96";
}
