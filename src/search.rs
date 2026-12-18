use nucleo_matcher::pattern::{AtomKind, CaseMatching, Normalization, Pattern};
use nucleo_matcher::{Config, Matcher, Utf32Str};
use std::collections::HashMap;

/// Which part of the history the picker looks at. Ctrl-R cycles through them.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Scope {
    All,
    Directory,
    Session,
}

impl Scope {
    pub fn next(self) -> Self {
        match self {
            Scope::All => Scope::Directory,
            Scope::Directory => Scope::Session,
            Scope::Session => Scope::All,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Scope::All => "all",
            Scope::Directory => "directory",
            Scope::Session => "session",
        }
    }
}

/// One distinct command line and when it last ran, in nanoseconds since the
/// Unix epoch: anywhere, in the current directory, in the current session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Command {
    pub text: String,
    pub last: i64,
    pub last_here: Option<i64>,
    pub last_session: Option<i64>,
}

/// A command as listed in the picker: its index among the history's commands
/// and the time shown next to it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Hit {
    pub command: u32,
    pub time: i64,
}

/// The history as the picker needs it: every distinct command once, the most
/// recently used first.
#[derive(Debug, Default)]
pub struct History {
    commands: Vec<Command>,
}

#[derive(Default)]
struct Times {
    last: Option<i64>,
    here: Option<i64>,
    session: Option<i64>,
}

/// Collects history rows, in any order, into a [`History`].
#[derive(Default)]
pub struct Builder {
    seen: HashMap<String, Times>,
}

impl Builder {
    /// One run of `text` at `time`; `here` and `session` say whether it ran in
    /// the current directory and in the current shell session.
    pub fn add(&mut self, text: &str, time: i64, here: bool, session: bool) {
        // Looked up by &str first: most rows repeat a command already seen,
        // and those must not cost an allocation each.
        let times = match self.seen.get_mut(text) {
            Some(times) => times,
            None => self.seen.entry(text.to_owned()).or_default(),
        };
        times.last = times.last.max(Some(time));
        if here {
            times.here = times.here.max(Some(time));
        }
        if session {
            times.session = times.session.max(Some(time));
        }
    }

    pub fn finish(self) -> History {
        let mut commands: Vec<Command> = self
            .seen
            .into_iter()
            .map(|(text, times)| Command {
                text,
                last: times.last.unwrap_or(0),
                last_here: times.here,
                last_session: times.session,
            })
            .collect();
        commands.sort_unstable_by(|a, b| b.last.cmp(&a.last).then_with(|| a.text.cmp(&b.text)));
        History { commands }
    }
}

impl History {
    pub fn builder() -> Builder {
        Builder::default()
    }

    #[cfg(test)]
    pub fn commands(&self) -> &[Command] {
        &self.commands
    }

    pub fn text(&self, hit: Hit) -> &str {
        &self.commands[hit.command as usize].text
    }

    /// Drops a command. Hits made before this point at the wrong commands
    /// afterwards: ask for [`History::candidates`] again.
    pub fn forget(&mut self, text: &str) {
        self.commands.retain(|c| c.text != text);
    }

    /// The commands of `scope`, the most recently used first. With
    /// `session_first`, `Scope::All` lists what ran in this session before
    /// everything else, the way arrow-up walks a shell's own history first.
    pub fn candidates(&self, scope: Scope, session_first: bool) -> Vec<Hit> {
        let by = |time: fn(&Command) -> Option<i64>| {
            let mut hits: Vec<Hit> = self
                .commands
                .iter()
                .enumerate()
                .filter_map(|(i, c)| {
                    time(c).map(|time| Hit {
                        command: i as u32,
                        time,
                    })
                })
                .collect();
            // Stable: equal times keep the order of `commands`.
            hits.sort_by_key(|hit| std::cmp::Reverse(hit.time));
            hits
        };
        match scope {
            Scope::Directory => by(|c| c.last_here),
            Scope::Session => by(|c| c.last_session),
            Scope::All if session_first => {
                let mut hits = by(|c| c.last_session);
                hits.extend(by(|c| match c.last_session {
                    Some(_) => None,
                    None => Some(c.last),
                }));
                hits
            }
            Scope::All => by(|c| Some(c.last)),
        }
    }
}

/// Matches a query against commands. A query is words separated by spaces;
/// a command matches if every word does.
pub struct Searcher {
    matcher: Matcher,
    buf: Vec<char>,
}

impl Default for Searcher {
    fn default() -> Self {
        Searcher {
            matcher: Matcher::new(Config::DEFAULT),
            buf: Vec::new(),
        }
    }
}

/// Lower case matches either case, an upper-case letter only itself.
fn pattern(query: &str, kind: AtomKind) -> Pattern {
    Pattern::new(query, CaseMatching::Smart, Normalization::Smart, kind)
}

impl Searcher {
    /// The `candidates` matching `query`, in two groups: first the commands
    /// that contain every word as written, in the order given (most recent
    /// first); then the ones that only match fuzzily (the letters of each word
    /// in order, with gaps), best match first.
    pub fn search(&mut self, history: &History, candidates: &[Hit], query: &str) -> Vec<Hit> {
        if query.trim().is_empty() {
            return candidates.to_vec();
        }
        let exact = pattern(query, AtomKind::Substring);
        let fuzzy = pattern(query, AtomKind::Fuzzy);
        let mut hits = Vec::new();
        let mut loose: Vec<(u32, Hit)> = Vec::new();
        for &hit in candidates {
            let text = haystack(history.text(hit), &mut self.buf);
            if exact.score(text, &mut self.matcher).is_some() {
                hits.push(hit);
            } else if let Some(score) = fuzzy.score(text, &mut self.matcher) {
                loose.push((score, hit));
            }
        }
        // Stable: equal scores keep the more recent command first.
        loose.sort_by_key(|&(score, _)| std::cmp::Reverse(score));
        hits.extend(loose.into_iter().map(|(_, hit)| hit));
        hits
    }

    /// Which characters of `text` to highlight for `query`, ascending. They
    /// count the way [`units`] splits a text.
    pub fn highlights(&mut self, text: &str, query: &str) -> Vec<u32> {
        let mut indices = Vec::new();
        if query.trim().is_empty() {
            return indices;
        }
        let haystack = haystack(text, &mut self.buf);
        let exact = pattern(query, AtomKind::Substring);
        if exact
            .indices(haystack, &mut self.matcher, &mut indices)
            .is_none()
        {
            indices.clear();
            pattern(query, AtomKind::Fuzzy).indices(haystack, &mut self.matcher, &mut indices);
        }
        indices.sort_unstable();
        indices.dedup();
        indices
    }
}

/// `text` for the matcher, in the same units as [`units`] splits it into.
/// Not `Utf32Str::new`: for text whose grapheme clusters all start with an
/// ASCII character (an "e" with a combining accent) that counts in bytes
/// again, and the highlights would land beside the match.
fn haystack<'a>(text: &'a str, buf: &'a mut Vec<char>) -> Utf32Str<'a> {
    use unicode_segmentation::UnicodeSegmentation;
    if text.is_ascii() {
        return Utf32Str::Ascii(text.as_bytes());
    }
    buf.clear();
    buf.extend(text.graphemes(true).filter_map(|g| g.chars().next()));
    Utf32Str::Unicode(buf)
}

/// Splits `text` into the units the matcher counts in: bytes for ASCII,
/// grapheme clusters for anything else.
pub fn units(text: &str) -> Box<dyn Iterator<Item = &str> + '_> {
    use unicode_segmentation::UnicodeSegmentation;
    if text.is_ascii() {
        Box::new((0..text.len()).map(move |i| &text[i..=i]))
    } else {
        Box::new(text.graphemes(true))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Rows of (command, time, in this directory, in this session).
    fn history(rows: &[(&str, i64, bool, bool)]) -> History {
        let mut builder = History::builder();
        for &(text, time, here, session) in rows {
            builder.add(text, time, here, session);
        }
        builder.finish()
    }

    fn texts<'a>(history: &'a History, hits: &[Hit]) -> Vec<&'a str> {
        hits.iter().map(|&h| history.text(h)).collect()
    }

    fn search<'a>(history: &'a History, query: &str) -> Vec<&'a str> {
        let candidates = history.candidates(Scope::All, false);
        let hits = Searcher::default().search(history, &candidates, query);
        texts(history, &hits)
    }

    #[test]
    fn lists_each_command_once_most_recent_first() {
        let h = history(&[
            ("ls", 1, false, false),
            ("git status", 2, false, false),
            ("ls", 5, false, false),
            ("make", 3, false, false),
        ]);
        let all = h.candidates(Scope::All, false);
        assert_eq!(texts(&h, &all), ["ls", "make", "git status"]);
        assert_eq!(all[0].time, 5);
    }

    #[test]
    fn rows_can_arrive_in_any_order() {
        let h = history(&[
            ("b", 9, false, false),
            ("a", 1, true, true),
            ("b", 4, true, false),
        ]);
        assert_eq!(
            h.commands()[0],
            Command {
                text: "b".into(),
                last: 9,
                last_here: Some(4),
                last_session: None
            }
        );
    }

    #[test]
    fn directory_and_session_scopes_order_by_their_own_last_use() {
        let h = history(&[
            ("cargo test", 1, true, false),
            ("cargo test", 9, false, false),
            ("ls", 2, true, true),
            ("vim", 3, false, true),
            ("top", 8, false, false),
        ]);
        let dir = h.candidates(Scope::Directory, false);
        assert_eq!(texts(&h, &dir), ["ls", "cargo test"]);
        // The time shown is the last run in this directory, not the last anywhere.
        assert_eq!(dir[1].time, 1);
        let session = h.candidates(Scope::Session, false);
        assert_eq!(texts(&h, &session), ["vim", "ls"]);
    }

    #[test]
    fn arrow_up_lists_this_sessions_commands_before_the_rest() {
        let h = history(&[
            ("other terminal, just now", 9, false, false),
            ("here, a while ago", 2, false, true),
            ("here, earlier", 1, false, true),
            ("old", 0, false, false),
        ]);
        let up = h.candidates(Scope::All, true);
        assert_eq!(
            texts(&h, &up),
            [
                "here, a while ago",
                "here, earlier",
                "other terminal, just now",
                "old"
            ]
        );
        assert_eq!(h.candidates(Scope::All, true).len(), h.commands().len());
    }

    #[test]
    fn every_word_has_to_match() {
        let h = history(&[
            ("docker run -it alpine", 3, false, false),
            ("docker ps", 2, false, false),
            ("run tests", 1, false, false),
        ]);
        assert_eq!(search(&h, "docker run"), ["docker run -it alpine"]);
        assert_eq!(search(&h, "run docker"), ["docker run -it alpine"]);
        assert_eq!(
            search(&h, "  "),
            ["docker run -it alpine", "docker ps", "run tests"]
        );
    }

    #[test]
    fn literal_matches_come_first_by_recency_then_fuzzy_ones_by_quality() {
        let h = history(&[
            ("ping archmage", 9, false, false),
            ("git commit -m wip", 8, false, false),
            ("echo gcm", 2, false, false),
            ("gcm", 1, false, false),
        ]);
        // "gcm" as written beats the recent commands that merely contain
        // g…c…m; among those, word starts beat scattered letters, however
        // recent.
        assert_eq!(
            search(&h, "gcm"),
            ["echo gcm", "gcm", "git commit -m wip", "ping archmage"]
        );
    }

    #[test]
    fn lower_case_ignores_case_upper_case_does_not() {
        let h = history(&[
            ("export FOO=1", 2, false, false),
            ("echo foo", 1, false, false),
        ]);
        assert_eq!(search(&h, "foo"), ["export FOO=1", "echo foo"]);
        assert_eq!(search(&h, "FOO"), ["export FOO=1"]);
    }

    #[test]
    fn one_upper_case_letter_makes_the_whole_word_exact() {
        let h = history(&[
            ("cat Makefile", 3, false, false),
            ("make test", 2, false, false),
            ("MAKE_OPTS=-j8 ./configure", 1, false, false),
        ]);
        assert_eq!(search(&h, "Make"), ["cat Makefile"]);
        assert_eq!(search(&h, "make TEST"), [] as [&str; 0]);
        // Word by word: "configure" still matches either case.
        assert_eq!(search(&h, "MAKE configure"), ["MAKE_OPTS=-j8 ./configure"]);
    }

    #[test]
    fn accents_count_only_when_typed() {
        let h = history(&[
            ("cd über", 2, false, false),
            ("uber --help", 1, false, false),
        ]);
        // Found without its accent, though after what has the word as typed.
        assert_eq!(search(&h, "uber"), ["uber --help", "cd über"]);
        assert_eq!(search(&h, "über"), ["cd über"]);
    }

    #[test]
    fn query_characters_have_no_special_meaning() {
        let h = history(&[
            ("ls !$", 3, false, false),
            ("grep '^a$' f", 2, false, false),
            ("echo plain", 1, false, false),
        ]);
        assert_eq!(search(&h, "!$"), ["ls !$"]);
        assert_eq!(search(&h, "'^a$'"), ["grep '^a$' f"]);
    }

    #[test]
    fn highlights_the_matched_characters() {
        let mut s = Searcher::default();
        assert_eq!(s.highlights("git status", "stat"), [4, 5, 6, 7]);
        assert_eq!(s.highlights("git status", "st gi"), [0, 1, 4, 5]);
        assert_eq!(s.highlights("git commit -m", "gcm"), [0, 4, 12]);
        assert_eq!(s.highlights("git status", ""), [] as [u32; 0]);
        assert_eq!(s.highlights("git status", "zzz"), [] as [u32; 0]);
    }

    #[test]
    fn highlights_count_graphemes_in_non_ascii_text() {
        let mut s = Searcher::default();
        let text = "echo 'grüße' > übung.txt";
        let marked: Vec<&str> = {
            let units: Vec<&str> = units(text).collect();
            s.highlights(text, "übung")
                .iter()
                .map(|&i| units[i as usize])
                .collect()
        };
        assert_eq!(marked, ["ü", "b", "u", "n", "g"]);
    }

    #[test]
    fn highlights_stay_in_place_after_a_decomposed_accent() {
        // "é" as "e" plus a combining accent, the way macOS spells file names.
        let mut s = Searcher::default();
        let text = "cd Cafe\u{301}/ && git status";
        let all: Vec<&str> = units(text).collect();
        let marked: String = s
            .highlights(text, "status")
            .iter()
            .map(|&i| all[i as usize])
            .collect();
        assert_eq!(marked, "status");
        assert_eq!(s.highlights(text, "cafe"), [3, 4, 5, 6]);
    }

    #[test]
    fn forgetting_a_command_removes_it() {
        let mut h = history(&[("secret", 2, false, false), ("ls", 1, false, false)]);
        h.forget("secret");
        assert_eq!(search(&h, ""), ["ls"]);
    }
}
