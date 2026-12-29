+++
title = "Configuration"
weight = 30
[extra]
description = "How to configure KSBH"
icon = "settings"
+++

# Configuration

KSBH has two kinds of configuration:

- **Settings**: ports, TLS, storage, sessions and limits. Read once at startup from `ksbh.yaml` and `KSBH__*` [environment variables](/docs/configuration/env-variables). See the [reference](./reference).
- **Routes**: ingresses, certificates and modules. They come from a [provider](./providers), which is a YAML file or [Kubernetes](https://kubernetes.io/). Changes apply without a restart.

<img class="ksbh-figure is-dark" src="/img/configuration-dark.svg" width="800" height="346" alt="Settings come from ksbh.yaml and KSBH__ environment variables and are read once at startup. Routes, certificates and modules come from a provider file or Kubernetes and apply live."><img class="ksbh-figure is-light" src="/img/configuration-light.svg" width="800" height="346" alt="">
