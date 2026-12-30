+++
title = "Ban List"
weight = 40
[extra]
description = "Ban clients that request a trap path"
icon = "ban"
+++

# Ban List Module

Bans the address of any client that requests the `trap` path, a path no visitor has a reason to request, such as `/wp-login.php` on a site that does not run WordPress. Every later request from a banned address gets a `403` until the ban ends, and so does the request to the trap. An IPv6 client is banned by its /64.

Bans are stored in [Postgres](https://www.postgresql.org/), so this module needs [`storage.postgres_url`](/docs/configuration/reference#configuration-reference--storage). They survive restarts and apply on every instance that uses the database. Each instance remembers its check of an address for 5 seconds, so a ban made on another instance, or lifted by deleting its row, takes up to 5 seconds to show. A ban made by a request to the trap applies on that instance at once.

Bans are by client address. Behind another proxy or load balancer, list it in [`proxy.trusted_proxies`](/docs/configuration/reference#configuration-reference--proxy), or every client has its address and one trap request bans them all. A high `weight` makes the module run before others that might answer the trap first.

The trap path has to match exactly: `/wp-login.php/` does not spring a trap set on `/wp-login.php`. Any web page can also make its visitors request the trap, for example as an image address, and get them banned, so choose a path that is not public and keep `ban_seconds` as short as serves you.

## Configuration

| Key | Default | Meaning |
|---|---|---|
| `trap` | required | The path that bans whoever requests it. It starts with `/` and has no query |
| `ban_seconds` | `86400` | How long a ban lasts. A request to the trap starts it again |
| `on_error` | required | `open` lets the request through when the database cannot be used, `closed` answers `403` |

The module needs `database` and `database-write`. The operator has to allow both in [`wasm.allowed_capabilities`](/docs/configuration/reference#configuration-reference--wasm), they are not allowed by default.

## The database

The bans are the rows of the `bans` table in the module's schema, which is named `ksbh_<module name>_<suffix>`. To lift a ban, find the schema and delete the row:

```sql
SELECT nspname FROM pg_namespace WHERE nspname LIKE 'ksbh\_ban\_list\_%';
DELETE FROM ksbh_ban_list_1a2b3c4d.bans WHERE address = '203.0.113.7';
```

## File provider

The storage setting:

```yaml
# ksbh.yaml
storage:
  postgres_url: postgres://ksbh:password@postgres:5432/ksbh

wasm:
  allowed_capabilities: [logging, database, database-write]
```

The module:

```yaml
# provider.yaml
modules:
  - name: ban-list
    type: ban-list
    weight: 100
    global: true
    capabilities: [database, database-write, logging]
    config:
      trap:
        literal: /wp-login.php
      on_error:
        literal: closed
```

## Kubernetes

```yaml
# ban-list.yaml
apiVersion: modules.ksbh.rs/v1
kind: ModuleConfiguration
metadata:
  name: ban-list
spec:
  type: ban-list
  weight: 100
  global: true
  capabilities: [database, database-write, logging]
  config:
    trap: /wp-login.php
    on_error: closed
```

Add `database` and `database-write` to `app.wasm.allowedCapabilities` in the [Helm](https://helm.sh/) values. Set `app.postgresUrl` or `app.postgresUrlSecret` too.
