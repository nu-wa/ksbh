+++
title = "Docker Deployment"
weight = 40
path = "/docs/deployment/docker/"
[extra]
icon = "container"
description = "Run KSBH in a container"
+++

# Docker Deployment

## Build

From the repository root:

```sh
docker build -f docker/build/release.Dockerfile -t ksbh .
```

## Run

The settings:

```yaml
# ksbh.yaml
provider:
  type: file
  path: /app/config/provider.yaml
static_files:
  path: /app/data/static
wasm:
  allowed_capabilities: [logging]
```

```sh
docker run -d --name ksbh \
  -p 8080:8080 -p 8081:8081 -p 8082:8082 \
  -v $PWD/ksbh.yaml:/app/config/ksbh.yaml:ro \
  -v $PWD/provider.yaml:/app/config/provider.yaml:ro \
  -v ksbh-data:/app/data \
  -e KSBH_CONFIG_FILE=/app/config/ksbh.yaml \
  ksbh
```

See [Configuration providers](/docs/configuration/providers/) for what goes in `provider.yaml`.

## Layout

| Path | Contents |
|---|---|
| `/app/ksbh` | The binary |
| `/app/modules` | The built-in modules, as `.wasm` files |
| `/app/config` | Where to mount configuration |
| `/app/data/static` | Static files |

The image runs as UID 10001. The `ksbh-data` volume keeps what modules write under `/app/data/modules`.
