//! Authentik with one OIDC application, provisioned from a blueprint.

use ::std::time::Duration;

use testcontainers::{
    ContainerAsync, GenericImage, ImageExt,
    core::{IntoContainerPort, WaitFor},
    runners::AsyncRunner,
};

use super::{AUTHENTIK_PORT, HOST};
use crate::e2e::network::{on_loopback, published};

const IMAGE: &str = "ghcr.io/goauthentik/server";
const TAG: &str = "2026.8";

/// Starts Postgres, the server and the worker. They stop when the returned value is dropped.
pub async fn start() -> anyhow::Result<[ContainerAsync<GenericImage>; 3]> {
    let network = "ksbh-e2e-authentik";
    // A run that was cancelled leaves its container behind, and a fixed name would then fail
    // every later run with a 409. The server and worker reach the database by this name.
    let stamp = ::std::time::SystemTime::now()
        .duration_since(::std::time::UNIX_EPOCH)?
        .as_nanos();
    let database_name = format!("ksbh-e2e-authentik-db-{stamp}");
    let database_name = database_name.as_str();
    let database = GenericImage::new("postgres", "17-alpine")
        .with_wait_for(WaitFor::message_on_stderr(
            "database system is ready to accept connections",
        ))
        .with_network(network)
        .with_container_name(database_name)
        .with_env_var("POSTGRES_PASSWORD", "e2e-only")
        .with_env_var("POSTGRES_USER", "authentik")
        .with_env_var("POSTGRES_DB", "authentik")
        .start()
        .await?;

    let env = [
        ("AUTHENTIK_SECRET_KEY", "e2e-only"),
        ("AUTHENTIK_POSTGRESQL__HOST", database_name),
        ("AUTHENTIK_POSTGRESQL__PASSWORD", "e2e-only"),
        ("AUTHENTIK_POSTGRESQL__USER", "authentik"),
        ("AUTHENTIK_POSTGRESQL__NAME", "authentik"),
        ("AUTHENTIK_BOOTSTRAP_PASSWORD", "e2e-password"),
        ("AUTHENTIK_DISABLE_UPDATE_CHECK", "true"),
        ("AUTHENTIK_ERROR_REPORTING__ENABLED", "false"),
    ];

    let mut server = GenericImage::new(IMAGE, TAG)
        .with_exposed_port(9000.tcp())
        .with_cmd(["server"])
        .with_network(network)
        .with_mapped_port(published(AUTHENTIK_PORT)?, 9000.tcp())
        .with_startup_timeout(Duration::from_secs(600));
    let blueprint = format!(
        r#"version: 1
metadata:
  name: ksbh-e2e
entries:
  - model: authentik_providers_oauth2.oauth2provider
    id: provider
    identifiers:
      name: ksbh
    attrs:
      authorization_flow: !Find [authentik_flows.flow, [slug, default-provider-authorization-implicit-consent]]
      invalidation_flow: !Find [authentik_flows.flow, [slug, default-provider-invalidation-flow]]
      client_type: confidential
      grant_types: [authorization_code, refresh_token]
      client_id: ksbh
      client_secret: e2e-client-secret
      redirect_uris:
        - matching_mode: strict
          url: http://{HOST}/_ksbh/modules/sso/callback
      signing_key: !Find [authentik_crypto.certificatekeypair, [name, "authentik Self-signed Certificate"]]
      property_mappings:
        - !Find [authentik_providers_oauth2.scopemapping, [scope_name, openid]]
  - model: authentik_core.application
    identifiers:
      slug: ksbh
    attrs:
      name: ksbh
      provider: !KeyOf provider
"#
    );
    let mut worker = GenericImage::new(IMAGE, TAG)
        .with_cmd(["worker"])
        .with_network(network)
        .with_copy_to("/blueprints/custom/ksbh.yaml", blueprint.into_bytes());
    for (name, value) in env {
        server = server.with_env_var(name, value);
        worker = worker.with_env_var(name, value);
    }
    let server = server.start().await?;
    let worker = worker.start().await?;
    on_loopback(&server, AUTHENTIK_PORT, published(AUTHENTIK_PORT)?).await?;

    // Ready once the worker has applied the blueprint, which is when discovery answers.
    let http = reqwest::Client::new();
    let discovery = format!(
        "http://127.0.0.1:{AUTHENTIK_PORT}/application/o/ksbh/.well-known/openid-configuration"
    );
    for _ in 0..200 {
        if let Ok(response) = http.get(&discovery).send().await
            && response.status().is_success()
        {
            return Ok([server, worker, database]);
        }
        tokio::time::sleep(Duration::from_secs(3)).await;
    }
    anyhow::bail!("Authentik did not serve the test application within 10 minutes")
}
