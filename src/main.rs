mod db;
mod id;
mod picker;
mod search;
mod shell;
mod timeago;
mod tui;

use anyhow::{Context, Result};
use clap::{Parser, Subcommand, ValueEnum};
use db::{Db, Start};
use picker::{Options, Outcome, Picker};
use std::io::{Read, Write};
use std::process::ExitCode;

/// Shell history for Ctrl-R and arrow-up: one local SQLite file, no network.
///
/// Set it up with `eval "$(ctrlrsearch init zsh)"` in ~/.zshrc. The history
/// is $CTRLRSEARCH_DB, by default ~/.local/share/ctrlrsearch/history.db.
#[derive(Parser)]
#[command(version)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Print the shell integration, for: eval "$(ctrlrsearch init zsh)"
    Init {
        shell: Shell,
        /// Leave Ctrl-R as it is
        #[arg(long)]
        no_ctrl_r: bool,
        /// Leave arrow-up as it is
        #[arg(long)]
        no_up: bool,
    },
    /// Pick a command from the history; what Ctrl-R and arrow-up run
    ///
    /// Draws on the terminal, below the cursor's line, and starts with
    /// $CTRLRSEARCH_QUERY as the query. Keys: Enter runs the
    /// selection, Tab puts it on the prompt, Esc leaves; Ctrl-R switches
    /// between all history, this directory and this session; Ctrl-X, twice,
    /// deletes the selected command from the history.
    Search {
        /// Opened with arrow-up: this session's commands first
        #[arg(long)]
        up: bool,
        /// Write the choice to this file descriptor, as "run" or "edit", a
        /// line break, and the command. Without it, the command is printed
        /// on the terminal
        #[arg(long, value_name = "FD")]
        result_fd: Option<u32>,
    },
    /// Record a command that is about to run, read from standard input;
    /// prints the entry's id
    #[command(hide = true)]
    Start,
    /// Record that a command finished
    #[command(hide = true)]
    End {
        #[arg(long, allow_negative_numbers = true)]
        exit: i64,
        #[arg(last = true, required = true)]
        id: String,
    },
}

#[derive(Clone, Copy, ValueEnum)]
enum Shell {
    Zsh,
}

fn main() -> ExitCode {
    match run(Cli::parse().command) {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("ctrlrsearch: {err:#}");
            ExitCode::FAILURE
        }
    }
}

fn run(command: Command) -> Result<()> {
    match command {
        Command::Init {
            shell: Shell::Zsh,
            no_ctrl_r,
            no_up,
        } => {
            print!(
                "{}",
                shell::zsh(shell::Bindings {
                    ctrl_r: !no_ctrl_r,
                    up: !no_up,
                })
            );
        }
        Command::Start => {
            // Not an argument, which others can see. Read as bytes: a command
            // line need not be valid UTF-8, and has to be recorded all the same.
            let mut line = Vec::new();
            std::io::stdin()
                .read_to_end(&mut line)
                .context("cannot read the command line")?;
            let command = String::from_utf8_lossy(&line);
            if command.trim().is_empty() {
                return Ok(());
            }
            let id = open()?.start(&Start {
                command: &command,
                cwd: &cwd(),
                session: &session(),
                hostname: &hostname(),
                timestamp: db::now(),
            })?;
            println!("{id}");
        }
        Command::End { exit, id } => {
            // The history can be gone by now: `rm -rf` of it was the command.
            if let Some(db) = Db::open_existing(&db::default_path()?)? {
                db.end(&id, exit, db::now())?;
            }
        }
        Command::Search { up, result_fd } => {
            // From the environment, for the reason `start` reads its input.
            let query = std::env::var_os("CTRLRSEARCH_QUERY").unwrap_or_default();
            search(up, result_fd, query.to_string_lossy().into_owned())?;
        }
    }
    Ok(())
}

fn search(up: bool, result_fd: Option<u32>, query: String) -> Result<()> {
    // Opened before the picker draws anything: a wrong fd is an error to
    // report, not a choice to lose.
    let mut result = match result_fd {
        Some(fd) => Some(
            std::fs::File::options()
                .write(true)
                .open(format!("/dev/fd/{fd}"))
                .with_context(|| format!("cannot write to file descriptor {fd}"))?,
        ),
        None => None,
    };
    // Before the history is loaded, which takes a moment: keys pressed in
    // the meantime must arrive as typed.
    let raw = tui::Raw::enter()?;
    let db = open()?;
    let mut picker = Picker::new(
        db.history(&cwd(), &session())?,
        Options {
            up,
            query,
            now: db::now(),
        },
    );
    let outcome = tui::run(&raw, &mut picker, height(), |command| {
        db.forget(command).map(|_| ())
    })?;
    drop(raw);
    let (verb, command) = match outcome {
        Outcome::Run(command) => ("run", command),
        Outcome::Edit(command) => ("edit", command),
        Outcome::Cancel => return Ok(()),
    };
    match &mut result {
        Some(file) => write!(file, "{verb}\n{command}")?,
        None => println!("{command}"),
    }
    Ok(())
}

/// The history at $CTRLRSEARCH_DB or its default path, created on first use.
fn open() -> Result<Db> {
    Db::open(&db::default_path()?)
}

/// Lines the picker takes: `$CTRLRSEARCH_HEIGHT`, 20 unless set.
fn height() -> u16 {
    std::env::var("CTRLRSEARCH_HEIGHT")
        .ok()
        .and_then(|h| h.parse().ok())
        .unwrap_or(20)
}

/// The shell's idea of where it is: `$PWD` keeps the symlinks a user cd'ed
/// through, and is the path the prompt shows.
fn cwd() -> String {
    std::env::var("PWD")
        .ok()
        .filter(|pwd| pwd.starts_with('/'))
        .or_else(|| {
            std::env::current_dir()
                .ok()
                .map(|dir| dir.to_string_lossy().into_owned())
        })
        .unwrap_or_default()
}

/// Set by the shell integration; without it nothing counts as "this session".
fn session() -> String {
    std::env::var("CTRLRSEARCH_SESSION").unwrap_or_default()
}

/// `host:user`.
fn hostname() -> String {
    let user = std::env::var("USER")
        .or_else(|_| std::env::var("LOGNAME"))
        .unwrap_or_default();
    format!("{}:{user}", gethostname::gethostname().to_string_lossy())
}
