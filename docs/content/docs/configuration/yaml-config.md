+++
title = "YAML Configuration"
weight = 40
[extra]
icon = "file-text"
description = "A minimal process configuration for the file provider"
+++

# YAML Configuration

A minimal process configuration for the file provider:

```yaml
# ksbh.yaml
provider:
  type: file
  path: provider.yaml

modules:
  modules_directory: modules

wasm:
  allowed_capabilities: [logging, client, storage, clock]
```

All keys and defaults are in the [configuration reference](./reference). The format of `provider.yaml` is in [Configuration providers](./providers).
