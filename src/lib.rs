//! A small capability host for independently compiled WebAssembly components.
//!
//! Install registers a validated artifact; activation binds and starts instances.
//! The embedding application owns execution: enqueue operations, then drive the
//! kernel or integrate `Kernel::poll` into its own loop. There are no hidden
//! threads, WASI permissions, or runtime-specific executors. Optional
//! `PluginManager` orchestration reads only explicitly supplied directory packages.
//!
//! Business identity and exact versions live in manifests. WIT describes only
//! the fixed transport; the host does not decode unknown business payloads.

mod assembly;
mod error;
mod kernel;
mod management;
mod manifest;
mod operation;
mod runtime;

pub use assembly::{AssemblyError, AssemblyPlan, AssemblyRequest, ProviderCandidate};
pub use error::{Error, FaultKind, Result};
pub use kernel::{
    ArtifactId, CapabilityHandle, InstanceId, InstanceSnapshot, Kernel, Limits, Phase, Termination,
};
pub use management::{
    EnabledPlugins, InstanceStopResult, ManagementError, PackageId, PackageInfo,
    PackageLoadFailure, PackageLoadReport, PluginManager, RuntimeConfig, RuntimeInstance,
    StopReport,
};
pub use manifest::{BindingTarget, CapabilityDecl, Dependency, InstanceSpec, Manifest};
pub use operation::{CancelResult, Operation};
