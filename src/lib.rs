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
#[cfg(feature = "packaging")]
mod packaging;
mod runtime;

pub use assembly::{AssemblyError, AssemblyPlan, AssemblyRequest, ProviderCandidate};
pub use error::{Error, FaultKind, Result};
pub use kernel::{
    ArtifactId, BehaviorPolicy, CapabilityHandle, EnabledPlugins, InstanceId, InstanceSnapshot,
    InstanceStopResult, Kernel, KernelBuilder, LimitAllowance, LimitOverrides, Limits,
    ManagementError, PackageId, PackageInfo, PackageLoadFailure, PackageLoadReport, Phase,
    ProfileBinding, ProfileOptions, ProfileOutcome, ProfilePhase, ProfileProvider, ProfileRecord,
    ProfileSnapshot, Profiler, RuntimeConfig, RuntimeInstance, StopReport, Termination,
    read_package_manifest,
};
pub use manifest::{
    BindingTarget, CapabilityDecl, CommandDecl, Dependency, InstanceSpec, Manifest,
    ProvidedCapability,
};
pub use operation::{CancelResult, Operation};
#[cfg(feature = "packaging")]
pub use packaging::{PackagedPlugin, PackagingError, PluginPackager};

#[doc(hidden)]
pub use kernel_policy_macros::__behavior_policy;

/// Read and validate a host policy TOML file during compilation.
///
/// Takes a string literal, relative to the calling package's manifest directory
/// (not its source directory), or an absolute source path. No host build.rs is
/// needed. Changes to the source trigger recompilation; an already built binary
/// never reads that source at runtime.
///
/// Fields: `config_read`, `dependency_start`, `existing_instances` are booleans;
/// `package_loading` is a boolean or a list of directory strings. Missing grants
/// default to denial. Unknown fields, invalid types and empty directories are
/// compilation errors. Relative directory grants are preserved until Kernel
/// construction, exactly like `BehaviorPolicy::allow_package_directory`.
/// The source must be a regular UTF-8 file of at most 64 KiB. Host build inputs
/// must remain stable while compiling; this does not provide atomic reads
/// against concurrent replacement or make directory grants a filesystem sandbox.
///
/// Returns a normally constructed `BehaviorPolicy`, not a const value. Existing
/// `allow_*` calls may append grants; they do not narrow a prior grant. Specific
/// instance IDs still require the host's runtime `Kernel::grant_existing` call.
/// See `examples/host-policy.toml` and `examples/interaction.rs` for a full use.
#[macro_export]
macro_rules! behavior_policy {
    ($source:literal $(,)?) => {
        $crate::__behavior_policy!($crate::BehaviorPolicy, $source)
    };
}
