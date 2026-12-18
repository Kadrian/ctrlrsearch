use crate::picker::{Outcome, Picker, Step};
use anyhow::{Context, Result, bail};
use ratatui::{
    Terminal, TerminalOptions, Viewport,
    backend::CrosstermBackend,
    crossterm::{
        cursor::{self, MoveTo},
        event::{self, DisableBracketedPaste, EnableBracketedPaste, Event, KeyEventKind},
        execute, queue,
        terminal::{self, Clear, ClearType},
    },
    layout::Rect,
};
use std::io::{IsTerminal, Stdout, Write, stdin, stdout};

/// The terminal in raw mode, with pastes marked as such. Dropping it puts
/// the terminal back the way the shell had it, also when unwinding.
pub struct Raw(());

impl Raw {
    /// To be entered before anything slow, like loading the history: a key
    /// pressed before this arrives the way the shell's terminal settings
    /// translate it (Enter as a line feed), one pressed after as typed.
    pub fn enter() -> Result<Self> {
        // Not falling back to /dev/tty for input: macOS cannot poll it, and
        // waiting for a key would spin forever.
        if !stdout().is_terminal() || !stdin().is_terminal() {
            bail!("search needs the terminal as standard input and output");
        }
        terminal::enable_raw_mode().context("cannot switch the terminal to raw mode")?;
        let raw = Raw(());
        // Without it a pasted line break would be an Enter: it would run
        // whatever is selected at that moment.
        execute!(stdout(), EnableBracketedPaste)?;
        Ok(raw)
    }
}

impl Drop for Raw {
    fn drop(&mut self) {
        let _ = execute!(stdout(), DisableBracketedPaste, cursor::Show);
        let _ = terminal::disable_raw_mode();
    }
}

/// The lines below the prompt that the picker draws on. Dropping it blanks
/// them and puts the cursor back where it was, so that the shell's line
/// editor can carry on as if nothing had been drawn.
struct Region {
    terminal: Terminal<CrosstermBackend<Stdout>>,
    /// Where the cursor was, and goes back to: the row above `top`.
    column: u16,
    top: u16,
}

impl Region {
    /// Makes room for `height` lines below the cursor's line, scrolling the
    /// screen up if the prompt is too close to the bottom.
    fn open(height: u16) -> Result<Self> {
        let (columns, rows) = terminal::size()?;
        if rows < 3 {
            bail!("the terminal is too small: search needs at least 3 lines");
        }
        // The prompt's line stays, so at most all the other lines.
        let height = height.clamp(2, rows - 1);
        // The one question to the terminal; all else is arithmetic.
        let (column, row) = cursor::position().context("cannot ask the terminal for the cursor")?;
        let row = row.min(rows - 1);
        let missing = height.saturating_sub(rows - 1 - row);
        let top = row - missing + 1;

        let mut out = stdout();
        if missing > 0 {
            // A line feed on the last line scrolls everything up by one.
            queue!(out, MoveTo(column, rows - 1))?;
            out.write_all(&vec![b'\n'; missing as usize])?;
        }
        // Whatever is below the prompt goes: a completion list, the rest of
        // a command of several lines. The shell redraws what is its own.
        queue!(out, MoveTo(0, top), Clear(ClearType::FromCursorDown))?;
        out.flush()?;
        let terminal = Terminal::with_options(
            CrosstermBackend::new(stdout()),
            TerminalOptions {
                viewport: Viewport::Fixed(Rect::new(0, top, columns, height)),
            },
        )?;
        Ok(Region {
            terminal,
            column,
            top,
        })
    }
}

impl Drop for Region {
    fn drop(&mut self) {
        let _ = execute!(
            stdout(),
            MoveTo(0, self.top),
            Clear(ClearType::FromCursorDown),
            MoveTo(self.column, self.top - 1),
        );
    }
}

/// Runs the picker in the `height` lines below the cursor's line and returns
/// how it was left. `forget` deletes a command from the stored history.
pub fn run(
    _raw: &Raw,
    picker: &mut Picker,
    height: u16,
    mut forget: impl FnMut(&str) -> Result<()>,
) -> Result<Outcome> {
    let mut region = Region::open(height)?;
    loop {
        region.terminal.draw(|frame| picker.render(frame))?;
        let step = match event::read()? {
            Event::Key(key) if key.kind != KeyEventKind::Release => picker.on_key(key),
            Event::Paste(text) => {
                picker.paste(&text);
                Step::Continue
            }
            // The lines the picker was given are not where they were, or not
            // as wide: rather leave than draw over something else.
            Event::Resize(..) => Step::Done(Outcome::Cancel),
            _ => Step::Continue,
        };
        match step {
            Step::Continue => {}
            Step::Forget(command) => forget(&command)?,
            Step::Done(outcome) => return Ok(outcome),
        }
    }
}
