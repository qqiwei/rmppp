//! `rmppp` — one command for the reMarkable Paper Pro toolbox.
//!
//! Verbs map to the two transports the tablet exposes:
//! `sh`/`push`/`wifi` use SSH and rsync; `list`/`upload`/`download` use the
//! USB web interface; `mkdir` writes xochitl folder objects over SSH; `books`
//! compares the device library with a local folder in a terminal UI.

mod books;
mod cli;
mod mkdir;
mod rmdoc;
mod sh;
mod web;

use cli::Command;
use std::process::ExitCode;

const USAGE: &str = "\
rmppp — reMarkable Paper Pro toolbox (SSH/rsync, USB web interface, folders)

USAGE:
    rmppp <COMMAND> [OPTIONS]

COMMANDS:
    sh        open an SSH session, or run one remote command
    push      rsync a local path to the tablet
    wifi      turn SSH over Wi-Fi on or off through USB
    list      list documents and folders (device root by default)
    upload    upload a PDF/EPUB file or a local directory
    download  export a document or a device folder
    mkdir     create a device folder (and its parents)
    books     compare the device library with a local folder (TUI)
    version   print the version
    help      print this text

SH:
    rmppp sh [--host HOST | --through usb|wifi|auto] [--scan[=all]] [--] COMMAND...
    No COMMAND opens an interactive session. --scan probes for tablets and
    prints them instead of connecting.

PUSH:
    rmppp push LOCAL REMOTE [--host HOST | --through ...] [--delete] [--dry-run]

WIFI:
    rmppp wifi --on|--off

LIST:
    rmppp list [DEVICE_PATH] [--json] [--recursive] [--sort FIELD]
    DEVICE_PATH is a device path or a GUID; the root is used when omitted.
    One level is listed by default; --recursive descends into collections.
    --sort modified|name|type|id sorts siblings; modified is newest first and
    the default. --json prints the raw listing; with --recursive it is the flat
    tree with a synthetic Path for scripts.

UPLOAD:
    rmppp upload LOCAL_PATH [DEVICE_DIR]
    DEVICE_DIR is a device path (or GUID) and defaults to the root. A local
    directory is uploaded recursively; missing device folders are created.

DOWNLOAD:
    rmppp download DEVICE_PATH [LOCAL_PATH] [--format pdf|rmdoc]
    LOCAL_PATH defaults to the current directory and the visible name; a
    device directory is downloaded recursively.

MKDIR:
    rmppp mkdir DEVICE_PATH [--dry-run]

BOOKS:
    rmppp books [LOCAL_ROOT] [--host HOST] [--device PATH] [--indent N]
                [--cache-ttl SECS]
    LOCAL_ROOT defaults to $RMPPP_BOOKS_ROOT (or $BOOKS_ROOT). --device limits
    the device side to a folder; --indent sets the width of one tree level
    (default 1, 0 flattens). --cache-ttl keeps an expanded folder fresh for
    that many seconds (default 30, 0 disables). PDF/EPUB rows pair, and a
    local EPUB pairs with the device's converted PDF. A document with device
    ink is compared by its rmdoc bundle (X.rmdoc) instead of PDF sizes. Keys:
    ←/→ switch panes, ctrl+←/→ copy the selected file, ↑/↓ move, enter folds,
    ctrl+d twice deletes, r clears the cache, q quits.

DEVICE PATHS:
    Paths are case-sensitive and separated by `/` (for example
    `_books_epub/2026`). A UUID-shaped argument is treated as a device ID.
    A bare name works only when it is unambiguous.

ENVIRONMENT:
    RMPPP_PASS          SSH password for the askpass helper
    RMPPP_PASS_FILE     password file (default ~/.config/rmppp/ssh.pass)
    RMPPP_TRUST_LAN     1 = trust LAN-scanned hosts without asking
    RMPPP_BOOKS_ROOT    default LOCAL_ROOT for `rmppp books`
";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let cli = match cli::parse(&args) {
        Ok(cli) => cli,
        Err(err) => {
            eprintln!("rmppp: {err}");
            eprintln!("try `rmppp help`");
            return ExitCode::from(2);
        }
    };
    match execute(cli.command) {
        Ok(code) => ExitCode::from(code.clamp(0, 255) as u8),
        Err(err) => {
            eprintln!("rmppp: {err}");
            ExitCode::FAILURE
        }
    }
}

fn execute(command: Command) -> Result<i32, String> {
    match command {
        Command::Help => {
            print!("{USAGE}");
            Ok(0)
        }
        Command::Version => {
            println!("rmppp {}", env!("CARGO_PKG_VERSION"));
            Ok(0)
        }
        Command::Sh {
            mode,
            host,
            scan,
            command,
        } => {
            if let Some(all) = scan {
                sh::scan(all, mode)?;
                Ok(0)
            } else {
                sh::run_ssh(mode, host, command)
            }
        }
        Command::Push {
            mode,
            host,
            source,
            destination,
            delete,
            dry_run,
        } => sh::run_push(mode, host, source, destination, delete, dry_run),
        Command::Wifi { action } => {
            sh::wifi(action)?;
            Ok(0)
        }
        Command::List {
            target,
            host,
            json,
            recursive,
            sort,
        } => {
            web::list(target.as_deref(), &host, json, recursive, sort)?;
            Ok(0)
        }
        Command::Upload {
            local,
            target,
            host,
        } => {
            web::upload(&local, target.as_deref(), &host)?;
            Ok(0)
        }
        Command::Download {
            target,
            local,
            format,
            host,
        } => {
            web::download(&target, local.as_deref(), format, &host)?;
            Ok(0)
        }
        Command::Mkdir {
            target,
            host,
            dry_run,
        } => {
            web::mkdir(&target, host.as_deref(), dry_run)?;
            Ok(0)
        }
        Command::Books {
            root,
            host,
            device,
            indent,
            cache_ttl,
        } => {
            books::run(books::Options {
                root,
                host,
                device,
                indent,
                cache_ttl,
            })?;
            Ok(0)
        }
    }
}
