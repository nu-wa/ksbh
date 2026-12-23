+++
title = "Module Development"
weight = 60
path = "/docs/module-development/"
[extra]
description = "Write your own module"
icon = "code"
+++

# Module Development

A KSBH module is a WebAssembly component (`wasm32-wasip2`) that exports the `ksbh:module` interface. KSBH loads it from `modules.modules_directory` and runs it in a sandbox, with a memory limit and a timeout. It can only do what the operator allows.

The interface is defined in `crates/ksbh-modules-runtime/wit/modules.wit`. In Rust, use `ksbh-modules-sdk`.

- [Getting started](./getting-started/): build and load a module
- [SDK reference](./sdk-reference/): types, helpers and capabilities
- [Module results](./module-result/): continuing, changing headers, answering
- [Examples](./examples/): counters, storage, outbound HTTP
