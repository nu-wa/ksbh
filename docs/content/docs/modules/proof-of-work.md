+++
title = "Proof of Work"
weight = 60
[extra]
description = "Make browsers do some work before they get through"
icon = "cpu"
+++

# Proof of Work Module

Before a client gets through, its browser has to do a small calculation. This makes bulk bot traffic more expensive.

1. A `GET` without a pass gets a `401` with the challenge page. Other methods and WebSocket upgrades get a `403` and do not reach the backend. CORS preflight requests pass through.
2. The browser finds a nonce whose SHA-256 hash with the challenge starts with enough zeros and submits it.
3. KSBH checks the solution, gives the session a pass for up to 24 hours, and redirects to the page that was asked for.

<img class="ksbh-figure is-dark" src="/img/proof-of-work-dark.svg" width="800" height="452" alt="The browser asks for a page and gets a challenge. It finds a nonce, posts it, and KSBH gives the session a pass and redirects to the page."><img class="ksbh-figure is-light" src="/img/proof-of-work-light.svg" width="800" height="452" alt="">

The pass lives on the KSBH session, so it ends when the session does: after [`sessions.ttl_seconds`](/docs/configuration/reference#configuration-reference--sessions) (300 by default) without a request, sometimes after half of that. Raise it for passes that should last. The module answers the path `/pow` on every route it runs on, so a backend cannot use it there.

A challenge is valid for 5 minutes, only from the address it was issued to, and can be solved once. A pass stops working if its session is used from more than `max_addresses` addresses.

## Configuration

| Key | Default | Meaning |
|---|---|---|
| `secret` | required | Signing secret, at least 32 bytes |
| `difficulty` | `4` | Leading zeros required. Each step is 16 times more work |
| `max_addresses` | `100` | Revoke a pass once its session has been used from more addresses than this |
| `browser_checks` | `false` | Refuse solutions from browsers that report being automated. Only stops automation that does not hide |

The difficulty goes up for clients KSBH has counted trouble for, up to 6. A higher configured `difficulty` applies as configured.

## File provider

```yaml
# provider.yaml
modules:
  - name: pow
    type: proof-of-work
    weight: 20
    capabilities: [storage, client, clock, logging]
    config:
      secret:
        file: /run/secrets/ksbh-pow
      difficulty:
        literal: "4"

ingresses:
  - name: app
    host: app.example.com
    modules: [pow]
    paths:
      - path: /
        type: prefix
        target:
          service:
            host: 127.0.0.1
            port: 3000
```

## Kubernetes

Keep the signing secret in a Secret. Keys of the Secret are merged into the module's configuration.

```yaml
# proof-of-work.yaml
apiVersion: v1
kind: Secret
metadata:
  name: ksbh-pow
  namespace: ksbh
stringData:
  secret: "change-me-to-32-or-more-random-bytes"
---
apiVersion: modules.ksbh.rs/v1
kind: ModuleConfiguration
metadata:
  name: pow
spec:
  type: proof-of-work
  weight: 20
  capabilities: [storage, client, clock, logging]
  secretRef:
    name: ksbh-pow
    namespace: ksbh
  config:
    difficulty: "4"
```

Select it on an Ingress with the annotation `ksbh.rs/modules: "pow"`.

## Notes

- The pass belongs to the KSBH session, so the client needs cookies.
- Single-use tracking is per KSBH instance.
- Do not put this in front of APIs or webhooks. Clients that cannot run JavaScript cannot solve it, so their `POST` requests are refused. Give those paths their own Ingress or route without this module.
