//! All rewrites a WDQS v1 query needs for QLever, in the order they work in.

use super::aggregate_aliases::rewrite_aggregate_aliases;
use super::around::rewrite_around_service;
use super::escapes::decode_codepoint_escapes;
use super::functions::rewrite_functions;
use super::literals::rewrite_literals;
use super::{
    rewrite_label_service, rewrite_named_subqueries, LabelServiceRewrite, NamedSubqueryRewrite,
    UnsupportedLabelService, UnsupportedNamedSubquery,
};
use std::borrow::Cow;
use std::fmt;

/// The outcome of [`rewrite_for_qlever`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum QleverRewrite {
    /// The query needs no rewriting.
    Unchanged,
    /// The rewritten query.
    Rewritten(String),
    /// The query uses named subqueries or the label service in a way the
    /// rewrites do not support; it should be sent as it is.
    Unsupported(UnsupportedQleverRewrite),
}

/// Why [`rewrite_for_qlever`] left a query unchanged.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum UnsupportedQleverRewrite {
    /// Named subqueries could not be rewritten, with the reason.
    NamedSubqueries(UnsupportedNamedSubquery),
    /// The label service could not be rewritten, with the reason.
    LabelService(UnsupportedLabelService),
}

impl fmt::Display for UnsupportedQleverRewrite {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NamedSubqueries(reason) => write!(f, "cannot rewrite named subqueries: {reason}"),
            Self::LabelService(reason) => write!(f, "cannot rewrite label service: {reason}"),
        }
    }
}

/// Rewrites everything in `sparql` that Blazegraph accepts and QLever
/// rejects or reads differently, as far as the rewrites in this module
/// support it; see the [module documentation](super).
///
/// `is_needed` is passed on to [`rewrite_label_service`]. The rewrites of
/// features other than named subqueries and the label service do what they
/// can and leave the rest as it is.
pub fn rewrite_for_qlever(sparql: &str, is_needed: impl Fn(&str) -> bool) -> QleverRewrite {
    // Escapes first: they may stand for syntax the other rewrites look for.
    let query = decode_codepoint_escapes(sparql);
    // Named subqueries next: the label service rewrite does not look into
    // them.
    let query = match rewrite_named_subqueries(&query) {
        NamedSubqueryRewrite::Rewritten(rewritten) => Cow::Owned(rewritten),
        NamedSubqueryRewrite::Unchanged => query,
        NamedSubqueryRewrite::Unsupported(reason) => {
            return QleverRewrite::Unsupported(UnsupportedQleverRewrite::NamedSubqueries(reason));
        }
    };
    let query = match rewrite_label_service(&query, is_needed) {
        LabelServiceRewrite::Rewritten(rewritten) => Cow::Owned(rewritten),
        LabelServiceRewrite::Unchanged => query,
        LabelServiceRewrite::Unsupported(reason) => {
            return QleverRewrite::Unsupported(UnsupportedQleverRewrite::LabelService(reason));
        }
    };
    // Aggregate aliases last, so that they also rename a label the label
    // service rewrite binds.
    let rewrites: [fn(&str) -> Option<String>; 4] = [
        rewrite_literals,
        rewrite_functions,
        rewrite_around_service,
        rewrite_aggregate_aliases,
    ];
    let query = rewrites.iter().fold(query, |query, rewrite| {
        rewrite(&query).map_or(query, Cow::Owned)
    });
    if query == sparql {
        QleverRewrite::Unchanged
    } else {
        QleverRewrite::Rewritten(query.into_owned())
    }
}

#[cfg(test)]
mod tests {
    use super::super::support::assert_valid;
    use super::*;

    fn rewritten(sparql: &str) -> String {
        match rewrite_for_qlever(sparql, |_| false) {
            QleverRewrite::Rewritten(query) => {
                assert_valid(&query);
                query
            }
            other => panic!("expected a rewrite, got {other:?}"),
        }
    }

    #[test]
    fn test_standard_query_is_unchanged() {
        let query = "SELECT ?item WHERE { ?item wdt:P31|wdt:P279 wd:Q5 }";
        assert_eq!(
            rewrite_for_qlever(query, |_| true),
            QleverRewrite::Unchanged
        );
    }

    #[test]
    fn test_all_rewrites_apply_together() {
        let query = "SELECT ?item ?itemLabel (SAMPLE(?img) AS ?img) WHERE {
  ?item wdt:P31\\u007Cwdt:P279 wd:Q5 ; wdt:P570 ?dod .
  FILTER(?dod > NOW() - \"P30D\"^^xsd:duration && ?dod > \"2020-01-01\"^^xsd:dateTime)
  FILTER(!wikibase:isSomeValue(?dod))
  OPTIONAL { ?item wdt:P18 ?img }
  SERVICE wikibase:label { bd:serviceParam wikibase:language \"en\" . }
} GROUP BY ?item ?itemLabel";
        let query = rewritten(query);
        for expected in [
            "wdt:P31|wdt:P279",
            "\"P30D\"^^xsd:dayTimeDuration",
            "\"2020-01-01T00:00:00Z\"^^xsd:dateTime",
            "STRSTARTS(STR(?dod)",
            "(SAMPLE(?img__value) AS ?img)",
            "?item wdt:P18 ?img__value",
        ] {
            assert!(query.contains(expected), "{expected} missing in {query}");
        }
        assert!(!query.contains("SERVICE"), "{query}");
    }

    #[test]
    fn test_unsupported_label_service_says_why() {
        let query = "SELECT ?item ?itemAltLabel WHERE { ?item wdt:P31 wd:Q5 . SERVICE wikibase:label { bd:serviceParam wikibase:language \"en\" . } }";
        let QleverRewrite::Unsupported(reason) = rewrite_for_qlever(query, |_| true) else {
            panic!("expected Unsupported");
        };
        assert!(
            reason
                .to_string()
                .starts_with("cannot rewrite label service"),
            "{reason}"
        );
    }
}
