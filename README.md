# KSBH

A reverse proxy and Kubernetes Ingress controller with modules, built on [pingora](https://github.com/cloudflare/pingora).

> [!NOTE]
> **AI Disclaimer**: AI was used in the project.

## Why KSBH?

I run my own Kubernetes cluster, I was using Kong Community as my Ingress Controller, and I was relying on an open-source OIDC lua plugin.
One day it broke, and I just thought why not build my own solution, instead of trying to fix the already *working* Ingress Controller I had in place, as you would.

I thought of the project as a simple reverse proxy at first, and decided to stick with what I knew, running an Ingress Controller in Kubernetes, but always had modularity in mind.

## Features

- HTTP/1.1 and HTTP/2 reverse proxy on pingora
- TLS, with a certificate per host name. New certificates are picked up without a restart
- Routes come from Kubernetes (`Ingress` and `ModuleConfiguration`) or from a YAML file, and changes apply while it runs
- Modules are WebAssembly. They run in a sandbox and can only do what you allow
- Counts what each session, address and network does, so modules can spot bad traffic
- Can give modules the JA4 TLS fingerprint and the network number (ASN) of a client
- Postgres for sessions and module data, if you want them to survive restarts
- Prometheus metrics, health and readiness endpoints

## Built-in modules

| Module | What it does |
|--------|--------------|
| `ban-list` | Bans clients that request a trap path, and remembers the bans in its own database |
| `ip-filter` | Allows or denies clients by address, from lists in files |
| `oidc` | Requires sign-in with an OpenID Connect provider |
| `proof-of-work` | Makes browsers solve a small challenge before they get through |
| `rate-limit` | Limits requests per session, address and network |
| `scanner` | Blocks clients that probe for paths which do not exist |
| `robots-dot-txt` | Serves a `robots.txt` |

## Layout

| Crate | Contents |
|-------|----------|
| `crates/ksbh-bin` | The `ksbh` binary |
| `crates/ksbh-core` | Proxying, routing, TLS, sessions, storage, client counters |
| `crates/ksbh-config-providers/*` | File and Kubernetes configuration providers |
| `crates/ksbh-modules-runtime` | The WIT contract between KSBH and modules |
| `crates/ksbh-modules-sdk` | Rust SDK for writing modules |
| `crates/ksbh-modules/*` | The built-in modules |
| `crates/xtask` | Build, end-to-end tests, benchmarks |
| `charts/ksbh` | Helm chart |

## Development

```sh
cargo test --workspace     # unit tests
cargo xtask e2e binary     # end-to-end tests against the binary (needs Docker)
cargo xtask e2e kind       # end-to-end tests against the Helm chart (needs Docker and kind)
cargo xtask bench          # benchmarks
cargo xtask chart          # lint and render the chart
```

Documentation is in [docs/](docs/content/docs/).

## Alternatives

If you need something for production, use one of these:

- [Kong](https://konghq.com/)
- [Caddy](https://caddyserver.com/)
- [Traefik](https://traefik.io/)
- [Envoy](https://www.envoyproxy.io/)

## License

MIT
