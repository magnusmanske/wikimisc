//! SPARQL's codepoint escapes, `\uXXXX` and `\UXXXXXXXX`.
//!
//! SPARQL decodes them before it parses the query, so they may stand for any
//! character anywhere: wikis write `wdt:P31|wdt:P279` because a literal
//! `|` would end a template parameter. Blazegraph honours them; QLever
//! rejects them outside strings.

use std::borrow::Cow;

/// `sparql` with its codepoint escapes decoded.
///
/// An escape standing for a quote, backslash, angle bracket, `#` or a
/// control character is kept: decoding it would change where a string, IRI
/// or comment ends, which only a full parse could get right. An escaped
/// backslash (`\\u0041`) is not an escape.
pub(super) fn decode_codepoint_escapes(sparql: &str) -> Cow<'_, str> {
    if !sparql.contains("\\u") && !sparql.contains("\\U") {
        return Cow::Borrowed(sparql);
    }
    let mut decoded = String::with_capacity(sparql.len());
    let mut rest = sparql;
    while let Some(backslash) = rest.find('\\') {
        decoded.push_str(&rest[..backslash]);
        let escape = &rest[backslash..];
        let length = match escape.as_bytes().get(1) {
            Some(b'u') => 6,
            Some(b'U') => 10,
            _ => {
                // Copy the backslash and what it escapes unchanged.
                let length = escape.chars().take(2).map(char::len_utf8).sum();
                decoded.push_str(&escape[..length]);
                rest = &escape[length..];
                continue;
            }
        };
        match escape.get(2..length).and_then(decodable) {
            Some(c) => {
                decoded.push(c);
                rest = &escape[length..];
            }
            None => {
                decoded.push('\\');
                rest = &escape[1..];
            }
        }
    }
    decoded.push_str(rest);
    Cow::Owned(decoded)
}

/// The character the hex digits `hex` stand for, if it is safe to decode.
fn decodable(hex: &str) -> Option<char> {
    if !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let c = char::from_u32(u32::from_str_radix(hex, 16).ok()?)?;
    let changes_tokens = matches!(c, '"' | '\'' | '\\' | '<' | '>' | '#') || c.is_control();
    (!changes_tokens).then_some(c)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_query_without_escapes_is_borrowed() {
        let query = r#"SELECT ?x { ?x rdfs:label "a\"b" }"#;
        assert!(matches!(decode_codepoint_escapes(query), Cow::Borrowed(q) if q == query));
    }

    #[test]
    fn test_pipe_escape_is_decoded() {
        assert_eq!(
            decode_codepoint_escapes(r"?item wdt:P825\u007Cwdt:P138 wd:Q1 ."),
            "?item wdt:P825|wdt:P138 wd:Q1 ."
        );
        assert_eq!(
            decode_codepoint_escapes(r"(wdt:P279 \u007c wdt:P361)*"),
            "(wdt:P279 | wdt:P361)*"
        );
    }

    #[test]
    fn test_long_escapes_and_strings_are_decoded() {
        assert_eq!(
            decode_codepoint_escapes(r#""caf\u00E9 \U0001F600""#),
            "\"café 😀\""
        );
    }

    #[test]
    fn test_escapes_that_would_change_tokens_are_kept() {
        for query in [
            r#""a\u0022b""#,
            r"\u005C",
            r"\u003Chttp://x\u003E",
            r"\u0023",
            r"\u000A",
        ] {
            assert_eq!(decode_codepoint_escapes(query), query, "{query}");
        }
    }

    #[test]
    fn test_escaped_backslash_and_malformed_escapes_are_kept() {
        for query in [r#""\\u0041""#, r"\u00G1", r"\u12", r"\U0011FFFF", "\\"] {
            assert_eq!(decode_codepoint_escapes(query), query, "{query}");
        }
    }
}
