+++
title = "Deployment"
weight = 50
path = "/docs/deployment/"
[extra]
description = "Run KSBH as a binary or in Docker, and what to check before real use"
icon = "server"
hide_list = true
+++

# Deployment

| Option | Best for | Start at |
|---|---|---|
| Binary | One machine, configuration in files | [Binary](/docs/deployment/binary/) |
| [Docker](https://www.docker.com/) | One machine, containers | [Docker](/docs/deployment/docker/) |
| [Kubernetes](https://kubernetes.io/) | A cluster, as an Ingress or [Gateway API](/docs/deployment/kubernetes/gateway-api) controller | [Kubernetes](/docs/deployment/kubernetes/) |

Read [Production considerations](/docs/deployment/production/) before putting it in front of anything you care about.
