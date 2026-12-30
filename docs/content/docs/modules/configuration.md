+++
title = "Module Configuration"
weight = 10
[extra]
description = "Turn modules on, order them and pick them per route"
icon = "settings"
+++

# Module Configuration

A module instance is a name, a `type` and its settings. You can have several instances of one type with different settings.

## Outbound requests

A module with `outbound-http` can only use `https`. It does not follow redirects and cannot reach private or loopback addresses. Two settings in the module's `config` change what it can reach:

- `allow-private-networks: "true"` allows hosts on your LAN or in your cluster
- `allowed-hosts` is a comma-separated list of the only hosts it may call

## Fields

| Field | File provider | [`ModuleConfiguration`](/docs/deployment/kubernetes/module-configuration) | Meaning |
|---|---|---|---|
| Name | `name` | `metadata.name` | What Ingresses refer to |
| Type | `type` | `spec.type` | Must match the module's type exactly |
| Weight | `weight` | `spec.weight` | Order within the global or route group |
| Global | `global` | `spec.global` | Run on every request. Default `false` |
| Enforced | `enforced` | `spec.enforced` | Run on every request, and Ingresses cannot exclude it. Default `false` |
| Capabilities | `capabilities` | `spec.capabilities` | What the instance may do. Must also be in [`wasm.allowed_capabilities`](/docs/configuration/reference#configuration-reference--wasm) |
| Settings | `config` | `spec.config` | Module-specific keys |
| Secret settings | `file` or `environment` values | `spec.secretRef` | See below |
| Failure policy | `failure_policy` | not available | `fail-closed` or `fail-open` for this instance |

## Values

In the file provider each setting says where its value comes from:

```yaml
config:
  difficulty:
    literal: "4"
  secret:
    file: /run/secrets/pow
  client_secret:
    environment: OIDC_CLIENT_SECRET
```

In a `ModuleConfiguration`, `spec.config` is a map of strings, and `spec.secretRef` names a Secret (`name` and `namespace`, both required) whose keys are merged over it. If the Secret is deleted, the module is removed, and Ingresses that still select it follow the failure policy.

## Selecting modules

- File provider: `modules: [a, b]` and `excluded_modules: [c]` on an ingress.
- [Kubernetes](https://kubernetes.io/): the annotations `ksbh.rs/modules: "a,b"` and `ksbh.rs/excluded-modules: "c"` on an Ingress. An HTTPRoute or GRPCRoute takes `ksbh.rs/excluded-modules` too: see [Skipping global modules](/docs/deployment/kubernetes/gateway-api#gateway-api--httproute--skipping-global-modules).

Excluding applies to global modules. A module that is both selected and excluded runs. The name `https-redirect` is not a module but the built-in [HTTP to HTTPS redirect](/docs/configuration/https-redirect/), and the same lists switch it for a route. The name `compression` is the same kind of built-in, for [response compression](/docs/configuration/compression/).

Anyone who can create an Ingress can exclude a global module on it. If other people deploy to your cluster, set `enforced: true` on the modules they must not be able to turn off, such as authentication or [rate limiting](/docs/modules/rate-limit).

## Order

1. Global modules, then the modules the route selects.
2. Within each group, by `weight`, highest first.

The first module that answers the request ends the chain.

## Running more than one KSBH

A `ModuleConfiguration` is cluster-scoped. `spec.namespaceSelector` is matched against the labels of the namespace KSBH runs in, so each installation can take only its own modules.

## When configuration is wrong

If a module's settings are invalid, KSBH logs it and keeps the last valid ones. If a module fails while handling a request, the failure policy decides: `fail-closed` (the default) refuses the request and `fail-open` lets it through.

The same goes for a module that is not loaded: `fail-closed` routes answer `503`, `fail-open` routes work without it. A route that names a module that does not exist follows [`wasm.failure_policy`](/docs/configuration/reference#configuration-reference--wasm), so by default it answers `503`.
