+++
title = "Production Considerations"
weight = 50
path = "/docs/deployment/production/"
[extra]
icon = "shield"
description = "Read this before real use"
+++

# Production Considerations

## Client addresses

[Rate limiting](/docs/modules/rate-limit), the scanner and [proof of work](/docs/modules/proof-of-work) all key on the client's address. If there is a load balancer or CDN in front of KSBH, put it in [`proxy.trusted_proxies`](/docs/configuration/reference#configuration-reference--proxy), or every client will look like that one address. Never list a range that clients can connect from directly, because they could then pick their own address.

On [Kubernetes](https://kubernetes.io/) with a `LoadBalancer` Service, keep `service.externalTrafficPolicy: Local` so the source address survives.

## Request limits

- A client address (IPv4 /32, IPv6 /64) can have 256 requests open whose body has not finished arriving. Further ones get a `429`. A load balancer that is not in `proxy.trusted_proxies` counts as one client.
- A path that would select a different route if `%2F` or `\` were read as `/`, or if `;...` were dropped from its segments as Tomcat does, is refused with `400`.
- An HTTP/2 request whose body makes no progress for 60 seconds is dropped, except towards backends marked as HTTP/2 (see [gRPC and other HTTP/2 backends](/docs/deployment/kubernetes/ingress/#ingress--grpc-and-other-http-2-backends)).
- The only protocol upgrade passed to backends is `websocket`. Other `Upgrade` requests, such as `h2c` or the SPDY that older `kubectl` versions use, are forwarded as ordinary requests.
- Headers that a client names in its `Connection` header are removed before modules and backends see the request.

## State

Without [`storage.postgres_url`](/docs/configuration/reference#configuration-reference--storage), sessions and module data are in memory and are lost on restart. Client counters are always in memory, so each instance counts on its own.

With more than one instance, use one [Postgres](https://www.postgresql.org/) for all of them:

- A new value reaches the other instances within about a second.
- A change or a sign-out reaches an instance that already holds the value within [`storage.revalidate_after`](/docs/configuration/reference#configuration-reference--storage) (2 seconds).
- A single-use value is given to one instance only.
- If two instances change the same value at once, one change can be lost.
- While Postgres is down, instances keep using what they have in memory. A sign-out on one does not reach the others until Postgres is back.
- If Postgres loses its data, everyone is signed out.

Each instance opens up to [`storage.max_connections`](/docs/configuration/reference#configuration-reference--storage) plus [`modules.database.max_connections`](/docs/configuration/reference#configuration-reference--modules) connections, 20 by default. Keep the total below the server's `max_connections`.

`/readyz` still answers `200` when Postgres is down, and reports storage as unavailable.

## Sessions

Set [`sessions.cookie.key`](/docs/configuration/reference#configuration-reference--sessions) explicitly (the chart does this with a Secret) and keep `sessions.cookie.secure: true`.

The session cookie is bound to the host it was issued on, and KSBH removes it from requests before proxying them, so backends never see it.

## Modules

By default (`wasm.failure_policy: fail-closed`), a request is refused when a module crashes or times out. If a module is missing or cannot load, its routes answer `503`. Check that this is what you want for each module.

## Error pages

When KSBH answers with an error itself, for example because no route matched or the backend is down, it sends a small self-contained HTML page. Error responses from your backend are passed through as they are.

The page is visible to whoever made the request and shows:

- the status code and a short explanation
- the request method and path
- the hostname that was requested
- for `502` and `504`, that the backend is what failed

The query string is never shown on the page, since it can contain tokens. Access logs do include it. Backend addresses and internal error details are not shown either. Keep in mind that the path is shown: if you put secrets in paths, such as password reset links, they will appear on the page when that request fails.

The response has `Cache-Control: no-store` and an `x-ksbh-request-id` header with the ID of the request.

## Health and metrics

The metrics listener serves `/healthz`, `/readyz` and `/metrics`. Do not expose it to the internet. The [Helm chart](/docs/deployment/kubernetes/helm-chart) puts it on its own `ClusterIP` Service, `<fullname>-metrics` (`ksbh-metrics` for a release named `ksbh`), separate from the Service that takes traffic.

## Shutdown

KSBH stops accepting connections as soon as it gets SIGTERM, but Kubernetes still sends the pod requests for a moment. The Helm chart waits 5 seconds first (`preStopSleepSeconds`). Without the chart, add that wait yourself.

On SIGTERM KSBH waits up to [`server.grace_period_seconds`](/docs/configuration/reference#configuration-reference--server) (25) and then allows [`server.graceful_shutdown_timeout_seconds`](/docs/configuration/reference#configuration-reference--server) (5) for teardown. Keep the pod's `terminationGracePeriodSeconds` above the sum you need.

## Memory

Idle KSBH uses about 80 MiB. Three settings and behaviors bound the rest:

- Module storage keeps at most [`storage.memory_max_entries`](/docs/configuration/reference#configuration-reference--storage) entries and [`storage.memory_max_bytes`](/docs/configuration/reference#configuration-reference--storage) bytes of values (256 MiB) in memory. The least recently used 10% are evicted when either is reached.
- Up to 256 MiB of log lines can wait to be written. When that is full, requests wait. No lines are dropped, so keep your log collector running.
- A client that accepts no response bytes for [`proxy.client_write_timeout`](/docs/configuration/reference#configuration-reference--proxy) (60 seconds by default) is disconnected.

The Helm chart requests 128Mi and limits memory to 1Gi. Raise the limit together with `storage.memory_max_bytes`.

The request line and headers can be at most 64 KiB ([`proxy.max_request_head_bytes`](/docs/configuration/reference#configuration-reference--proxy)). Larger requests are refused: `400` on HTTP/1.1. Connections that send nothing, or send headers very slowly, are closed after 60 to 75 seconds.

Each connection that has not finished sending its headers can use up to 64 KiB, and KSBH cannot limit how many there are. If KSBH faces the internet, also limit connections per address in front of it.
