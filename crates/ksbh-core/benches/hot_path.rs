//! Criterion microbenchmarks for ksbh-core hot-path functions.
//!
//! These measure the per-request cost of individual functions called on
//! every HTTP request through the proxy. Run with:
//!
//! ```sh
//! cargo bench -p ksbh-core
//! ```
//!
//! Each function here is called 1–2× per proxied request. A 5% regression
//! in any of these is invisible to the HTTP-level bench (vegeta) but
//! compounds across millions of requests.

use std::net::IpAddr;

use criterion::{BatchSize, Criterion, black_box, criterion_group, criterion_main};
use http::{HeaderMap, HeaderName, HeaderValue, Method};

use ksbh_core::proxy::ClientInformation;
use ksbh_core::proxy::stages::header_injector::{
    compose_forwarded_header_value, forwarded_header_entry,
};
use ksbh_core::routing::hosts::HostPaths;
use ksbh_core::routing::service_backend::{RoutingDestination, Upstream};
use ksbh_types::{KsbhHashMap, KsbhStr, KsbhVec};

// ── 1. get_cookie_domain (PSL lookup) ───────────────────────────────

fn bench_cookie_domain(c: &mut Criterion) {
    let hosts = [
        "example.com",
        "app.staging.example.co.uk",
        "myservice",
        "127.0.0.1",
        "very.long.hostname.that.tests.psl.parsing.performance.example.com",
    ];

    c.bench_function("get_cookie_domain/psl_lookup", |b| {
        b.iter(|| {
            for host in &hosts {
                let _ = black_box(ksbh_core::cookies::get_cookie_domain(host));
            }
        })
    });
}

// ── 2. HostPaths::find (path routing) ───────────────────────────────

fn bench_host_paths_find(c: &mut Criterion) {
    let mut exact: KsbhHashMap<KsbhStr, RoutingDestination> = KsbhHashMap::new();
    exact.insert(
        KsbhStr::from("exact-match"),
        RoutingDestination::Upstream(Upstream {
            name: KsbhStr::from("svc-exact"),
            port: 8080,
        }),
    );

    let mut prefix: KsbhVec<(KsbhStr, RoutingDestination)> = KsbhVec::new();
    for i in 0..100 {
        prefix.push((
            KsbhStr::from(format!("/api/v{}/users", i)),
            RoutingDestination::Upstream(Upstream {
                name: KsbhStr::from(format!("svc-{}", i)),
                port: 8080,
            }),
        ));
    }

    let hp = HostPaths {
        exact,
        prefix,
        implementation_specific: KsbhVec::new(),
    };

    let paths = [
        "/api/v0/users/123",
        "/api/v99/users/456/profile",
        "/api/v50/users",
        "/nonexistent/path",
        "/api/v0/users/a/b/c/d/e/f/g/h",
    ];

    c.bench_function("HostPaths::find/100_prefix_rules", |b| {
        b.iter(|| {
            for p in &paths {
                let _ = black_box(hp.find(p));
            }
        })
    });

    let empty = HostPaths::default();
    c.bench_function("HostPaths::find/empty", |b| {
        b.iter(|| {
            let _ = black_box(empty.find("/anything"));
        })
    });
}

// ── 3. stable_filtered_header_hash (Blake3 header fingerprint) ─────

fn bench_header_hash(c: &mut Criterion) {
    // Simulate a realistic set of request headers.
    let mut headers = HeaderMap::new();
    headers.insert("host", "bench.local".parse().unwrap());
    headers.insert("user-agent", "vegeta/12.12.0".parse().unwrap());
    headers.insert("accept", "*/*".parse().unwrap());
    headers.insert("accept-encoding", "gzip".parse().unwrap());
    headers.insert("x-forwarded-for", "10.0.0.1".parse().unwrap());
    headers.insert("x-forwarded-proto", "https".parse().unwrap());
    // Add some noise — headers that get filtered out.
    headers.insert("connection", "keep-alive".parse().unwrap());
    headers.insert("cookie", "session=abc123; other=xyz".parse().unwrap());

    c.bench_function("stable_filtered_header_hash/typical", |b| {
        b.iter(|| {
            let _ = black_box(ClientInformation::stable_filtered_header_hash(black_box(
                &headers,
            )));
        })
    });

    // Heavy case: many headers.
    let mut many = HeaderMap::new();
    for i in 0..50 {
        many.insert(
            HeaderName::from_bytes(format!("x-custom-{}", i).as_bytes()).unwrap(),
            format!("value-{}", i).parse().unwrap(),
        );
    }
    c.bench_function("stable_filtered_header_hash/50_headers", |b| {
        b.iter(|| {
            let _ = black_box(ClientInformation::stable_filtered_header_hash(black_box(
                &many,
            )));
        })
    });
}

// ── 4. compose_forwarded_header_value (header assembly) ────────────

fn bench_forwarded_header_compose(c: &mut Criterion) {
    let existing = HeaderValue::from_static("10.0.0.1, 192.168.1.1");
    let appended = "172.16.0.1";

    c.bench_function(
        "compose_forwarded_header_value/trusted_with_existing",
        |b| {
            b.iter(|| {
                let _ = black_box(compose_forwarded_header_value(
                    black_box(Some(&existing)),
                    black_box(appended),
                    black_box(true),
                ));
            })
        },
    );

    c.bench_function("compose_forwarded_header_value/untrusted", |b| {
        b.iter(|| {
            let _ = black_box(compose_forwarded_header_value(
                black_box(Some(&existing)),
                black_box(appended),
                black_box(false),
            ));
        })
    });

    c.bench_function("compose_forwarded_header_value/no_existing", |b| {
        b.iter(|| {
            let _ = black_box(compose_forwarded_header_value(
                black_box(None),
                black_box(appended),
                black_box(true),
            ));
        })
    });
}

// ── 5. forwarded_header_entry (RFC 7239 Forwarded) ─────────────────

fn bench_forwarded_header_entry(c: &mut Criterion) {
    let ipv4 = Some(IpAddr::from([10, 0, 0, 1]));
    let ipv6 = Some(IpAddr::from([0x2001, 0xdb8, 0, 0, 0, 0, 0, 1]));

    c.bench_function("forwarded_header_entry/ipv4", |b| {
        b.iter(|| {
            let _ = black_box(forwarded_header_entry(
                black_box(ipv4),
                black_box("https"),
                black_box("bench.local"),
            ));
        })
    });

    c.bench_function("forwarded_header_entry/ipv6", |b| {
        b.iter(|| {
            let _ = black_box(forwarded_header_entry(
                black_box(ipv6),
                black_box("https"),
                black_box("bench.local"),
            ));
        })
    });
}

// ── 6. header_has_token (comma-split + case-insensitive match) ─────

fn bench_header_has_token(c: &mut Criterion) {
    use ksbh_types::requests::http_request::header_has_token;

    let mut headers = HeaderMap::new();
    headers.insert("host", "bench.local".parse().unwrap());
    headers.insert("connection", "keep-alive, Upgrade".parse().unwrap());
    headers.insert("user-agent", "vegeta/12.12.0".parse().unwrap());
    headers.insert("accept-encoding", "gzip, deflate, br".parse().unwrap());
    headers.insert("cookie", "session=abc123".parse().unwrap());

    c.bench_function("header_has_token/connection_hit", |b| {
        b.iter(|| {
            let _ = black_box(header_has_token(
                black_box(&headers),
                black_box(http::header::CONNECTION),
                black_box("upgrade"),
            ));
        })
    });

    c.bench_function("header_has_token/connection_miss", |b| {
        b.iter(|| {
            let _ = black_box(header_has_token(
                black_box(&headers),
                black_box(http::header::CONNECTION),
                black_box("close"),
            ));
        })
    });

    c.bench_function("header_has_token/ua_hit", |b| {
        b.iter(|| {
            let _ = black_box(header_has_token(
                black_box(&headers),
                black_box(http::header::USER_AGENT),
                black_box("vegeta/12.12.0"),
            ));
        })
    });
}

// ── 7. normalize_cookie_header_for_upstream ────────────────────────

fn bench_normalize_cookie_header_for_upstream(c: &mut Criterion) {
    use ksbh_core::proxy::stages::header_injector::normalize_cookie_header_for_upstream;

    let make_request = |cookies: &[&str]| -> pingora_http::RequestHeader {
        let mut req = pingora_http::RequestHeader::build_no_case(Method::GET, b"/", Some(4))
            .expect("request build should succeed");
        req.insert_header(http::header::HOST, HeaderValue::from_static("bench.local"))
            .expect("insert host should succeed");
        req.insert_header(
            http::header::USER_AGENT,
            HeaderValue::from_static("vegeta/12.12.0"),
        )
        .expect("insert user-agent should succeed");
        for c in cookies {
            req.append_header(http::header::COOKIE, *c)
                .expect("append cookie should succeed");
        }
        req
    };

    c.bench_function("normalize_cookie_header_for_upstream/single", |b| {
        b.iter_batched(
            || make_request(&["session=abc123"]),
            |mut req| {
                let _ = black_box(normalize_cookie_header_for_upstream(black_box(&mut req)));
            },
            BatchSize::SmallInput,
        )
    });

    c.bench_function("normalize_cookie_header_for_upstream/many", |b| {
        b.iter_batched(
            || {
                make_request(&[
                    "ksbh=abc",
                    "authentik_session=def",
                    "session=xyz",
                    "csrftoken=token123",
                    "pref=dark",
                ])
            },
            |mut req| {
                let _ = black_box(normalize_cookie_header_for_upstream(black_box(&mut req)));
            },
            BatchSize::SmallInput,
        )
    });

    c.bench_function("normalize_cookie_header_for_upstream/no_cookies", |b| {
        b.iter_batched(
            || make_request(&[]),
            |mut req| {
                let _ = black_box(normalize_cookie_header_for_upstream(black_box(&mut req)));
            },
            BatchSize::SmallInput,
        )
    });
}

criterion_group!(
    benches,
    bench_cookie_domain,
    bench_host_paths_find,
    bench_header_hash,
    bench_forwarded_header_compose,
    bench_forwarded_header_entry,
    bench_header_has_token,
    bench_normalize_cookie_header_for_upstream,
);
criterion_main!(benches);
