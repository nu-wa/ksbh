+++
title = "Robots.txt"
weight = 80
[extra]
description = "Serve a robots.txt"
icon = "file"
+++

# Robots.txt Module

Answers `GET /robots.txt` with the configured text. Every other request continues to the backend.

## Configuration

| Key | Default | Meaning |
|---|---|---|
| `content` | none | Body of the response. Without it the module does nothing |

## File provider

```yaml
# provider.yaml
modules:
  - name: robots
    type: robots-dot-txt
    weight: 1
    global: true
    capabilities: [logging]
    config:
      content:
        literal: |
          User-agent: *
          Disallow: /
```

## Kubernetes

```yaml
# robots-txt.yaml
apiVersion: modules.ksbh.rs/v1
kind: ModuleConfiguration
metadata:
  name: robots
spec:
  type: robots-dot-txt
  weight: 1
  global: true
  capabilities: [logging]
  config:
    content: |
      User-agent: *
      Disallow: /
```
