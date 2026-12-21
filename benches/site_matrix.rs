//! Criterion benchmarks for SiteMatrix lookups.

use criterion::{criterion_group, criterion_main, Criterion};
use std::hint::black_box;
use wikimisc::site_matrix::SiteMatrix;

const LANGUAGES: usize = 333;
const PROJECTS: usize = 3;

/// A matrix of about a thousand sites, like Wikimedia's.
fn sized_matrix() -> SiteMatrix {
    let mut sitematrix = serde_json::Map::new();
    let mut count = 0usize;
    for lang in 0..LANGUAGES {
        let mut sites = Vec::new();
        for project in 0..PROJECTS {
            let dbname = format!("lang{lang}proj{project}wiki");
            let url = format!("https://lang{lang}.proj{project}.org");
            sites.push(serde_json::json!({
                "dbname": dbname,
                "url": url,
                "code": "wiki",
            }));
            count += 1;
        }
        sitematrix.insert(
            lang.to_string(),
            serde_json::json!({
                "code": format!("l{lang}"),
                "dir": "ltr",
                "site": sites,
            }),
        );
    }
    sitematrix.insert(
        "specials".to_string(),
        serde_json::json!([
            {"dbname": "commonswiki", "url": "https://commons.wikimedia.org"}
        ]),
    );
    sitematrix.insert("count".to_string(), serde_json::json!(count));
    SiteMatrix::from_value(serde_json::json!({"sitematrix": sitematrix}), None)
}

fn benches(c: &mut Criterion) {
    let matrix = sized_matrix();
    let wiki = "lang332proj2wiki";
    let url = "https://lang332.proj2.org";
    // Warm the lazily built lookup maps before measuring.
    assert_eq!(
        matrix.get_server_url_for_wiki(wiki).unwrap(),
        "https://lang332.proj2.org"
    );
    assert_eq!(matrix.get_wiki_for_server_url(url).as_deref(), Some(wiki));

    let mut group = c.benchmark_group("site_matrix");
    group.bench_function("get_server_url_for_wiki", |b| {
        b.iter(|| black_box(matrix.get_server_url_for_wiki(black_box(wiki))));
    });
    group.bench_function("get_wiki_for_server_url", |b| {
        b.iter(|| black_box(matrix.get_wiki_for_server_url(black_box(url))));
    });
    group.finish();
}

criterion_group!(benches_group, benches);
criterion_main!(benches_group);
