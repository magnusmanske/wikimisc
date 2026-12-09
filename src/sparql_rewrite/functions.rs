//! Blazegraph's Wikibase functions, in standard SPARQL.
//!
//! `wikibase:isSomeValue(?x)` tells whether `?x` is an "unknown value",
//! which Wikidata's RDF writes as an IRI under
//! `http://www.wikidata.org/.well-known/genid/`. QLever rejects the
//! function; the test it stands for is standard SPARQL. Only a plain
//! variable argument is rewritten, as the test names its argument twice.

use super::support::{apply_edits, Edit, Prefixes};
use crate::sparql_lexer::tokenize;

const IS_SOME_VALUE: &str = "http://wikiba.se/ontology#isSomeValue";
const GENID: &str = "http://www.wikidata.org/.well-known/genid/";

/// `sparql` with `wikibase:isSomeValue(?x)` written in standard SPARQL, or
/// `None` if it does not use the function on a variable.
pub(super) fn rewrite_functions(sparql: &str) -> Option<String> {
    let tokens = tokenize(sparql);
    let prefixes = Prefixes::of(&tokens);
    let edits: Vec<Edit> = tokens
        .windows(4)
        .filter_map(|window| {
            let [function, open, var, close] = window else {
                return None;
            };
            let is_call = open.is_punct('(') && var.var_name().is_some() && close.is_punct(')');
            if !is_call || !prefixes.is(function, IS_SOME_VALUE) {
                return None;
            }
            let var = var.text;
            Some((
                function.start,
                close.end(),
                format!("(isIRI({var}) && STRSTARTS(STR({var}), \"{GENID}\"))"),
            ))
        })
        .collect();
    (!edits.is_empty()).then(|| apply_edits(sparql, edits))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_is_some_value_of_a_variable_is_rewritten() {
        assert_eq!(
            rewrite_functions("FILTER(!wikibase:isSomeValue( ?coll )) .").as_deref(),
            Some(
                "FILTER(!(isIRI(?coll) && STRSTARTS(STR(?coll), \"http://www.wikidata.org/.well-known/genid/\"))) ."
            )
        );
        assert!(
            rewrite_functions("FILTER(<http://wikiba.se/ontology#isSomeValue>($x))")
                .is_some_and(|q| q.contains("isIRI($x)"))
        );
    }

    #[test]
    fn test_other_calls_are_left_alone() {
        for query in [
            "FILTER(wikibase:isSomeValue(STR(?x)))",
            "FILTER(wikibase:decodeUri(?x))",
            "# wikibase:isSomeValue(?x)",
            "PREFIX wikibase: <http://example.org/> FILTER(wikibase:isSomeValue(?x))",
        ] {
            assert_eq!(rewrite_functions(query), None, "{query}");
        }
    }
}
