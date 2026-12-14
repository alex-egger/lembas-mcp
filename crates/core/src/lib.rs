//! What every lembas server shares.
//!
//! A lembas server answers in as few bytes as the question allows, and says what it left
//! out rather than dropping it silently. This crate holds that budget, so the rule is
//! written once instead of once per tool.
//!
//! It also holds the audit that keeps a server's read-only promise true, for the same
//! reason: a rule stated once is a rule that gets checked.
//!
//! It has no dependencies on purpose: the accounting should be readable without reading
//! anything else.

pub mod audit;
pub mod budget;

pub use budget::{Budget, Fitted, fit_lines, fit_rows, truncate_middle};
