//! Criterion benchmarks for merging Wikibase items.

use criterion::{criterion_group, criterion_main, BatchSize, Criterion};
use std::hint::black_box;
use wikimisc::item_merger::ItemMerger;
use wikimisc::wikibase::{EntityTrait, ItemEntity, Snak, Statement};

fn fixture_entity(json: &str) -> ItemEntity {
    let value: serde_json::Value = serde_json::from_str(json).unwrap();
    ItemEntity::new_from_json(&value).unwrap()
}

fn synthetic_entity(claims: usize) -> ItemEntity {
    let mut entity = ItemEntity::new_empty();
    for i in 0..claims {
        let value = format!("value {i}");
        entity.add_claim(Statement::new_normal(
            Snak::new_string("P31", &value),
            vec![],
            vec![],
        ));
    }
    entity
}

fn benches(c: &mut Criterion) {
    let item1 = fixture_entity(include_str!("../test_data/item1.json"));
    let item2 = fixture_entity(include_str!("../test_data/item2.json"));
    let mut group = c.benchmark_group("item_merger");
    group.sample_size(20);

    group.bench_function("merge_fixture", |b| {
        b.iter_batched(
            || ItemMerger::new(item1.clone()),
            |mut merger| black_box(merger.merge(&item2)),
            BatchSize::SmallInput,
        );
    });

    let base = ItemEntity::new_empty();
    let other = synthetic_entity(3000);
    group.bench_function("merge_3000_claims", |b| {
        b.iter_batched(
            || ItemMerger::new(base.clone()),
            |mut merger| black_box(merger.merge(&other)),
            BatchSize::SmallInput,
        );
    });

    group.finish();
}

criterion_group!(benches_group, benches);
criterion_main!(benches_group);
