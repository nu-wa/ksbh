use ksbh_modules_abi::prelude::KSBHModuleStage;

pub struct ModuleMetric {
    pub(super) name: ksbh_types::KsbhStr,
    pub(super) exec_time: f64,
    pub(super) global: bool,
    pub(super) module_replied: bool,
    pub(super) stage: KSBHModuleStage,
}

impl Clone for ModuleMetric {
    fn clone(&self) -> Self {
        Self {
            name: self.name.clone(),
            exec_time: self.exec_time,
            global: self.global,
            module_replied: self.module_replied,
            stage: self.stage,
        }
    }
}

impl ModuleMetric {
    pub fn new(
        name: &str,
        exec_time: f64,
        global: bool,
        module_replied: bool,
        stage: KSBHModuleStage,
    ) -> Self {
        Self {
            name: ksbh_types::KsbhStr::from(name),
            exec_time,
            global,
            module_replied,
            stage,
        }
    }

    /// Whether the module in this metric terminated the chain with a response.
    pub fn module_replied(&self) -> bool {
        self.module_replied
    }

    /// Whether this metric corresponds to a global module.
    pub fn global(&self) -> bool {
        self.global
    }

    /// The pipeline stage at which this metric was recorded.
    pub fn stage(&self) -> KSBHModuleStage {
        self.stage
    }
}

/// Stable lowercase label for use as a Prometheus label value.
pub fn stage_label(stage: KSBHModuleStage) -> &'static str {
    match stage {
        KSBHModuleStage::BeforeRouting => "before_routing",
        KSBHModuleStage::Request => "request",
        KSBHModuleStage::ResponseHeaders => "response_headers",
        KSBHModuleStage::Logging => "logging",
    }
}

impl ::std::fmt::Debug for ModuleMetric {
    fn fmt(&self, f: &mut ::std::fmt::Formatter<'_>) -> ::std::fmt::Result {
        write!(
            f,
            "Module<{}>: global: {}, module_replied: {}, stage: {}, time: {:.2}",
            self.name,
            self.global,
            self.module_replied,
            stage_label(self.stage),
            self.exec_time * 1000.0f64,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ksbh_modules_abi::prelude::KSBHModuleStage;

    #[test]
    fn stage_label_round_trip() {
        assert_eq!(
            stage_label(KSBHModuleStage::BeforeRouting),
            "before_routing"
        );
        assert_eq!(stage_label(KSBHModuleStage::Request), "request");
        assert_eq!(
            stage_label(KSBHModuleStage::ResponseHeaders),
            "response_headers"
        );
        assert_eq!(stage_label(KSBHModuleStage::Logging), "logging");
    }

    #[test]
    fn module_metric_carries_stage() {
        let m = ModuleMetric::new("oidc", 0.005, false, true, KSBHModuleStage::Request);
        assert_eq!(m.stage, KSBHModuleStage::Request);
        assert!(m.module_replied);
        assert!(!m.global);
    }
}
