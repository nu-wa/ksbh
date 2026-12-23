+++
title = "Rate Limit"
weight = 50
[extra]
description = "Limit how many requests a client can send"
icon = "gauge"
+++

# Rate Limit Module

Answers `429 Too Many Requests` with a `Retry-After` header when a client sends too much.

- A client with a session is limited by what its session does, and by its address against the higher `address_limit`. People behind one office or CGNAT address each get their own session budget and share the address one, and a client that collects new sessions does not get a new budget with each.
- A client without a session is limited by its address (IPv4 /32, IPv6 /64), against `limit`.
- The network (IPv4 /24, IPv6 /48) is always limited too, which catches traffic spread over many sessions or addresses.

## Configuration

| Key | Default | Meaning |
|---|---|---|
| `limit` | `300` | Limit for one session, or for one address without a session |
| `address_limit` | `1000`, or `limit` if higher | Limit for all sessions behind one address together |
| `network_limit` | `3000` | Limit for one network |

Request counts halve every 10 seconds. `limit: 300` allows a burst of 300 requests, or about 20 requests per second sustained.

The defaults are a starting point. Look at your own traffic before relying on them.

## File provider

```yaml
# provider.yaml
modules:
  - name: limit
    type: rate-limit
    weight: 10
    global: true
    capabilities: [client, logging]
    config:
      limit:
        literal: "300"
```

## Kubernetes

```yaml
# rate-limit.yaml
apiVersion: modules.ksbh.rs/v1
kind: ModuleConfiguration
metadata:
  name: limit
spec:
  type: rate-limit
  weight: 10
  global: true
  capabilities: [client, logging]
  config:
    limit: "300"
```

## Upgrading

Older versions scored clients with a `reputation` value and a `score_threshold` key. Both are gone. Replace `score_threshold` with `limit` and grant the `client` capability.
