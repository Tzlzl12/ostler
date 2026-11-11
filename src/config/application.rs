//! Apply runtime choices to the existing Kernel; configuration does not own execution.

use std::collections::BTreeMap;

use super::RuntimeConfig;
use crate::{
    EnabledPlugins, Kernel, ManagementError, Operation,
    profiler::{ProfileContext, ProfilePhase},
};

impl Kernel {
    /// Apply runtime choices to this existing owner and submit, but do not drive.
    ///
    /// Explicit parameter changes require a new Kernel and fail before package IO.
    /// Omitted parameters keep this Kernel's values. Registrations can partially
    /// succeed; a load report is returned on failure and no activation is submitted.
    /// The same directory reuses its registered snapshot, never hot-reloads it.
    pub fn configure(
        &mut self, config: RuntimeConfig,
    ) -> Result<Operation<EnabledPlugins>, ManagementError> {
        self.configure_profiled(config, &self.shared.profile.clone())
    }

    pub(crate) fn configure_profiled(
        &mut self, config: RuntimeConfig, profile: &ProfileContext,
    ) -> Result<Operation<EnabledPlugins>, ManagementError> {
        profile.observe(ProfilePhase::Configure, |context| {
            config.validate()?;
            let effective =
                config.resolve_limits_with(&self.shared.limits, self.shared.allowance.as_ref())?;
            if effective != self.shared.limits {
                return Err(ManagementError::RequiresNewKernel);
            }
            let loaded = self.load_configuration_packages(&config.packages, context);
            if !loaded.is_success() {
                return Err(ManagementError::PackageLoadingFailed(Box::new(loaded)));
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
            let request = config.assembly_request(self)?;
            self.enqueue_assembly_profiled(request, context)
        })
    }
}
