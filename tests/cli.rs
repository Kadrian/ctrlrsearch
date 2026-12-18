//! The binary as the shell integration calls it.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

/// The history file as the `sqlite3` crate sees it, to check what the binary
/// wrote without going through the binary again.
fn rows(db: &Path) -> Vec<(String, i64, i64, String, String, String)> {
    let conn = rusqlite::Connection::open(db).unwrap();
    conn.prepare(
        "SELECT command, exit, duration, cwd, session, hostname FROM history ORDER BY timestamp",
    )
    .unwrap()
    .query_map([], |r| {
        Ok((
            r.get(0)?,
            r.get(1)?,
            r.get(2)?,
            r.get(3)?,
            r.get(4)?,
            r.get(5)?,
        ))
    })
    .unwrap()
    .collect::<rusqlite::Result<_>>()
    .unwrap()
}

struct Sandbox {
    dir: tempfile::TempDir,
}

impl Sandbox {
    fn new() -> Self {
        Sandbox {
            dir: tempfile::tempdir().unwrap(),
        }
    }

    fn path(&self) -> PathBuf {
        self.dir.path().canonicalize().unwrap()
    }

    fn db(&self) -> PathBuf {
        self.path().join("home/.local/share/ctrlrsearch/history.db")
    }

    /// `ctrlrsearch` with nothing of the real environment: its own home, no
    /// session unless given.
    fn command(&self) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_ctrlrsearch"));
        command
            .env_clear()
            .env("HOME", self.path().join("home"))
            .env("USER", "tester")
            .current_dir(self.path());
        command
    }

    fn run(&self, args: &[&str]) -> Output {
        self.command().args(args).output().unwrap()
    }

    /// `start`, the way the shell integration calls it.
    fn start(&self, line: &str) -> Output {
        feed(self.command().arg("start"), line.as_bytes())
    }
}

/// Runs `command` with `input` on its standard input.
fn feed(command: &mut Command, input: &[u8]) -> Output {
    let mut child = command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(input).unwrap();
    child.wait_with_output().unwrap()
}

fn stdout(output: &Output) -> String {
    assert!(
        output.status.success(),
        "failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout.clone()).unwrap()
}

fn stderr(output: &Output) -> String {
    assert!(!output.status.success(), "expected a failure");
    String::from_utf8(output.stderr.clone()).unwrap()
}

#[test]
fn start_and_end_record_a_command() {
    let sandbox = Sandbox::new();
    let work = sandbox.path().join("work");
    std::fs::create_dir(&work).unwrap();
    let output = feed(
        sandbox
            .command()
            .arg("start")
            .env("CTRLRSEARCH_SESSION", "session-1")
            .env("PWD", &work)
            .current_dir(&work),
        b"make -j8 test",
    );
    let id = stdout(&output);
    let id = id.trim_end();
    assert_eq!(id.len(), 32, "{id:?}");

    let row = &rows(&sandbox.db())[0];
    assert_eq!(
        (row.0.as_str(), row.1, row.2, row.3.as_str(), row.4.as_str()),
        ("make -j8 test", -1, -1, work.to_str().unwrap(), "session-1")
    );
    assert!(row.5.ends_with(":tester"), "{}", row.5);
    assert!(row.5.len() > ":tester".len(), "no host name in {}", row.5);

    assert_eq!(stdout(&sandbox.run(&["end", "--exit", "2", "--", id])), "");
    let row = &rows(&sandbox.db())[0];
    assert_eq!(row.1, 2);
    assert!(row.2 > 0, "duration {}", row.2);
}

#[test]
fn takes_any_command_line_as_it_is() {
    let sandbox = Sandbox::new();
    let odd = [
        "--help",
        "-x --exit 3",
        "echo 'quotes' \"and\" $VARS \\ backslashes",
        "for f in *; do\n\techo \"$f\"\ndone",
        "echo grüße 日本語 🚀",
    ];
    for command in odd {
        let id = stdout(&sandbox.start(command));
        stdout(&sandbox.run(&["end", "--exit", "-1", "--", id.trim_end()]));
    }
    let recorded: Vec<String> = rows(&sandbox.db()).into_iter().map(|r| r.0).collect();
    assert_eq!(recorded, odd);
}

#[test]
fn ending_a_command_does_not_bring_a_deleted_history_back() {
    let sandbox = Sandbox::new();
    let id = stdout(&sandbox.start("rm -rf ~/.local/share/ctrlrsearch"));
    std::fs::remove_dir_all(sandbox.db().parent().unwrap()).unwrap();
    stdout(&sandbox.run(&["end", "--exit", "0", "--", id.trim_end()]));
    assert!(!sandbox.db().parent().unwrap().exists());
}

#[test]
fn an_empty_command_is_not_recorded() {
    let sandbox = Sandbox::new();
    assert_eq!(stdout(&sandbox.start("")), "");
    assert_eq!(stdout(&sandbox.start(" \n\t")), "");
    assert!(!sandbox.db().exists());
}

#[test]
fn ctrlrsearch_db_says_where_the_history_is() {
    let sandbox = Sandbox::new();
    let db = sandbox.path().join("elsewhere/h.db");
    let output = feed(
        sandbox.command().arg("start").env("CTRLRSEARCH_DB", &db),
        b"ls",
    );
    stdout(&output);
    assert_eq!(rows(&db).len(), 1);
    assert!(!sandbox.db().exists());
}

#[test]
fn xdg_data_home_is_respected() {
    let sandbox = Sandbox::new();
    let data = sandbox.path().join("xdg");
    let output = feed(
        sandbox.command().arg("start").env("XDG_DATA_HOME", &data),
        b"ls",
    );
    stdout(&output);
    assert_eq!(rows(&data.join("ctrlrsearch/history.db")).len(), 1);
}

#[test]
fn without_a_home_it_says_what_to_set() {
    let sandbox = Sandbox::new();
    let output = feed(sandbox.command().arg("start").env_remove("HOME"), b"ls");
    assert!(stderr(&output).contains("CTRLRSEARCH_DB"));
}

#[test]
fn relative_paths_do_not_scatter_histories() {
    let sandbox = Sandbox::new();
    let output = feed(
        sandbox
            .command()
            .arg("start")
            .env("CTRLRSEARCH_DB", "history.db"),
        b"ls",
    );
    assert!(!output.status.success());
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("absolute path"),
        "{output:?}"
    );
    // A relative XDG_DATA_HOME counts as none, as its specification says.
    let output = feed(
        sandbox.command().arg("start").env("XDG_DATA_HOME", "data"),
        b"ls",
    );
    stdout(&output);
    assert_eq!(rows(&sandbox.db()).len(), 1);
}

#[test]
fn a_command_that_is_not_valid_utf8_is_recorded_all_the_same() {
    let sandbox = Sandbox::new();
    let output = feed(sandbox.command().arg("start"), b"echo caf\xe9");
    stdout(&output);
    assert_eq!(rows(&sandbox.db())[0].0, "echo caf\u{fffd}");
}

#[test]
fn init_prints_a_script_zsh_accepts() {
    let sandbox = Sandbox::new();
    let script = stdout(&sandbox.run(&["init", "zsh"]));
    assert!(script.contains("bindkey -M emacs '^R' ctrlrsearch-search"));
    assert!(script.contains("bindkey -M emacs '^[[A' ctrlrsearch-up"));
    let bare = stdout(&sandbox.run(&["init", "zsh", "--no-up", "--no-ctrl-r"]));
    assert!(!bare.contains("bindkey"));
    // The widgets and the hooks are there either way.
    assert!(bare.contains("zle -N ctrlrsearch-up"));
    assert!(bare.contains("add-zsh-hook preexec"));
    // Printing the integration must not create a history yet.
    assert!(!sandbox.db().exists());

    let file = sandbox.path().join("init.zsh");
    std::fs::write(&file, &script).unwrap();
    // -f: without reading the settings of whoever runs the tests.
    match Command::new("zsh").arg("-f").arg("-n").arg(&file).output() {
        Ok(check) => assert!(
            check.status.success(),
            "zsh -n: {}",
            String::from_utf8_lossy(&check.stderr)
        ),
        Err(_) => eprintln!("zsh is not installed: syntax of the integration not checked"),
    }
}

#[test]
fn search_refuses_to_run_without_a_terminal() {
    let sandbox = Sandbox::new();
    let error = stderr(&sandbox.run(&["search"]));
    assert!(error.contains("needs the terminal"), "{error}");
    let error = stderr(&sandbox.run(&["search", "--result-fd", "99"]));
    assert!(error.contains("file descriptor 99"), "{error}");
}

#[test]
fn help_names_the_setup_line_and_hides_the_plumbing() {
    let sandbox = Sandbox::new();
    let help = stdout(&sandbox.run(&["--help"]));
    assert!(help.contains("eval \"$(ctrlrsearch init zsh)\""), "{help}");
    for command in ["init", "search"] {
        assert!(
            help.contains(&format!("\n  {command} ")),
            "{command} in {help}"
        );
    }
    assert!(!help.contains("\n  start "), "{help}");
    assert!(!help.contains("\n  end "), "{help}");
    let version = stdout(&sandbox.run(&["--version"]));
    assert_eq!(
        version,
        format!("ctrlrsearch {}\n", env!("CARGO_PKG_VERSION"))
    );
}

/// The promise in the README: nothing in the dependency tree talks to a
/// network. Fails when a dependency update pulls such a crate in.
#[test]
fn no_dependency_can_open_a_network_connection() {
    let lock = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/Cargo.lock")).unwrap();
    let banned = [
        "reqwest",
        "hyper",
        "h2",
        "h3",
        "quinn",
        "tokio",
        "async-std",
        "smol",
        "async-io",
        "socket2",
        "rustls",
        "native-tls",
        "openssl",
        "openssl-sys",
        "curl",
        "curl-sys",
        "ureq",
        "isahc",
        "surf",
        "attohttpc",
        "minreq",
        "tonic",
        "tungstenite",
        "hickory-resolver",
        "trust-dns-resolver",
        "dns-lookup",
        "sentry",
        "opentelemetry",
    ];
    let found: Vec<&str> = lock
        .lines()
        .filter_map(|line| line.strip_prefix("name = \"")?.strip_suffix('"'))
        .filter(|name| banned.contains(name))
        .collect();
    assert_eq!(found, [] as [&str; 0], "network crates in Cargo.lock");
}

/// And the binary itself: it does not even import the calls a program needs
/// to reach another machine. Checked with `nm`, where there is one.
#[test]
fn the_binary_imports_no_networking_calls() {
    // -D on Linux, where the binary may be stripped of all but the dynamic
    // symbols; macOS's nm lists the imports without it and does not know it.
    let flags: &[&str] = if cfg!(target_os = "macos") {
        &["-u"]
    } else {
        &["-u", "-D"]
    };
    let output = Command::new("nm")
        .args(flags)
        .arg(env!("CARGO_BIN_EXE_ctrlrsearch"))
        .output();
    let symbols = match output {
        Ok(output) if output.status.success() && !output.stdout.is_empty() => {
            String::from_utf8_lossy(&output.stdout).into_owned()
        }
        other => {
            // Where the tests have to run, not checking is a failure.
            assert!(
                std::env::var_os("CI").is_none(),
                "nm cannot list the imports of the binary: {other:?}"
            );
            eprintln!("nm cannot list the imports of the binary: not checked");
            return;
        }
    };
    // A sanity check of the check: it does see what the binary imports.
    assert!(symbols.contains("write"), "{symbols}");
    // To reach another machine a program has to create a socket (`socket`)
    // and connect it or wait on it, and usually look up a name first. What
    // is not banned, and is there on Linux: `socketpair` and `sendmsg`, from
    // the standard library and the terminal crate, which join two ends
    // within this process and work on sockets one already has.
    let banned = [
        "socket",
        "connect",
        "bind",
        "listen",
        "accept",
        "accept4",
        "sendto",
        "recvfrom",
        "getaddrinfo",
        "gethostbyname",
        "res_query",
        "res_search",
        "res_init",
    ];
    let found: Vec<&str> = symbols
        .lines()
        .filter_map(|line| line.split_whitespace().last())
        // "_connect" on macOS, "connect@GLIBC_2.17" on Linux.
        .map(|symbol| {
            let symbol = symbol.split('@').next().unwrap_or(symbol);
            symbol.strip_prefix('_').unwrap_or(symbol)
        })
        .filter(|symbol| banned.contains(symbol))
        .collect();
    assert_eq!(
        found,
        [] as [&str; 0],
        "networking calls imported by the binary"
    );
}
