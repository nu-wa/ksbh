+++
title = "Examples"
weight = 40
path = "/docs/module-development/examples/"
[extra]
icon = "code"
description = "Short module samples"
+++

# Examples

The built-in modules in `crates/ksbh-modules/` are full examples. From smallest to largest: `robots-txt`, `rate-limit`, `scanner`, `proof-of-work`, `oidc`.

## Block on a custom counter

Needs the `client` capability.

```rust
fn handle(call: Call) -> Result<Outcome, ModuleError> {
    let request = &request_call(&call).request;

    if client::signal(client::Scope::Address, "bad-token") > 10.0 {
        return Ok(respond!(403));
    }

    if header(request, "x-api-token").is_some_and(|token| !looks_valid(token)) {
        client::add(client::Scope::Address, "bad-token", 1.0);
        return Ok(respond!(401));
    }

    Ok(continue_request())
}
```

## Accept a token once

Needs the `storage` capability.

```rust
let first_use = storage::shared_insert(token, &[1], Some(300_000))
    .map_err(|error| ModuleError::HostOperationFailed(format!("{error:?}")))?;

if !first_use {
    return Ok(respond!(409, text: "already used"));
}
```

## Ask another service

Needs the `outbound-http` capability. The call is bounded by [`wasm.outbound_http_timeout`](/docs/configuration/reference#configuration-reference--wasm).

```rust
let response = http::fetch(&Method::Get, "https://auth.example.com/check", &[], None)
    .map_err(|error| ModuleError::HostOperationFailed(format!("{error:?}")))?;

if response.status != 200 {
    return Ok(respond!(403));
}
```
