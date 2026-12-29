+++
title = "ModuleConfiguration"
weight = 40
path = "/docs/deployment/kubernetes/module-configuration/"
[extra]
icon = "modules"
description = "The ModuleConfiguration resource"
+++

# ModuleConfiguration

The chart installs one CRD, `ModuleConfiguration` (`modules.ksbh.rs/v1`, short name `mc`). It is cluster-scoped.

[Helm](https://helm.sh/) installs this CRD but never upgrades it. After upgrading the chart, run `kubectl apply --server-side -f charts/ksbh/crds/`: an older CRD silently drops fields it does not know.

## Spec

| Field | Type | |
|---|---|---|
| `type` | string | Required. The module type, for example `rate-limit` |
| `weight` | integer | Required. Higher runs earlier within the global or route group |
| `global` | boolean | Run on every request. Default `false` |
| `enforced` | boolean | Run on every request, and Ingresses cannot exclude it. Default `false` |
| `capabilities` | list of strings | What the module may do. Must also be allowed by the KSBH configuration |
| `config` | map of strings | Module settings |
| `secretRef` | `{name, namespace}` | A Secret whose keys are merged over `config` |
| `namespaceSelector` | label selector | Take this module only if the namespace KSBH runs in matches |

## Example

```yaml
# module.yaml
apiVersion: modules.ksbh.rs/v1
kind: ModuleConfiguration
metadata:
  name: scanner
spec:
  type: scanner
  weight: 5
  global: true
  capabilities: [client, logging]
  config:
    threshold: "14"
```

The CRD is generated from the Rust types: `cargo xtask crd`. A unit test fails if the committed file is out of date.
