//! One-shot preparation. Guest work stays in the returned Kernel, not a builder future.

use std::path::PathBuf;

use super::RuntimeConfig;
use crate::{
    BehaviorPolicy, EnabledPlugins, Kernel, LimitAllowance, Limits, ManagementError, Operation,
    observation::ObservationContext,
    profiler::{ProfilePhase, Profiler},
};

#[derive(Debug)]
enum Source {
    File(PathBuf),
    Value(RuntimeConfig),
}

/// Optional initialization convenience, never an additional runtime owner.
///
/// Default denies behavior and uses library parameter defaults without an extra
/// override policy. Grant behavior explicitly; supply either a file or a value.
/// Preparation performs synchronous bounded file IO and component compilation.
/// It only submits guest work: the returned Kernel must still be driven.
#[derive(Debug, Default)]
pub struct KernelBuilder {
    source: Option<Source>,
    conflicting_sources: bool,
    policy: BehaviorPolicy,
    limits: Limits,
    allowance: Option<LimitAllowance>,
    profiler: Option<Profiler>,
}

impl KernelBuilder {
    /// Capture lifecycle wall times, including preparation failures.
    /// Keep a clone in the host to inspect records after an error or Kernel drop.
    pub fn profiler(mut self, profiler: Profiler) -> Self {
        self.profiler = Some(profiler);
        self
    }

    pub fn policy(mut self, policy: BehaviorPolicy) -> Self {
        self.policy = policy;
        self
    }

    pub fn config_file(mut self, path: impl Into<PathBuf>) -> Self {
        self.set_source(Source::File(path.into()));
        self
    }

    /// Accept host-native configuration without any configuration-file IO.
    /// Relative collection index paths use the preparation-time working directory;
    /// hosts embedding their own file should supply already resolved paths.
    pub fn config(mut self, config: RuntimeConfig) -> Self {
        self.set_source(Source::Value(config));
        self
    }

    /// Optional trusted baseline; ordinary hosts need not repeat library defaults.
    pub fn limits(mut self, limits: Limits) -> Self {
        self.limits = limits;
        self
    }

    /// Optional restrictions on explicit parameter requests, not execution limits.
    pub fn limit_allowance(mut self, allowance: LimitAllowance) -> Self {
        self.allowance = Some(allowance);
        self
    }

    /// Create the sole runtime owner and submit a cancellable activation operation.
    /// No guest code executes until that Kernel is polled. A preparation error
    /// drops the temporary Kernel; IDs in a load-failure report then have no owner.
    pub fn prepare(self) -> Result<(Kernel, Operation<EnabledPlugins>), ManagementError> {
        let profile = self
            .profiler
            .as_ref()
            .map(Profiler::session)
            .unwrap_or_default();
        let profile = ObservationContext::capture(profile);
        profile.observe(ProfilePhase::Prepare, |context| {
            self.prepare_profiled(context)
        })
    }

    fn prepare_profiled(
        self, profile: &ObservationContext,
    ) -> Result<(Kernel, Operation<EnabledPlugins>), ManagementError> {
        if self.conflicting_sources {
            return Err(ManagementError::InvalidConfig(
                "provide one configuration source, not multiple sources".into(),
            ));
        }
        let policy = self.policy.freeze()?;
        let config = match self.source {
            Some(Source::File(path)) => {
                policy.check_config_read()?;
                RuntimeConfig::read_profiled(path, profile)?
            }
            Some(Source::Value(config)) => config,
            None => RuntimeConfig::default(),
        };
        let limits = profile.measure(ProfilePhase::ConfigurationValidate, || {
            config.validate()?;
            config.resolve_limits_with(&self.limits, self.allowance.as_ref())
        })?;
        let mut kernel = Kernel::construct(limits, policy, self.allowance, profile.clone())?;
        let kernel_id = kernel.shared.state().kernel;
        let context = profile.clone().with_kernel(kernel_id);
        let operation = kernel.configure_profiled(config, &context)?;
        Ok((kernel, operation))
    }

    fn set_source(&mut self, source: Source) {
        if self.source.is_some() {
            self.conflicting_sources = true;
        } else {
            self.source = Some(source);
        }
    }
}
