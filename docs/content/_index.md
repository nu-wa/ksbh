+++
title = "KSBH"
[extra]
description = "A reverse proxy in Rust with modules, configured from a file or from Kubernetes"
+++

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
