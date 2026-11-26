//! Activation receipts and dependency-ordered batch shutdown for assembly requests.

use std::collections::BTreeMap;

use super::{AssemblyError, AssemblyPlan, PluginSource};
use crate::{
    ArtifactId, AssemblyRequest, InstanceId, InstanceSpec, Kernel, ManagementError, Manifest,
    Operation, PackageLoadFailure, PackageLoadReport, observation::ObservationContext,
    profiler::ProfilePhase,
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
        self.enqueue_assembly_profiled(request, &self.profile_context())
    }

    pub(crate) fn enqueue_assembly_profiled(
        &mut self, request: AssemblyRequest, profile: &ObservationContext,
    ) -> Result<Operation<EnabledPlugins>, ManagementError> {
        profile.observe(ProfilePhase::EnableSubmit, |context| {
            let plan = self.assemble_profiled(request, context)?;
            self.prepare_activation_profiled(plan, context)
        })
    }

    /// Prepare only the frozen plan's selected packages, then enqueue guest activation.
    ///
    /// Package IO and compilation finish synchronously before this returns. A failed
    /// preparation never queues activation; successful registrations remain available.
    /// Cancelling the returned operation cancels queued guests, not compiled packages.
    pub fn prepare_activation(
        &mut self, plan: AssemblyPlan,
    ) -> Result<Operation<EnabledPlugins>, ManagementError> {
        self.prepare_activation_profiled(plan, &self.profile_context())
    }

    pub(crate) fn prepare_activation_profiled(
        &mut self, plan: AssemblyPlan, profile: &ObservationContext,
    ) -> Result<Operation<EnabledPlugins>, ManagementError> {
        self.validate_frozen_plan(&plan)?;
        let mut report = PackageLoadReport::default();
        let mut artifacts = Vec::with_capacity(plan.starts.len());
        // A source includes its exact request directory and declaration, not just
        // package identity. Distinct sources must each pass authorization/verification.
        let mut prepared: BTreeMap<_, Vec<(&Manifest, Option<ArtifactId>)>> = BTreeMap::new();
        for candidate in &plan.starts {
            let PluginSource::Package(package) = &candidate.source else {
                let PluginSource::Artifact(artifact) = &candidate.source else {
                    unreachable!()
                };
                artifacts.push(Some(*artifact));
                continue;
            };
            let key = (package.directory(), package.digest(), package.local_identity());
            let bucket = prepared.entry(key).or_default();
            if let Some((_, artifact)) = bucket
                .iter()
                .find(|(manifest, _)| *manifest == package.manifest())
            {
                artifacts.push(*artifact);
                continue;
            }
            let artifact = match self.prepare_package(package, profile) {
                Ok((info, newly_registered)) => {
                    let artifact = info.artifact();
                    if newly_registered {
                        report.registered.push(info);
                    } else {
                        report.reused.push(info);
                    }
                    Some(artifact)
                }
                Err(error) => {
                    report.failures.push(PackageLoadFailure {
                        directory: package.directory().to_owned(),
                        error,
                    });
                    None
                }
            };
            bucket.push((package.manifest(), artifact));
            artifacts.push(artifact);
        }
        drop(prepared);
        if !report.is_success() {
            return Err(ManagementError::PackageLoadingFailed(Box::new(report)));
        }
        let submitted: Result<Operation<EnabledPlugins>, ManagementError> = (|| {
            // Recheck state and grants after synchronous loading, before submitting
            // anything. Lifecycle activation repeats graph checks under its lock.
            self.validate_frozen_plan(&plan)?;
            let names: Vec<_> = plan.starts.iter().map(|spec| spec.name.clone()).collect();
            let specs: Vec<_> = plan
                .starts
                .into_iter()
                .zip(artifacts)
                .map(|(candidate, artifact)| InstanceSpec {
                    name: candidate.name,
                    artifact: artifact.expect("successful package preparation"),
                    bindings: candidate.bindings.into_iter()
                        .map(|(alias, binding)| (alias, binding.target))
                        .collect(),
                })
                .collect();
            self.validate_activation(&specs)?;
            Ok(self.enqueue_activation(
                specs,
                move |ids| {
                    let instances: BTreeMap<_, _> = names.into_iter().zip(ids).collect();
                    let stop_order = plan
                        .initialization_order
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
                        reused: plan.reused,
                    }
                },
                profile,
            )?)
        })();
        submitted.map_err(|cause| {
            if report.registered.is_empty() && report.reused.is_empty() {
                cause
            } else {
                ManagementError::PreparationFailed {
                    cause: Box::new(cause),
                    report: Box::new(report),
                }
            }
        })
    }

    fn validate_frozen_plan(&self, plan: &AssemblyPlan) -> Result<(), ManagementError> {
        if plan.kernel != self.shared.state().kernel {
            return Err(AssemblyError::ForeignKernel.into());
        }
        for name in &plan.dependency_starts {
            self.authorize_dependency_start(name)?;
        }
        self.validate_candidates(&plan.starts)?;
        Ok(())
    }

    /// Assemble, prepare selected package sources, then drive queued activation.
    /// This also progresses other queued work.
    ///
    /// Dropping this future after submission does not cancel activation. Continue
    /// driving this Kernel and recover IDs through snapshots; use `assemble` plus
    /// `prepare_activation` for an explicit Operation/cancellation handle.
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
