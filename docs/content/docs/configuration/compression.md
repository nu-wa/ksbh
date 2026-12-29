+++
title = "Compression"
weight = 31
[extra]
icon = "zap"
description = "How KSBH compresses responses, and how to turn that on or off for one route"
+++

# Compression

KSBH can compress responses for clients that ask for it with `Accept-Encoding` (gzip, brotli or zstd). It is off by default because it costs CPU.

KSBH compresses responses from your backend and most of its own, such as error pages and static files. Modules that run on `on-response` see the response before it is compressed.

These are not compressed:

- responses that are already compressed
- images and other content that is not text, or has `zip` in its type
- bodies under 20 bytes
- the HTTPS redirect, early `400` and `429` refusals, and answers on a module's callback path

A compressed response gets `Vary: Accept-Encoding` and a weak `ETag`.

## Setting

```yaml
# ksbh.yaml
proxy:
  compression: off       # on, off or enforced
  compression_level: 4   # 1 (fast) to 9 (small)
```

| Value | Meaning |
|---|---|
| `on` | Every route is compressed. A route can opt out. |
| `off` | No route is compressed. A route can opt in. |
| `enforced` | Every route is compressed, and none can opt out. |

The [environment variables](/docs/configuration/env-variables) are `KSBH__PROXY__COMPRESSION` and `KSBH__PROXY__COMPRESSION_LEVEL`. Requests that match no route follow `compression`.

## Per route

You switch it per route with the module lists, using the name `compression`. No module can have that name.

- File provider: `modules: [compression]` turns it on for an ingress, `excluded_modules: [compression]` turns it off.
- [Kubernetes](https://kubernetes.io/): `ksbh.rs/modules: "compression"` or `ksbh.rs/excluded-modules: "compression"` on an Ingress.

If a route both enables and excludes it, it is compressed.

Turn it off for routes that stream, such as server-sent events. Also turn it off where a response holds a secret next to text an attacker can choose, because compression can leak the secret (the BREACH attack). With `enforced` you cannot turn it off.
