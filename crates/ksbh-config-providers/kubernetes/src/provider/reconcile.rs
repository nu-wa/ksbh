use ::std::{collections::BTreeMap, sync::Arc};

use k8s_openapi::api::{
    core::v1::{Secret, Service},
    networking::v1::Ingress,
};
use ksbh_core::{
    certs::CertificateId,
    runtime::{RuntimeUpdate, SourceId},
};
use kube::{Api, runtime::controller::Action};

use super::{
    context::{Applied, Context, ObjectKey},
    error::ReconcileError,
    translate,
};

pub(super) async fn reconcile(
    ingress: Arc<Ingress>,
    ctx: Arc<Context>,
) -> Result<Action, ReconcileError> {
    let Some(namespace) = ingress.metadata.namespace.clone() else {
        tracing::warn!("Ingress without namespace; ignoring");
        return Ok(Action::await_change());
    };
    let Some(name) = ingress.metadata.name.clone() else {
        tracing::warn!("Ingress without name; ignoring");
        return Ok(Action::await_change());
    };
    let key: ObjectKey = (namespace.clone(), name.clone());

    let class = ingress
        .spec
        .as_ref()
        .and_then(|spec| spec.ingress_class_name.as_deref());

    if class != Some(ctx.ingress_class.as_str()) {
        remove_ingress(&ctx, &key).await?;
        return Ok(Action::await_change());
    }

    let Some(uid) = ingress.metadata.uid.clone() else {
        tracing::warn!(ingress = %name, "Ingress without UID; ignoring");
        return Ok(Action::await_change());
    };
    let source = SourceId::new(format!("kubernetes:ingress:{namespace}/{name}:{uid}"));

    // Older Ingresses win conflicts, so a missing or pre-epoch timestamp sorts last.
    let order = ingress
        .metadata
        .creation_timestamp
        .as_ref()
        .and_then(|timestamp| u64::try_from(timestamp.0.as_millisecond()).ok())
        .unwrap_or(u64::MAX);

    let tls_entries = ingress
        .spec
        .as_ref()
        .and_then(|spec| spec.tls.as_deref())
        .unwrap_or_default();

    let secret_api: Api<Secret> = Api::namespaced(ctx.client.clone(), &namespace);
    let mut secrets = BTreeMap::new();

    for entry in tls_entries {
        let Some(secret_name) = entry.secret_name.as_deref() else {
            continue;
        };

        if secrets.contains_key(secret_name) {
            continue;
        }

        let secret = secret_api.get_opt(secret_name).await?;
        secrets.insert(secret_name.to_string(), secret);
    }

    // Read from the API, not from a cache: a cache can lag behind the watch event that started this
    // reconcile, and nothing would reconcile again once it caught up.
    let service_api: Api<Service> = Api::namespaced(ctx.client.clone(), &namespace);
    let mut services = BTreeMap::new();

    for name in ingress.spec.iter().flat_map(translate::service_names) {
        if services.contains_key(name) {
            continue;
        }

        if let Some(service) = service_api.get_opt(name).await? {
            services.insert(name.to_string(), service);
        }
    }

    let translated = match translate::translate(
        &ingress,
        &namespace,
        source.clone(),
        order,
        &services,
        &secrets,
    ) {
        Ok(translated) => translated,
        Err(err) => {
            tracing::warn!(
                ingress = %name,
                namespace = %namespace,
                error = %err,
                "Ingress rejected; keeping its last valid state"
            );
            return Ok(Action::await_change());
        }
    };

    let certificate_ids: Vec<CertificateId> = translated
        .certificates
        .iter()
        .map(|certificate| certificate.id.clone())
        .collect();

    let mut applied = ctx.applied.lock().await;
    let mut updates = Vec::new();

    if let Some(previous) = applied.get(&key) {
        if previous.source != source {
            updates.push(RuntimeUpdate::RemoveSource(previous.source.clone()));
        }

        updates.extend(
            previous
                .certificates
                .iter()
                .filter(|id| !certificate_ids.contains(id))
                .cloned()
                .map(RuntimeUpdate::RemoveCertificate),
        );
    }

    updates.push(RuntimeUpdate::ReplaceSource(translated.source));
    updates.extend(
        translated
            .certificates
            .into_iter()
            .map(RuntimeUpdate::ReplaceCertificate),
    );

    if let Err(err) = ctx.runtime.apply(updates).await {
        tracing::warn!(
            ingress = %name,
            namespace = %namespace,
            error = %err,
            "runtime rejected Ingress; keeping its last valid state"
        );
        return Ok(Action::await_change());
    }

    applied.insert(
        key,
        Applied {
            source,
            certificates: certificate_ids,
        },
    );

    Ok(Action::await_change())
}

/// Removes everything KSBH published for one Ingress. Called on delete, on a
/// class change, and by the periodic sweep for Ingresses that disappeared.
pub(super) async fn remove_ingress(ctx: &Context, key: &ObjectKey) -> Result<(), ReconcileError> {
    let mut applied = ctx.applied.lock().await;

    let Some(previous) = applied.get(key) else {
        return Ok(());
    };

    let mut updates = vec![RuntimeUpdate::RemoveSource(previous.source.clone())];
    updates.extend(
        previous
            .certificates
            .iter()
            .cloned()
            .map(RuntimeUpdate::RemoveCertificate),
    );

    ctx.runtime.apply(updates).await?;
    applied.remove(key);

    Ok(())
}
