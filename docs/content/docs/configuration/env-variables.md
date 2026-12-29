+++
title = "Environment Variables"
weight = 30
[extra]
icon = "terminal"
description = "Environment variables KSBH reads"
+++

# Environment Variables

| Variable | Meaning |
|---|---|
| `KSBH_CONFIG_FILE` | Path to the process configuration. Default `ksbh.yaml` in the working directory. If set, the file must exist |
| `DEBUG_LEVEL` | Log filter, for example `info,ksbh_core=debug`. Unset, only errors are logged, so there are no access logs: use at least `info` |
| `KSBH__*` | Overrides for any key in the [configuration reference](./reference) |

An override is `KSBH__` followed by the path to the key, upper case, with `__` between levels:

| Key | Variable |
|---|---|
| [`storage.postgres_url`](/docs/configuration/reference#configuration-reference--storage) | `KSBH__STORAGE__POSTGRES_URL` |
| [`sessions.cookie.key`](/docs/configuration/reference#configuration-reference--sessions) | `KSBH__SESSIONS__COOKIE__KEY` |
| [`server.threads`](/docs/configuration/reference#configuration-reference--server) | `KSBH__SERVER__THREADS` |
| [`listeners.http`](/docs/configuration/reference#configuration-reference--listeners) | `KSBH__LISTENERS__HTTP` |

Environment variables win over the file. Empty variables are ignored.

[`proxy.trusted_proxies`](/docs/configuration/reference#configuration-reference--proxy) and [`wasm.allowed_capabilities`](/docs/configuration/reference#configuration-reference--wasm) are lists, written with commas: `KSBH__PROXY__TRUSTED_PROXIES=192.0.2.20/32,198.51.100.0/24`. Other lists cannot be set through the environment.

A value that looks like a number or `true`/`false` is read as one.
