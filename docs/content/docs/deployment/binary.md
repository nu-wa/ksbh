+++
title = "Binary"
weight = 30
path = "/docs/deployment/binary/"
[extra]
icon = "terminal"
description = "Run the ksbh binary on one machine, with a systemd unit"
+++

# Binary

Build the binary as in [Installing KSBH](/docs/getting-started/installation/#installing-ksbh--from-source), or take it from the container image. It needs a [configuration file](/docs/configuration/yaml-config/) and a [provider file](/docs/configuration/providers/), which hold your routes.

```sh
install -m 0755 target/release/ksbh /usr/local/bin/ksbh
mkdir -p /etc/ksbh
```

## systemd

```ini
# /etc/systemd/system/ksbh.service
[Unit]
Description=KSBH reverse proxy
After=network-online.target

[Service]
Environment=KSBH_CONFIG_FILE=/etc/ksbh/ksbh.yaml
Environment=DEBUG_LEVEL=info
ExecStart=/usr/local/bin/ksbh
Restart=on-failure
AmbientCapabilities=CAP_NET_BIND_SERVICE
DynamicUser=yes

[Install]
WantedBy=multi-user.target
```

```sh
systemctl enable --now ksbh
```

The default ports are 8080 and 8081, so `CAP_NET_BIND_SERVICE` is only needed if you set `80` and `443`. See [Running KSBH](/docs/getting-started/running/) for ports, the cookie key and logs, and [Production considerations](/docs/deployment/production/) before real use.
