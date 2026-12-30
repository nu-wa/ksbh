+++
title = "Configuration Reference"
weight = 20
[extra]
icon = "book-open"
description = "Every setting and its default"
+++

# Configuration Reference

Every key is shown with its default. You can leave out any of them, with these exceptions: `provider.ingress_class` for [Kubernetes](https://kubernetes.io/), `provider.path` for a file, and both fields of `tls.fallback` if you set it.

The modules directory and the [provider file](/docs/configuration/providers) must exist at startup. An unknown key is an error. A setting marked *secret* takes a string or `{ file: /path/to/file }`.

Each section below is one top-level key of `ksbh.yaml`.

## server

```yaml
# ksbh.yaml
server:
  threads: <available CPUs>
  grace_period_seconds: 25
  graceful_shutdown_timeout_seconds: 5
  tcp_options:
    fast_open_queue_size: 12
    reuse_port: false
```

## listeners

```yaml
# ksbh.yaml
listeners:
  http: 0.0.0.0:8080
  https: 0.0.0.0:8081
  metrics: 0.0.0.0:8082      # /metrics, /healthz, /readyz
  profiling: null            # needs a build with profiling-heap, which the `dev` betas have and the releases do not
```

## provider

```yaml
# ksbh.yaml
provider:
  type: kubernetes           # or: type: file, path: provider.yaml
  ingress_class: ksbh
  gateway_service: null      # namespace/name of KSBH's Service; Gateways report its addresses
  watch_namespace: null      # null watches all namespaces
  retry_interval: 5s
```

## storage

```yaml
# ksbh.yaml
storage:
  postgres_url: null            # secret. null keeps everything in memory
  hot_ttl: 1h             # how long a value stays in memory; Postgres gets it within about a second
  default_ttl: 24h           # lifetime of a value stored without one
  expiry_interval: 1h
  max_ttl: null
  max_key_size: 1024
  max_value_size: 1048576
  command_timeout: 5s
  revalidate_after: 2s       # with Postgres, a value in memory is checked again after this long
  max_connections: 10        # most Postgres connections for storage, per instance
  memory_max_entries: 100000 # entries kept in memory. With Postgres, evicted entries are read back from it
  memory_max_bytes: 268435456 # bytes of values kept in memory (256 MiB). Either limit starts eviction
```

## sessions

```yaml
# ksbh.yaml
sessions:
  ttl_seconds: 300         # how long an idle session lives, and with it sign-ins and proof-of-work passes
  cookie:
    name: ksbh
    secure: true
    same_site: lax           # strict, lax, none
    key: null                # secret, at least 64 bytes. null generates one at startup
```

## modules

```yaml
# ksbh.yaml
modules:
  modules_directory: /app/modules
  callback_path: /_ksbh/modules/
  data_directory: /app/data/modules   # one folder per module name, for the files capability
  files:
    max_file_bytes: 8388608     # bytes, a larger file is refused
    cache_bytes: 67108864     # bytes of files kept in memory, least recently used go first
    cache_idle: 60s          # a file nobody reads is dropped from memory
    recheck: 5s              # how often a file in use is checked for changes
    max_folder_bytes: 67108864   # bytes one module's folder may hold
  database:                  # for modules with the database capabilities, needs storage.postgres_url
    max_bytes: 67108864      # a statement that grows a module's schema past this is undone
    max_rows: 10000          # most rows one query returns
    max_result_bytes: 8388608 # most bytes of values one query returns
    timeout: 1s              # a longer statement is stopped
    idle: 60s                # a connection nobody uses is closed
    max_connections: 10      # most connections and running statements, over all modules
```

## static_files

```yaml
# ksbh.yaml
static_files:
  path: static
  list_directory: false
```

## proxy

```yaml
# ksbh.yaml
proxy:
  https_redirect: on         # on, off or enforced: redirect plain HTTP to HTTPS
  https_redirect_port: null  # port clients reach HTTPS on. null uses the listener port
  compression: off           # on, off or enforced: compress responses for clients that accept it
  compression_level: 4       # 1 (fast) to 9 (small)
  trusted_proxies: []        # CIDRs whose forwarded headers are believed
  upstream_retries: 1
  upstream_connect_timeout: 5s   # per attempt, TLS handshake included
  # upstream_read_timeout: 30s    # give up on a backend that sends nothing for this long; unset by default
  client_write_timeout: 60s       # a client that makes no progress reading a response this long is disconnected
  upstream_idle_connections: 1024 # idle connections to backends kept open for reuse, in total
  max_request_head_bytes: 65536   # request line and headers on HTTP/1, decoded header list on HTTP/2
  reputation_key: null       # secret. keys the hashes of client identities, exactly 32 bytes (no trailing newline)
  client_keys:               # prefix lengths for the address and network keys
    ipv4_address: 32
    ipv4_network: 24
    ipv6_address: 64
    ipv6_network: 48
  ja4: false                 # fingerprint TLS clients for modules
  asn_database: null         # path to a MaxMind ASN .mmdb, for modules
  not_found: null            # { host: example.org, path: /404 }: page served, with status 404, for unrouted requests
```

## tls

```yaml
# ksbh.yaml
tls:
  fallback: null             # { certificate_chain: <secret>, private_key: <secret> }
  minimum_version: "1.2"     # "1.0" to "1.3". HTTP/2 needs 1.2 or newer
  http2: true
  cipher_list: null
  cipher_suites: null
```

Without `tls.fallback`, KSBH generates a self-signed certificate for clients that match no configured certificate.

## observability

```yaml
# ksbh.yaml
observability:
  pyroscope: null            # { endpoint: <url>, sample_rate: 100 }. Needs a build with profiling-pyroscope, which the `dev` betas have and the releases do not
```

## wasm

```yaml
# ksbh.yaml
wasm:
  allowed_capabilities: []   # logging, client, storage, clock, outbound-http,
                             # secure-random, request-body, files, files-write,
                             # database, database-write
  failure_policy: fail-closed
  timeout: 10s
  memory_size: 16            # MiB per module instance
  table_size: 1024
  max_request_body_size: 65536 # at most 65536
  request_body_timeout: 10s
  outbound_http_timeout: 2s
  outbound_http_max_response_size: 1048576
  pooling:
    enabled: true
    max_instances: 64
    keep_resident_kib: 64
  reuse:
    enabled: true
    max_calls: 1000
    max_idle: 8
  cache_directory: null      # compiled modules. null uses $XDG_CACHE_HOME/ksbh/modules or ~/.cache/ksbh/modules
```
