//! Criterion benchmarks for deserialising and tabulating SPARQL JSON results.

use criterion::{criterion_group, criterion_main, BatchSize, Criterion};
use std::fmt::Write;
use std::hint::black_box;
use wikimisc::sparql_results::SparqlApiResult;
use wikimisc::sparql_table::SparqlTableVec;

const ROWS: usize = 100_000;

/// A SELECT result with `ROWS` bindings mixing entity URIs, literals, dates and
/// WKT points in both WDQS and QLever spellings.
fn synthetic_json() -> Vec<u8> {
    let mut out = String::with_capacity(ROWS * 220);
    out.push_str(r#"{"head":{"vars":["item","label","date","coord"]},"results":{"bindings":["#);
    for i in 0..ROWS {
        if i > 0 {
            out.push(',');
        }
        let year = 1800 + (i % 200);
        let lon = (i % 360) as f64 - 180.0;
        let lat = (i % 180) as f64 - 90.0;
        let point = if i % 2 == 0 {
            format!("Point({lon} {lat})")
        } else {
            format!("POINT({lon} {lat})")
        };
        let _ = write!(
            out,
            r#"{{"item":{{"type":"uri","value":"http://www.wikidata.org/entity/Q{}"}},"label":{{"type":"literal","value":"Item {}"}},"date":{{"type":"literal","datatype":"http://www.w3.org/2001/XMLSchema#dateTime","value":"{}-01-01T00:00:00Z"}},"coord":{{"type":"literal","datatype":"http://www.opengis.net/ont/geosparql#wktLiteral","value":"{}"}}}}"#,
            i + 1,
            i,
            year,
            point
        );
    }
    out.push_str("]}}");
    out.into_bytes()
}

fn benches(c: &mut Criterion) {
    let json = synthetic_json();
    let result: SparqlApiResult = serde_json::from_slice(&json).unwrap();
    let table = SparqlTableVec::from_api_result(result.clone()).unwrap();
    let cols = 4;

    let mut group = c.benchmark_group("sparql_results");
    group.sample_size(10);

    group.bench_function("deserialize_100k", |b| {
        b.iter(|| {
            let parsed: SparqlApiResult = serde_json::from_slice(black_box(&json)).unwrap();
            black_box(parsed);
        });
    });

    group.bench_function("from_api_result_100k", |b| {
        b.iter_batched(
            || result.clone(),
            |result| black_box(SparqlTableVec::from_api_result(result).unwrap()),
            BatchSize::PerIteration,
        );
    });

    group.bench_function("get_row_col_all_cells", |b| {
        b.iter(|| {
            let mut bound = 0usize;
            for row in 0..table.len() {
                for col in 0..cols {
                    if table.get_row_col(row, col).is_some() {
                        bound += 1;
                    }
                }
            }
            black_box(bound);
        });
    });

    group.finish();
}

criterion_group!(benches_group, benches);
criterion_main!(benches_group);
