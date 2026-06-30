//! Criterion microbenchmarks for the `http_to_https` redirect logic.
//!
//! All three pure functions are on the per-request hot path:
//! - `build_redirect_url` is called once for every non-secure request to
//!   construct the `Location:` header value.
//! - `normalized_url_for_compare` is the cost of one `http::Uri` parse +
//!   scheme/host/port/path normalization.
//! - `is_self_redirect` does a string compare plus, on the negative path,
//!   two `normalized_url_for_compare` calls.
//!
//! Run with:
//!
//! ```sh
//! cargo bench -p http_to_https
//! ```

use criterion::{Criterion, black_box, criterion_group, criterion_main};

use http_to_https::{build_redirect_url, is_self_redirect, normalized_url_for_compare};

// ── build_redirect_url ───────────────────────────────────────────────

fn bench_build_redirect_url_absolute(c: &mut Criterion) {
    c.bench_function("build_redirect_url/absolute_http", |b| {
        b.iter(|| {
            let url = build_redirect_url(
                black_box("http://example.com/api/v1/users/123"),
                black_box("example.com"),
            );
            black_box(url);
        })
    });
}

fn bench_build_redirect_url_relative(c: &mut Criterion) {
    c.bench_function("build_redirect_url/relative_path", |b| {
        b.iter(|| {
            let url = build_redirect_url(black_box("/api/v1/users?x=1"), black_box("example.com"));
            black_box(url);
        })
    });
}

// ── normalized_url_for_compare ───────────────────────────────────────

fn bench_normalized_url(c: &mut Criterion) {
    c.bench_function(
        "normalized_url_for_compare/mixed_case_with_port_and_query",
        |b| {
            b.iter(|| {
                let result =
                    normalized_url_for_compare(black_box("https://EXAMPLE.COM:443/path?key=value"));
                black_box(result);
            })
        },
    );
}

// ── is_self_redirect ─────────────────────────────────────────────────

fn bench_is_self_redirect_match(c: &mut Criterion) {
    // Identical strings → returns true via the cheap `==` branch.
    c.bench_function("is_self_redirect/identical", |b| {
        b.iter(|| {
            let result = is_self_redirect(
                black_box("https://example.com/path"),
                black_box("https://example.com/path"),
            );
            black_box(result);
        })
    });
}

fn bench_is_self_redirect_mismatch(c: &mut Criterion) {
    // Schemes differ → both URLs are normalized (parsed + rebuilt) before
    // the final compare returns false.
    c.bench_function("is_self_redirect/scheme_differs", |b| {
        b.iter(|| {
            let result = is_self_redirect(
                black_box("https://example.com/path"),
                black_box("http://example.com/path"),
            );
            black_box(result);
        })
    });
}

criterion_group!(
    benches,
    bench_build_redirect_url_absolute,
    bench_build_redirect_url_relative,
    bench_normalized_url,
    bench_is_self_redirect_match,
    bench_is_self_redirect_mismatch,
);
criterion_main!(benches);
