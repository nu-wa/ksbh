use ::std::collections::HashMap;

use ksbh_core::{
    certs::{CertificateDefinition, CertificateId},
    runtime::{RuntimeState, RuntimeStateError, RuntimeUpdate, SourceDefinition, SourceId},
};
use tokio::sync::Mutex;

/// Namespace and name of an object. The UID is not part of the key, so a
/// recreated object replaces its predecessor's state.
pub(in crate::provider) type ObjectKey = (String, String);

/// What KSBH last published for one object.
pub(in crate::provider) struct Applied {
    pub(in crate::provider) source: SourceId,
    pub(in crate::provider) certificates: Vec<CertificateId>,
}

/// Replaces what KSBH published for one object with `source` and
/// `certificates`. On error nothing changes, so the last valid state stays.
pub(in crate::provider) async fn publish(
    runtime: &RuntimeState,
    applied: &Mutex<HashMap<ObjectKey, Applied>>,
    key: ObjectKey,
    source: SourceDefinition,
    certificates: Vec<CertificateDefinition>,
) -> Result<(), RuntimeStateError> {
    let source_id = source.id.clone();
    let certificate_ids: Vec<CertificateId> = certificates
        .iter()
        .map(|certificate| certificate.id.clone())
        .collect();

    let mut applied = applied.lock().await;
    let mut updates = Vec::new();

    if let Some(previous) = applied.get(&key) {
        if previous.source != source_id {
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

    updates.push(RuntimeUpdate::ReplaceSource(source));
    updates.extend(
        certificates
            .into_iter()
            .map(RuntimeUpdate::ReplaceCertificate),
    );

    runtime.apply(updates).await?;
    tracing::debug!(object = ?key, source = ?source_id, "published");

    applied.insert(
        key,
        Applied {
            source: source_id,
            certificates: certificate_ids,
        },
    );

    Ok(())
}

/// Removes everything KSBH published for one object.
pub(in crate::provider) async fn withdraw(
    runtime: &RuntimeState,
    applied: &Mutex<HashMap<ObjectKey, Applied>>,
    key: &ObjectKey,
) -> Result<(), RuntimeStateError> {
    let mut applied = applied.lock().await;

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

    runtime.apply(updates).await?;
    tracing::debug!(object = ?key, "withdrawn");
    applied.remove(key);

    Ok(())
}
