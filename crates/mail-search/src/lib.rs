//! Search over mail-storage: Gmail-style query parsing, compilation to
//! parameterized SQL/FTS5, and execution returning thread ids.
//!
//! Port of upstream imap/search.ts + mail-search-overlay.ts (see the
//! query module for the grammar and the sql module for the label
//! mapping). execute_search runs against a Storage handle through its
//! public repositories; execute_search_sql runs the same compiled SQL
//! against a raw rusqlite connection.

/// Plan execution (Storage public API and raw-SQL paths).
pub mod execute;
/// Query tokenizer, parser, and plan types.
pub mod query;
/// SearchPlan -> parameterized SQL compilation.
pub mod sql;

pub use execute::{
    execute_search, execute_search_for_account, execute_search_sql, SearchError, SearchResult,
};
pub use query::{parse_date, parse_query, Atom, Expr, LabelId, LabelTerm, SearchPlan};
pub use sql::{
    fts_match_query, fts_quote_phrase, sql_fast_path_eligible, to_sql_search_query, to_sql_where,
    SqlSearchQuery, SqlWhere,
};
