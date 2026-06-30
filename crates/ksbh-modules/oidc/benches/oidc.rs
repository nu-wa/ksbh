use criterion::{Criterion, black_box, criterion_group, criterion_main};
use std::collections::HashMap;

use oidc::provider;
use oidc::state;

fn make_req_info(
    scheme: &'static str,
    host: &'static str,
    port: u16,
) -> ksbh_modules_sdk::RequestInfo<'static> {
    ksbh_modules_sdk::RequestInfo {
        scheme,
        host,
        port,
        uri: "",
        method: "GET",
        path: "/",
        query_params: HashMap::new(),
        is_websocket_handshake: false,
    }
}

fn bench_build_base_url(c: &mut Criterion) {
    let mut group = c.benchmark_group("build_base_url");

    let info_https_443 = make_req_info("https", "example.com", 443);
    group.bench_function("https_port_443", |b| {
        b.iter(|| provider::build_base_url(black_box(&info_https_443)))
    });

    let info_http_80 = make_req_info("http", "example.com", 80);
    group.bench_function("http_port_80", |b| {
        b.iter(|| provider::build_base_url(black_box(&info_http_80)))
    });

    let info_https_8443 = make_req_info("https", "example.com", 8443);
    group.bench_function("https_port_8443", |b| {
        b.iter(|| provider::build_base_url(black_box(&info_https_8443)))
    });

    group.finish();
}

fn logged_in_session_data() -> state::OidcSessionData {
    state::OidcSessionData {
        flow: Some(state::OidcFlowState {
            nonce: "test-nonce".into(),
            pkce_verifier: "test-pkce-verifier".into(),
            redirect_to: "/dashboard".into(),
            csrf_token: "test-csrf".into(),
            time: 1717800000,
        }),
        refresh_token: Some("test-refresh-token".into()),
        oidc_complete: Some(1717800000),
    }
}

fn bench_session_serialize_logged_in(c: &mut Criterion) {
    let data = logged_in_session_data();
    c.bench_function("session_serialize_logged_in", |b| {
        b.iter(|| {
            let bytes = rmp_serde::to_vec(black_box(&data)).expect("serialize session data");
            black_box(bytes);
        })
    });
}

fn bench_session_serialize_logged_out(c: &mut Criterion) {
    let data = state::OidcSessionData::default();
    c.bench_function("session_serialize_logged_out", |b| {
        b.iter(|| {
            let bytes = rmp_serde::to_vec(black_box(&data)).expect("serialize session data");
            black_box(bytes);
        })
    });
}

fn bench_session_roundtrip_logged_in(c: &mut Criterion) {
    let data = logged_in_session_data();
    c.bench_function("session_roundtrip_logged_in", |b| {
        b.iter(|| {
            let bytes = rmp_serde::to_vec(black_box(&data)).expect("serialize session data");
            let decoded: state::OidcSessionData =
                rmp_serde::from_slice(black_box(&bytes)).expect("deserialize session data");
            black_box(decoded);
        })
    });
}

criterion_group!(
    benches,
    bench_build_base_url,
    bench_session_serialize_logged_in,
    bench_session_serialize_logged_out,
    bench_session_roundtrip_logged_in,
);
criterion_main!(benches);
