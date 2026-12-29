+++
title = "Installing KSBH"
weight = 20
[extra]
icon = "package"
description = "Install with Helm, Docker or from source"
+++

# Installing KSBH

## Kubernetes

```sh
helm install ksbh ./charts/ksbh --namespace ksbh --create-namespace
```

See [Helm chart](/docs/deployment/kubernetes/helm-chart/) for the values you will want to set.

## Docker

```sh
docker build -f docker/build/release.Dockerfile -t ksbh .
```

See [Docker deployment](/docs/deployment/docker/).

## From source

You need Rust (the version in `rust-toolchain.toml`) and, on Debian or Ubuntu, `pkg-config`, `libssl-dev`, `build-essential` and `cmake`.

```sh
git clone https://github.com/nu-wa/ksbh.git
cd ksbh
cargo build --release -p ksbh
```

The binary is `target/release/ksbh`. Modules are built separately for `wasm32-wasip2`, see the [quick start](/docs/getting-started/quick-start/).

## Postgres

Optional. Without it, sessions and module storage live in memory and are lost on restart. KSBH creates its `ksbh_storage` table itself, so the database user needs the right to create tables. Modules with a database also need [Postgres](https://www.postgresql.org/) 15 or newer and a user that may create roles, see [Database](/docs/module-development/sdk-reference/#sdk-reference--database).
