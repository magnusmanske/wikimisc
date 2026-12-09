//! Aggregates named after the variable they aggregate.
//!
//! ```sparql
//! SELECT ?item (SAMPLE(?image) AS ?image) WHERE { ?item wdt:P18 ?image } GROUP BY ?item
//! ```
//!
//! is not valid SPARQL: `?image` is already in scope where the projection
//! binds it. Blazegraph accepts it and returns the aggregate; QLever rejects
//! it. Renaming the variable inside the `SELECT` keeps the meaning:
//! `(SAMPLE(?image__value) AS ?image) WHERE { ?item wdt:P18 ?image__value }`.
//! The name the query projects stays as it is, so do `HAVING` and
//! `ORDER BY`, which refer to the aggregate.
//!
//! The renaming is only done where the meaning is clear: the variable must
//! not also be projected as such, grouped by, or the target of another
//! expression in the same projection.

use super::support::{apply_edits, group_by_clause, next_groups, Edit, FreshNames};
use crate::sparql_lexer::{tokenize, Brackets, Token};
use std::collections::HashSet;

const AGGREGATES: &[&str] = &[
    "COUNT",
    "SUM",
    "MIN",
    "MAX",
    "AVG",
    "SAMPLE",
    "GROUP_CONCAT",
];

/// `sparql` with every aggregate named after its own variable renamed, or
/// `None` if it has none this can rewrite.
pub(super) fn rewrite_aggregate_aliases(sparql: &str) -> Option<String> {
    let tokens = tokenize(sparql);
    let brackets = Brackets::new(&tokens)?;
    let next = next_groups(&tokens, &brackets);
    let mut names = FreshNames::of(&tokens);
    let mut renamed: HashSet<usize> = HashSet::new();
    let mut edits: Vec<Edit> = Vec::new();
    for (select, token) in tokens.iter().enumerate() {
        if !token.is_keyword("SELECT") {
            continue;
        }
        let Some(scope) = SelectScope::new(&tokens, &brackets, &next, select) else {
            continue;
        };
        for (alias, var) in scope.aggregate_aliases() {
            let occurrences = scope.renamed_occurrences(alias, var);
            // A nested SELECT may already have renamed one of them.
            if occurrences.is_empty() || occurrences.iter().any(|i| renamed.contains(i)) {
                continue;
            }
            let name = names.fresh(&format!("{var}__value"));
            for i in occurrences {
                let Some(token) = tokens.get(i) else { continue };
                let sigil = token.text.get(..1).unwrap_or("?");
                edits.push((token.start, token.end(), format!("{sigil}{name}")));
                renamed.insert(i);
            }
        }
    }
    (!edits.is_empty()).then(|| apply_edits(sparql, edits))
}

/// One `SELECT`: its projection `tokens[select + 1..open]` and its `WHERE`
/// group `tokens[open..=close]`.
struct SelectScope<'t, 'a> {
    tokens: &'t [Token<'a>],
    brackets: &'t Brackets,
    select: usize,
    open: usize,
    close: usize,
    group_by: Option<(usize, usize)>,
}

impl<'t, 'a> SelectScope<'t, 'a> {
    fn new(
        tokens: &'t [Token<'a>],
        brackets: &'t Brackets,
        next: &[Option<usize>],
        select: usize,
    ) -> Option<Self> {
        let open = next.get(select + 1).copied().flatten()?;
        let close = brackets.partner(open)?;
        Some(Self {
            tokens,
            brackets,
            select,
            open,
            close,
            group_by: group_by_clause(tokens, close + 1),
        })
    }

    fn var_at(&self, i: usize) -> Option<&'a str> {
        self.tokens.get(i)?.var_name()
    }

    /// The projection's `(AGG(…) AS ?var)`, as the index of `?var` and its
    /// name.
    fn aggregate_aliases(&self) -> Vec<(usize, &'a str)> {
        (self.select + 1..self.open)
            .filter(|&i| self.is_top_level(i))
            .filter_map(|open| {
                let close = self.brackets.partner(open)?;
                let is_aggregate = AGGREGATES
                    .iter()
                    .any(|a| self.tokens.get(open + 1).is_some_and(|t| t.is_keyword(a)))
                    && self.tokens.get(open + 2)?.is_punct('(');
                let alias = close.checked_sub(1)?;
                let is_alias = self.tokens.get(alias.checked_sub(1)?)?.is_keyword("AS");
                (is_aggregate && is_alias).then_some((alias, self.var_at(alias)?))
            })
            .collect()
    }

    /// Whether `tokens[i]` opens a bracket of the projection itself, not one
    /// inside an expression there.
    fn is_top_level(&self, i: usize) -> bool {
        self.tokens.get(i).is_some_and(|t| t.is_punct('('))
            && self.brackets.parent(i).is_none_or(|b| b < self.select)
    }

    /// Where `?var` is to be renamed for the alias at `tokens[alias]`: in the
    /// projection, apart from the alias, and in the `WHERE` group. Empty if
    /// the meaning of the renaming would not be clear, or there is nothing
    /// to rename.
    fn renamed_occurrences(&self, alias: usize, var: &str) -> Vec<usize> {
        let in_projection: Vec<usize> = (self.select + 1..self.open)
            .filter(|&i| i != alias && self.var_at(i) == Some(var))
            .collect();
        let projected_otherwise = in_projection.iter().any(|&i| {
            let is_target = self
                .tokens
                .get(i.saturating_sub(1))
                .is_some_and(|t| t.is_keyword("AS"));
            is_target || self.brackets.parent(i).is_none_or(|b| b < self.select)
        });
        let grouped = self
            .group_by
            .is_some_and(|(start, end)| (start..end).any(|i| self.var_at(i) == Some(var)));
        let in_body: Vec<usize> = (self.open..=self.close)
            .filter(|&i| self.var_at(i) == Some(var))
            .collect();
        if projected_otherwise || grouped || in_body.is_empty() {
            return Vec::new();
        }
        in_projection.into_iter().chain(in_body).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::super::support::assert_valid;
    use super::*;

    #[test]
    fn test_rewrites_are_valid_sparql() {
        for query in [
            "SELECT ?item (SAMPLE(?img) AS ?img) WHERE { OPTIONAL { ?item wdt:P18 ?img . } } GROUP BY ?item",
            "SELECT ?item ?count WHERE { { SELECT ?item (COUNT(DISTINCT ?count) AS ?count) WHERE { ?count wdt:P50 ?item } GROUP BY ?item } }",
        ] {
            assert_valid(&rewrite_aggregate_aliases(query).unwrap());
        }
    }

    #[test]
    fn test_sample_named_after_its_variable_is_renamed() {
        assert_eq!(
            rewrite_aggregate_aliases(
                "SELECT ?item (SAMPLE(?img) AS ?img) WHERE { OPTIONAL { ?item wdt:P18 ?img . } } GROUP BY ?item ORDER BY ?img"
            )
            .as_deref(),
            Some(
                "SELECT ?item (SAMPLE(?img__value) AS ?img) WHERE { OPTIONAL { ?item wdt:P18 ?img__value . } } GROUP BY ?item ORDER BY ?img"
            )
        );
    }

    #[test]
    fn test_subquery_aliases_are_renamed_inside_the_subquery_only() {
        let query = "SELECT ?item ?count WHERE { { SELECT ?item (COUNT(DISTINCT $count) AS ?count) WHERE { ?count wdt:P50 ?item } GROUP BY ?item } ?item wdt:P31 wd:Q5 } ORDER BY DESC(?count)";
        assert_eq!(
            rewrite_aggregate_aliases(query).as_deref(),
            Some("SELECT ?item ?count WHERE { { SELECT ?item (COUNT(DISTINCT $count__value) AS ?count) WHERE { ?count__value wdt:P50 ?item } GROUP BY ?item } ?item wdt:P31 wd:Q5 } ORDER BY DESC(?count)")
        );
    }

    #[test]
    fn test_fresh_names_avoid_existing_variables() {
        let query = "SELECT (MAX(?n) AS ?n) WHERE { ?x wdt:P1 ?n . ?x wdt:P2 ?n__value }";
        assert_eq!(
            rewrite_aggregate_aliases(query).as_deref(),
            Some("SELECT (MAX(?n__value_2) AS ?n) WHERE { ?x wdt:P1 ?n__value_2 . ?x wdt:P2 ?n__value }")
        );
    }

    #[test]
    fn test_unclear_cases_are_left_alone() {
        for query in [
            // Valid already.
            "SELECT ?item (SAMPLE(?img) AS ?image) WHERE { ?item wdt:P18 ?img } GROUP BY ?item",
            // Not an aggregate.
            "SELECT (COALESCE(?s, \"none\") AS ?s) WHERE { OPTIONAL { ?x wdt:P1 ?s } }",
            // Also grouped by.
            "SELECT ?n (COUNT(?t) AS ?count) WHERE { ?x wdt:P1 ?t } GROUP BY ?n ?count",
            "SELECT (COUNT(?count) AS ?count) WHERE { ?x wdt:P1 ?count } GROUP BY ?count",
            // Also projected as such.
            "SELECT ?img (SAMPLE(?img) AS ?img) WHERE { ?item wdt:P18 ?img } GROUP BY ?item",
            // Not used in the body.
            "SELECT (COUNT(*) AS ?n) WHERE { ?x wdt:P1 ?y }",
        ] {
            assert_eq!(rewrite_aggregate_aliases(query), None, "{query}");
        }
    }
}
