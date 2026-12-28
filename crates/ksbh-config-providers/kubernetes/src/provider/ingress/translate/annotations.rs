use ::std::collections::BTreeMap;

use ksbh_core::{
    constants,
    routing::{ModuleSelection, UpstreamTls},
};

use super::TranslateError;

pub(super) struct Annotations {
    pub(super) modules: ModuleSelection,
    pub(super) upstream_tls: Option<UpstreamTls>,
}

/// Reads the KSBH annotations on an Ingress. A malformed value is an error and
/// the Ingress keeps its last valid state.
pub(super) fn parse(annotations: &BTreeMap<String, String>) -> Result<Annotations, TranslateError> {
    let enabled = module_list(annotations, constants::KSBH_ANNOTATION_MODULES)?;
    let mut disabled = module_list(annotations, constants::KSBH_ANNOTATION_EXCLUDED_MODULES)?;

    // Explicit selection wins over exclusion.
    disabled.retain(|module| !enabled.contains(module));

    let tls_enabled =
        parse_bool(annotations, constants::KSBH_ANNOTATION_UPSTREAM_TLS)?.unwrap_or(false);

    let upstream_tls = if tls_enabled {
        let verify_certificate = parse_bool(
            annotations,
            constants::KSBH_ANNOTATION_UPSTREAM_TLS_VERIFY_CERTIFICATE,
        )?
        .unwrap_or(true);

        Some(UpstreamTls {
            sni: annotations
                .get(constants::KSBH_ANNOTATION_UPSTREAM_TLS_SNI)
                .map(|value| value.trim().to_string()),
            verify_certificate,
            alternative_name: annotations
                .get(constants::KSBH_ANNOTATION_UPSTREAM_TLS_ALTERNATIVE_NAME)
                .map(|value| value.trim().to_string()),
            ca: None,
            subject_alt_names: Vec::new(),
        })
    } else {
        let ignored_options = [
            constants::KSBH_ANNOTATION_UPSTREAM_TLS_SNI,
            constants::KSBH_ANNOTATION_UPSTREAM_TLS_VERIFY_CERTIFICATE,
            constants::KSBH_ANNOTATION_UPSTREAM_TLS_ALTERNATIVE_NAME,
        ];

        if ignored_options
            .iter()
            .any(|key| annotations.contains_key(*key))
        {
            tracing::warn!("upstream TLS options ignored because upstream TLS is disabled");
        }

        None
    };

    Ok(Annotations {
        modules: ModuleSelection { enabled, disabled },
        upstream_tls,
    })
}

fn module_list(
    annotations: &BTreeMap<String, String>,
    annotation: &'static str,
) -> Result<Vec<String>, TranslateError> {
    let Some(value) = annotations.get(annotation) else {
        return Ok(Vec::new());
    };

    let mut modules = Vec::new();

    for item in value.split(',') {
        let name = item.trim();

        if name.is_empty() {
            return Err(TranslateError::EmptyModuleName { annotation });
        }

        modules.push(name.to_string());
    }

    Ok(modules)
}

fn parse_bool(
    annotations: &BTreeMap<String, String>,
    annotation: &'static str,
) -> Result<Option<bool>, TranslateError> {
    let Some(value) = annotations.get(annotation) else {
        return Ok(None);
    };

    match value.trim().to_ascii_lowercase().as_str() {
        "true" => Ok(Some(true)),
        "false" => Ok(Some(false)),
        _ => Err(TranslateError::InvalidBoolean {
            annotation,
            value: value.clone(),
        }),
    }
}
