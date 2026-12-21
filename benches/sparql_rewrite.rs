//! Criterion benchmarks for the SPARQL query rewrites.

use criterion::{criterion_group, criterion_main, Criterion};
use std::hint::black_box;
use wikimisc::sparql_rewrite::{
    rewrite_label_service, rewrite_named_subqueries, NamedSubqueryRewrite,
};

const QUERY: &str = r#"SELECT ?item ?itemLabel ?itemDescription
WITH {
  SELECT ?item WHERE {
    ?item wdt:P31 wd:Q5 .
    ?item wdt:P106 wd:Q169470 .
  } LIMIT 500
} AS %people
WHERE {
  INCLUDE %people .
  ?item wdt:P569 ?dob .
  SERVICE wikibase:label { bd:serviceParam wikibase:language "en,de,fr". }
}
ORDER BY ?dob
LIMIT 100"#;

fn inlined() -> String {
    match rewrite_named_subqueries(QUERY) {
        NamedSubqueryRewrite::Rewritten(query) => query,
        other => panic!("named subquery rewrite failed: {other:?}"),
    }
}

fn benches(c: &mut Criterion) {
    let inlined = inlined();
    let mut group = c.benchmark_group("sparql_rewrite");

    group.bench_function("named_subqueries", |b| {
        b.iter(|| black_box(rewrite_named_subqueries(black_box(QUERY))));
    });

    group.bench_function("label_service", |b| {
        b.iter(|| black_box(rewrite_label_service(black_box(&inlined), |_| true)));
    });

    group.finish();
}

criterion_group!(benches_group, benches);
criterion_main!(benches_group);
