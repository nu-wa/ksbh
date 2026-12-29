+++
title = "OIDC sign-in"
weight = 70
[extra]
description = "Require sign-in with OpenID Connect"
icon = "key"
+++

# OIDC Authentication Module

Requires users to sign in with an [OpenID Connect](https://openid.net/connect/) provider before their requests reach the backend. Uses the authorization code flow with PKCE and discovers the provider's endpoints from the issuer URL.

## Who can sign in

This module only checks that a visitor signed in. It does not check who they are. **Anyone your provider lets sign in to this client gets through.**

Restrict access at the provider, for example by binding the application to a group in Authentik or requiring a role in Keycloak. Be careful with a public provider such as Google: unless the client is limited to your organization, anyone with an account there can reach your backend.

## Configuration

| Key | Default | Meaning |
|---|---|---|
| `issuer_url` | required | The provider's issuer URL. Must be reachable from KSBH |
| `client_id` | required | OAuth client ID |
| `client_secret` | required | OAuth client secret |
| `session_ttl_seconds` | `3600` | How long a sign-in lasts at most. It also ends with the KSBH session, see below |
| `enable_refresh` | `false` | Ask the provider for a refresh token (the `offline_access` scope) and use it to extend an expired sign-in without sending the user to the provider |
| `allow-private-networks` | `false` | Allow the issuer to resolve to a private or loopback address. Needed for a provider on your LAN or in your cluster |
| `allowed-hosts` | any | Comma-separated hosts this module may make requests to |

The issuer and its endpoints must be served over HTTPS.

## Redirect URI

Register this with your provider:

```text
https://<host>/_ksbh/modules/<module-name>/callback
```

`<module-name>` is the name of the module instance, and `/_ksbh/modules/` is [`modules.callback_path`](/docs/configuration/reference#configuration-reference--modules).

## File provider

```yaml
# provider.yaml
modules:
  - name: sso
    type: oidc
    weight: 30
    capabilities: [storage, outbound-http, clock, secure-random, logging]
    config:
      issuer_url:
        literal: https://id.example.com
      client_id:
        literal: ksbh
      client_secret:
        file: /run/secrets/oidc-client-secret
```

## Kubernetes

```yaml
# oidc.yaml
apiVersion: v1
kind: Secret
metadata:
  name: ksbh-oidc
  namespace: ksbh
stringData:
  client_secret: "..."
---
apiVersion: modules.ksbh.rs/v1
kind: ModuleConfiguration
metadata:
  name: sso
spec:
  type: oidc
  weight: 30
  capabilities: [storage, outbound-http, clock, secure-random, logging]
  secretRef:
    name: ksbh-oidc
    namespace: ksbh
  config:
    issuer_url: https://id.example.com
    client_id: ksbh
```

## Notes

- Signing in gives the client a new session ID, to stop session fixation. Data that other modules kept on the old session is lost, so a client that passed [proof of work](/docs/modules/proof-of-work) has to solve it again.
- The sign-in is stored on the KSBH session, so the client needs cookies. A session belongs to one host: signing in on `a.example.com` does not sign the client in on `b.example.com`, even with the same module. With more than one instance, or to keep sign-ins across restarts, configure [Postgres](https://www.postgresql.org/).
- With `enable_refresh`, an expired sign-in can be refreshed for up to 7 days, and never longer than [`storage.max_ttl`](/docs/configuration/reference#configuration-reference--storage) (24 hours by default) allows it to be stored. The provider must allow the `offline_access` scope for this client. Providers that hand out refresh tokens another way, such as Google's `access_type=offline`, are not supported.
- The KSBH session ends after [`sessions.ttl_seconds`](/docs/configuration/reference#configuration-reference--sessions) (300 by default) without a request, sometimes after half of that, and the sign-in ends with it. Raise it to at least `session_ttl_seconds`. To keep sign-ins across restarts, set a fixed [`sessions.cookie.key`](/docs/configuration/reference#configuration-reference--sessions) too.
- WebSocket upgrades from clients that are not signed in get a `403`.
- `/favicon.ico` from a client that is not signed in gets a `401`, without starting a sign-in.
- While a visitor is at the provider, the pending sign-in is kept in their browser, in an encrypted `ksbh_oidc_flow` cookie that lasts 5 minutes and is only sent to the callback path. Visitors who have not signed in use no storage.
- After signing in, the visitor is sent back to the page they asked for. If that is not a path on this site, or is over 2048 bytes, they are sent to `/`.
- Calls to the provider are bounded by [`wasm.outbound_http_timeout`](/docs/configuration/reference#configuration-reference--wasm) (2 seconds by default). Raise it if your provider is slow.
