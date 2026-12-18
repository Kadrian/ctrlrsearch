//! The real thing: an interactive zsh with the integration loaded, in a
//! terminal that tmux provides, driven by key presses and read off the screen.
//!
//! Needs `tmux` and `zsh`; where either is missing the tests pass without
//! testing anything, and say so. Each test has its own tmux server and its
//! own home directory, so neither your tmux sessions nor your history are
//! touched.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

static COUNTER: AtomicUsize = AtomicUsize::new(0);

struct Terminal {
    socket: String,
    home: tempfile::TempDir,
}

impl Terminal {
    /// A zsh in `~/work` with the prompt `$ `, unless `zshrc` sets another,
    /// in a terminal of the given size. `zshrc` goes before the line that
    /// loads ctrlrsearch.
    fn open(columns: u16, rows: u16, zshrc: &str) -> Option<Self> {
        // Asking for the version only: anything more would start the tmux
        // server of whoever runs the tests, or read their zsh settings.
        for (tool, version) in [("tmux", "-V"), ("zsh", "--version")] {
            if Command::new(tool).arg(version).output().is_err() {
                // Where the tests have to run, a missing tool is a failure.
                assert!(std::env::var_os("CI").is_none(), "{tool} is not installed");
                eprintln!("{tool} is not installed: not tested");
                return None;
            }
        }
        let home = tempfile::tempdir().unwrap();
        let terminal = Terminal {
            socket: format!(
                "ctrlrsearch-test-{}-{}",
                std::process::id(),
                COUNTER.fetch_add(1, Ordering::Relaxed)
            ),
            home,
        };
        std::fs::create_dir(terminal.home().join("work")).unwrap();
        std::fs::write(
            terminal.home().join(".zshrc"),
            format!("PS1='$ '\n{zshrc}\neval \"$(ctrlrsearch init zsh)\"\n"),
        )
        .unwrap();
        terminal.tmux(&[
            "new-session",
            "-d",
            "-x",
            &columns.to_string(),
            "-y",
            &rows.to_string(),
            "-c",
            terminal.home().join("work").to_str().unwrap(),
            &terminal.shell(),
        ]);
        terminal.wait("the first prompt", |screen| {
            screen.iter().any(|line| line == "$")
        });
        Some(terminal)
    }

    fn home(&self) -> PathBuf {
        self.home.path().canonicalize().unwrap()
    }

    /// The command line of a zsh that knows nothing of the real environment.
    /// `-d`: nor of the machine's `/etc/zshrc`. Ubuntu's sets up completion,
    /// which stops to ask a question where a system folder is writable by
    /// others, as on GitHub's runners.
    fn shell(&self) -> String {
        let bin = Path::new(env!("CARGO_BIN_EXE_ctrlrsearch"))
            .parent()
            .unwrap();
        format!(
            "env -i HOME='{home}' ZDOTDIR='{home}' PATH='{bin}:/usr/bin:/bin' \
             TERM=xterm-256color USER=tester zsh -d -i",
            home = self.home().display(),
            bin = bin.display(),
        )
    }

    fn tmux(&self, args: &[&str]) -> String {
        let output = Command::new("tmux")
            .args(["-L", &self.socket, "-f", "/dev/null"])
            .args(args)
            .env_remove("TMUX")
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "tmux {args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8_lossy(&output.stdout).into_owned()
    }

    /// Presses keys by their tmux names: `Up`, `Enter`, `C-r`, `Escape`, …
    fn press(&self, keys: &[&str]) {
        for key in keys {
            self.tmux(&["send-keys", key]);
        }
    }

    /// Types text as it is.
    fn type_(&self, text: &str) {
        self.tmux(&["send-keys", "-l", text]);
    }

    /// Types a command, runs it and waits until it is in the history with
    /// its exit status.
    fn run(&self, command: &str) {
        let before = self.finished();
        self.type_(command);
        self.press(&["Enter"]);
        let start = Instant::now();
        while self.finished() == before {
            assert!(
                start.elapsed() < Duration::from_secs(10),
                "{command:?} never got into the history; screen:\n{}",
                self.screen().join("\n")
            );
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// The screen, a line per row, without trailing spaces. In the picker's
    /// rows every age reads `0s`: a test must not depend on whether a second
    /// has passed since a command ran.
    fn screen(&self) -> Vec<String> {
        self.tmux(&["capture-pane", "-p"])
            .lines()
            .map(|line| {
                let line = line.trim_end();
                let bytes = line.as_bytes();
                let aged = bytes.len() > 7
                    && matches!(bytes[0], b'>' | b' ')
                    && bytes[1] == b' '
                    && bytes[6] == b' '
                    && line[2..6]
                        .trim_start()
                        .strip_suffix('s')
                        .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()));
                if aged {
                    format!("{}  0s{}", &line[..2], &line[6..])
                } else {
                    line.to_owned()
                }
            })
            .collect()
    }

    /// Waits until the screen is as `ready` wants it, and returns it.
    fn wait(&self, what: &str, ready: impl Fn(&[String]) -> bool) -> Vec<String> {
        let start = Instant::now();
        loop {
            let screen = self.screen();
            if !screen.is_empty() && ready(&screen) {
                return screen;
            }
            assert!(
                start.elapsed() < Duration::from_secs(10),
                "waited in vain for {what}; screen:\n{}",
                screen.join("\n")
            );
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// Waits for the picker: its last line ends in the status.
    fn picker(&self) -> Vec<String> {
        self.wait("the picker", |screen| {
            screen.iter().any(|line| line.ends_with("· all"))
        })
    }

    /// Waits until the picker is gone again.
    fn closed(&self) -> Vec<String> {
        self.wait("the picker to close", |screen| {
            !screen.iter().any(|line| line.contains(" · "))
        })
    }

    fn db(&self) -> PathBuf {
        self.home().join(".local/share/ctrlrsearch/history.db")
    }

    /// (command, exit) of every entry, oldest first.
    fn history(&self) -> Vec<(String, i64)> {
        if !self.db().exists() {
            return Vec::new();
        }
        let conn = rusqlite::Connection::open(self.db()).unwrap();
        conn.busy_timeout(Duration::from_secs(5)).unwrap();
        let Ok(mut stmt) = conn.prepare("SELECT command, exit FROM history ORDER BY timestamp")
        else {
            return Vec::new(); // the very first command is creating the table
        };
        stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap()
    }

    /// How many commands have finished and been recorded as such.
    fn finished(&self) -> usize {
        self.history()
            .iter()
            .filter(|(_, exit)| *exit != -1)
            .count()
    }
}

impl Drop for Terminal {
    fn drop(&mut self) {
        let _ = Command::new("tmux")
            .args(["-L", &self.socket, "kill-server"])
            .env_remove("TMUX")
            .output();
    }
}

/// A history that cannot be opened: its folder would have to be a file's child.
const BROKEN: &str = "export CTRLRSEARCH_DB=$HOME/.zshrc/history.db";

/// The lines of the screen that have something on them.
fn filled(screen: &[String]) -> Vec<&str> {
    screen
        .iter()
        .map(String::as_str)
        .filter(|line| !line.is_empty())
        .collect()
}

#[test]
fn records_what_runs_with_its_exit_status() {
    let Some(term) = Terminal::open(60, 12, "") else {
        return;
    };
    term.run("echo hello");
    term.run("false");
    term.run("sh -c 'exit 7'");
    // A leading space keeps a command out of the history.
    term.type_(" echo not recorded");
    term.press(&["Enter"]);
    term.wait("the unrecorded command's output", |screen| {
        screen.iter().any(|line| line == "not recorded")
    });
    term.run("true");
    assert_eq!(
        term.history(),
        [
            ("echo hello".to_owned(), 0),
            ("false".to_owned(), 1),
            ("sh -c 'exit 7'".to_owned(), 7),
            ("true".to_owned(), 0),
        ]
    );
}

#[test]
fn the_exit_status_survives_other_hooks() {
    // A precmd hook that runs before ours and succeeds must not turn every
    // exit status into 0.
    let Some(term) = Terminal::open(60, 12, "other() { true }\nprecmd_functions+=(other)") else {
        return;
    };
    term.run("false");
    assert_eq!(term.history(), [("false".to_owned(), 1)]);
}

#[test]
fn arrow_up_walks_back_through_the_history_and_enter_runs() {
    let Some(term) = Terminal::open(60, 12, "export CTRLRSEARCH_HEIGHT=5") else {
        return;
    };
    term.run("echo one");
    term.run("echo two");
    term.run("echo three");

    term.press(&["Up"]);
    let screen = term.picker();
    // The prompt stays where it is; the picker takes the 5 lines below it.
    assert_eq!(
        filled(&screen)[6..],
        [
            "$",
            "    0s echo one",
            "    0s echo two",
            ">   0s echo three",
            ">                                                  3/3 · all",
        ]
    );
    term.press(&["Up"]);
    term.wait("the selection to move", |screen| {
        screen
            .iter()
            .any(|line| line.starts_with(">   ") && line.ends_with("echo two"))
    });
    term.press(&["Enter"]);
    let screen = term.wait("echo two to run again", |screen| {
        screen.iter().filter(|line| *line == "two").count() == 2
            && filled(screen).last() == Some(&"$")
    });
    // Nothing of the picker is left, and the next prompt follows directly.
    assert_eq!(filled(&screen)[6..], ["$ echo two", "two", "$"]);
    assert_eq!(term.history().last().unwrap().0, "echo two");
}

#[test]
fn arrow_up_then_arrow_down_is_back_on_the_prompt() {
    let Some(term) = Terminal::open(60, 12, "export CTRLRSEARCH_HEIGHT=4") else {
        return;
    };
    term.run("echo one");
    let before = term.screen();
    term.press(&["Up"]);
    term.picker();
    term.press(&["Down"]);
    assert_eq!(term.closed(), before);
    // And the prompt still works.
    term.run("echo still here");
}

#[test]
fn ctrl_r_searches_tab_edits_and_escape_changes_nothing() {
    let Some(term) = Terminal::open(60, 12, "export CTRLRSEARCH_HEIGHT=4") else {
        return;
    };
    // `:` does nothing, whatever follows it.
    term.run(": git status");
    term.run(": hello");
    term.run(": git stash");

    term.press(&["C-r"]);
    term.picker();
    term.type_("git");
    let screen = term.wait("the matches for git", |screen| {
        screen.iter().any(|line| line.contains("2/3 · all"))
    });
    assert_eq!(
        filled(&screen)[3..],
        [
            "$",
            "    0s : git status",
            ">   0s : git stash",
            "> git                                              2/3 · all",
        ]
    );
    term.press(&["Up", "Tab"]);
    // Tab puts the command on the prompt without running it.
    term.wait("git status on the prompt", |screen| {
        filled(screen).last() == Some(&"$ : git status")
    });
    term.type_(" --short");
    term.press(&["C-r"]);
    // The prompt's text is the query now, and matches nothing.
    term.wait("the picker with the prompt's text", |screen| {
        screen
            .iter()
            .any(|line| line.starts_with("> : git status --short") && line.ends_with("0/3 · all"))
    });
    term.press(&["Escape"]);
    // Waited for: the picker goes first, then zsh writes the prompt anew.
    term.wait("the command on the prompt", |screen| {
        filled(screen).last() == Some(&"$ : git status --short")
    });
    term.closed();
    assert_eq!(term.history().len(), 3, "nothing ran in the meantime");
}

#[test]
fn works_on_the_last_line_of_the_screen_with_a_two_line_prompt() {
    // Application cursor keys, as oh-my-zsh and others switch them on:
    // arrow-up then sends a different sequence.
    let zshrc = "PS1=$'%1~\\n$ '
zle-line-init() { echoti smkx }
zle-line-finish() { echoti rmkx }
zle -N zle-line-init
zle -N zle-line-finish
export CTRLRSEARCH_HEIGHT=4";
    let Some(term) = Terminal::open(60, 10, zshrc) else {
        return;
    };
    for i in 1..=5 {
        term.run(&format!("echo {i}"));
    }
    let before = term.screen();
    assert_eq!(
        before.last().map(String::as_str),
        Some("$"),
        "prompt on the last line"
    );

    term.press(&["Up"]);
    let screen = term.picker();
    assert_eq!(
        screen[4..],
        [
            "work",
            "$",
            "    0s echo 3",
            "    0s echo 4",
            ">   0s echo 5",
            ">                                                  5/5 · all",
        ]
    );
    term.press(&["Up", "Up"]);
    term.wait("the selection on echo 3", |screen| {
        screen.iter().any(|line| line == ">   0s echo 3")
    });
    term.press(&["Escape"]);
    let screen = term.closed();
    // The screen moved up by the picker's 4 lines; the prompt is intact.
    assert_eq!(screen[..6], before[4..]);
    assert_eq!(filled(&screen[6..]), [] as [&str; 0]);

    term.run("echo after");
    let screen = term.screen();
    assert_eq!(
        filled(&screen)[4..],
        ["work", "$ echo after", "after", "work", "$"]
    );
}

#[test]
fn arrow_up_prefers_this_terminals_commands_ctrl_r_does_not() {
    let Some(term) = Terminal::open(60, 12, "export CTRLRSEARCH_HEIGHT=4") else {
        return;
    };
    term.run("echo from the first terminal");
    // A second shell: another session, in another directory.
    term.tmux(&[
        "new-window",
        "-c",
        term.home().to_str().unwrap(),
        &term.shell(),
    ]);
    term.wait("the second shell", |screen| {
        screen[0] == "$" && screen[1].is_empty()
    });
    term.run("echo from the second terminal");
    term.tmux(&["select-window", "-t", "0"]);

    term.press(&["Up"]);
    let screen = term.picker();
    assert_eq!(
        filled(&screen)[3..5],
        [
            "    0s echo from the second terminal",
            ">   0s echo from the first terminal"
        ]
    );
    term.press(&["Escape"]);
    term.closed();

    term.press(&["C-r"]);
    let screen = term.picker();
    assert_eq!(
        filled(&screen)[3..5],
        [
            "    0s echo from the first terminal",
            ">   0s echo from the second terminal"
        ]
    );
    // Ctrl-R again: only what ran in this directory, then in this session.
    term.press(&["C-r"]);
    let screen = term.wait("the directory scope", |screen| {
        screen.iter().any(|line| line.ends_with("1/1 · directory"))
    });
    assert!(screen.contains(&">   0s echo from the first terminal".to_owned()));
    term.press(&["C-r"]);
    term.wait("the session scope", |screen| {
        screen.iter().any(|line| line.ends_with("1/1 · session"))
    });
    term.press(&["Escape"]);
}

#[test]
fn ctrl_x_deletes_a_command_from_the_history() {
    let Some(term) = Terminal::open(60, 12, "export CTRLRSEARCH_HEIGHT=4") else {
        return;
    };
    term.run("export TOKEN=hunter2");
    term.run("echo fine");
    term.press(&["C-r"]);
    term.picker();
    term.type_("token");
    term.wait("the match", |screen| {
        screen
            .iter()
            .any(|line| line == ">   0s export TOKEN=hunter2")
    });
    term.press(&["C-x"]);
    term.wait("the question", |screen| {
        screen
            .iter()
            .any(|line| line.ends_with("Ctrl-X again to delete"))
    });
    assert_eq!(term.history().len(), 2, "nothing deleted yet");
    term.press(&["C-x"]);
    term.wait("the command to go", |screen| {
        screen.iter().any(|line| line.ends_with("0/1 · all"))
    });
    term.press(&["Escape"]);
    term.closed();
    assert_eq!(term.history(), [("echo fine".to_owned(), 0)]);
}

#[test]
fn a_command_of_several_lines_comes_back_whole() {
    let Some(term) = Terminal::open(60, 14, "export CTRLRSEARCH_HEIGHT=4") else {
        return;
    };
    term.type_("for i in 1 2; do");
    term.press(&["Enter"]);
    term.type_("echo \"line $i\"");
    term.press(&["Enter"]);
    term.type_("done");
    term.press(&["Enter"]);
    term.wait("the loop's output", |screen| {
        screen.iter().any(|line| line == "line 2")
    });
    let command = "for i in 1 2; do\necho \"line $i\"\ndone";
    let start = Instant::now();
    while term.history() != [(command.to_owned(), 0)] {
        assert!(
            start.elapsed() < Duration::from_secs(10),
            "{:?}",
            term.history()
        );
        std::thread::sleep(Duration::from_millis(20));
    }

    term.press(&["Up"]);
    let screen = term.picker();
    assert!(
        screen.contains(&">   0s for i in 1 2; do↵echo \"line $i\"↵done".to_owned()),
        "{screen:?}"
    );
    term.press(&["Enter"]);
    term.wait("the loop to run again", |screen| {
        screen.iter().filter(|line| *line == "line 2").count() == 2
    });
    // In a command of several lines, arrow-up moves within the command.
    term.press(&["Up", "Tab"]);
    term.wait("the loop on the prompt", |screen| {
        screen.iter().any(|line| line == "done") && filled(screen).last() == Some(&"done")
    });
    term.press(&["Up"]);
    term.type_("#");
    // The cursor went from the end of "done" straight up, into "echo".
    let screen = term.wait("the edit on the second line", |screen| {
        screen.iter().any(|line| line == "echo# \"line $i\"")
    });
    assert!(
        !screen.iter().any(|line| line.contains(" · ")),
        "no picker: {screen:?}"
    );
}

#[test]
fn enter_right_after_arrow_up_runs_the_last_command() {
    // Both keys at once: the Enter is there before the picker is, and
    // arrives as a line feed.
    let Some(term) = Terminal::open(60, 12, "export CTRLRSEARCH_HEIGHT=4") else {
        return;
    };
    term.run("echo again");
    for round in 2..=4 {
        term.tmux(&["send-keys", "Up", "Enter"]);
        term.wait("the command to run again", |screen| {
            screen.iter().filter(|line| *line == "again").count() == round
        });
    }
    term.closed();
}

#[test]
fn what_was_below_the_prompt_does_not_show_through() {
    let Some(term) = Terminal::open(60, 12, "export CTRLRSEARCH_HEIGHT=5") else {
        return;
    };
    for file in ["report-one", "report-two"] {
        std::fs::write(term.home().join("work").join(file), "").unwrap();
    }
    term.run(": recorded");
    // A list of completions, which zsh puts below the prompt.
    term.type_("ls report-");
    term.press(&["Tab", "Tab"]);
    term.wait("the completions", |screen| {
        screen.iter().any(|line| line.contains("report-two"))
    });
    // With the list still there; a second Tab has put its first entry on
    // the prompt. That is the query, and nothing in the history matches it.
    term.press(&["C-r"]);
    let screen = term.wait("the picker", |screen| {
        screen.iter().any(|line| line.ends_with("0/1 · all"))
    });
    assert_eq!(
        filled(&screen)[1..],
        [
            "$ ls report-one",
            "> ls report-one                                    0/1 · all"
        ],
        "{screen:?}"
    );
    term.press(&["Escape"]);
    // Back on the prompt, zsh puts up again what is its own.
    term.wait(
        "the prompt and the completions, and nothing else",
        |screen| filled(screen)[1..] == ["$ ls report-one", "report-one  report-two"],
    );
}

#[test]
fn a_command_of_several_lines_is_whole_again_after_the_picker() {
    let Some(term) = Terminal::open(60, 12, "export CTRLRSEARCH_HEIGHT=4") else {
        return;
    };
    term.run(": recorded");
    // Alt-Enter adds a line to the command; the cursor goes back to the first.
    term.type_("echo one");
    term.press(&["M-Enter"]);
    term.type_("echo two");
    term.press(&["Up", "Up"]);
    term.picker();
    term.press(&["Escape"]);
    // The picker blanked the second line; zsh writes it again.
    term.wait("both lines and nothing else", |screen| {
        filled(screen)[1..] == ["$ echo one", "echo two"]
    });
}

#[test]
fn a_pasted_line_break_does_not_run_anything() {
    // Also for someone who has switched bracketed paste off in zsh.
    let Some(term) = Terminal::open(
        60,
        12,
        "export CTRLRSEARCH_HEIGHT=4\nunset zle_bracketed_paste",
    ) else {
        return;
    };
    term.run(": two words");
    term.press(&["C-r"]);
    term.picker();
    term.tmux(&["set-buffer", "two\nwords\n"]);
    term.tmux(&["paste-buffer", "-p"]);
    let screen = term.wait("the pasted text as the query", |screen| {
        screen.iter().any(|line| line.starts_with("> two words"))
    });
    assert!(
        screen.iter().any(|line| line.ends_with("1/1 · all")),
        "{screen:?}"
    );
    term.press(&["Escape"]);
    term.closed();
    assert_eq!(term.history().len(), 1);
}

#[test]
fn resizing_the_window_closes_the_picker() {
    let Some(term) = Terminal::open(60, 12, "export CTRLRSEARCH_HEIGHT=4") else {
        return;
    };
    term.run(": recorded");
    term.press(&["C-r"]);
    term.picker();
    // The lines it drew on may be elsewhere now, depending on how the
    // terminal rearranges its text: it leaves rather than draw over others.
    term.tmux(&["resize-window", "-x", "40", "-y", "12"]);
    let screen = term.closed();
    assert_eq!(filled(&screen).last(), Some(&"$"), "{screen:?}");
    // And it opens again, in the new width.
    term.press(&["C-r"]);
    let screen = term.picker();
    assert!(
        screen
            .iter()
            .any(|line| line.chars().count() == 40 && line.ends_with("1/1 · all")),
        "{screen:?}"
    );
}

#[test]
fn without_a_history_the_keys_do_what_they_do_in_plain_zsh() {
    // ERR_EXIT on top: a failing hook must not take the shell with it.
    // A tall terminal: every command comes with a complaint of several lines.
    let Some(term) = Terminal::open(70, 40, &format!("{BROKEN}\nsetopt ERR_EXIT")) else {
        return;
    };
    term.type_(": first");
    term.press(&["Enter"]);
    term.type_(": second");
    term.press(&["Enter"]);
    term.wait("the shell to be still there", |screen| {
        screen.iter().filter(|line| line.starts_with("$ :")).count() == 2
            && filled(screen).last() == Some(&"$")
    });
    term.press(&["Up"]);
    let screen = term.wait("zsh's own history", |screen| {
        screen.iter().any(|line| line == "$ : second")
            && screen.iter().filter(|line| *line == "$ : second").count() == 2
    });
    // And why, below the prompt.
    let prompt = screen.iter().rposition(|line| line == "$ : second");
    assert!(
        screen[prompt.unwrap() + 1].starts_with("ctrlrsearch: cannot open"),
        "{screen:?}"
    );
    term.press(&["Up"]);
    term.wait("the command before", |screen| {
        screen.iter().filter(|line| *line == "$ : first").count() == 2
    });
    term.press(&["C-c", "C-r"]);
    term.wait("zsh's own search", |screen| {
        screen.iter().any(|line| line.contains("bck-i-search"))
    });
}

#[test]
fn a_leading_space_keeps_a_command_out_whatever_zsh_does_to_it() {
    // HIST_REDUCE_BLANKS removes the space before the hook sees the line.
    let Some(term) = Terminal::open(60, 12, "setopt HIST_REDUCE_BLANKS") else {
        return;
    };
    term.type_(" echo   secret");
    term.press(&["Enter"]);
    term.wait("the output", |screen| {
        screen.iter().any(|line| line == "secret")
    });
    term.run("echo  kept");
    assert_eq!(term.history(), [("echo kept".to_owned(), 0)]);
}

#[test]
fn history_ignore_keeps_a_command_out_as_it_does_from_zshs_file() {
    // zsh's own way to keep commands out of ~/.zsh_history, secrets among
    // them. Matched with the user's options, as zsh does: `(#i)`, any case,
    // needs EXTENDED_GLOB.
    let Some(term) = Terminal::open(
        60,
        12,
        "setopt EXTENDED_GLOB\nHISTORY_IGNORE='(#i)*secret*'",
    ) else {
        return;
    };
    term.type_("echo my SECRET");
    term.press(&["Enter"]);
    term.wait("the output", |screen| {
        screen.iter().any(|line| line == "my SECRET")
    });
    term.run("echo kept");
    assert_eq!(term.history(), [("echo kept".to_owned(), 0)]);
}

#[test]
fn no_command_line_becomes_an_argument_of_a_process() {
    // What a process is started with is there for others to see: other
    // users in `ps`, and whatever logs the processes started, like the
    // security agents on company machines. A wrapper in front of
    // ctrlrsearch writes down every argument it is given.
    let zshrc = format!(
        "mkdir -p $HOME/wrap
print -r -- '#!/bin/sh
printf \"%s\\n\" \"$@\" >> \"$HOME/arguments\"
exec \"{}\" \"$@\"' > $HOME/wrap/ctrlrsearch
chmod +x $HOME/wrap/ctrlrsearch
PATH=$HOME/wrap:$PATH
export CTRLRSEARCH_HEIGHT=4",
        env!("CARGO_BIN_EXE_ctrlrsearch")
    );
    let Some(term) = Terminal::open(60, 12, &zshrc) else {
        return;
    };
    term.run("export TOKEN=hunter2");
    // Nor the prompt's text, which the picker starts with as its query.
    term.type_(": hunter3");
    term.press(&["C-r"]);
    term.picker();
    term.press(&["Escape"]);
    term.closed();
    let arguments = std::fs::read_to_string(term.home().join("arguments")).unwrap();
    assert!(
        arguments.contains("start"),
        "the wrapper saw nothing: {arguments}"
    );
    assert!(
        arguments.contains("search"),
        "the wrapper saw nothing: {arguments}"
    );
    assert!(!arguments.contains("hunter"), "{arguments}");
}

#[test]
fn every_shell_is_a_session_of_its_own() {
    let Some(term) = Terminal::open(60, 12, "") else {
        return;
    };
    term.run(": here");
    term.tmux(&["new-window", &term.shell()]);
    term.wait("the other shell", |screen| filled(screen) == ["$"]);
    term.run(": there");
    let conn = rusqlite::Connection::open(term.db()).unwrap();
    let sessions: Vec<String> = conn
        .prepare("SELECT session FROM history ORDER BY timestamp")
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap();
    assert_eq!(sessions.len(), 2);
    assert_ne!(sessions[0], sessions[1]);
    for session in &sessions {
        assert!(
            session.len() == 32 && session.bytes().all(|b| b.is_ascii_hexdigit()),
            "{session}"
        );
    }
}
