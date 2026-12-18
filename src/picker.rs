use crate::search::{History, Hit, Scope, Searcher, units};
use crate::timeago::ago;
use ratatui::{
    Frame,
    crossterm::event::{KeyCode, KeyEvent, KeyModifiers},
    layout::{Position, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
};
use unicode_width::UnicodeWidthStr;

/// How the picker was left.
#[derive(Debug, PartialEq, Eq)]
pub enum Outcome {
    /// Run this command.
    Run(String),
    /// Put this command on the prompt, to be edited first.
    Edit(String),
    /// Leave the prompt as it was.
    Cancel,
}

/// What a key press asks of whoever runs the picker.
#[derive(Debug, PartialEq, Eq)]
pub enum Step {
    Continue,
    /// Delete this command from the history; the picker has dropped it already.
    Forget(String),
    Done(Outcome),
}

pub struct Options {
    /// Opened with arrow-up instead of Ctrl-R: this session's commands come
    /// first, and arrow-down from the first entry leaves again.
    pub up: bool,
    pub query: String,
    /// Nanoseconds since the Unix epoch, for the "3m" ago column.
    pub now: i64,
}

/// The picker's state. Entry 0 is the most recent or best match and sits at
/// the bottom, right above the query; arrow-up walks to older ones.
pub struct Picker {
    history: History,
    searcher: Searcher,
    scope: Scope,
    up: bool,
    now: i64,
    query: String,
    /// Cursor in `query`, in characters.
    cursor: usize,
    /// The commands of the scope, before the query narrows them down.
    candidates: Vec<Hit>,
    hits: Vec<Hit>,
    selected: usize,
    /// The hit on the bottom row.
    offset: usize,
    /// Rows the list had when last drawn, for page up and down.
    rows: usize,
    /// Ctrl-X was pressed once: a second one deletes the selected command,
    /// any other key leaves it be.
    confirm_forget: bool,
}

const MARKER: &str = "> ";
/// Marker, 4 columns of "ago", a space.
const GUTTER: u16 = 7;

impl Picker {
    pub fn new(history: History, options: Options) -> Self {
        let mut picker = Picker {
            history,
            searcher: Searcher::default(),
            scope: Scope::All,
            up: options.up,
            now: options.now,
            cursor: 0,
            query: String::new(),
            candidates: Vec::new(),
            hits: Vec::new(),
            selected: 0,
            offset: 0,
            rows: 1,
            confirm_forget: false,
        };
        picker.candidates = picker.history.candidates(picker.scope, picker.up);
        // Inserted, not assigned: the prompt's text can have line breaks too.
        picker.insert(&options.query);
        picker
    }

    fn rescope(&mut self) {
        self.candidates = self.history.candidates(self.scope, self.up);
        self.research();
    }

    fn research(&mut self) {
        self.hits = self
            .searcher
            .search(&self.history, &self.candidates, &self.query);
        self.selected = 0;
        self.offset = 0;
    }

    fn selected(&self) -> Option<&str> {
        self.hits
            .get(self.selected)
            .map(|&hit| self.history.text(hit))
    }

    /// Moves the selection towards older (positive) or newer entries.
    fn step(&mut self, by: isize) {
        let last = self.hits.len().saturating_sub(1);
        self.selected = self.selected.saturating_add_signed(by).min(last);
    }

    /// The byte in `query` of the character the cursor is on.
    fn byte(&self, cursor: usize) -> usize {
        self.query
            .char_indices()
            .nth(cursor)
            .map_or(self.query.len(), |(i, _)| i)
    }

    fn insert(&mut self, text: &str) {
        // A line break, pasted or from a prompt of several lines, would end
        // up inside the query, where it can match nothing and is not drawn:
        // treat it as the space between two words.
        let text: String = text
            .chars()
            .map(|c| if c.is_control() { ' ' } else { c })
            .collect();
        let at = self.byte(self.cursor);
        self.query.insert_str(at, &text);
        self.cursor += text.chars().count();
        self.research();
    }

    /// Deletes the characters from `from` up to `to`, which the cursor ends on.
    fn delete(&mut self, from: usize, to: usize) {
        if from < to {
            let range = self.byte(from)..self.byte(to);
            self.query.replace_range(range, "");
            self.cursor = from;
            self.research();
        }
    }

    /// Where the word before the cursor starts.
    fn word_start(&self) -> usize {
        let before: Vec<char> = self.query.chars().take(self.cursor).collect();
        let end = before
            .iter()
            .rposition(|c| !c.is_whitespace())
            .map_or(0, |i| i + 1);
        before[..end]
            .iter()
            .rposition(|c| c.is_whitespace())
            .map_or(0, |i| i + 1)
    }

    /// Text typed with bracketed paste.
    pub fn paste(&mut self, text: &str) {
        self.confirm_forget = false;
        self.insert(text);
    }

    pub fn on_key(&mut self, key: KeyEvent) -> Step {
        // Ctrl-X deletes only when pressed twice in a row: it sits next to
        // Ctrl-C, and a deletion cannot be undone.
        let confirmed = std::mem::take(&mut self.confirm_forget);
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let alt = key.modifiers.contains(KeyModifiers::ALT);
        let len = self.query.chars().count();
        let pick = |picker: &Self, run: bool| {
            Step::Done(match picker.selected() {
                Some(command) if run => Outcome::Run(command.to_owned()),
                Some(command) => Outcome::Edit(command.to_owned()),
                // Nothing matches: hand back what was typed rather than lose it.
                None if picker.query.is_empty() => Outcome::Cancel,
                None => Outcome::Edit(picker.query.clone()),
            })
        };
        match key.code {
            KeyCode::Enter => return pick(self, true),
            // An Enter pressed before the terminal was in raw mode arrives
            // as a line feed, which reads as Ctrl-J: arrow-up, Enter in
            // quick succession has to run the last command all the same.
            KeyCode::Char('j') if ctrl => return pick(self, true),
            KeyCode::Tab => return pick(self, false),
            KeyCode::Esc => return Step::Done(Outcome::Cancel),
            KeyCode::Char('c' | 'g') if ctrl => return Step::Done(Outcome::Cancel),
            KeyCode::Char('d') if ctrl && self.query.is_empty() => {
                return Step::Done(Outcome::Cancel);
            }

            KeyCode::Up => self.step(1),
            KeyCode::Char('p') if ctrl => self.step(1),
            KeyCode::Down | KeyCode::Char('n') if key.code == KeyCode::Down || ctrl => {
                // Arrow-up, arrow-down: back on the prompt, as in a shell
                // without ctrlrsearch.
                if self.up && self.selected == 0 {
                    return Step::Done(Outcome::Cancel);
                }
                self.step(-1);
            }
            KeyCode::PageUp => self.step(self.rows as isize),
            KeyCode::PageDown => self.step(-(self.rows as isize)),

            KeyCode::Char('r') if ctrl => {
                self.scope = self.scope.next();
                self.rescope();
            }
            KeyCode::Char('x') if ctrl => {
                if let Some(command) = self.selected().map(str::to_owned) {
                    if !confirmed {
                        self.confirm_forget = true;
                        return Step::Continue;
                    }
                    let selected = self.selected;
                    self.history.forget(&command);
                    self.rescope();
                    self.step(selected as isize);
                    return Step::Forget(command);
                }
            }

            KeyCode::Char('u') if ctrl => self.delete(0, self.cursor),
            KeyCode::Char('w') if ctrl => self.delete(self.word_start(), self.cursor),
            KeyCode::Backspace if alt => self.delete(self.word_start(), self.cursor),
            KeyCode::Backspace => self.delete(self.cursor.saturating_sub(1), self.cursor),
            KeyCode::Char('h') if ctrl => self.delete(self.cursor.saturating_sub(1), self.cursor),
            KeyCode::Delete => self.delete_after(len),
            KeyCode::Char('d') if ctrl => self.delete_after(len),
            KeyCode::Left => self.cursor = self.cursor.saturating_sub(1),
            KeyCode::Char('b') if ctrl => self.cursor = self.cursor.saturating_sub(1),
            KeyCode::Right => self.cursor = (self.cursor + 1).min(len),
            KeyCode::Char('f') if ctrl => self.cursor = (self.cursor + 1).min(len),
            KeyCode::Home => self.cursor = 0,
            KeyCode::Char('a') if ctrl => self.cursor = 0,
            KeyCode::End => self.cursor = len,
            KeyCode::Char('e') if ctrl => self.cursor = len,

            KeyCode::Char(c) if !ctrl && !alt => self.insert(c.encode_utf8(&mut [0; 4])),
            _ => {}
        }
        Step::Continue
    }

    /// Deletes the character under the cursor.
    fn delete_after(&mut self, len: usize) {
        let cursor = self.cursor;
        self.delete(cursor, (cursor + 1).min(len));
        self.cursor = cursor;
    }

    /// Draws the list bottom-up, with the query on the last line.
    pub fn render(&mut self, frame: &mut Frame) {
        let area = frame.area();
        if area.height == 0 || area.width == 0 {
            return;
        }
        let rows = (area.height - 1) as usize;
        self.rows = rows.max(1);
        if self.selected < self.offset {
            self.offset = self.selected;
        } else if rows > 0 && self.selected >= self.offset + rows {
            self.offset = self.selected + 1 - rows;
        }

        let width = area.width.saturating_sub(GUTTER) as usize;
        for row in 0..rows {
            let Some(&hit) = self.hits.get(self.offset + row) else {
                break;
            };
            let selected = self.offset + row == self.selected;
            let text = self.history.text(hit);
            let marks = self.searcher.highlights(text, &self.query);
            let mut spans = vec![
                Span::styled(
                    if selected { MARKER } else { "  " },
                    Style::new().fg(Color::Cyan).add_modifier(Modifier::BOLD),
                ),
                Span::styled(
                    format!("{:>4} ", ago(self.now, hit.time)),
                    Style::new().add_modifier(Modifier::DIM),
                ),
            ];
            spans.extend(command(text, &marks, width, selected));
            let line = Rect {
                y: area.y + (rows - 1 - row) as u16,
                height: 1,
                ..area
            };
            frame.render_widget(Line::from(spans), line);
        }

        let input = Rect {
            y: area.y + area.height - 1,
            height: 1,
            ..area
        };
        let (status, style) = if self.confirm_forget {
            (
                "Ctrl-X again to delete".to_owned(),
                Style::new().fg(Color::Red).add_modifier(Modifier::BOLD),
            )
        } else {
            (
                format!(
                    "{}/{} · {}",
                    self.hits.len(),
                    self.candidates.len(),
                    self.scope.label()
                ),
                Style::new().add_modifier(Modifier::DIM),
            )
        };
        let typed = MARKER.width() + self.query.width();
        // On a narrow terminal the query wins: no status then.
        let wide = status.width() as u16;
        if typed + 2 + status.width() <= area.width as usize {
            frame.render_widget(
                Line::styled(status, style),
                Rect {
                    x: input.x + input.width - wide,
                    width: wide,
                    ..input
                },
            );
        }
        frame.render_widget(
            Line::from(vec![
                Span::styled(MARKER, Style::new().add_modifier(Modifier::BOLD)),
                Span::raw(self.query.as_str()),
            ]),
            Rect {
                width: (typed as u16).min(area.width),
                ..input
            },
        );
        let before: String = self.query.chars().take(self.cursor).collect();
        let x = (MARKER.width() + before.width()).min(area.width as usize - 1) as u16;
        frame.set_cursor_position(Position::new(area.x + x, input.y));
    }
}

/// `text` on one line of at most `width` columns, cut off with an ellipsis,
/// the characters at `marks` highlighted.
fn command(text: &str, marks: &[u32], width: usize, selected: bool) -> Vec<Span<'static>> {
    let base = if selected {
        Style::new().add_modifier(Modifier::BOLD)
    } else {
        Style::new()
    };
    let marked = base.fg(Color::Green).add_modifier(Modifier::BOLD);
    let fits = units(text)
        .map(shown)
        .map(UnicodeWidthStr::width)
        .sum::<usize>()
        <= width;

    let mut spans: Vec<Span<'static>> = Vec::new();
    let mut used = 0;
    let mut marks = marks.iter().peekable();
    for (i, unit) in units(text).enumerate() {
        let unit = shown(unit);
        // One column stays free for the ellipsis, unless everything fits.
        if !fits && used + unit.width() > width.saturating_sub(1) {
            if width > 0 {
                spans.push(Span::styled("…", base.add_modifier(Modifier::DIM)));
            }
            break;
        }
        used += unit.width();
        let style = if marks.next_if(|&&mark| mark as usize == i).is_some() {
            marked
        } else {
            base
        };
        match spans.last_mut() {
            Some(last) if last.style == style => last.content.to_mut().push_str(unit),
            _ => spans.push(Span::styled(unit.to_owned(), style)),
        }
    }
    spans
}

/// What stands in for a character that would break the one-line layout.
fn shown(unit: &str) -> &str {
    match unit {
        "\n" | "\r\n" | "\r" => "↵",
        "\t" => " ",
        _ if unit.chars().any(char::is_control) => "�",
        _ => unit,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::{Terminal, backend::TestBackend};

    const NOW: i64 = 1_000_000 * SEC;
    const SEC: i64 = 1_000_000_000;

    /// A history of commands that ran 1, 2, 3, … minutes ago, in that order,
    /// none of them in this session or directory.
    fn picker(commands: &[&str], up: bool, query: &str) -> Picker {
        let mut history = History::builder();
        for (i, command) in commands.iter().enumerate() {
            history.add(command, NOW - (i as i64 + 1) * 60 * SEC, false, false);
        }
        new(history, up, query)
    }

    fn new(history: crate::search::Builder, up: bool, query: &str) -> Picker {
        Picker::new(
            history.finish(),
            Options {
                up,
                query: query.to_owned(),
                now: NOW,
            },
        )
    }

    fn key(picker: &mut Picker, code: KeyCode) -> Step {
        picker.on_key(KeyEvent::new(code, KeyModifiers::NONE))
    }

    fn ctrl(picker: &mut Picker, c: char) -> Step {
        picker.on_key(KeyEvent::new(KeyCode::Char(c), KeyModifiers::CONTROL))
    }

    fn typed(picker: &mut Picker, text: &str) {
        for c in text.chars() {
            assert_eq!(key(picker, KeyCode::Char(c)), Step::Continue);
        }
    }

    /// The picker drawn on a screen of the given size, a line per row, with
    /// trailing spaces dropped.
    fn screen(picker: &mut Picker, width: u16, height: u16) -> Vec<String> {
        let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
        terminal.draw(|frame| picker.render(frame)).unwrap();
        let buffer = terminal.backend().buffer();
        (0..height)
            .map(|y| {
                let mut line = String::new();
                let mut x = 0;
                while x < width {
                    let symbol = buffer[(x, y)].symbol();
                    line.push_str(symbol);
                    // A wide character takes two cells; the second is filler.
                    x += symbol.width().max(1) as u16;
                }
                line.trim_end().to_owned()
            })
            .collect()
    }

    #[test]
    fn lists_the_most_recent_command_right_above_the_query() {
        let mut p = picker(&["git push", "cargo test", "ls -la"], false, "");
        assert_eq!(
            screen(&mut p, 40, 5),
            [
                "",
                "    3m ls -la",
                "    2m cargo test",
                ">   1m git push",
                ">                              3/3 · all",
            ]
        );
    }

    #[test]
    fn enter_runs_and_tab_edits_the_selection() {
        let mut p = picker(&["git push", "cargo test"], false, "");
        key(&mut p, KeyCode::Up);
        assert_eq!(
            key(&mut p, KeyCode::Enter),
            Step::Done(Outcome::Run("cargo test".into()))
        );
        assert_eq!(
            key(&mut p, KeyCode::Tab),
            Step::Done(Outcome::Edit("cargo test".into()))
        );
    }

    #[test]
    fn a_line_feed_counts_as_enter() {
        // What an Enter turns into when it is typed before raw mode is on.
        let mut p = picker(&["git push", "cargo test"], true, "");
        assert_eq!(
            ctrl(&mut p, 'j'),
            Step::Done(Outcome::Run("git push".into()))
        );
    }

    #[test]
    fn a_prompt_of_several_lines_becomes_a_one_line_query() {
        let mut p = picker(&["echo a b"], false, "echo a\n\tb");
        assert_eq!(p.query, "echo a  b");
        assert_eq!(p.cursor, 9);
        assert_eq!(p.selected(), Some("echo a b"));
        assert_eq!(screen(&mut p, 30, 2)[1], "> echo a  b          1/1 · all");
    }

    #[test]
    fn escape_and_ctrl_c_cancel() {
        let mut p = picker(&["ls"], false, "");
        assert_eq!(key(&mut p, KeyCode::Esc), Step::Done(Outcome::Cancel));
        assert_eq!(ctrl(&mut p, 'c'), Step::Done(Outcome::Cancel));
        assert_eq!(ctrl(&mut p, 'g'), Step::Done(Outcome::Cancel));
        assert_eq!(ctrl(&mut p, 'd'), Step::Done(Outcome::Cancel));
    }

    #[test]
    fn typing_narrows_the_list_and_selects_the_best_match() {
        let mut p = picker(&["git push", "cargo test", "git status"], false, "");
        key(&mut p, KeyCode::Up);
        typed(&mut p, "git st");
        assert_eq!(
            screen(&mut p, 40, 4),
            [
                "",
                "",
                ">   3m git status",
                "> git st                       1/3 · all"
            ]
        );
        assert_eq!(
            key(&mut p, KeyCode::Enter),
            Step::Done(Outcome::Run("git status".into()))
        );
    }

    #[test]
    fn opens_with_the_prompts_text_as_the_query() {
        let mut p = picker(&["git push", "cargo test"], false, "cargo");
        assert_eq!(p.selected(), Some("cargo test"));
        typed(&mut p, " t");
        assert_eq!(p.query, "cargo t");
    }

    #[test]
    fn when_nothing_matches_enter_hands_back_what_was_typed() {
        let mut p = picker(&["ls"], false, "");
        typed(&mut p, "kubectl");
        assert_eq!(
            key(&mut p, KeyCode::Enter),
            Step::Done(Outcome::Edit("kubectl".into()))
        );
        let mut empty = picker(&[], false, "");
        assert_eq!(key(&mut empty, KeyCode::Enter), Step::Done(Outcome::Cancel));
        assert_eq!(screen(&mut empty, 20, 2), ["", ">          0/0 · all"]);
    }

    #[test]
    fn the_selection_stops_at_both_ends() {
        let mut p = picker(&["a", "b", "c"], false, "");
        key(&mut p, KeyCode::Down);
        assert_eq!(p.selected(), Some("a"));
        for _ in 0..5 {
            key(&mut p, KeyCode::Up);
        }
        assert_eq!(p.selected(), Some("c"));
        ctrl(&mut p, 'n');
        ctrl(&mut p, 'n');
        assert_eq!(p.selected(), Some("a"));
        ctrl(&mut p, 'p');
        ctrl(&mut p, 'p');
        assert_eq!(p.selected(), Some("c"));
    }

    #[test]
    fn arrow_down_from_the_first_entry_leaves_only_when_opened_with_arrow_up() {
        let mut p = picker(&["a", "b"], true, "");
        key(&mut p, KeyCode::Up);
        assert_eq!(key(&mut p, KeyCode::Down), Step::Continue);
        assert_eq!(key(&mut p, KeyCode::Down), Step::Done(Outcome::Cancel));
        let mut p = picker(&["a", "b"], false, "");
        assert_eq!(key(&mut p, KeyCode::Down), Step::Continue);
    }

    #[test]
    fn arrow_up_starts_with_this_sessions_last_command() {
        let mut history = History::builder();
        history.add("from another terminal", NOW - SEC, false, false);
        history.add("typed here", NOW - 60 * SEC, false, true);
        let mut p = new(history, true, "");
        assert_eq!(p.selected(), Some("typed here"));
        assert_eq!(
            screen(&mut p, 40, 3),
            [
                "    1s from another terminal",
                ">   1m typed here",
                ">                              2/2 · all",
            ]
        );
    }

    #[test]
    fn ctrl_r_cycles_through_directory_and_session() {
        let mut history = History::builder();
        history.add("anywhere", NOW - SEC, false, false);
        history.add("in this directory", NOW - 2 * SEC, true, false);
        history.add("in this session", NOW - 3 * SEC, false, true);
        let mut p = new(history, false, "in");
        assert_eq!(p.hits.len(), 2);
        ctrl(&mut p, 'r');
        assert_eq!(p.selected(), Some("in this directory"));
        assert_eq!(
            screen(&mut p, 40, 2),
            [
                ">   2s in this directory",
                "> in                     1/1 · directory"
            ]
        );
        ctrl(&mut p, 'r');
        assert_eq!(p.selected(), Some("in this session"));
        assert_eq!(
            screen(&mut p, 40, 2)[1],
            "> in                       1/1 · session"
        );
        ctrl(&mut p, 'r');
        assert_eq!(p.hits.len(), 2);
    }

    #[test]
    fn scrolls_to_keep_the_selection_in_view() {
        let commands: Vec<String> = (1..=9).map(|i| format!("cmd {i}")).collect();
        let commands: Vec<&str> = commands.iter().map(String::as_str).collect();
        let mut p = picker(&commands, false, "");
        screen(&mut p, 30, 4);
        for _ in 0..4 {
            key(&mut p, KeyCode::Up);
        }
        assert_eq!(
            screen(&mut p, 30, 4)[..3],
            [">   5m cmd 5", "    4m cmd 4", "    3m cmd 3"]
        );
        key(&mut p, KeyCode::PageUp);
        assert_eq!(p.selected(), Some("cmd 8"));
        key(&mut p, KeyCode::PageUp);
        assert_eq!(p.selected(), Some("cmd 9"));
        assert_eq!(screen(&mut p, 30, 4)[0], ">   9m cmd 9");
        key(&mut p, KeyCode::PageDown);
        key(&mut p, KeyCode::PageDown);
        key(&mut p, KeyCode::PageDown);
        assert_eq!(
            screen(&mut p, 30, 4)[..3],
            ["    3m cmd 3", "    2m cmd 2", ">   1m cmd 1"]
        );
    }

    #[test]
    fn edits_the_query_like_a_shell_line() {
        let mut p = picker(&[], false, "");
        typed(&mut p, "git  commit");
        ctrl(&mut p, 'w');
        assert_eq!(p.query, "git  ");
        ctrl(&mut p, 'w');
        assert_eq!(p.query, "");
        typed(&mut p, "häuser");
        key(&mut p, KeyCode::Left);
        key(&mut p, KeyCode::Left);
        key(&mut p, KeyCode::Backspace);
        assert_eq!(p.query, "häuer");
        key(&mut p, KeyCode::Delete);
        assert_eq!(p.query, "häur");
        key(&mut p, KeyCode::Home);
        key(&mut p, KeyCode::Backspace);
        key(&mut p, KeyCode::Right);
        typed(&mut p, "x");
        assert_eq!(p.query, "hxäur");
        key(&mut p, KeyCode::End);
        key(&mut p, KeyCode::Delete);
        typed(&mut p, "!");
        assert_eq!(p.query, "hxäur!");
        ctrl(&mut p, 'a');
        ctrl(&mut p, 'f');
        ctrl(&mut p, 'd');
        assert_eq!(p.query, "häur!");
        ctrl(&mut p, 'e');
        ctrl(&mut p, 'b');
        ctrl(&mut p, 'u');
        assert_eq!(p.query, "!");
        p.on_key(KeyEvent::new(KeyCode::Backspace, KeyModifiers::ALT));
        assert_eq!(p.query, "!");
        key(&mut p, KeyCode::End);
        p.on_key(KeyEvent::new(KeyCode::Backspace, KeyModifiers::ALT));
        assert_eq!(p.query, "");
    }

    #[test]
    fn keys_with_alt_or_other_ctrl_combinations_type_nothing() {
        let mut p = picker(&["ls"], false, "");
        p.on_key(KeyEvent::new(KeyCode::Char('x'), KeyModifiers::ALT));
        ctrl(&mut p, 'z');
        assert_eq!(p.query, "");
    }

    #[test]
    fn a_paste_goes_into_the_query_on_one_line() {
        let mut p = picker(&["echo one two"], false, "");
        p.paste("one\r\n\ttwo");
        assert_eq!(p.query, "one   two");
        assert_eq!(p.selected(), Some("echo one two"));
    }

    #[test]
    fn ctrl_x_twice_forgets_the_selected_command() {
        let mut p = picker(&["a", "export TOKEN=x", "c"], false, "");
        key(&mut p, KeyCode::Up);
        // The first one asks, where the status was.
        assert_eq!(ctrl(&mut p, 'x'), Step::Continue);
        assert_eq!(screen(&mut p, 30, 2)[1], ">       Ctrl-X again to delete");
        assert_eq!(ctrl(&mut p, 'x'), Step::Forget("export TOKEN=x".into()));
        // The selection stays where it was, now on the next older command.
        assert_eq!(p.selected(), Some("c"));
        ctrl(&mut p, 'x');
        assert_eq!(ctrl(&mut p, 'x'), Step::Forget("c".into()));
        assert_eq!(p.selected(), Some("a"));
        ctrl(&mut p, 'x');
        assert_eq!(ctrl(&mut p, 'x'), Step::Forget("a".into()));
        assert_eq!(ctrl(&mut p, 'x'), Step::Continue);
        assert_eq!(ctrl(&mut p, 'x'), Step::Continue);
        assert_eq!(screen(&mut p, 20, 2), ["", ">          0/0 · all"]);
    }

    #[test]
    fn anything_between_two_ctrl_x_deletes_nothing() {
        let mut p = picker(&["a", "b", "c"], false, "");
        ctrl(&mut p, 'x');
        key(&mut p, KeyCode::Up);
        assert_eq!(ctrl(&mut p, 'x'), Step::Continue, "asks again, for b");
        p.paste("c");
        assert_eq!(ctrl(&mut p, 'x'), Step::Continue, "asks again, for c");
        assert_eq!(ctrl(&mut p, 'x'), Step::Forget("c".into()));
    }

    #[test]
    fn long_and_multi_line_commands_stay_on_one_line() {
        let mut p = picker(
            &[
                "curl https://example.com/a/very/long/path",
                "for f in *; do\n\techo $f\ndone",
            ],
            false,
            "",
        );
        assert_eq!(
            screen(&mut p, 30, 3),
            [
                "    2m for f in *; do↵ echo $…",
                ">   1m curl https://example.c…",
                ">                    2/2 · all",
            ]
        );
    }

    #[test]
    fn wide_characters_are_cut_at_the_right_width() {
        let mut p = picker(&["echo 日本語のテキスト"], false, "");
        // 13 columns for the command: "echo " and three 2-column characters
        // make 11, a fourth would leave no room for the ellipsis.
        assert_eq!(screen(&mut p, 20, 2)[0], ">   1m echo 日本語…");
    }

    #[test]
    fn highlights_matches_and_the_selection() {
        let mut p = picker(&["git push", "cargo test"], false, "pu");
        let mut terminal = Terminal::new(TestBackend::new(30, 2)).unwrap();
        terminal.draw(|frame| p.render(frame)).unwrap();
        let buffer = terminal.backend().buffer();
        let style = |x: u16| buffer[(x, 0)].style();
        // ">   1m git push": the match "pu" is green, the whole row bold.
        assert_eq!(buffer[(11, 0)].symbol(), "p");
        assert_eq!(style(11).fg, Some(Color::Green));
        assert_eq!(style(12).fg, Some(Color::Green));
        assert_ne!(style(13).fg, Some(Color::Green));
        assert!(style(7).add_modifier.contains(Modifier::BOLD));
        assert_eq!(style(0).fg, Some(Color::Cyan));
    }

    #[test]
    fn the_status_is_dim_the_query_is_not() {
        let mut p = picker(&["ls"], false, "ls");
        let mut terminal = Terminal::new(TestBackend::new(30, 2)).unwrap();
        terminal.draw(|frame| p.render(frame)).unwrap();
        let buffer = terminal.backend().buffer();
        let dim = |x: u16| buffer[(x, 1)].style().add_modifier.contains(Modifier::DIM);
        assert_eq!(buffer[(2, 1)].symbol(), "l");
        assert!(!dim(2), "the query");
        assert!(!dim(10), "the gap");
        assert_eq!(buffer[(29, 1)].symbol(), "l");
        assert!(dim(29), "the status");
    }

    #[test]
    fn the_cursor_sits_in_the_query() {
        let mut p = picker(&[], false, "");
        typed(&mut p, "日本");
        key(&mut p, KeyCode::Left);
        let mut terminal = Terminal::new(TestBackend::new(30, 3)).unwrap();
        terminal.draw(|frame| p.render(frame)).unwrap();
        terminal
            .backend_mut()
            .assert_cursor_position(Position::new(4, 2));
    }

    #[test]
    fn a_narrow_terminal_drops_the_status_before_the_query() {
        let mut p = picker(&["ls"], false, "a long query");
        assert_eq!(screen(&mut p, 16, 2)[1], "> a long query");
        assert_eq!(screen(&mut p, 8, 2)[1], "> a long");
        assert_eq!(screen(&mut p, 1, 1), [">"]);
    }
}
