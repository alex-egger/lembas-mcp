//! A table's shape, not its rows.
//!
//! Not built yet. What exists is the shape of the answers, settled before the parsing is
//! written: `profile`, `head` and `select` are typed and documented, and none of them is
//! registered as a tool, so no host is offered one that cannot answer.
//!
//! The rule this crate has to keep: a model asking what a column looks like should not
//! pay for the column.
//!
//! Nothing in this crate writes to the table it is asked about, and `tests/read_only.rs`
//! is what keeps that true.

#![forbid(unsafe_code)]

use rmcp::{ErrorData, Json, handler::server::wrapper::Parameters};
use serde::Serialize;

pub use lembas_core;

/// The server this crate will grow into. There is no transport and no registered tool
/// yet, only the answers the tools will return.
#[derive(Debug, Default, Clone)]
pub struct Table;

/// The arguments to `profile`.
#[derive(Debug, serde::Deserialize, schemars::JsonSchema)]
pub struct ProfileArgs {
    #[schemars(description = "Path to a table on this machine.")]
    pub path: String,
    #[schemars(description = "How many columns to describe, 1 to 100. Defaults to 20.")]
    pub limit: Option<usize>,
}

/// One column, described.
#[derive(Debug, Clone, Serialize, schemars::JsonSchema)]
pub struct ColumnProfile {
    pub name: String,
    /// The type inferred from the values: `integer`, `float`, `boolean`, `timestamp` or
    /// `string`.
    pub kind: String,
    /// How many values are missing.
    pub nulls: u64,
    /// How many distinct values there are, where counting them was cheap.
    pub distinct: Option<u64>,
    /// Smallest and largest value, for the types that have an order.
    pub min: Option<String>,
    pub max: Option<String>,
    /// The 25th, 50th and 75th percentiles, for numeric columns.
    pub quartiles: Option<[f64; 3]>,
}

/// The answer to `profile`.
#[derive(Debug, Clone, Serialize, schemars::JsonSchema)]
pub struct Profile {
    /// How many rows the table has, where the format says so cheaply.
    pub rows: Option<u64>,
    pub columns: Vec<ColumnProfile>,
    /// How many columns were left out to keep the answer small.
    pub omitted: usize,
}

/// The arguments to `head`.
#[derive(Debug, serde::Deserialize, schemars::JsonSchema)]
pub struct HeadArgs {
    #[schemars(description = "Path to a table on this machine.")]
    pub path: String,
    #[schemars(description = "How many rows to return, 1 to 50. Defaults to 5.")]
    pub limit: Option<usize>,
}

/// The answer to `head`: a few rows, never the table.
#[derive(Debug, Clone, Serialize, schemars::JsonSchema)]
pub struct Head {
    /// Column names, in file order.
    pub header: Vec<String>,
    /// Each row as its values rendered as text, in column order.
    pub rows: Vec<Vec<String>>,
    /// How many rows were left out to keep the answer small.
    pub omitted: usize,
}

/// The arguments to `select`.
#[derive(Debug, serde::Deserialize, schemars::JsonSchema)]
pub struct SelectArgs {
    #[schemars(description = "Path to a table on this machine.")]
    pub path: String,
    #[schemars(description = "Columns to return, in order. Defaults to every column.")]
    pub columns: Option<Vec<String>>,
    #[schemars(description = "A filter. The form it takes is not settled yet.")]
    pub filter: Option<String>,
    #[schemars(description = "How many rows to return, 1 to 50. Defaults to 10.")]
    pub limit: Option<usize>,
}

/// The answer to `select`.
#[derive(Debug, Clone, Serialize, schemars::JsonSchema)]
pub struct Select {
    pub header: Vec<String>,
    pub rows: Vec<Vec<String>>,
    /// How many matching rows were left out to keep the answer small.
    pub omitted: usize,
    /// True when the byte ceiling, rather than the row ceiling, is what stopped the
    /// answer. Both ceilings come from `lembas_core::Budget`.
    pub byte_ceiling_hit: bool,
}

impl Table {
    /// What each column looks like: its type, how many values are missing, how many
    /// distinct values it has, and for numeric columns its range and quartiles. Never
    /// the rows themselves.
    ///
    /// Not implemented yet, and not registered as a tool.
    pub async fn profile(
        &self,
        Parameters(args): Parameters<ProfileArgs>,
    ) -> Result<Json<Profile>, ErrorData> {
        let _ = args;
        Err(not_implemented("profile"))
    }

    /// The first few rows of a table, capped hard, for when the shape is not enough.
    ///
    /// Not implemented yet, and not registered as a tool.
    pub async fn head(
        &self,
        Parameters(args): Parameters<HeadArgs>,
    ) -> Result<Json<Head>, ErrorData> {
        let _ = args;
        Err(not_implemented("head"))
    }

    /// A projection and a filter, with a row ceiling and a byte ceiling from
    /// `lembas_core::Budget`.
    ///
    /// Not implemented yet, and not registered as a tool. The filter language is the open
    /// question, so the argument is a string until it is settled.
    pub async fn select(
        &self,
        Parameters(args): Parameters<SelectArgs>,
    ) -> Result<Json<Select>, ErrorData> {
        let _ = args;
        Err(not_implemented("select"))
    }
}

/// The error a planned tool returns. Nothing can call one yet; the error is here so that
/// an implemented tool cannot quietly return an empty answer instead.
fn not_implemented(name: &str) -> ErrorData {
    ErrorData::internal_error(format!("{name} is planned but not implemented"), None)
}
