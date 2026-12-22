+++
title = "Documentation"
[extra]
description = "How to install, configure and extend KSBH"
+++

# KSBH Documentation

How to install, configure and extend KSBH.

## [Getting Started](/docs/getting-started/)

- [Quick Start](/docs/getting-started/quick-start/): get it running
- [Installation](/docs/getting-started/installation/): Helm, Docker or from source
- [Running](/docs/getting-started/running/): config file, ports and logs

## [Configuration](/docs/configuration/)

- [Reference](/docs/configuration/reference/): every setting and its default
- [Environment Variables](/docs/configuration/env-variables/): set settings without a file
- [YAML Config](/docs/configuration/yaml-config/): a small config to start from
- [Providers](/docs/configuration/providers/): where routes come from
- [HTTP to HTTPS](/docs/configuration/https-redirect/): the redirect, on by default
- [Compression](/docs/configuration/compression/): off by default

## [Modules](/docs/modules/)

- [Module Configuration](/docs/modules/configuration/): how to turn modules on and in what order
- [Scanner](/docs/modules/scanner/): blocks clients that look for missing pages
- [IP Filter](/docs/modules/ip-filter/): allow and deny lists of addresses
- [Ban List](/docs/modules/ban-list/): bans clients that request a trap path
- [Rate Limit](/docs/modules/rate-limit/): limits how many requests a client can send
- [Proof of Work](/docs/modules/proof-of-work/): makes browsers do some work first
- [OIDC](/docs/modules/oidc/): requires sign-in
- [Robots.txt](/docs/modules/robots-txt/): serves a `robots.txt`

## [Deployment](/docs/deployment/)

- [Docker](/docs/deployment/docker/)
- [Kubernetes](/docs/deployment/kubernetes/): the Helm chart
- [CRDs](/docs/deployment/crds/): the `ModuleConfiguration` resource
- [Production](/docs/deployment/production/): read this before real use

## [Module Development](/docs/module-development/)

- [Getting Started](/docs/module-development/getting-started/): your first module
- [SDK Reference](/docs/module-development/sdk-reference/): what a module can call
- [Module Results](/docs/module-development/module-result/): what a module can answer
- [Examples](/docs/module-development/examples/): short samples
