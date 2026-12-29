//! Typed literals Blazegraph accepts but QLever reads differently.
//!
//! QLever does not reject these; a comparison with them is simply never
//! true, so a query silently loses rows:
//!
//! - an `xsd:dateTime` that is only a date (`"2020-01-01"`), or has
//!   Wikidata's leading `+` (`"+2020-01-01T00:00:00Z"`). Blazegraph reads the
//!   former as midnight UTC, which is how Wikidata stores dates, so it
//!   becomes `"2020-01-01T00:00:00Z"`;
//! - an `xsd:duration` used in date arithmetic (`NOW() - "P30D"^^xsd:duration`).
//!   QLever only computes with `xsd:dayTimeDuration`, which a duration of
//!   days, hours, minutes and seconds is. Durations with years or months
//!   are left alone: QLever has no equivalent for them.

use super::support::{apply_edits, string_value, Edit, Prefixes};
use crate::sparql_lexer::{tokenize, Token, TokenKind};
use regex::Regex;
use std::sync::LazyLock;

const XSD: &str = "http://www.w3.org/2001/XMLSchema#";

/// `sparql` with its date and duration literals written as QLever reads
/// them, or `None` if it has none to change.
pub(super) fn rewrite_literals(sparql: &str) -> Option<String> {
    let tokens = tokenize(sparql);
    let prefixes = Prefixes::of(&tokens);
    let edits: Vec<Edit> = tokens
        .windows(4)
        .filter_map(|window| {
            let [value, caret1, caret2, datatype] = window else {
                return None;
            };
            let is_typed = value.kind == TokenKind::String
                && caret1.is_punct('^')
                && caret2.is_punct('^')
                && caret1.end() == caret2.start;
            if !is_typed {
                return None;
            }
            match prefixes.resolve(datatype)?.strip_prefix(XSD)? {
                "dateTime" => date_time_edit(value),
                "duration" => duration_edit(value, datatype),
                _ => None,
            }
        })
        .collect();
    (!edits.is_empty()).then(|| apply_edits(sparql, edits))
}

/// A date-only value, with an optional sign.
static DATE_ONLY: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"^([+-]?)(\d{4,})-(\d{1,2})-(\d{1,2})$").ok());

/// A full `xsd:dateTime` value without a sign.
static DATE_TIME: LazyLock<Option<Regex>> = LazyLock::new(|| {
    Regex::new(
        r"^\d{4,}-(0[1-9]|1[0-2])-(0[1-9]|[12]\d|3[01])T\d{2}:\d{2}:\d{2}(\.\d+)?(Z|[+-]\d{2}:\d{2})?$",
    )
    .ok()
});

/// A day-time duration: days, hours, minutes and seconds, but no years or
/// months.
static DAY_TIME_DURATION: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"^-?P(\d+D)?(T(\d+H)?(\d+M)?(\d+(\.\d+)?S)?)?$").ok());

/// The `xsd:dateTime` value `value` should be, if it is not that already.
fn full_date_time(value: &str) -> Option<String> {
    if let Some(captures) = DATE_ONLY.as_ref().and_then(|re| re.captures(value)) {
        let sign = captures.get(1)?.as_str();
        let year = captures.get(2)?.as_str();
        let month: u32 = captures.get(3)?.as_str().parse().ok()?;
        let day: u32 = captures.get(4)?.as_str().parse().ok()?;
        if !(1..=12).contains(&month) || !(1..=31).contains(&day) {
            return None;
        }
        let sign = if sign == "-" { "-" } else { "" };
        return Some(format!("{sign}{year}-{month:02}-{day:02}T00:00:00Z"));
    }
    let unsigned = value.strip_prefix('+')?;
    DATE_TIME
        .as_ref()
        .is_some_and(|re| re.is_match(unsigned))
        .then(|| unsigned.to_string())
}

fn date_time_edit(value: &Token) -> Option<Edit> {
    let quote = single_quote(value.text)?;
    let fixed = full_date_time(string_value(value.text))?;
    Some((value.start, value.end(), format!("{quote}{fixed}{quote}")))
}

fn duration_edit(value: &Token, datatype: &Token) -> Option<Edit> {
    let duration = string_value(value.text);
    let is_day_time = DAY_TIME_DURATION
        .as_ref()
        .is_some_and(|re| re.is_match(duration));
    // "P" and "PT" alone match the pattern, but are no duration.
    if !is_day_time || duration.ends_with('P') || duration.ends_with('T') {
        return None;
    }
    let replacement = match datatype.kind {
        TokenKind::Iri => format!("<{XSD}dayTimeDuration>"),
        _ => format!("{}:dayTimeDuration", datatype.text.split_once(':')?.0),
    };
    Some((datatype.start, datatype.end(), replacement))
}

/// The quote of a literal in single quotes (`"…"` or `'…'`), as opposed to
/// a long one (`"""…"""`).
fn single_quote(literal: &str) -> Option<char> {
    let quote = literal.chars().next()?;
    let mut rest = literal.chars().skip(1);
    let long = rest.next() == Some(quote) && rest.next() == Some(quote);
    (!long).then_some(quote)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_date_only_date_time_gets_midnight_utc() {
        assert_eq!(
            rewrite_literals(
                r#"FILTER(?d >= "2016-1-5"^^xsd:dateTime && ?d < '2017-01-01'^^xsd:dateTime)"#
            )
            .as_deref(),
            Some(
                r#"FILTER(?d >= "2016-01-05T00:00:00Z"^^xsd:dateTime && ?d < '2017-01-01T00:00:00Z'^^xsd:dateTime)"#
            )
        );
    }

    #[test]
    fn test_leading_plus_is_dropped() {
        assert_eq!(
            rewrite_literals(r#"FILTER(?d < "+1964-05-01T00:00:00Z"^^<http://www.w3.org/2001/XMLSchema#dateTime>)"#)
                .as_deref(),
            Some(r#"FILTER(?d < "1964-05-01T00:00:00Z"^^<http://www.w3.org/2001/XMLSchema#dateTime>)"#)
        );
        assert_eq!(
            rewrite_literals(r#"BIND("+2020-02-03"^^xsd:dateTime AS ?d)"#).as_deref(),
            Some(r#"BIND("2020-02-03T00:00:00Z"^^xsd:dateTime AS ?d)"#)
        );
    }

    #[test]
    fn test_dates_without_a_clear_meaning_are_left_alone() {
        for value in [
            "2016-00-00",
            "2016-12-32",
            "+1964-00-00T00:00:00Z",
            "200-01-01",
            "2020-01-01T00:00:00Z",
        ] {
            let query = format!("BIND(\"{value}\"^^xsd:dateTime AS ?d)");
            assert_eq!(rewrite_literals(&query), None, "{query}");
        }
    }

    #[test]
    fn test_day_time_durations_are_typed_as_such() {
        assert_eq!(
            rewrite_literals(r#"FILTER(?dod > (NOW() - "P30D"^^xsd:duration))"#).as_deref(),
            Some(r#"FILTER(?dod > (NOW() - "P30D"^^xsd:dayTimeDuration))"#)
        );
        assert_eq!(
            rewrite_literals(
                r#"BIND("P1DT2H3M4.5S"^^<http://www.w3.org/2001/XMLSchema#duration> AS ?x)"#
            )
            .as_deref(),
            Some(
                r#"BIND("P1DT2H3M4.5S"^^<http://www.w3.org/2001/XMLSchema#dayTimeDuration> AS ?x)"#
            )
        );
    }

    #[test]
    fn test_durations_with_years_or_months_are_left_alone() {
        for value in ["P3M", "P1Y", "P1Y2D", "P", "PT"] {
            let query = format!("BIND(\"{value}\"^^xsd:duration AS ?x)");
            assert_eq!(rewrite_literals(&query), None, "{query}");
        }
    }

    #[test]
    fn test_look_alikes_are_left_alone() {
        for query in [
            r#"# "2020-01-01"^^xsd:dateTime"#,
            r#"BIND("2020-01-01"^^xsd:date AS ?x)"#,
            r#"BIND("x ""2020-01-01""^^xsd:dateTime" AS ?x)"#,
            r#"PREFIX xsd: <http://example.org/> BIND("2020-01-01"^^xsd:dateTime AS ?x)"#,
        ] {
            assert_eq!(rewrite_literals(query), None, "{query}");
        }
    }
}
