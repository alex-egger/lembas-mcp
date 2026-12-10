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

    /// A ceiling on rows alone, for an answer returned as data rather than as text.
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

/// Keep at most `budget.max_rows` rows, in the order given.
///
/// This counts rows only. It cannot know how large a row is; use [`fit_lines`] when the
/// result is text and the byte ceiling matters too.
pub fn fit_rows<T>(mut rows: Vec<T>, budget: Budget) -> Fitted<T> {
    if rows.len() <= budget.max_rows {
        return Fitted {
            kept: rows,
            dropped: 0,
        };
    }
    let dropped = rows.len() - budget.max_rows;
    rows.truncate(budget.max_rows);
    Fitted {
        kept: rows,
        dropped,
    }
}

/// Keep the leading lines that fit both ceilings, then say how many were left out.
///
/// Order is preserved: once a line does not fit, every later line is counted as dropped
/// rather than sneaking in because it happened to be short.
pub fn fit_lines(text: &str, budget: Budget) -> String {
    let mut out = String::new();
    let mut kept = 0usize;
    let mut dropped = 0usize;
    let mut full = false;

    for line in text.lines() {
        if full {
            dropped += 1;
            continue;
        }
        // +1 for the newline this line will carry.
        if kept >= budget.max_rows || out.len() + line.len() + 1 > budget.max_bytes {
            full = true;
            dropped += 1;
            continue;
        }
        out.push_str(line);
        out.push('\n');
        kept += 1;
    }

    if dropped > 0 {
        out.push_str(&format!("({dropped} more lines omitted)\n"));
    }
    out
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
        let text = "aaaa\nbbbb\ncccc\n";
        // Room for two 4-byte lines and their newlines, not a third.
        let out = fit_lines(text, Budget::new(10, 100));
        assert_eq!(out, "aaaa\nbbbb\n(1 more lines omitted)\n");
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

    #[test]
    fn fit_rows_reports_what_it_dropped() {
        let fitted = fit_rows(vec![1, 2, 3, 4, 5], Budget::new(1_000, 2));
        assert_eq!(fitted.kept, vec![1, 2]);
        assert_eq!(fitted.dropped, 3);
        assert!(!fitted.is_complete());
    }
}
