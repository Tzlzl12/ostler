//! Host-driven Astra domains. Only Runtime retains external control. Instance
//! handles are addresses and immutable descriptions, never leases on a Store.
mod admission;
mod batch;
mod driver;
pub(crate) mod graph;
#[cfg(feature = "assembly")]
pub(crate) use {admission::UNIT, batch::descriptor_weight};
mod event;
mod limits;
mod native;
mod observation;
mod outcome;
mod port;
mod provide;

use crate::{CapabilityId, Component, ComponentInfo, Engine, PluginContract, PluginDescriptor};
use admission::command_weight;
use driver::Command;
use port::{Port, Ticket};
use std::{sync::Arc, time::Duration};

pub use batch::{
    ActivationBatch, BatchKey, BindingTarget, InstanceBuilder, InstanceGroup, InstanceSpec, Label,
};
pub use driver::Driver;
pub use event::*;
pub use limits::*;
pub use native::{
    Caller, HostProvider, ProviderFuture, ProviderRequest, ProviderResult, ProviderSpec,
    StopContext,
};
pub use observation::*;
pub use outcome::*;
pub use port::Runtime;
pub use provide::ProvideError;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct RuntimeId(u64);

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct InstanceId(RuntimeId, u64);
impl InstanceId {
    pub fn runtime_id(self) -> RuntimeId {
        self.0
    }
}

#[derive(Clone, Debug)]
pub enum InstanceSource {
    Wasm(ComponentInfo),
    Native(PluginDescriptor),
}
impl InstanceSource {
    pub fn descriptor(&self) -> &PluginDescriptor {
        match self {
            Self::Wasm(info) => info.descriptor(),
            Self::Native(descriptor) => descriptor,
        }
    }
}

#[derive(Debug)]
pub struct InstanceInfo {
    id: InstanceId,
    label: Option<Label>,
    source: InstanceSource,
}
impl InstanceInfo {
    pub fn id(&self) -> InstanceId {
        self.id
    }
    pub fn label(&self) -> Option<&Label> {
        self.label.as_ref()
    }
    pub fn contract(&self) -> &PluginContract {
        self.source.descriptor().contract()
    }
    pub fn source(&self) -> &InstanceSource {
        &self.source
    }
}

#[derive(Clone)]
pub struct Instance {
    port: Arc<Port>,
    info: Arc<InstanceInfo>,
}
impl std::fmt::Debug for Instance {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Instance")
            .field("id", &self.id())
            .field("label", &self.info.label)
            .finish()
    }
}

#[derive(Clone, Copy, Debug)]
pub struct CallOptions {
    pub timeout: Duration,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InstanceStatus {
    Starting,
    Ready,
    Running,
    Draining,
    Stopping,
}

#[derive(Clone, Debug)]
pub struct InstanceSnapshot {
    pub info: Arc<InstanceInfo>,
    pub status: InstanceStatus,
    pub bindings: Box<[(Box<str>, InstanceId)]>,
    pub execution: ExecutionSummary,
}
#[derive(Clone, Debug)]
pub struct RuntimeSnapshot {
    pub id: RuntimeId,
    pub captured_at: std::time::Instant,
    pub event_watermark: Option<u64>,
    pub usage: UsageSnapshot,
    pub instances: Box<[InstanceSnapshot]>,
}

struct Call {
    capability: CapabilityId,
    method: Box<str>,
    payload: Box<[u8]>,
}

impl Instance {
    pub fn id(&self) -> InstanceId {
        self.info.id
    }
    pub fn info(&self) -> &InstanceInfo {
        &self.info
    }
    pub fn contract(&self) -> &PluginContract {
        self.info.contract()
    }
    pub async fn status(&self) -> Result<InstanceStatus, QueryError> {
        self.port
            .request(
                command_weight(1, &[])?,
                false,
                self.port.management_wait(),
                |t| Command::Status(self.id(), t),
            )
            .await
    }
    pub async fn stop(&self) -> Result<StopReport, StopError> {
        self.port.stop_many(&[self.id()]).await
    }
    pub async fn call(
        &self, capability: &CapabilityId, method: &str, payload: Vec<u8>,
    ) -> Result<Vec<u8>, CallError> {
        self.call_with(
            capability,
            method,
            payload,
            CallOptions {
                timeout: self.port.config.limits.calls.default_call_timeout,
            },
        )
        .await
    }
    pub async fn call_with(
        &self, capability: &CapabilityId, method: &str, payload: Vec<u8>, options: CallOptions,
    ) -> Result<Vec<u8>, CallError> {
        self.port.check_access()?;
        let limits = &self.port.config.limits.calls;
        if options.timeout.is_zero() {
            return Err(Rejection::DeadlineExceeded.into());
        }
        if options.timeout > limits.max_call_timeout {
            return Err(Rejection::InvalidTimeout.into());
        }
        if payload.len() > limits.max_payload_bytes {
            return Err(Rejection::PayloadTooLarge(
                LimitResource::InputBytes.violation(limits.max_payload_bytes, payload.len()),
            )
            .into());
        }
        let Some(methods) = self.contract().export(capability) else {
            return Err(Rejection::UnknownCapability.into());
        };
        if !methods.contains(method) {
            return Err(Rejection::UnknownMethod.into());
        }
        let bytes = command_weight(
            1,
            &[
                capability.name().len(),
                capability.version().to_string().len(),
                method.len(),
                payload.len(),
            ],
        )?;
        self.port
            .request(bytes, true, options.timeout, |t| {
                Command::Call(
                    self.id(),
                    Call {
                        capability: capability.clone(),
                        method: method.into(),
                        payload: payload.into_boxed_slice(),
                    },
                    t,
                )
            })
            .await
    }
}

impl Port {
    fn management_wait(&self) -> Duration {
        self.config.limits.lifecycle.default_management_wait
    }
    async fn stop_many(&self, ids: &[InstanceId]) -> Result<StopReport, StopError> {
        self.check_access()?;
        LimitResource::StopTargets
            .check_spec(self.config.limits.instances.max_instances, ids.len())?;
        if ids.is_empty() {
            return Err(Rejection::InvalidBatch.into());
        }
        let bytes = command_weight(ids.len(), &[])?;
        self.request(bytes, false, self.management_wait(), |t| {
            Command::Stop(ids.into(), t)
        })
        .await
    }
}
impl Runtime {
    pub async fn instance(&self, id: InstanceId) -> Result<Instance, QueryError> {
        let info = self
            .port
            .request(
                command_weight(1, &[])?,
                false,
                self.port.management_wait(),
                |t| Command::Lookup(id, t),
            )
            .await?;
        Ok(Instance {
            port: self.port.clone(),
            info,
        })
    }
    pub async fn stop_many(&self, ids: &[InstanceId]) -> Result<StopReport, StopError> {
        self.port.stop_many(ids).await
    }
    pub async fn snapshot(&self) -> Result<RuntimeSnapshot, QueryError> {
        self.port
            .request(
                command_weight(0, &[])?,
                false,
                self.port.management_wait(),
                Command::Snapshot,
            )
            .await
    }
}
