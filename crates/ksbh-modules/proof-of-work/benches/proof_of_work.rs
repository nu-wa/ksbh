use criterion::{Criterion, black_box, criterion_group, criterion_main};

use proof_of_work::templates;
use proof_of_work::{build_pow_path, create_challenge, verify_pow};

const SECRET: [u8; 32] = [
    0x6b, 0xc1, 0xbe, 0xe2, 0x2e, 0x40, 0x9f, 0x96, 0xe9, 0x3d, 0x7e, 0x11, 0x73, 0x93, 0x17, 0x2a,
    0xae, 0x2d, 0x8a, 0x57, 0x1e, 0x03, 0xac, 0x9c, 0x9e, 0xb7, 0x6f, 0xac, 0x45, 0xaf, 0x8e, 0x51,
];

fn bench_build_pow_path(c: &mut Criterion) {
    let mut group = c.benchmark_group("build_pow_path");
    group.bench_function("empty", |b| b.iter(|| build_pow_path(black_box(""))));
    group.bench_function("internal_path", |b| {
        b.iter(|| build_pow_path(black_box("/_ksbh_internal")))
    });
    group.finish();
}

fn bench_create_challenge(c: &mut Criterion) {
    let mut group = c.benchmark_group("create_challenge");
    let reputation_key = b"reputation-key-bytes";

    group.bench_function("difficulty_4", |b| {
        b.iter(|| {
            let challenge = create_challenge(
                black_box(&SECRET),
                black_box(reputation_key),
                1_700_000_000,
                4,
            );
            black_box(challenge);
        })
    });
    group.bench_function("difficulty_8", |b| {
        b.iter(|| {
            let challenge = create_challenge(
                black_box(&SECRET),
                black_box(reputation_key),
                1_700_000_000,
                8,
            );
            black_box(challenge);
        })
    });
    group.bench_function("difficulty_16", |b| {
        b.iter(|| {
            let challenge = create_challenge(
                black_box(&SECRET),
                black_box(reputation_key),
                1_700_000_000,
                16,
            );
            black_box(challenge);
        })
    });
    group.finish();
}

fn bench_verify_pow(c: &mut Criterion) {
    let mut group = c.benchmark_group("verify_pow");

    let challenge = "1700000000.4.0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
    group.bench_function("difficulty_4", |b| {
        b.iter(|| {
            let ok = verify_pow(black_box(challenge), black_box(42u64), black_box(4usize));
            black_box(ok);
        })
    });

    let challenge = "1700000000.8.0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
    group.bench_function("difficulty_8", |b| {
        b.iter(|| {
            let ok = verify_pow(black_box(challenge), black_box(42u64), black_box(8usize));
            black_box(ok);
        })
    });

    group.finish();
}

fn bench_render_challenge(c: &mut Criterion) {
    let mut group = c.benchmark_group("render_challenge");

    let challenge = "1700000000.4.0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

    group.bench_function("root_pow_action", |b| {
        b.iter(|| {
            let html = templates::render_challenge(
                black_box(challenge),
                black_box(4usize),
                black_box("/pow?redirect_to=/"),
            )
            .expect("render challenge");
            black_box(html);
        })
    });

    group.bench_function("internal_pow_action", |b| {
        b.iter(|| {
            let html = templates::render_challenge(
                black_box(challenge),
                black_box(8usize),
                black_box("/_ksbh_internal/pow?redirect_to=%2Fdashboard"),
            )
            .expect("render challenge");
            black_box(html);
        })
    });

    group.bench_function("full_url_pow_action", |b| {
        b.iter(|| {
            let html = templates::render_challenge(
                black_box(challenge),
                black_box(16usize),
                black_box("https://example.com/_ksbh_internal/pow?redirect_to=%2Fprotected%2Fpage"),
            )
            .expect("render challenge");
            black_box(html);
        })
    });

    group.finish();
}

criterion_group!(
    benches,
    bench_build_pow_path,
    bench_create_challenge,
    bench_verify_pow,
    bench_render_challenge,
);
criterion_main!(benches);
