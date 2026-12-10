//! What every lembas server shares.
//!
//! A lembas server answers in as few bytes as the question allows, and says what it left
//! out rather than dropping it silently. This crate holds that budget, so the rule is
//! written once instead of once per tool.
//!
//! It has no dependencies on purpose: the accounting should be readable without reading
//! anything else.

pub mod budget;

pub use budget::{Budget, Fitted, fit_lines, fit_rows, truncate_middle};
