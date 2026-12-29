+++
title = "Running"
weight = 40
[extra]
icon = "activity"
description = "Config file, ports and logs"
+++

# Running KSBH

KSBH reads `ksbh.yaml` from the working directory, or the file named by `KSBH_CONFIG_FILE`. Any key can be overridden with an environment variable: `KSBH__` followed by the path to the key, with `__` between levels.

```sh
KSBH_CONFIG_FILE=/etc/ksbh/ksbh.yaml \
KSBH__STORAGE__POSTGRES_URL=postgres://ksbh:password@127.0.0.1:5432/ksbh \
ksbh
```

## Listeners

| Default | Serves |
|---|---|
| `0.0.0.0:8080` | HTTP |
| `0.0.0.0:8081` | HTTPS |
| `0.0.0.0:8082` | `/metrics`, `/healthz`, `/readyz` |

## Cookie key

Set [`sessions.cookie.key`](/docs/configuration/reference#configuration-reference--sessions), at least 64 bytes, to keep sessions valid across restarts and shared between instances. Without a key KSBH generates one at startup.

## Logs

`DEBUG_LEVEL` takes a `tracing` filter, for example `DEBUG_LEVEL=info,ksbh_core=debug`. Unset, only errors are logged, so there are no access logs.
