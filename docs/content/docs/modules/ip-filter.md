+++
title = "IP Filter"
weight = 30
[extra]
description = "Allow or deny clients by address, from lists of networks kept in files"
icon = "globe"
+++

# IP Filter Module

Allows or denies clients by address. The lists are text files that you keep on the machine, so you can change them without touching the configuration. KSBH notices a changed file and loads it again within a few seconds.

## Lists

The module reads files from its own folder, `<modules.data_directory>/<module name>/`. KSBH creates the folder the first time the module asks for a file. With the default data directory and a module named `ip-filter`, that is `/app/data/modules/ip-filter/`.

A list has one network per line, optionally followed by a label. Blank lines and lines starting with `#` are ignored. A bare address is a single host. IPv4-mapped IPv6 addresses count as the IPv4 address.

```text
# office
203.0.113.0/24   office
2001:db8::/32    lab
198.51.100.7
```

A file with a line that is not a network is rejected as a whole. If a list that was working is replaced by one that does not parse, KSBH keeps using the old one.

Every instance of the module has its own folder, so two instances can use the same file names for different lists. Each KSBH pod reads its own copy, so mount the same files on every replica.

## Configuration

| Key | Default | Meaning |
|---|---|---|
| `deny` | none | File name of a list. A client in it gets a `403` |
| `allow` | none | File name of a list. When set, a client that is not in it gets a `403` |
| `on_error` | required | `open` lets the request through when a list cannot be read, `closed` answers `403` |

Set `deny`, `allow` or both. `deny` wins over `allow`. File names are plain names with letters, digits, `.`, `_` and `-`, not starting with a dot.

The lists are matched against the client address. Behind another proxy or load balancer, list it in [`proxy.trusted_proxies`](/docs/configuration/reference#configuration-reference--proxy), or the module sees the proxy's address instead. A high `weight` makes it run before modules that might answer first.

`on_error` has no default so the choice is always yours: `closed` means a missing file blocks everyone, `open` means it blocks no one.

The module needs the `files` capability, which the operator also has to allow with [`wasm.allowed_capabilities`](/docs/configuration/reference#configuration-reference--wasm).

## File provider

```yaml
# provider.yaml
modules:
  - name: ip-filter
    type: ip-filter
    weight: 100
    global: true
    capabilities: [files, logging]
    config:
      deny:
        literal: blocked.txt
      on_error:
        literal: closed
```

## Kubernetes

```yaml
# ip-filter.yaml
apiVersion: modules.ksbh.rs/v1
kind: ModuleConfiguration
metadata:
  name: ip-filter
spec:
  type: ip-filter
  weight: 100
  global: true
  capabilities: [files, logging]
  config:
    deny: blocked.txt
    on_error: closed
```

With the [Helm chart](/docs/deployment/kubernetes/helm-chart), set `persistence.enabled: true` to mount a volume at `/app/data`, so the default [`modules.data_directory`](/docs/configuration/reference#configuration-reference--modules) (`/app/data/modules`) lives on it. Its default access mode, `ReadWriteMany`, needs a storage class that supports it. Put the module folder there, and add `files` to `app.wasm.allowedCapabilities`.
