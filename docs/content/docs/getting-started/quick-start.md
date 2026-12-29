+++
title = "Quick Start"
weight = 10
[extra]
icon = "zap"
description = "Get KSBH running"
+++

# Quick Start

Run KSBH in front of something listening on port 3000.

## 1. Build

```sh
git clone https://github.com/nu-wa/ksbh.git
cd ksbh
cargo build --release -p ksbh
rustup target add wasm32-wasip2
cargo build --release --target wasm32-wasip2 -p robots-txt
mkdir -p modules static
cp target/wasm32-wasip2/release/robots_txt.wasm modules/
```

## 2. Configure

The settings:

```yaml
# ksbh.yaml
provider:
  type: file
  path: provider.yaml
modules:
  modules_directory: modules
wasm:
  allowed_capabilities: [logging]
proxy:
  https_redirect: off   # this guide uses plain HTTP, and KSBH redirects it to HTTPS by default
```

The routes and modules. KSBH reloads it when it changes:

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
        literal: "User-agent: *\nDisallow: /\n"

ingresses:
  - name: app
    host: localhost
    paths:
      - path: /
        type: prefix
        target:
          service:
            host: 127.0.0.1
            port: 3000
```

## 3. Run

```sh
./target/release/ksbh
```

## 4. Try it

```sh
curl http://localhost:8080/             # your app
curl http://localhost:8080/robots.txt   # the module
curl http://localhost:8082/metrics      # Prometheus metrics
```
