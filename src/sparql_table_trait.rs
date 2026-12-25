//! Shared trait implemented by [`crate::sparql_table::SparqlTable`] for every
//! [`crate::sparql_table::RowStorage`] backend it is instantiated with.

use crate::sparql_results::SparqlRow;
use crate::sparql_table::SparqlTableError;
use crate::sparql_value::SparqlValue;

/// Common interface implemented by [`crate::sparql_table::SparqlTable`]
/// regardless of its [`crate::sparql_table::RowStorage`] backend.
///
/// This trait exists to allow code to be generic over storage backends without
/// duplicating logic.
pub trait SparqlTableTrait {
    /// Return the number of rows.
    fn len(&self) -> usize;

    /// Return `true` if there are no rows.
    fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Get the value of a cell. Returns `None` if the row or column is out of range.
    fn get_row_col(&self, row_id: usize, col_id: usize) -> Option<SparqlValue>;

    /// Get the zero-based column index for a variable name (case-insensitive).
    fn get_var_index(&self, var: &str) -> Option<usize>;

    /// Append a row. Returns `Err` if the underlying storage fails (e.g. disk I/O).
    fn push(&mut self, row: SparqlRow) -> Result<(), SparqlTableError>;

    /// Get a row by index. Returns `None` if out of range.
    fn get(&self, row_id: usize) -> Option<SparqlRow>;

    /// Return the main variable name, if set.
    fn main_variable(&self) -> Option<&str>;

    /// Set the main variable name.
    fn set_main_variable(&mut self, main_variable: Option<String>);

    /// Return the column index of the main variable, if set.
    fn main_column(&self) -> Option<usize>;

    /// Replace the header list.
    fn set_headers(&mut self, headers: Vec<String>);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sparql_table_vec::SparqlTableVec;

    /// Runs the same assertions against any `SparqlTableTrait` implementation,
    /// so every backend is held to identical behaviour.
    fn assert_table_behaviour(table: &mut dyn SparqlTableTrait) {
        assert!(table.is_empty());
        assert_eq!(table.len(), 0);
        assert_eq!(table.get(0), None);
        assert_eq!(table.get_row_col(0, 0), None);

        table.set_headers(vec!["item".to_string(), "label".to_string()]);
        table.set_main_variable(Some("item".to_string()));

        assert_eq!(table.get_var_index("item"), Some(0));
        assert_eq!(table.get_var_index("LABEL"), Some(1)); // case-insensitive
        assert_eq!(table.get_var_index("missing"), None);
        assert_eq!(table.main_column(), Some(0));
        assert_eq!(table.main_variable(), Some("item"));

        table
            .push(vec![
                Some(SparqlValue::Entity("Q1".to_string())),
                Some(SparqlValue::Literal("Earth".to_string())),
            ])
            .unwrap();
        table
            .push(vec![Some(SparqlValue::Entity("Q2".to_string())), None])
            .unwrap();

        assert!(!table.is_empty());
        assert_eq!(table.len(), 2);
        assert_eq!(
            table.get(0),
            Some(vec![
                Some(SparqlValue::Entity("Q1".to_string())),
                Some(SparqlValue::Literal("Earth".to_string())),
            ])
        );
        assert_eq!(
            table.get(1),
            Some(vec![Some(SparqlValue::Entity("Q2".to_string())), None])
        );
        assert_eq!(table.get(99), None);
        assert_eq!(
            table.get_row_col(0, 0),
            Some(SparqlValue::Entity("Q1".to_string()))
        );
        assert_eq!(
            table.get_row_col(0, 1),
            Some(SparqlValue::Literal("Earth".to_string()))
        );
        assert_eq!(table.get_row_col(1, 1), None);
        assert_eq!(table.get_row_col(0, 99), None);
        assert_eq!(
            table.get_row_col(1, 0),
            Some(SparqlValue::Entity("Q2".to_string()))
        );
        assert_eq!(table.get_row_col(99, 0), None);
    }

    #[test]
    fn test_sparql_table_trait_vec_backend() {
        let mut table = SparqlTableVec::new();
        assert_table_behaviour(&mut table);
    }

    #[test]
    fn test_dyn_dispatch() {
        // The trait must remain object-safe so callers can hold a `&dyn SparqlTableTrait`.
        fn count(t: &dyn SparqlTableTrait) -> usize {
            t.len()
        }
        let v = SparqlTableVec::new();
        assert_eq!(count(&v), 0);
    }
}
