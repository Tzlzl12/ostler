//! Apply runtime choices to the existing Kernel; configuration does not own execution.

use std::collections::BTreeMap;

use super::RuntimeConfig;
use crate::{
    CollectionLimits, EnabledPlugins, Kernel, ManagementError, Operation, PluginCollection,
    observation::ObservationContext, profiler::ProfilePhase,
};

impl Kernel {
    /// Apply runtime choices to this existing owner and submit, but do not drive.
    ///
    /// Explicit parameter changes require a new Kernel and fail before package IO.
    /// Omitted parameters keep this Kernel's values. Only selected packages are
    /// prepared; partial preparation is reported and submits no activation.
    /// Empty roots complete without reading collection indexes or components.
    /// Index IO requires its supplied parent directory to be authorized; request
    /// conversion also checks the snapshot's canonical index directory. A grant
    /// for either index directory never recursively authorizes child packages.
    pub fn configure(
        &mut self, config: RuntimeConfig,
    ) -> Result<Operation<EnabledPlugins>, ManagementError> {
        self.configure_profiled(config, &self.profile_context())
    }

    pub(crate) fn configure_profiled(
        &mut self, config: RuntimeConfig, profile: &ObservationContext,
    ) -> Result<Operation<EnabledPlugins>, ManagementError> {
        profile.observe(ProfilePhase::Configure, |context| {
            config.validate()?;
            let effective =
                config.resolve_limits_with(&self.shared.limits, self.shared.allowance.as_ref())?;
            if effective != self.shared.limits {
                return Err(ManagementError::RequiresNewKernel);
            }
            if config.roots.is_empty() {
                return Ok(self.enqueue_activation(
                    Vec::new(),
                    |_| EnabledPlugins {
                        instances: BTreeMap::new(),
                        stop_order: Vec::new(),
                        reused: Vec::new(),
                    },
                    context,
                )?);
            }
            let collection_limits = CollectionLimits::default();
            let collections = config
                .collections
                .iter()
                .map(|index| {
                    let absolute =
                        std::path::absolute(index).map_err(|source| ManagementError::Io {
                            path: index.clone(),
                            source,
                        })?;
                    let directory = absolute.parent().ok_or_else(|| {
                        ManagementError::InvalidConfig(format!(
                            "collection index path has no parent directory: {}",
                            absolute.display()
                        ))
                    })?;
                    self.authorize_package_directory(directory)?;
                    Ok(PluginCollection::read(&absolute, &collection_limits)?)
                })
                .collect::<Result<Vec<_>, ManagementError>>()?;
            let request = config.assembly_request(self, &collections)?;
            self.enqueue_assembly_profiled(request, context)
        })
    }
}
