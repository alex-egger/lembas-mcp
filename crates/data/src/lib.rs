//! A table's shape, not its rows.
//!
//! Not built yet. The intended tools, so the shape of the work is written down before the
//! work:
//!
//! - `profile` — read a CSV or Parquet file and return, per column, its type, how many
//!   values are missing, its cardinality, and for numeric columns its range and quartiles.
//!   Never the rows themselves.
//! - `head` — the first few rows, capped hard, for when the shape is not enough.
//! - `select` — a filter or projection, with a row cap and a byte cap from
//!   [`lembas_core::Budget`].
//!
//! The rule this crate has to keep: a model asking what a column looks like should not pay
//! for the column.

pub use lembas_core;
