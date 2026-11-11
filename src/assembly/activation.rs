//! Activation receipts and dependency-ordered batch shutdown for assembly requests.

use std::collections::BTreeMap;

use crate::{
    AssemblyRequest, InstanceId, Kernel, ManagementError, Operation,
    profiler::{ProfileContext, ProfilePhase},
};

/// Receipt for one successful activation, not a second owner of guest resources.
/// Dropping it does not stop anything. IDs remain scoped to their original Kernel.
#[derive(Debug)]
#[must_use = "explicitly stop new instances when finished"]
pub struct EnabledPlugins {
    pub(crate) instances: BTreeMap<String, InstanceId>,
    pub(crate) stop_order: Vec<(String, InstanceId)>,
    pub(crate) reused: Vec<InstanceId>,
}

impl EnabledPlugins {
    pub fn instances(&self) -> &BTreeMap<String, InstanceId> {
        &self.instances
    }

    pub fn instance(&self, name: &str) -> Option<InstanceId> {
        self.instances.get(name).copied()
    }

    pub fn reused(&self) -> &[InstanceId] {
        &self.reused
    }
}

#[derive(Debug)]
pub struct InstanceStopResult {
    pub name: String,
    pub instance: InstanceId,
    pub result: crate::Result<()>,
}

/// Per-attempt outcomes in reverse initialization order; no implicit cascading.
#[derive(Debug)]
#[must_use = "inspect partial stop failures; a provider may still be running"]
pub struct StopReport {
    pub results: Vec<InstanceStopResult>,
}

impl StopReport {
    pub fn is_success(&self) -> bool {
        self.results.iter().all(|entry| entry.result.is_ok())
    }
}

impl Kernel {
    fn enqueue_assembly(
        &mut self, request: AssemblyRequest,
    ) -> Result<Operation<EnabledPlugins>, ManagementError> {
        self.enqueue_assembly_profiled(request, &self.shared.profile.clone())
    }

    pub(crate) fn enqueue_assembly_profiled(
        &mut self, request: AssemblyRequest, profile: &ProfileContext,
    ) -> Result<Operation<EnabledPlugins>, ManagementError> {
        profile.observe(ProfilePhase::EnableSubmit, |context| {
            let plan = self.assemble_profiled(request, context)?;
            let names: Vec<_> = plan.starts().iter().map(|spec| spec.name.clone()).collect();
            let order = plan.initialization_order().to_vec();
            let reused = plan.reused().to_vec();
            Ok(self.enqueue_activation(
                plan.into_specs(),
                move |ids| {
                    let instances: BTreeMap<_, _> = names.into_iter().zip(ids).collect();
                    let stop_order = order
                        .into_iter()
                        .rev()
                        .map(|name| {
                            let id = instances[&name];
                            (name, id)
                        })
                        .collect();
                    EnabledPlugins {
                        instances,
                        stop_order,
                        reused,
                    }
                },
                context,
            )?)
        })
    }

    /// Assemble and activate an authorized request, driving on this future's polls.
    /// This also progresses other queued work; it performs no package/config IO.
    ///
    /// Dropping this future after submission does not cancel activation. Continue
    /// driving this Kernel and recover IDs through snapshots; use `assemble` plus
    /// low-level `activate` for an explicit Operation/cancellation handle.
    pub async fn enable(
        &mut self, request: AssemblyRequest,
    ) -> Result<EnabledPlugins, ManagementError> {
        let operation = self.enqueue_assembly(request)?;
        self.drive().await;
        Ok(operation.wait().await?)
    }

    /// Attempt only this receipt's new IDs, in reverse initialization order.
    /// Continue after errors and report each result. Reused providers and external
    /// consumers are never stopped. Retrying is permitted, but an evicted history
    /// record yields UnknownInstance rather than a fabricated clean termination.
    /// Dropping this future leaves a submitted stop owned by the Kernel and does
    /// not submit the remaining stops; the receipt remains usable for retry.
    pub async fn stop_batch(&mut self, enabled: &EnabledPlugins) -> StopReport {
        let mut results = Vec::new();
        for (name, instance) in &enabled.stop_order {
            let result = match self.stop(*instance) {
                Ok(operation) => {
                    self.drive().await;
                    operation.wait().await
                }
                Err(error) => Err(error),
            };
            results.push(InstanceStopResult {
                name: name.clone(),
                instance: *instance,
                result,
            });
        }
        StopReport { results }
    }
}
