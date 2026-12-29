//! Blazegraph's geospatial `SERVICE wikibase:around`, as a distance filter.
//!
//! ```sparql
//! SERVICE wikibase:around {
//!   ?item wdt:P625 ?location .
//!   bd:serviceParam wikibase:center ?center .
//!   bd:serviceParam wikibase:radius "5" .
//!   bd:serviceParam wikibase:distance ?distance .
//! }
//! ```
//!
//! becomes the triple, and at the end of the graph pattern the service was
//! in (where the center is bound, wherever the query binds it):
//!
//! ```sparql
//! BIND(geof:distance(?center, ?location) AS ?distance) FILTER(?distance <= 5)
//! ```
//!
//! Both measure in kilometres; QLever's distances are about 0.1 % longer,
//! so an item right at the edge of the radius may drop out. The function is
//! written as the OGC IRI QLever knows, not the one WDQS predeclares as
//! `geof:`. A service with anything else in it is left alone.

use super::support::{apply_edits, string_value, Edit, Prefixes};
use crate::sparql_lexer::{tokenize, Brackets, Token, TokenKind};

const AROUND: &str = "http://wikiba.se/ontology#around";
const SERVICE_PARAM: &str = "http://www.bigdata.com/rdf#serviceParam";
const CENTER: &str = "http://wikiba.se/ontology#center";
const RADIUS: &str = "http://wikiba.se/ontology#radius";
const DISTANCE: &str = "http://wikiba.se/ontology#distance";
const DISTANCE_FUNCTION: &str = "<http://www.opengis.net/def/function/geosparql/distance>";

/// `sparql` with its `wikibase:around` services written as distance
/// filters, or `None` if it has none this can rewrite.
pub(super) fn rewrite_around_service(sparql: &str) -> Option<String> {
    let tokens = tokenize(sparql);
    let brackets = Brackets::new(&tokens)?;
    let rewriter = AroundRewriter {
        sparql,
        tokens: &tokens,
        brackets: &brackets,
        prefixes: Prefixes::of(&tokens),
    };
    let edits: Vec<Edit> = (0..tokens.len())
        .filter_map(|i| rewriter.edits(i))
        .flatten()
        .collect();
    (!edits.is_empty()).then(|| apply_edits(sparql, edits))
}

/// What one `wikibase:around` service asks for.
#[derive(Debug, Default)]
struct Around<'a> {
    /// The text of the triple binding the location.
    triple: &'a str,
    location: &'a str,
    center: Option<&'a str>,
    radius: Option<String>,
    distance: Option<&'a str>,
}

struct AroundRewriter<'t, 'a> {
    sparql: &'a str,
    tokens: &'t [Token<'a>],
    brackets: &'t Brackets,
    prefixes: Prefixes<'a>,
}

impl<'a> AroundRewriter<'_, 'a> {
    /// The edits replacing the service starting at `tokens[i]`, if there is
    /// one this can rewrite.
    fn edits(&self, i: usize) -> Option<Vec<Edit>> {
        let service = self.tokens.get(i)?;
        let open = i + 2;
        let is_around = service.is_keyword("SERVICE")
            && self.prefixes.is(self.tokens.get(i + 1)?, AROUND)
            && self.tokens.get(open)?.is_punct('{');
        if !is_around {
            return None;
        }
        let close = self.brackets.partner(open)?;
        let around = self.parse_body(self.tokens.get(open + 1..close)?)?;
        let center = around.center?;
        let radius = around.radius?;
        let group_open = self
            .brackets
            .ancestors(i)
            .find(|&b| self.tokens.get(b).is_some_and(|t| t.is_punct('{')))?;
        let group_close = self.tokens.get(self.brackets.partner(group_open)?)?;
        let distance = format!("{DISTANCE_FUNCTION}({center}, {})", around.location);
        let filter = match around.distance {
            Some(var) => format!(" BIND({distance} AS {var}) FILTER({var} <= {radius}) "),
            None => format!(" FILTER({distance} <= {radius}) "),
        };
        // The triple needs a `.` before whatever follows, unless that is a
        // `.` already or the end of the group.
        let next = self.tokens.get(close + 1);
        let terminator = if next.is_some_and(|t| t.is_punct('.') || t.is_punct('}')) {
            ""
        } else {
            " ."
        };
        let mut edits = vec![
            (
                service.start,
                self.tokens.get(close)?.end(),
                format!("{}{terminator}", around.triple),
            ),
            (group_close.start, group_close.start, filter),
        ];
        // SERVICE needs no `.` before it either, so a triple directly before it
        // (`?s wdt:P1 ?o SERVICE …`) would be glued onto the replacement.
        // A `}` ends a graph pattern, after which a triple may follow directly.
        let previous = i.checked_sub(1).and_then(|p| self.tokens.get(p));
        if let Some(previous) =
            previous.filter(|t| !t.is_punct('{') && !t.is_punct('.') && !t.is_punct('}'))
        {
            edits.push((previous.end(), previous.end(), " .".to_string()));
        }
        Some(edits)
    }

    /// The service body `tokens`: one triple ending in a variable, and the
    /// center, radius and (optionally) distance parameters.
    fn parse_body(&self, tokens: &[Token<'a>]) -> Option<Around<'a>> {
        if tokens
            .iter()
            .any(|t| ["(", ")", "{", "}"].contains(&t.text))
        {
            return None;
        }
        let mut around = Around::default();
        for statement in tokens.split(|t| t.is_punct('.')) {
            let Some((subject, rest)) = statement.split_first() else {
                continue;
            };
            if self.prefixes.is(subject, SERVICE_PARAM) {
                for pair in rest.split(|t| t.is_punct(';')) {
                    self.parse_param(pair, &mut around)?;
                }
                continue;
            }
            let (object, _) = rest.split_last()?;
            if !around.triple.is_empty() || rest.len() < 2 || object.kind != TokenKind::Var {
                return None;
            }
            around.triple = self.sparql.get(subject.start..object.end())?;
            around.location = object.text;
        }
        (!around.triple.is_empty()).then_some(around)
    }

    fn parse_param(&self, pair: &[Token<'a>], around: &mut Around<'a>) -> Option<()> {
        let (predicate, object) = pair.split_first()?;
        let first = object.first()?;
        let text = self.sparql.get(first.start..object.last()?.end())?;
        let iri = self.prefixes.resolve(predicate)?;
        match iri.as_str() {
            CENTER => around.center = Some(text),
            RADIUS if object.len() == 1 => around.radius = Some(number(first)?),
            DISTANCE if first.kind == TokenKind::Var && object.len() == 1 => {
                around.distance = Some(text);
            }
            _ => return None,
        }
        Some(())
    }
}

/// The number a radius token stands for, as written in SPARQL: Blazegraph
/// takes it quoted or not.
fn number(token: &Token) -> Option<String> {
    let text = match token.kind {
        TokenKind::String => string_value(token.text),
        TokenKind::Word => token.text,
        _ => return None,
    }
    .trim();
    let value: f64 = text.parse().ok()?;
    (value.is_finite() && value >= 0.0).then(|| value.to_string())
}

#[cfg(test)]
mod tests {
    use super::super::support::assert_valid;
    use super::*;

    const CYWIKI: &str = "SELECT ?item ?location ?distance WHERE {
  wd:Q106709688 wdt:P625 ?arcLoc .
  SERVICE wikibase:around {
      ?item wdt:P625 ?location .
      bd:serviceParam wikibase:center ?arcLoc .
      bd:serviceParam wikibase:radius \"5\" .
  }
  BIND(geof:distance(?arcLoc, ?location) AS ?distance)
}";

    #[test]
    fn test_around_becomes_a_distance_filter() {
        let rewritten = rewrite_around_service(CYWIKI).unwrap();
        assert_valid(&rewritten);
        assert_eq!(
            rewritten,
            "SELECT ?item ?location ?distance WHERE {
  wd:Q106709688 wdt:P625 ?arcLoc .
  ?item wdt:P625 ?location .
  BIND(geof:distance(?arcLoc, ?location) AS ?distance)
 FILTER(<http://www.opengis.net/def/function/geosparql/distance>(?arcLoc, ?location) <= 5) }"
        );
    }

    #[test]
    fn test_distance_output_is_bound() {
        let query = "SELECT * { SERVICE wikibase:around { ?p wdt:P625 ?l . bd:serviceParam wikibase:center \"Point(1 2)\"^^geo:wktLiteral ; wikibase:radius 1.5 ; wikibase:distance ?d . } }";
        let rewritten = rewrite_around_service(query).unwrap();
        assert!(
            rewritten.starts_with("SELECT * { ?p wdt:P625 ?l  BIND("),
            "{rewritten}"
        );
        assert!(
            rewritten.ends_with(
                " BIND(<http://www.opengis.net/def/function/geosparql/distance>(\"Point(1 2)\"^^geo:wktLiteral, ?l) AS ?d) FILTER(?d <= 1.5) }"
            ),
            "{rewritten}"
        );
    }

    #[test]
    fn test_a_dot_after_the_service_is_not_doubled() {
        let query = "SELECT * { ?c wdt:P1 ?x . SERVICE wikibase:around { ?p wdt:P625 ?l . bd:serviceParam wikibase:center ?c . bd:serviceParam wikibase:radius 1 . } . ?p wdt:P31 ?t }";
        let rewritten = rewrite_around_service(query).unwrap();
        assert_valid(&rewritten);
        assert!(
            rewritten.contains("?p wdt:P625 ?l . ?p wdt:P31 ?t"),
            "{rewritten}"
        );
    }

    #[test]
    fn test_triple_before_the_service_is_not_glued() {
        let query = "SELECT * { ?s wdt:P1 ?o SERVICE wikibase:around { ?p wdt:P625 ?l . bd:serviceParam wikibase:center ?o . bd:serviceParam wikibase:radius 1 . } }";
        let rewritten = rewrite_around_service(query).unwrap();
        assert_valid(&rewritten);
        assert!(
            rewritten.contains("?s wdt:P1 ?o . ?p wdt:P625 ?l"),
            "{rewritten}"
        );

        let after_optional = "SELECT * { OPTIONAL { ?s wdt:P1 ?o } SERVICE wikibase:around { ?p wdt:P625 ?l . bd:serviceParam wikibase:center ?o . bd:serviceParam wikibase:radius 1 . } }";
        let rewritten = rewrite_around_service(after_optional).unwrap();
        assert_valid(&rewritten);
    }

    #[test]
    fn test_unknown_content_is_left_alone() {
        for body in [
            "?p wdt:P625 ?l . bd:serviceParam wikibase:radius \"5\" .",
            "?p wdt:P625 ?l . bd:serviceParam wikibase:center ?c .",
            "?p wdt:P625 ?l . bd:serviceParam wikibase:center ?c . bd:serviceParam wikibase:radius ?r .",
            "?p wdt:P625 ?l . ?p wdt:P31 ?t . bd:serviceParam wikibase:center ?c . bd:serviceParam wikibase:radius 1 .",
            "?p wdt:P625 ?l . bd:serviceParam wikibase:center ?c . bd:serviceParam wikibase:radius 1 . bd:serviceParam wikibase:limit 5 .",
            "?p wdt:P625 [] . bd:serviceParam wikibase:center ?c . bd:serviceParam wikibase:radius 1 .",
        ] {
            let query = format!("SELECT * {{ SERVICE wikibase:around {{ {body} }} }}");
            assert_eq!(rewrite_around_service(&query), None, "{query}");
        }
    }
}
