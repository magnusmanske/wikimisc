//! Criterion benchmarks for parsing SPARQL TSV results.

use criterion::{criterion_group, criterion_main, Criterion};
use std::fmt::Write;
use std::hint::black_box;
use wikimisc::sparql_tsv::SparqlTsv;

const ROWS: usize = 100_000;

/// The same mixed bindings as the JSON benchmark, as TSV.
fn synthetic_tsv() -> String {
    let mut out = String::with_capacity(ROWS * 180);
    out.push_str("?item\t?label\t?date\t?coord\n");
    for i in 0..ROWS {
        let year = 1800 + (i % 200);
        let lon = (i % 360) as f64 - 180.0;
        let lat = (i % 180) as f64 - 90.0;
        let point = if i % 2 == 0 {
            format!("Point({lon} {lat})")
        } else {
            format!("POINT({lon} {lat})")
        };
        let _ = writeln!(
            out,
            "<http://www.wikidata.org/entity/Q{}>\t\"Item {}\"\t\"{}-01-01T00:00:00Z\"^^<http://www.w3.org/2001/XMLSchema#dateTime>\t\"{}\"^^<http://www.opengis.net/ont/geosparql#wktLiteral>",
            i + 1, i, year, point
        );
    }
    out
}

fn benches(c: &mut Criterion) {
    let tsv = synthetic_tsv();
    let mut group = c.benchmark_group("sparql_tsv");
    group.sample_size(10);
    group.bench_function("parse_100k", |b| {
        b.iter(|| {
            let parsed = SparqlTsv::parse(black_box(&tsv));
            black_box(parsed);
        });
    });
    group.finish();
}

criterion_group!(benches_group, benches);
criterion_main!(benches_group);
