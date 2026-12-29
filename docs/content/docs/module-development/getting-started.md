+++
title = "Your First Module"
weight = 10
path = "/docs/module-development/getting-started/"
[extra]
icon = "rocket"
description = "Write your first module"
+++

# Your First Module

You need Rust with the `wasm32-wasip2` target:

```sh
rustup target add wasm32-wasip2
```

## 1. Create the crate

```toml
# Cargo.toml
[package]
name = "block-curl"
version = "0.1.0"
edition = "2024"

[lib]
crate-type = ["cdylib"]

[dependencies]
ksbh-modules-sdk = { path = "../ksbh/crates/ksbh-modules-sdk" }
```

## 2. Write the module

```rust
// src/lib.rs
use ksbh_modules_sdk::{
    Call, Module, ModuleConfig, ModuleError, ModuleMetadata, Outcome, continue_request, header,
    module_metadata, request_call, respond,
};

pub struct BlockCurl;

impl Module for BlockCurl {
    fn metadata() -> ModuleMetadata {
        module_metadata! {
            mod_type: "block-curl",
            events: [BeforeRouting],
            capabilities: [Logging],
            reads: [Headers],
        }
    }

    fn validate_config(_configuration: &[ModuleConfig]) -> Result<(), ModuleError> {
        Ok(())
    }

    fn handle(call: Call) -> Result<Outcome, ModuleError> {
        let request = &request_call(&call).request;
        let is_curl = header(request, "user-agent").is_some_and(|agent| agent.starts_with(b"curl/"));

        if is_curl {
            Ok(respond!(403, text: "no curl"))
        } else {
            Ok(continue_request())
        }
    }
}

ksbh_modules_sdk::export_module!(BlockCurl);
```

## 3. Build it

```sh
cargo build --release --target wasm32-wasip2
```

Copy `target/wasm32-wasip2/release/block_curl.wasm` into [`modules.modules_directory`](/docs/configuration/reference#configuration-reference--modules). KSBH watches the directory and loads it without a restart.

## 4. Configure an instance

```yaml
# provider.yaml
modules:
  - name: no-curl
    type: block-curl
    weight: 10
    global: true
    capabilities: [logging]
```

`logging` also has to be in [`wasm.allowed_capabilities`](/docs/configuration/reference#configuration-reference--wasm).

## Using `std`

A module is an ordinary Rust crate with `std`: `String`, `HashMap`, `format!` and so on work as usual. Two parts of `std` need a capability, in the module's metadata and in its configuration:

- `std::time::SystemTime` needs `clock`
- cryptographic randomness needs `secure-random`

There is no direct filesystem or network access. A module reaches them only through the `files`, `files-write`, `database`, `database-write` and `outbound-http` capabilities.

Do not set a `#[global_allocator]`. KSBH writes into the module's memory through the default allocator, and a second one will corrupt it.

If you wrote a module against an older SDK with `export_module!(Type, no_std)`, remove `no_std` and the `#![no_std]` attribute, then rebuild it. Modules built that way can corrupt their own memory.
