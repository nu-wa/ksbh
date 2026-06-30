//! Criterion microbenchmarks for the FFI boundary in `ksbh-modules-sdk`.
//!
//! These measure the per-request cost of crossing from the host's ABI into
//! the SDK's safe types. Run with:
//!
//! ```sh
//! cargo bench -p ksbh-modules-sdk
//! ```
//!
//! Every proxy request that hits a module pays:
//! 1. `ModuleContext::try_from` — ABI → SDK conversion (config blob, headers,
//!    request info, body, cookies, session/reputation handles).
//! 2. `SdkOwnedModuleResponse::new_empty` — building the "Pass" return (or
//!    `from_http_response` if the module short-circuits with a response).
//! 3. Optionally `ScopedStorage::get/set/delete` — session access.
//!
//! A regression in any of these compounds across millions of requests but
//! is invisible at the HTTP level.

use bytes::Bytes;
use criterion::{Criterion, black_box, criterion_group, criterion_main};
use ksbh_modules_abi::prelude::*;
use ksbh_modules_abi::request_info::RequestInfo as AbiRequestInfo;
use ksbh_modules_abi::types::ModuleContext as AbiModuleContext;

// ── Stub host function pointers (no-op) ──────────────────────────────

unsafe extern "C" fn stub_log(_: KSBHHostCtxHandle, _: LogLevel, _: KSBHBytes) -> KSBHHostFnReturn {
    KSBHHostFnReturn::Success
}

unsafe extern "C" fn stub_reputation_good_boy(_: KSBHHostCtxHandle) -> KSBHHostFnReturn {
    KSBHHostFnReturn::Success
}

unsafe extern "C" fn stub_reputation_get_score(
    _: KSBHHostCtxHandle,
    out: *mut u64,
) -> KSBHHostFnReturn {
    unsafe {
        *out = 42;
    }
    KSBHHostFnReturn::Success
}

unsafe extern "C" fn stub_signal_get(
    _: KSBHHostCtxHandle,
    _: KSBHHostSignalKind,
    out: *mut u64,
) -> KSBHHostFnReturn {
    unsafe {
        *out = 100;
    }
    KSBHHostFnReturn::Success
}

unsafe extern "C" fn stub_storage_get(
    _: KSBHHostCtxHandle,
    _: KSBHStorageScope,
    _: KSBHBytes,
    _: KSBHBytes,
    out: *mut KSBHBytes,
) -> KSBHHostFnReturn {
    unsafe {
        (*out).len = 0;
    }
    KSBHHostFnReturn::NotFound
}

unsafe extern "C" fn stub_storage_set(
    _: KSBHHostCtxHandle,
    _: KSBHStorageScope,
    _: KSBHBytes,
    _: KSBHBytes,
    _: KSBHBytes,
    _: u64,
) -> KSBHHostFnReturn {
    KSBHHostFnReturn::Success
}

unsafe extern "C" fn stub_storage_delete(
    _: KSBHHostCtxHandle,
    _: KSBHStorageScope,
    _: KSBHBytes,
    _: KSBHBytes,
) -> KSBHHostFnReturn {
    KSBHHostFnReturn::Success
}

// ── Empty / realistic fixture data ───────────────────────────────────

#[allow(dead_code)]
const EMPTY_KV: [KSBHKVString; 0] = [];

fn build_realistic_headers() -> (Vec<KSBHKVString>, Vec<Box<[u8]>>, Vec<Box<[u8]>>) {
    // ~8 headers, the kind a real request carries.
    let pairs: &[(&str, &str)] = &[
        (
            "user-agent",
            "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36",
        ),
        (
            "accept",
            "text/html,application/xhtml+xml,application/xml;q=0.9,*/*;q=0.8",
        ),
        ("accept-language", "en-US,en;q=0.5"),
        ("accept-encoding", "gzip, deflate, br"),
        ("referer", "https://example.com/landing"),
        ("x-forwarded-for", "203.0.113.42"),
        ("x-request-id", "abc123def4567890"),
        ("connection", "keep-alive"),
    ];
    let mut entries = Vec::with_capacity(pairs.len());
    let mut key_owners = Vec::with_capacity(pairs.len());
    let mut val_owners = Vec::with_capacity(pairs.len());
    for (k, v) in pairs {
        let k_box: Box<[u8]> = k.as_bytes().to_vec().into_boxed_slice();
        let v_box: Box<[u8]> = v.as_bytes().to_vec().into_boxed_slice();
        entries.push(KSBHKVString {
            key: KSBHString {
                inner: KSBHBytes {
                    ptr: k_box.as_ptr(),
                    len: k_box.len(),
                },
            },
            value: KSBHString {
                inner: KSBHBytes {
                    ptr: v_box.as_ptr(),
                    len: v_box.len(),
                },
            },
        });
        key_owners.push(k_box);
        val_owners.push(v_box);
    }
    (entries, key_owners, val_owners)
}

fn build_realistic_config_blob() -> Vec<u8> {
    let pairs = [
        ("client_id", "my-app"),
        ("issuer_url", "https://auth.example.com"),
        ("scope", "openid profile email"),
    ];
    ksbh_modules_abi::convert::encode_config_blob(&pairs)
}

fn build_realistic_body() -> Vec<u8> {
    // Small JSON-ish payload, ~64 bytes.
    br#"{"username":"alice","action":"login","ts":1700000000,"nonce":"abcd1234"}"#.to_vec()
}

// ── Builder: realistic ABI ModuleContext (for try_from bench) ────────

struct RealisticAbiFixture {
    #[allow(dead_code)]
    req_info: Box<AbiRequestInfo>,
    #[allow(dead_code)]
    config_blob: Vec<u8>,
    #[allow(dead_code)]
    body: Vec<u8>,
    #[allow(dead_code)]
    headers_entries: Vec<KSBHKVString>,
    _headers_keys: Vec<Box<[u8]>>,
    _headers_vals: Vec<Box<[u8]>>,
    #[allow(dead_code)]
    cookie_header: Vec<u8>,
    #[allow(dead_code)]
    reputation_key: Vec<u8>,
    #[allow(dead_code)]
    internal_path: Vec<u8>,
    #[allow(dead_code)]
    query_entries: Vec<KSBHKVString>,
    _query_keys: Vec<Box<[u8]>>,
    _query_vals: Vec<Box<[u8]>>,
    abi: AbiModuleContext,
}

fn build_realistic_abi() -> RealisticAbiFixture {
    let query_pairs: &[(&str, &str)] = &[("q", "search term"), ("page", "2")];
    let mut query_entries = Vec::with_capacity(query_pairs.len());
    let mut query_keys = Vec::with_capacity(query_pairs.len());
    let mut query_vals = Vec::with_capacity(query_pairs.len());
    for (k, v) in query_pairs {
        let k_box: Box<[u8]> = k.as_bytes().to_vec().into_boxed_slice();
        let v_box: Box<[u8]> = v.as_bytes().to_vec().into_boxed_slice();
        query_entries.push(KSBHKVString {
            key: KSBHString {
                inner: KSBHBytes {
                    ptr: k_box.as_ptr(),
                    len: k_box.len(),
                },
            },
            value: KSBHString {
                inner: KSBHBytes {
                    ptr: v_box.as_ptr(),
                    len: v_box.len(),
                },
            },
        });
        query_keys.push(k_box);
        query_vals.push(v_box);
    }

    let (headers_entries, headers_keys, headers_vals) = build_realistic_headers();

    let config_blob = build_realistic_config_blob();
    let body = build_realistic_body();
    let cookie_header = b"session=abc123; theme=dark; tracking=opt-out".to_vec();
    let reputation_key = b"203.0.113.42".to_vec();
    let internal_path = b"/_internal".to_vec();

    let req_info = Box::new(AbiRequestInfo {
        uri: KSBHString::from_str("https://example.com/api/v1/users/123?page=2&q=search%20term"),
        host: KSBHString::from_str("example.com"),
        method: KSBHString::from_str("GET"),
        path: KSBHString::from_str("/api/v1/users/123"),
        scheme: KSBHString::from_str("https"),
        port: 443,
        is_ws_handshake: 0,
        query_params: KSBHSliceKVStrings {
            ptr: query_entries.as_ptr(),
            len: query_entries.len(),
        },
    });

    let abi = AbiModuleContext {
        host_ctx: KSBHHostCtxHandle {
            inner: std::ptr::null_mut(),
        },
        config_ptr: config_blob.as_ptr(),
        config_len: config_blob.len(),
        headers: KSBHSliceKVStrings {
            ptr: headers_entries.as_ptr(),
            len: headers_entries.len(),
        },
        request_info: req_info.as_ref() as *const AbiRequestInfo,
        body: KSBHBytes {
            ptr: body.as_ptr(),
            len: body.len(),
        },
        cookie_header: KSBHString {
            inner: KSBHBytes {
                ptr: cookie_header.as_ptr(),
                len: cookie_header.len(),
            },
        },
        reputation_key: KSBHBytes {
            ptr: reputation_key.as_ptr(),
            len: reputation_key.len(),
        },
        internal_path: KSBHString {
            inner: KSBHBytes {
                ptr: internal_path.as_ptr(),
                len: internal_path.len(),
            },
        },
        session_id: SessionID {
            inner: [
                0x01, 0x23, 0x45, 0x67, 0x89, 0xab, 0xcd, 0xef, 0x10, 0x32, 0x54, 0x76, 0x98, 0xba,
                0xdc, 0xfe,
            ],
        },
        response_status: 200,
        response_headers: KSBHSliceKVStrings {
            ptr: std::ptr::null(),
            len: 0,
        },
        h_log_fn: stub_log,
        h_reputation_good_boy_fn: stub_reputation_good_boy,
        h_reputation_get_score_fn: stub_reputation_get_score,
        h_signal_get_fn: stub_signal_get,
        h_storage_get_fn: stub_storage_get,
        h_storage_set_fn: stub_storage_set,
        h_storage_delete_fn: stub_storage_delete,
    };

    RealisticAbiFixture {
        req_info,
        config_blob,
        body,
        headers_entries,
        _headers_keys: headers_keys,
        _headers_vals: headers_vals,
        cookie_header,
        reputation_key,
        internal_path,
        query_entries,
        _query_keys: query_keys,
        _query_vals: query_vals,
        abi,
    }
}

// ── 1. ModuleContext::try_from (ABI → SDK) ──────────────────────────

fn bench_try_from(c: &mut Criterion) {
    c.bench_function("try_from/realistic_request", |b| {
        b.iter(|| {
            let fixture = build_realistic_abi();
            let sdk = ksbh_modules_sdk::ModuleContext::try_from(&fixture.abi).unwrap();
            black_box(sdk);
        })
    });
}

// ── 2. SdkOwnedModuleResponse::new_empty (Pass) ─────────────────────

fn bench_new_empty(c: &mut Criterion) {
    c.bench_function("new_empty/pass", |b| {
        b.iter(|| {
            let resp = ksbh_modules_sdk::owned_module_response::SdkOwnedModuleResponse::new_empty(
                black_box(None),
            );
            black_box(resp);
        })
    });
}

// ── 3. SdkOwnedModuleResponse::from_http_response (Stop with body) ──

fn build_small_response() -> http::Response<Bytes> {
    http::Response::builder()
        .status(http::StatusCode::OK)
        .header("content-type", "application/json")
        .header("cache-control", "no-store")
        .header("x-request-id", "req-abc-123")
        .header("server", "ksbh/0.1")
        .header("vary", "Accept-Encoding")
        .header("date", "Tue, 13 Jun 2026 12:00:00 GMT")
        .header("x-ratelimit-limit", "100")
        .header("x-ratelimit-remaining", "42")
        .body(Bytes::from_static(br#"{"ok":true,"id":42}"#))
        .unwrap()
}

fn bench_from_http_response(c: &mut Criterion) {
    c.bench_function("from_http_response/200_with_8_headers", |b| {
        b.iter(|| {
            let http_resp = build_small_response();
            let resp =
                ksbh_modules_sdk::owned_module_response::SdkOwnedModuleResponse::from_http_response(
                    black_box(Some(KSBHModuleDecision::Stop)),
                    black_box(Some(http_resp)),
                );
            black_box(resp);
        })
    });
}

// ── 4. ScopedStorage::get (per-request session access) ──────────────

fn bench_storage_get(c: &mut Criterion) {
    // Build the SDK context once outside the loop; the cost we want to
    // measure is `ScopedStorage::get` itself, not the FFI-boundary
    // construction (which is captured by `bench_try_from`).
    let fixture = build_realistic_abi();
    let sdk = ksbh_modules_sdk::ModuleContext::try_from(&fixture.abi).unwrap();

    c.bench_function("scoped_storage.get", |b| {
        b.iter(|| {
            let result = sdk.storage().module().get(black_box("some_key")).unwrap();
            black_box(result);
        })
    });
}

criterion_group!(
    benches,
    bench_try_from,
    bench_new_empty,
    bench_from_http_response,
    bench_storage_get,
);
criterion_main!(benches);
