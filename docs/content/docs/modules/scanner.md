+++
title = "Scanner"
weight = 20
[extra]
description = "Block clients that probe for paths which do not exist"
icon = "scanner"
+++

# Scanner Module

Answers `403` to clients that keep asking for paths that do not exist, such as `/.env`, `/wp-login.php` and `/backup.zip`.

Each *different* path that answers 404 or 410 counts against the client. Each successful response counts for it. Asking 50 times for one missing favicon is not a scan. Asking for 7 different missing paths and nothing else is.

KSBH judges a client by its session, or by its address if it has none. The address also has a limit of five times the threshold, so using many sessions does not help. The counts halve every 10 minutes, so a block ends by itself.

A request that claims to be Chrome over HTTPS but sends no `Sec-Fetch-Site` header is judged at half the threshold. Headers alone never block anyone.

## Configuration

| Key | Default | Meaning |
|---|---|---|
| `threshold` | `14` | Score above which the client is blocked. A missing path adds 2.3, a successful response subtracts 0.64 |

## Example

```yaml
# scanner.yaml
apiVersion: modules.ksbh.rs/v1
kind: ModuleConfiguration
metadata:
  name: scanner
spec:
  type: scanner
  weight: 5
  global: true
  capabilities: [client, logging]
```

The method is adapted from threshold random walk scan detection (Jung et al., IEEE S&P 2004).
