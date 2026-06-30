//! Criterion microbenchmarks for the `robots-txt` gate logic.
//!
//! The module's `process` function is a thin wrapper around `should_serve`
//! plus a response build; the gate is the per-request hot path. Every
//! request that hits this module pays the gate, and almost every request
//! falls through to `Pass` (only GET /robots.txt actually serves content).
//!
//! Run with:
//!
//! ```sh
//! cargo bench -p robots-txt
//! ```

use criterion::{Criterion, black_box, criterion_group, criterion_main};

use robots_txt::should_serve;

fn bench_should_serve_hit(c: &mut Criterion) {
    c.bench_function("should_serve/hit", |b| {
        b.iter(|| {
            let result = should_serve(black_box("GET"), black_box("/robots.txt"), black_box(true));
            black_box(result);
        })
    });
}

fn bench_should_serve_miss_path(c: &mut Criterion) {
    c.bench_function("should_serve/miss_wrong_path", |b| {
        b.iter(|| {
            let result = should_serve(black_box("GET"), black_box("/api/users"), black_box(true));
            black_box(result);
        })
    });
}

fn bench_should_serve_miss_method(c: &mut Criterion) {
    c.bench_function("should_serve/miss_wrong_method", |b| {
        b.iter(|| {
            let result = should_serve(black_box("POST"), black_box("/robots.txt"), black_box(true));
            black_box(result);
        })
    });
}

fn bench_should_serve_miss_no_content(c: &mut Criterion) {
    c.bench_function("should_serve/miss_no_content", |b| {
        b.iter(|| {
            let result = should_serve(black_box("GET"), black_box("/robots.txt"), black_box(false));
            black_box(result);
        })
    });
}

criterion_group!(
    benches,
    bench_should_serve_hit,
    bench_should_serve_miss_path,
    bench_should_serve_miss_method,
    bench_should_serve_miss_no_content,
);
criterion_main!(benches);
