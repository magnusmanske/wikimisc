//! Helpers the query rewriters share: resolving prefixed names, splicing
//! edits into the query text, and finding fresh variable names.

use crate::sparql_endpoint::WIKIDATA_PREFIXES;
use crate::sparql_lexer::{Brackets, Token, TokenKind};
use std::collections::{HashMap, HashSet};

/// A text edit: replace the byte range `start..end` of the query.
pub(super) type Edit = (usize, usize, String);

/// `sparql` with `edits` made. Edits never overlap; an insertion at the
/// offset where a removal starts goes before it, so it survives.
pub(super) fn apply_edits(sparql: &str, mut edits: Vec<Edit>) -> String {
    edits.sort_by_key(|&(start, end, _)| (start, end));
    let mut query = String::with_capacity(sparql.len());
    let mut kept_from = 0;
    for (start, end, text) in edits {
        query.push_str(sparql.get(kept_from..start).unwrap_or_default());
        query.push_str(&text);
        kept_from = end;
    }
    query.push_str(sparql.get(kept_from..).unwrap_or_default());
    query
}

/// The prefixes a query declares, falling back to those WDQS predeclares.
#[derive(Debug, Default)]
pub(super) struct Prefixes<'a> {
    declared: HashMap<&'a str, &'a str>,
}

impl<'a> Prefixes<'a> {
    /// The prefixes `tokens` declare, by name (without `:`).
    pub fn of(tokens: &[Token<'a>]) -> Self {
        let declared = tokens
            .windows(3)
            .filter(|w| w[0].is_keyword("PREFIX") && w[2].kind == TokenKind::Iri)
            .filter_map(|w| {
                let name = w[1].text.strip_suffix(':')?;
                let iri = w[2].text.get(1..w[2].text.len() - 1)?;
                Some((name, iri))
            })
            .collect();
        Self { declared }
    }

    /// The full IRI a token names, if it is an IRI or a prefixed name with a
    /// known prefix.
    pub fn resolve(&self, token: &Token) -> Option<String> {
        match token.kind {
            TokenKind::Iri => token.text.get(1..token.text.len() - 1).map(str::to_string),
            TokenKind::Word => {
                let (prefix, local) = token.text.split_once(':')?;
                let namespace = self.declared.get(prefix).copied().or_else(|| {
                    WIKIDATA_PREFIXES
                        .iter()
                        .find(|(name, _)| *name == prefix)
                        .map(|(_, iri)| *iri)
                })?;
                Some(format!("{namespace}{local}"))
            }
            _ => None,
        }
    }

    /// Whether `token` names `iri`.
    pub fn is(&self, token: &Token, iri: &str) -> bool {
        self.resolve(token).as_deref() == Some(iri)
    }
}

/// The text of a string literal token, without its quotes.
pub(super) fn string_value(literal: &str) -> &str {
    for quotes in ["\"\"\"", "'''", "\"", "'"] {
        if let Some(inner) = literal
            .strip_prefix(quotes)
            .and_then(|s| s.strip_suffix(quotes))
        {
            return inner;
        }
    }
    literal
}

/// For each token, the first `{` from it on that is not inside parentheses
/// opened from it on. For the token after a `SELECT`, that is the `{` of its
/// `WHERE` group: a projection may contain `(EXISTS { … } AS ?x)`. Worked out
/// back to front in one pass, so that it takes linear time however many
/// `SELECT`s there are.
pub(super) fn next_groups(tokens: &[Token], brackets: &Brackets) -> Vec<Option<usize>> {
    let mut next: Vec<Option<usize>> = vec![None; tokens.len() + 1];
    for (j, token) in tokens.iter().enumerate().rev() {
        let found = if token.is_punct('{') {
            Some(j)
        } else if token.is_punct('(') {
            brackets
                .partner(j)
                .and_then(|close| next.get(close + 1).copied().flatten())
        } else {
            next.get(j + 1).copied().flatten()
        };
        if let Some(slot) = next.get_mut(j) {
            *slot = found;
        }
    }
    next
}

/// The tokens of the `GROUP BY` clause starting at `tokens[start]`, if
/// there is one there.
pub(super) fn group_by_clause(tokens: &[Token], start: usize) -> Option<(usize, usize)> {
    let group = tokens.get(start)?;
    let by = tokens.get(start + 1)?;
    if !(group.is_keyword("GROUP") && by.is_keyword("BY")) {
        return None;
    }
    let end = tokens
        .get(start + 2..)?
        .iter()
        .position(|t| {
            t.is_punct('}')
                || ["HAVING", "ORDER", "LIMIT", "OFFSET", "VALUES"]
                    .iter()
                    .any(|k| t.is_keyword(k))
        })
        .map_or(tokens.len(), |p| start + 2 + p);
    Some((start, end))
}

/// Hands out variable names the query does not use yet.
pub(super) struct FreshNames {
    taken: HashSet<String>,
    /// For each name asked for, the number of the suffix to try next, so
    /// that asking for the same name again and again takes no longer each
    /// time.
    next_suffix: HashMap<String, usize>,
}

impl FreshNames {
    /// Names other than those of the query's `variables`.
    pub fn new<'v>(variables: impl IntoIterator<Item = &'v str>) -> Self {
        Self {
            taken: variables.into_iter().map(str::to_string).collect(),
            next_suffix: HashMap::new(),
        }
    }

    /// Names other than those of the variables in `tokens`.
    pub fn of(tokens: &[Token]) -> Self {
        Self::new(tokens.iter().filter_map(Token::var_name))
    }

    /// `name`, or `name_2`, `name_3`, … — the first that is not taken yet.
    pub fn fresh(&mut self, name: &str) -> String {
        let n = self.next_suffix.entry(name.to_string()).or_insert(1);
        loop {
            let candidate = match *n {
                1 => name.to_string(),
                n => format!("{name}_{n}"),
            };
            *n += 1;
            if self.taken.insert(candidate.clone()) {
                return candidate;
            }
        }
    }
}

/// Panics unless `query` is valid SPARQL 1.1, with the prefixes WDQS
/// predeclares.
#[cfg(test)]
pub(super) fn assert_valid(query: &str) {
    let mut parser = spargebra::SparqlParser::new();
    for (name, iri) in WIKIDATA_PREFIXES {
        parser = parser.with_prefix(*name, *iri).unwrap();
    }
    if let Err(e) = parser.parse_query(query) {
        panic!("rewritten query is not valid SPARQL 1.1: {e}\n{query}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sparql_lexer::tokenize;

    #[test]
    fn test_fresh_names_skip_taken_ones() {
        let mut names = FreshNames::new(["a", "a_3", "b_2"]);
        let fresh: Vec<String> = ["a", "a", "a", "b", "b", "a"]
            .iter()
            .map(|name| names.fresh(name))
            .collect();
        assert_eq!(fresh, ["a_2", "a_4", "a_5", "b", "b_3", "a_6"]);
    }

    #[test]
    fn test_declared_prefixes_win_over_predeclared_ones() {
        let tokens = tokenize("PREFIX wd: <http://example.org/> SELECT * { wd:Q1 xsd:x ?y }");
        let prefixes = Prefixes::of(&tokens);
        let resolved: Vec<Option<String>> = tokens.iter().map(|t| prefixes.resolve(t)).collect();
        assert!(resolved.contains(&Some("http://example.org/Q1".to_string())));
        assert!(resolved.contains(&Some("http://www.w3.org/2001/XMLSchema#x".to_string())));
    }

    #[test]
    fn test_edits_are_applied_in_order() {
        let edits = vec![(4, 5, "B".to_string()), (0, 0, ">".to_string())];
        assert_eq!(apply_edits("abc d", edits), ">abc B");
    }
}
