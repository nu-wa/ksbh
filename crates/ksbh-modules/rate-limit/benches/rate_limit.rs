//! Criterion microbenchmarks for the `check_rate_limit` pure function.
//!
//! `check_rate_limit` is called once per request by the rate-limit module
//! (via `process` in `src/lib.rs`). It is a pure function of `(score,
//! threshold)`; the only allocation it does is on the block path (building
//! the 429 response). Run with:
//!
//! ```sh
//! cargo bench -p rate-limit
//! ```

use criterion::{Criterion, black_box, criterion_group, criterion_main};

use rate_limit::check_rate_limit;

fn bench_no_score(c: &mut Criterion) {
    c.bench_function("check_rate_limit/no_score", |b| {
        b.iter(|| {
            let result = check_rate_limit(black_box(None), black_box(100));
            black_box(result);
        })
    });
}

fn bench_below_threshold(c: &mut Criterion) {
    c.bench_function("check_rate_limit/below_threshold", |b| {
        b.iter(|| {
            let result = check_rate_limit(black_box(Some(50)), black_box(100));
            black_box(result);
        })
    });
}

fn bench_above_threshold(c: &mut Criterion) {
    // This path builds the 429 response (two headers + empty body).
    c.bench_function("check_rate_limit/above_threshold", |b| {
        b.iter(|| {
            let result = check_rate_limit(black_box(Some(200)), black_box(100));
            black_box(result);
        })
    });
}

fn bench_at_boundary(c: &mut Criterion) {
    // score == threshold-1 → passes (just under the limit). The most
    // interesting hot-path boundary case.
    c.bench_function("check_rate_limit/at_boundary", |b| {
        b.iter(|| {
            let threshold = 100_u64;
            let result = check_rate_limit(black_box(Some(threshold - 1)), black_box(threshold));
            black_box(result);
        })
    });
}

criterion_group!(
    benches,
    bench_no_score,
    bench_below_threshold,
    bench_above_threshold,
    bench_at_boundary,
);
criterion_main!(benches);
