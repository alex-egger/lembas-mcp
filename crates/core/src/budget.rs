//! A ceiling on what one tool result may carry, and the accounting to say what was dropped.
//!
//! A tool result is read by a model, not by a person with a scrollbar. The default budget
//! here is small on purpose; a server that needs more should say why in its own code.

use std::borrow::Cow;

/// How much a single tool result may carry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Budget {
    /// Most bytes the result may occupy.
    pub max_bytes: usize,
    /// Most rows the result may carry.
    pub max_rows: usize,
}

impl Budget {
    pub const fn new(max_bytes: usize, max_rows: usize) -> Self {
        Self {
            max_bytes,
            max_rows,
        }
    }

    /// A ceiling on rows alone, for an answer whose rows cannot be measured.
    ///
    /// The byte ceiling is left to the caller, which knows how its rows serialize.
    pub const fn rows(max_rows: usize) -> Self {
        Self {
            max_bytes: usize::MAX,
            max_rows,
        }
    }
}

impl Default for Budget {
    fn default() -> Self {
        Self {
            max_bytes: 2_000,
            max_rows: 20,
        }
    }
}

/// The rows that fit, and how many did not.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fitted<T> {
    pub kept: Vec<T>,
    pub dropped: usize,
}

impl<T> Fitted<T> {
    /// True when nothing was left out, so a caller need not print a caveat.
    pub fn is_complete(&self) -> bool {
        self.dropped == 0
    }
}

/// Keep the leading rows that fit both ceilings, then say how many did not.
///
/// `size` returns what one row costs in bytes, which is the caller's business because only
/// the caller knows how its rows serialize; a row that cannot be measured should return
/// `usize::MAX`, so that it is dropped rather than emitted at an unknown size.
///
/// The byte ceiling covers the rows as a JSON array: two brackets, and a comma before
/// every row but the first. Each row is measured once, so this stays linear however many
/// rows come in.
///
/// Order is preserved, as it is in [`fit_lines`]: once a row does not fit, every later row
/// is counted as dropped rather than sneaking in because it happened to be short. A single
/// row wider than the whole ceiling therefore empties the answer, and `dropped` says so.
///
/// [`Budget::rows`] sets no byte ceiling, so with it only `max_rows` applies.
pub fn fit_rows<T>(mut rows: Vec<T>, budget: Budget, size: impl Fn(&T) -> usize) -> Fitted<T> {
    let mut kept = 0usize;
    let mut used = 2usize;
    while kept < rows.len() && kept < budget.max_rows {
        let cost = size(&rows[kept]).saturating_add(usize::from(kept > 0));
        if used.saturating_add(cost) > budget.max_bytes {
            break;
        }
        used = used.saturating_add(cost);
        kept += 1;
    }

    let dropped = rows.len() - kept;
    rows.truncate(kept);
    Fitted {
        kept: rows,
        dropped,
    }
}

/// Keep the leading lines that fit both ceilings, then say how many were left out.
///
/// Order is preserved: once a line does not fit, every later line is counted as dropped
/// rather than sneaking in because it happened to be short.
///
/// The note about what was left out is counted against `max_bytes` like any other line, so
/// the string returned fits the ceiling. A ceiling too small to hold the note at all is the
/// one exception: the note is then returned on its own, because an answer that says nothing
/// about what it dropped is worse than one that overshoots by a few bytes.
pub fn fit_lines(text: &str, budget: Budget) -> String {
    let lines: Vec<&str> = text.lines().collect();

    // The longest prefix that fits both ceilings on its own.
    let mut kept = 0usize;
    let mut used = 0usize;
    for line in &lines {
        // +1 for the newline this line will carry.
        let cost = line.len() + 1;
        if kept >= budget.max_rows || used.saturating_add(cost) > budget.max_bytes {
            break;
        }
        used += cost;
        kept += 1;
    }

    // The note is part of the answer, so give lines back from the end until it fits too.
    let mut dropped = lines.len() - kept;
    while dropped > 0 && kept > 0 && used.saturating_add(note(dropped).len()) > budget.max_bytes {
        kept -= 1;
        used -= lines[kept].len() + 1;
        dropped += 1;
    }

    let mut out = String::new();
    for line in &lines[..kept] {
        out.push_str(line);
        out.push('\n');
    }
    if dropped > 0 {
        out.push_str(&note(dropped));
    }
    out
}

/// The line that says how many were left out.
fn note(dropped: usize) -> String {
    format!("({dropped} more lines omitted)\n")
}

/// Shorten `text` to `max_bytes`, keeping the head and the tail.
///
/// The middle goes because the ends carry the most meaning in a log or a table: what
/// happened first and what happened last. Returns the input untouched when it already
/// fits, and never splits a character.
pub fn truncate_middle(text: &str, max_bytes: usize) -> Cow<'_, str> {
    if text.len() <= max_bytes {
        return Cow::Borrowed(text);
    }

    const MARKER: &str = "\n...\n";
    if max_bytes <= MARKER.len() {
        let end = floor_boundary(text, max_bytes);
        return Cow::Owned(text[..end].to_string());
    }

    let keep = max_bytes - MARKER.len();
    let head_end = floor_boundary(text, keep / 2);
    let tail_start = ceil_boundary(text, text.len() - (keep - keep / 2));
    if tail_start <= head_end {
        return Cow::Owned(text[..head_end].to_string());
    }

    let mut out = String::with_capacity(max_bytes);
    out.push_str(&text[..head_end]);
    out.push_str(MARKER);
    out.push_str(&text[tail_start..]);
    Cow::Owned(out)
}

/// The largest index at or below `i` that starts a character.
fn floor_boundary(s: &str, mut i: usize) -> usize {
    if i > s.len() {
        i = s.len();
    }
    while i > 0 && !s.is_char_boundary(i) {
        i -= 1;
    }
    i
}

/// The smallest index at or above `i` that starts a character.
fn ceil_boundary(s: &str, mut i: usize) -> usize {
    if i > s.len() {
        i = s.len();
    }
    while i < s.len() && !s.is_char_boundary(i) {
        i += 1;
    }
    i
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn budget_default_is_small() {
        let b = Budget::default();
        assert_eq!(b.max_bytes, 2_000);
        assert_eq!(b.max_rows, 20);
    }

    #[test]
    fn fit_lines_keeps_order_and_reports_the_rest() {
        let text = "one\ntwo\nthree\nfour\n";
        let out = fit_lines(text, Budget::new(1_000, 2));
        assert_eq!(out, "one\ntwo\n(2 more lines omitted)\n");
    }

    #[test]
    fn fit_lines_stops_at_the_byte_ceiling() {
        let line = "a".repeat(100);
        let text = format!("{line}\n{line}\n{line}\n{line}\n");
        // Three 101-byte lines would fit in 250, but the note does not fit beside them.
        let out = fit_lines(&text, Budget::new(250, 100));
        assert_eq!(out, format!("{line}\n{line}\n(2 more lines omitted)\n"));
        assert!(out.len() <= 250);
    }

    #[test]
    fn fit_lines_counts_the_note_against_the_byte_ceiling() {
        let line = "a".repeat(100);
        let text = format!("{line}\n{line}\n{line}\n{line}\n");
        // Two lines fit in 210 and the note does not, so one line is given back to it.
        let out = fit_lines(&text, Budget::new(210, 100));
        assert_eq!(out, format!("{line}\n(3 more lines omitted)\n"));
        assert!(out.len() <= 210);
    }

    #[test]
    fn fit_lines_keeps_the_note_when_nothing_else_fits() {
        // A ceiling too small for the note is the one case where the result is longer:
        // saying what was dropped matters more than staying inside ten bytes.
        let out = fit_lines("aaaa\nbbbb\ncccc\n", Budget::new(10, 100));
        assert_eq!(out, "(3 more lines omitted)\n");
    }

    #[test]
    fn fit_lines_does_not_let_a_short_line_sneak_past_a_long_one() {
        let text = "aaaaaaaaaaaaaaaaaaaa\nb\n";
        let out = fit_lines(text, Budget::new(10, 100));
        assert_eq!(out, "(2 more lines omitted)\n");
    }

    #[test]
    fn fit_lines_leaves_a_short_result_alone() {
        let text = "one\ntwo\n";
        assert_eq!(fit_lines(text, Budget::default()), text);
    }

    #[test]
    fn fit_rows_reports_what_it_dropped() {
        let fitted = fit_rows(vec![1, 2, 3, 4, 5], Budget::new(1_000, 2), |_| 0);
        assert_eq!(fitted.kept, vec![1, 2]);
        assert_eq!(fitted.dropped, 3);
        assert!(!fitted.is_complete());
    }

    #[test]
    fn fit_rows_counts_the_brackets_and_the_commas() {
        // `[` + 4 + `,` + 4 + `]` is 11 bytes, which is exactly the ceiling.
        let fitted = fit_rows(vec!["aaaa", "bbbb", "cccc"], Budget::new(11, 10), |row| {
            row.len()
        });
        assert_eq!(fitted.kept, vec!["aaaa", "bbbb"]);
        assert_eq!(fitted.dropped, 1);
    }

    #[test]
    fn fit_rows_stops_at_the_byte_ceiling() {
        let fitted = fit_rows(vec!["aaaa", "bbbb", "cccc"], Budget::new(10, 10), |row| {
            row.len()
        });
        // One row is 6 bytes with its brackets; the second would make 11.
        assert_eq!(fitted.kept, vec!["aaaa"]);
        assert_eq!(fitted.dropped, 2);
    }

    #[test]
    fn fit_rows_does_not_let_a_short_row_sneak_past_a_long_one() {
        let fitted = fit_rows(
            vec!["aaaaaaaaaaaaaaaaaaaa", "b"],
            Budget::new(10, 10),
            |row| row.len(),
        );
        assert!(fitted.kept.is_empty());
        assert_eq!(fitted.dropped, 2);
    }

    #[test]
    fn fit_rows_drops_a_row_it_cannot_measure() {
        let fitted = fit_rows(vec!["a", "b"], Budget::new(1_000, 10), |row| {
            if *row == "a" { usize::MAX } else { 1 }
        });
        assert!(fitted.kept.is_empty());
        assert_eq!(fitted.dropped, 2);
    }

    #[test]
    fn fit_rows_ignores_size_when_there_is_no_byte_ceiling() {
        let fitted = fit_rows(vec![1, 2, 3], Budget::rows(2), |_| usize::MAX);
        assert_eq!(fitted.kept, vec![1, 2]);
        assert_eq!(fitted.dropped, 1);
    }

    #[test]
    fn fit_rows_keeps_everything_that_fits() {
        let fitted = fit_rows(vec!["a", "b"], Budget::new(100, 10), |row| row.len());
        assert_eq!(fitted.kept, vec!["a", "b"]);
        assert!(fitted.is_complete());
    }

    #[test]
    fn truncate_middle_borrows_when_it_fits() {
        let out = truncate_middle("short", 100);
        assert!(matches!(out, Cow::Borrowed(_)));
        assert_eq!(out, "short");
    }

    #[test]
    fn truncate_middle_keeps_both_ends() {
        let text = "HEAD-middle-TAIL";
        // Four bytes of head and five of tail, around a five-byte marker.
        let out = truncate_middle(text, 14);
        assert!(out.starts_with("HEAD"));
        assert!(out.ends_with("TAIL"));
        assert!(out.len() <= 14);
    }

    #[test]
    fn truncate_middle_gives_the_ends_what_the_budget_allows() {
        // The same text with less room keeps less of each end, and still fits.
        let out = truncate_middle("HEAD-middle-TAIL", 12);
        assert!(out.starts_with("HEA"));
        assert!(out.ends_with("TAIL"));
        assert!(out.len() <= 12);
    }

    #[test]
    fn truncate_middle_never_splits_a_character() {
        // Each of these is three bytes.
        let text = "\u{4e2d}\u{6587}\u{6d4b}\u{8bd5}\u{6587}\u{672c}";
        let out = truncate_middle(text, 14);
        assert!(out.is_char_boundary(out.len()));
        assert!(out.len() <= 14);
    }
}
