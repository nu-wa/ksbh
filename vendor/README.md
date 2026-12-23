# Patched Pingora

`pingora-core` and `pingora-proxy` 0.9.1 from crates.io, with the patches in `patches/` and
nothing else. The root `Cargo.toml` points at these copies through `[patch.crates-io]`.

| Patch | Upstream | What it fixes |
|---|---|---|
| 0001 | cloudflare/pingora#1218 | A limit on the size of an HTTP/1 request head (`h1_header_size_limit`). |
| 0002 | cloudflare/pingora#1025 | An HTTP/2 upstream connection could be pooled twice and never close. |
| 0003 | cloudflare/pingora#1051 | A websocket upgrade could be closed right after the 101. |

Do not edit these directories by hand. `cargo xtask pingora` (run by `mise run lint`) downloads the
crates, applies the patches and fails if the result differs from what is here.

To drop a patch once a Pingora release has it, or to move to a new version: change `VERSION` and the
hashes in `crates/xtask/src/pingora.rs`, regenerate the copies, and delete the patches that are no
longer needed. When none are left, delete `vendor/` and the `[patch.crates-io]` section.
