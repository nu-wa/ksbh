+++
title = "Getting Started"
weight = 10
[extra]
description = "Install and run KSBH"
icon = "rocket"
+++

# Getting Started

## Prerequisites

- **[Postgres](https://www.postgresql.org/)**: Optional. It keeps sessions and module storage across restarts and replicas, and the `database` capability needs it.
- **Rust toolchain with edition 2024 support**: Required if building from source
- **libssl-dev**, **pkg-config**, **build-essential**, **cmake**: System libraries for building

## Quick Reference

### Environment

- `KSBH_CONFIG_FILE`: path to the configuration file. Defaults to `ksbh.yaml`
- `KSBH__SESSIONS__COOKIE__KEY`: the cookie key, when you provide it through the environment
- `KSBH__STORAGE__POSTGRES_URL`: optional Postgres URL

### Default Ports

| Port | Purpose |
|------|---------|
| `8080` | HTTP |
| `8081` | HTTPS |
| `8082` | `/metrics`, `/healthz`, `/readyz` (`8084` with the [Helm chart](/docs/deployment/kubernetes/helm-chart)) |
