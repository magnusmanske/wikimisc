//! Tabular SPARQL results.
//!
//! [`SparqlTable`] is generic over its row container via [`RowStorage`],
//! implemented here for `Vec<SparqlRow>`. [`SparqlTableVec`] is the
//! ready-to-use in-memory alias; other backends can implement [`RowStorage`]
//! without changing [`SparqlTable`] itself.

use crate::{
    sparql_results::{SparqlApiResult, SparqlRow},
    sparql_table_trait::SparqlTableTrait,
    sparql_value::SparqlValue,
};
use thiserror::Error;

/// Failure modes of the tabular SPARQL result types.
#[derive(Debug, Error)]
#[non_exhaustive]
pub enum SparqlTableError {
    /// A row was pushed before the header list was established, so its cells
    /// cannot be assigned to columns.
    #[error("header not set")]
    HeaderNotSet,
}

/// Row-container abstraction used by [`SparqlTable`]. Implemented here for
/// `Vec<SparqlRow>`; other backends can implement it without changing
/// [`SparqlTable`] itself.
///
/// `push` returns `Result` so backends that can fail (e.g. on I/O) are
/// supported. The in-memory `Vec` impl always returns `Ok(())`.
pub trait RowStorage: Default {
    /// Appends a row whose cells are aligned to the table headers.
    fn push(&mut self, row: SparqlRow) -> Result<(), SparqlTableError>;
    /// The row at `idx`, or `None` if `idx` is out of range.
    fn get(&self, idx: usize) -> Option<SparqlRow>;
    /// Get one cell. The default implementation goes through [`Self::get`], so
    /// a backend need not override it; backends can avoid cloning the whole
    /// row when they can read a single cell directly.
    fn get_cell(&self, row: usize, col: usize) -> Option<SparqlValue> {
        self.get(row)?.get(col).and_then(|v| v.to_owned())
    }
    /// The number of stored rows.
    fn len(&self) -> usize;
    /// Whether there are no stored rows.
    fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

impl RowStorage for Vec<SparqlRow> {
    fn push(&mut self, row: SparqlRow) -> Result<(), SparqlTableError> {
        Vec::push(self, row);
        Ok(())
    }
    fn get(&self, idx: usize) -> Option<SparqlRow> {
        self.as_slice().get(idx).cloned()
    }
    fn get_cell(&self, row: usize, col: usize) -> Option<SparqlValue> {
        self.as_slice().get(row)?.get(col)?.to_owned()
    }
    fn len(&self) -> usize {
        Vec::len(self)
    }
}

/// Tabular SPARQL result set. Generic over the row container.
#[derive(Debug, Clone)]
pub struct SparqlTable<S: RowStorage> {
    /// `None` until headers are set; `Some(vec![])` is a valid zero-variable
    /// result (`SELECT *` over a pattern without variables).
    headers: Option<Vec<String>>,
    rows: S,
    main_variable: Option<String>,
}

/// In-memory alias for [`SparqlTable`] backed by a plain `Vec`.
pub type SparqlTableVec = SparqlTable<Vec<SparqlRow>>;

impl<S: RowStorage> Default for SparqlTable<S> {
    fn default() -> Self {
        Self::new()
    }
}

impl<S: RowStorage> SparqlTable<S> {
    /// Create a new empty table.
    pub fn new() -> Self {
        Self {
            headers: None,
            rows: S::default(),
            main_variable: None,
        }
    }

    /// Create a new table that copies the headers and main variable from `other` but no rows.
    pub fn from_table<T: RowStorage>(other: &SparqlTable<T>) -> Self {
        Self {
            headers: other.headers.clone(),
            rows: S::default(),
            main_variable: other.main_variable.clone(),
        }
    }

    /// Number of rows in the table.
    pub fn len(&self) -> usize {
        self.rows.len()
    }

    /// Whether the table has no rows.
    pub fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }

    /// Get the value of a cell. Returns `None` if the row or column is out of range.
    pub fn get_row_col(&self, row_id: usize, col_id: usize) -> Option<SparqlValue> {
        self.rows.get_cell(row_id, col_id)
    }

    /// Zero-based column index of a variable name (case-insensitive).
    pub fn get_var_index(&self, var: &str) -> Option<usize> {
        let var = var.to_lowercase();
        self.headers()
            .iter()
            .position(|name| name.to_lowercase() == var)
    }

    /// Append a row. Returns `Err` if the underlying [`RowStorage`] fails (e.g. disk I/O).
    pub fn push(&mut self, row: SparqlRow) -> Result<(), SparqlTableError> {
        self.rows.push(row)
    }

    /// Get a row by index. Returns `None` if out of range.
    pub fn get(&self, row_id: usize) -> Option<SparqlRow> {
        self.rows.get(row_id)
    }

    /// The main variable name, if set.
    pub fn main_variable(&self) -> Option<&str> {
        self.main_variable.as_deref()
    }

    /// Set the main variable name.
    pub fn set_main_variable(&mut self, main_variable: Option<String>) {
        self.main_variable = main_variable;
    }

    /// Column index of the main variable, if set.
    pub fn main_column(&self) -> Option<usize> {
        let mv = self.main_variable.as_deref()?;
        self.headers()
            .iter()
            .position(|header| header.as_str() == mv)
    }

    /// The column names; empty if none have been set.
    fn headers(&self) -> &[String] {
        self.headers.as_deref().unwrap_or_default()
    }

    /// Replace the header list.
    pub fn set_headers(&mut self, headers: Vec<String>) {
        self.headers = Some(headers);
    }

    /// Build a table from a deserialised SPARQL API result. Consumes `result`.
    pub fn from_api_result(result: SparqlApiResult) -> Result<Self, SparqlTableError> {
        let mut table = Self::new();
        let (mut head, bindings) = result.into_parts();
        // Without `vars` the headers stay unset and any row is an error; an
        // empty `vars` list is a valid zero-variable result.
        let Some(headers) = head.remove("vars") else {
            return if bindings.is_empty() {
                Ok(table)
            } else {
                Err(SparqlTableError::HeaderNotSet)
            };
        };
        // A variable listed more than once fills every one of its columns, so
        // the values cannot be moved out of the binding map. Real results never
        // repeat a variable, so check once here and only clone in that case.
        let duplicate_headers = headers
            .iter()
            .enumerate()
            .any(|(i, name)| headers[..i].iter().any(|earlier| earlier == name));
        for mut binding in bindings {
            let new_row: SparqlRow = if duplicate_headers {
                headers
                    .iter()
                    .map(|name| binding.get(name).cloned())
                    .collect()
            } else {
                headers.iter().map(|name| binding.remove(name)).collect()
            };
            table.rows.push(new_row)?;
        }
        table.set_headers(headers);
        Ok(table)
    }
}

impl<S: RowStorage> SparqlTableTrait for SparqlTable<S> {
    fn len(&self) -> usize {
        self.len()
    }

    fn get_row_col(&self, row_id: usize, col_id: usize) -> Option<SparqlValue> {
        self.get_row_col(row_id, col_id)
    }

    fn get_var_index(&self, var: &str) -> Option<usize> {
        self.get_var_index(var)
    }

    fn push(&mut self, row: SparqlRow) -> Result<(), SparqlTableError> {
        self.push(row)
    }

    fn get(&self, row_id: usize) -> Option<SparqlRow> {
        self.get(row_id)
    }

    fn main_variable(&self) -> Option<&str> {
        self.main_variable()
    }

    fn set_main_variable(&mut self, main_variable: Option<String>) {
        self.set_main_variable(main_variable);
    }

    fn main_column(&self) -> Option<usize> {
        self.main_column()
    }

    fn set_headers(&mut self, headers: Vec<String>) {
        self.set_headers(headers);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Runs the same assertions against both backends so they cannot drift.
    fn assert_table_behaviour<S: RowStorage>() {
        let mut table = SparqlTable::<S>::new();
        assert!(table.is_empty());
        assert_eq!(table.len(), 0);
        assert_eq!(table.get(0), None);
        assert_eq!(table.get_row_col(0, 0), None);

        table.set_headers(vec!["a".to_string(), "b".to_string()]);
        table.set_main_variable(Some("b".to_string()));

        assert_eq!(table.get_var_index("a"), Some(0));
        assert_eq!(table.get_var_index("b"), Some(1));
        assert_eq!(table.get_var_index("MYVAR"), None);
        assert_eq!(table.main_column(), Some(1));
        assert_eq!(table.main_variable(), Some("b"));

        table
            .push(vec![Some(SparqlValue::Literal("a".to_string()))])
            .unwrap();
        table
            .push(vec![Some(SparqlValue::Literal("b".to_string()))])
            .unwrap();
        table
            .push(vec![Some(SparqlValue::Literal("c".to_string()))])
            .unwrap();
        assert_eq!(table.len(), 3);
        assert!(!table.is_empty());
        assert_eq!(
            table.get(0),
            Some(vec![Some(SparqlValue::Literal("a".to_string()))])
        );
        assert_eq!(
            table.get(2),
            Some(vec![Some(SparqlValue::Literal("c".to_string()))])
        );
    }

    #[test]
    fn test_table_behaviour_vec_backend() {
        assert_table_behaviour::<Vec<SparqlRow>>();
    }

    #[test]
    fn test_get_var_index_case_insensitive() {
        let mut table = SparqlTableVec::new();
        table.set_headers(vec!["MyVar".to_string()]);
        assert_eq!(table.get_var_index("myvar"), Some(0));
        assert_eq!(table.get_var_index("MYVAR"), Some(0));
    }

    #[test]
    fn test_get_row_col_out_of_bounds() {
        let mut table = SparqlTableVec::new();
        table
            .push(vec![Some(SparqlValue::Literal("a".to_string()))])
            .unwrap();
        assert_eq!(table.get_row_col(99, 0), None);
        assert_eq!(table.get_row_col(0, 99), None);
    }

    #[test]
    fn test_main_column_not_set() {
        let table = SparqlTableVec::new();
        assert_eq!(table.main_column(), None);
    }

    #[test]
    fn test_from_table_copies_headers_not_rows() {
        let mut original = SparqlTableVec::new();
        original.set_headers(vec!["x".to_string(), "y".to_string()]);
        original.set_main_variable(Some("x".to_string()));
        original
            .push(vec![Some(SparqlValue::Literal("a".to_string()))])
            .unwrap();

        let copy: SparqlTableVec = SparqlTable::from_table(&original);
        assert_eq!(copy.headers, original.headers);
        assert_eq!(copy.main_variable, original.main_variable);
        assert_eq!(copy.len(), 0);
    }

    // ── from_api_result ──────────────────────────────────────────────────────

    fn make_api_result(json: serde_json::Value) -> SparqlApiResult {
        serde_json::from_value(json).unwrap()
    }

    #[test]
    fn test_from_api_result_basic() {
        let result = make_api_result(serde_json::json!({
            "head": {"vars": ["item", "label"]},
            "results": {"bindings": [
                {
                    "item":  {"type": "uri",     "value": "http://www.wikidata.org/entity/Q42"},
                    "label": {"type": "literal", "value": "Douglas Adams"}
                }
            ]}
        }));

        let table: SparqlTableVec = SparqlTable::from_api_result(result).unwrap();
        assert_eq!(table.len(), 1);
        assert_eq!(table.get_var_index("item"), Some(0));
        assert_eq!(
            table.get_row_col(0, 0),
            Some(SparqlValue::Entity("Q42".to_string()))
        );
    }

    #[test]
    fn test_from_api_result_empty_bindings() {
        let json = serde_json::json!({
            "head": {"vars": ["x", "y"]},
            "results": {"bindings": []}
        });
        let table: SparqlTableVec = SparqlTable::from_api_result(make_api_result(json)).unwrap();
        assert!(table.is_empty());
        assert_eq!(table.get_var_index("x"), Some(0));
    }

    #[test]
    fn test_from_api_result_no_vars_in_head_is_err() {
        let result = make_api_result(serde_json::json!({
            "head": {},
            "results": {"bindings": [
                {"x": {"type": "literal", "value": "v"}}
            ]}
        }));
        assert!(SparqlTableVec::from_api_result(result).is_err());
    }

    #[test]
    fn test_from_api_result_zero_variables() {
        // Blazegraph's answer to a matching `SELECT * { wd:Q42 wdt:P31 wd:Q5 }`.
        let result = make_api_result(serde_json::json!({
            "head": {"vars": []},
            "results": {"bindings": [{}]}
        }));
        let table: SparqlTableVec = SparqlTable::from_api_result(result).unwrap();
        assert_eq!(table.len(), 1);
        assert_eq!(table.get(0), Some(vec![]));
        assert_eq!(table.get_row_col(0, 0), None);
    }

    #[test]
    fn test_from_api_result_duplicate_variable_fills_every_column() {
        let result = make_api_result(serde_json::json!({
            "head": {"vars": ["x", "y", "x"]},
            "results": {"bindings": [
                {
                    "x": {"type": "literal", "value": "value"},
                    "y": {"type": "literal", "value": "other"}
                }
            ]}
        }));
        let table: SparqlTableVec = SparqlTable::from_api_result(result).unwrap();
        assert_eq!(
            table.get(0),
            Some(vec![
                Some(SparqlValue::Literal("value".to_string())),
                Some(SparqlValue::Literal("other".to_string())),
                Some(SparqlValue::Literal("value".to_string())),
            ])
        );
    }

    #[test]
    fn test_vec_row_storage_get_cell() {
        let rows: Vec<SparqlRow> = vec![vec![Some(SparqlValue::Literal("a".to_string())), None]];
        assert_eq!(
            RowStorage::get_cell(&rows, 0, 0),
            Some(SparqlValue::Literal("a".to_string()))
        );
        assert_eq!(RowStorage::get_cell(&rows, 0, 1), None);
        assert_eq!(RowStorage::get_cell(&rows, 0, 2), None);
        assert_eq!(RowStorage::get_cell(&rows, 1, 0), None);
    }

    #[test]
    fn test_from_api_result_missing_variable_in_row_becomes_none() {
        let result = make_api_result(serde_json::json!({
            "head": {"vars": ["item", "label"]},
            "results": {"bindings": [
                {"item": {"type": "uri", "value": "http://www.wikidata.org/entity/Q1"}}
            ]}
        }));
        let table: SparqlTableVec = SparqlTable::from_api_result(result).unwrap();
        assert_eq!(table.len(), 1);
        assert_eq!(
            table.get_row_col(0, 0),
            Some(SparqlValue::Entity("Q1".to_string()))
        );
        assert_eq!(table.get_row_col(0, 1), None);
    }

    #[test]
    fn test_default_is_an_empty_table() {
        let vec_table = SparqlTableVec::default();
        assert_eq!(vec_table.len(), 0);
        assert!(vec_table.is_empty());
        assert!(vec_table.main_variable().is_none());
    }
}
