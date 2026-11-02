//! A small capability host for independently compiled WebAssembly components.
//!
//! Install registers a validated artifact; activation binds and starts instances.
//! The embedding application owns execution: enqueue operations, then drive the
//! kernel or integrate `Kernel::poll` into its own loop. There are no hidden
//! threads, WASI permissions, or runtime-specific executors. Kernel is the sole
//! runtime owner; directory registration and TOML input adaptation are optional.
//!
//! Business identity and exact versions live in manifests. WIT describes only
//! the fixed transport; the host does not decode unknown business payloads.

mod assembly;
mod error;
mod kernel;
mod manifest;
mod operation;
mod runtime;

pub use assembly::{AssemblyError, AssemblyPlan, AssemblyRequest, ProviderCandidate};
pub use error::{Error, FaultKind, Result};
pub use kernel::{
    ArtifactId, BehaviorPolicy, CapabilityHandle, EnabledPlugins, InstanceId, InstanceSnapshot,
    InstanceStopResult, Kernel, KernelBuilder, LimitAllowance, LimitOverrides, Limits,
    ManagementError, PackageId, PackageInfo, PackageLoadFailure, PackageLoadReport, Phase,
    RuntimeConfig, RuntimeInstance, StopReport, Termination,
};
pub use manifest::{BindingTarget, CapabilityDecl, Dependency, InstanceSpec, Manifest};
pub use operation::{CancelResult, Operation};
