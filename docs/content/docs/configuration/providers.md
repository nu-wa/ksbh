+++
title = "Configuration Providers"
weight = 50
[extra]
icon = "layers"
description = "Where routes, certificates and modules come from"
+++

# Configuration Providers

A provider gives KSBH its routes, certificates and modules. Pick one with [`provider.type`](/docs/configuration/reference#configuration-reference--provider).

## File

```yaml
# ksbh.yaml
provider:
  type: file
  path: /etc/ksbh/provider.yaml
```

```yaml
# /etc/ksbh/provider.yaml
modules:
  - name: limit
    type: rate-limit
    weight: 10
    global: true
    capabilities: [client, logging]
    failure_policy: fail-open
    config:
      limit:
        literal: "300"

certificates:
  - name: example
    hosts: [app.example.com]
    certificate-chain:
      file: /etc/ksbh/tls/app-chain
    private-key:
      file: /etc/ksbh/tls/app-private

ingresses:
  - name: app
    host: app.example.com
    modules: []
    excluded_modules: []
    paths:
      - path: /
        type: prefix              # exact, prefix, implementation-specific
        target:
          service:
            host: 127.0.0.1
            port: 3000
      - path: /assets
        type: prefix
        target:
          static:
            list-directory: false
    fallback:                     # optional, for any host or path no route matches. Only the first one in the file counts
      service:
        host: 127.0.0.1
        port: 3001
```

A service target can talk TLS to the backend:

```yaml
target:
  service:
    host: backend.internal
    port: 8443
    tls:
      sni: backend.internal
      verify-certificate: true
```

A service target speaks HTTP/1.1 to the backend. For [gRPC](https://grpc.io/) or another HTTP/2 backend, set `protocol`:

```yaml
target:
  service:
    host: backend.internal
    port: 9000
    protocol: h2c      # plaintext. For HTTP/2 over TLS: `h2`, together with `tls`
```

KSBH checks this file, and every file it points to, once a second. Changes apply within a few seconds, without a restart. This covers renewed certificates, changed secrets and updated ConfigMaps.

When something is wrong:

- If the file cannot be read or parsed, KSBH logs the error and keeps the old configuration. At startup, it stops instead.
- If one module's settings are invalid, the other changes still apply. That module keeps its old settings. If it never had valid ones, its [failure policy](/docs/modules/configuration/) decides what its routes do.

## Kubernetes

```yaml
# ksbh.yaml
provider:
  type: kubernetes
  ingress_class: ksbh
  gateway_service: ksbh/ksbh   # namespace/name of KSBH's own Service; the Helm chart sets it
  watch_namespace: null
  retry_interval: 5s
```

KSBH watches:

- `Ingress` resources with the configured class, for routes
- `Service` resources, to resolve backends
- TLS `Secret` resources named by those Ingresses, for certificates
- [`ModuleConfiguration`](/docs/deployment/kubernetes/module-configuration) resources, for module instances, plus the Secrets they reference
- When the [Gateway API](/docs/deployment/kubernetes/gateway-api) CRDs are installed: `Gateway` resources of the configured class, the `HTTPRoute` resources attached to them, `ReferenceGrant` and `BackendTLSPolicy` resources, and the ConfigMaps and Secrets holding those policies' CAs

See [Ingress](/docs/deployment/kubernetes/ingress/) for annotations, [Gateway API](/docs/deployment/kubernetes/gateway-api/) for Gateways and HTTPRoutes, and [ModuleConfiguration](/docs/deployment/kubernetes/module-configuration/) for the module resource.
