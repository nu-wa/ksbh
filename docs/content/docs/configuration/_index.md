+++
title = "Configuration"
weight = 30
[extra]
description = "How to configure KSBH"
icon = "settings"
+++

# Configuration

KSBH has two kinds of configuration:

- **Settings**: ports, TLS, storage, sessions and limits. Read once at startup from `ksbh.yaml` and `KSBH__*` environment variables. See the [reference](./reference).
- **Routes**: ingresses, certificates and modules. They come from a [provider](./providers), which is a YAML file or Kubernetes. Changes apply without a restart.
