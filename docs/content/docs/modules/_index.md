+++
title = "Modules"
weight = 40
[extra]
description = "What modules are and which ones are built in"
icon = "modules"
hide_list = true
+++

# Modules

Modules are [WebAssembly](https://webassembly.org/) programs that run on each request. A module lets the request through or answers it. KSBH counts what each client does, and modules decide what to do about it.

To turn a module on and set its order, see [Module configuration](./configuration).

## Built-in modules

| Module | `type` | Capabilities it needs |
|---|---|---|
| [Ban list](./ban-list) | `ban-list` | `database`, `database-write`, `logging` |
| [IP filter](./ip-filter) | `ip-filter` | `files`, `logging` |
| [OIDC](./oidc) | `oidc` | `storage`, `outbound-http`, `clock`, `secure-random`, `logging` |
| [Proof of work](./proof-of-work) | `proof-of-work` | `storage`, `client`, `clock`, `logging` |
| [Rate limit](./rate-limit) | `rate-limit` | `client`, `logging` |
| [Scanner](./scanner) | `scanner` | `client`, `logging` |
| [robots.txt](./robots-txt) | `robots-dot-txt` | `logging` |

## Turning a module on

Three things have to be true:

1. The `.wasm` file is in [`modules.modules_directory`](/docs/configuration/reference#configuration-reference--modules). The release image ships all built-in modules in `/app/modules`.
2. The instance is granted its capabilities in `capabilities`, and every one of them is also in [`wasm.allowed_capabilities`](/docs/configuration/reference#configuration-reference--wasm) in the KSBH configuration. That list is empty by default. The [Helm chart](/docs/deployment/kubernetes/helm-chart) sets it through `app.wasm.allowedCapabilities`.
3. The instance is `global: true`, or an Ingress selects it by name.

## Order

Global modules run before route modules. Within each group, modules run by `weight`, see [Module configuration](./configuration). The first module that answers the request ends the chain.

## What KSBH records about clients

For every request KSBH updates decaying counters for three keys: the session (once the client has returned a valid session cookie), the address (IPv4 /32, IPv6 /64) and the network (IPv4 /24, IPv6 /48). Modules with the `client` capability read them: requests, successes, client errors, distinct missing paths, server errors and blocked requests, each with a 10 second and a 10 minute half-life.

The counters live in the memory of one KSBH process. They start empty after a restart and are not shared between replicas.
