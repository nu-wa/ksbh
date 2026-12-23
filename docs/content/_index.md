+++
title = "KSBH"
[extra]
description = "A reverse proxy in Rust with modules, configured from a file or from Kubernetes"
+++

## Why This Exists

I wanted to learn how a reverse proxy works by building one, with modules I can write myself.

## Request Flow

```aasvg
┌──────────┐
│ Request  │
└────┬─────┘
     │
     ▼
┌──────────────┐
│ Route Match  │
│ host + path  │
└────┬─────────┘
     │
     ▼
┌──────────────────────────────┐
│ Global Modules               │
│ sorted by weight descending  │
└────┬─────────────────────────┘
     │
     ▼
┌──────────────────────────────┐
│ Ingress Modules              │
│ sorted by weight descending  │
└────┬─────────────────────────┘
     │
     ├─────────────── module replies ───────────────▶ response
     │
     ▼
┌──────────────┐
│ Backend      │
└──────────────┘
```

## The Parts

### Proxy

Takes the request, finds the route, runs the modules and sends the request to your backend.

### Modules

Small WebAssembly programs that see each request. A module lets the request through or answers it itself.

The built-in ones:

- `robots.txt`
- sign-in with OpenID Connect
- proof of work
- rate limiting
- scanner blocking
- IP allow and deny lists
- ban lists

### Configuration

Routes and modules come from a YAML file or from Kubernetes. Both work the same way.

## Documentation

- [Getting Started](/docs/getting-started/): install and first run
- [Configuration](/docs/configuration/): settings and environment variables
- [Modules](/docs/modules/): what each module does
- [Deployment](/docs/deployment/): Docker, Kubernetes and production notes
- [Module Development](/docs/module-development/): write your own module
