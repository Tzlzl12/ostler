//! A small capability host for independently compiled WebAssembly components.
//!
//! [`Engine::inspect`] reads an Astra component's embedded contract and digest.
//! [`Engine::compile`] validates and prelinks that same binary synchronously.
//! Cloning a [`Component`] shares its compiled code and admission charge.
//! [`Engine::runtime`] creates a domain and its host-driven [`Driver`].
//! [`Engine::run`] drives both the domain and a business future through shutdown.
//! These APIs use kernel:plugin@0.2.0. The existing [`Kernel`] runtime still
//! consumes the earlier plugin format during migration.
//!
//! In that runtime, install registers an artifact and activation starts instances.
//! The embedding application owns execution: enqueue operations, then drive the
//! kernel or integrate `Kernel::poll` into its own loop. There are no hidden
//! threads, WASI permissions, or runtime-specific executors. Kernel is the sole
//! runtime owner; directory registration and TOML input adaptation are optional.
//!
//! Business identity and exact versions live in manifests. WIT describes only
//! the fixed transport; the host does not decode unknown business payloads.

#[cfg(feature = "assembly")]
#[path = "assembly_astra/mod.rs"]
pub mod assembly;
#[cfg(feature = "client-generation")]
mod client_generation;
mod component;
mod config;
mod engine;
mod error;
mod kernel;
#[path = "assembly/mod.rs"]
mod kernel_assembly;
mod limits;
mod manifest;
mod observation;
mod operation;
mod package;
mod policy;
mod profiler;
pub mod runtime;
pub use runtime::{Driver, Instance, Runtime};

#[cfg(feature = "client-generation")]
pub use client_generation::{ClientGenerationError, generate_guest_client, generate_host_client};
pub use config::{KernelBuilder, RuntimeConfig, RuntimeInstance};
pub use engine::{
    CompilationLimits, CompileError, Component, ComponentInfo, Engine, EngineConfig, EngineError,
    InspectError,
};
pub use error::{
    ActivationInstance, ActivationSite, CleanupFailure, Error, FaultKind, ManagementError, Result,
};
pub use kernel::{
    ArtifactCompiler, ArtifactId, CapabilityHandle, CompiledArtifact, HostClient, HostProvider,
    InstanceId, InstanceSnapshot, Kernel, Phase, Termination,
};
pub use kernel_assembly::{
    AssemblyError, AssemblyPlan, AssemblyRequest, BindingReason, EnabledPlugins, InstanceCandidate,
    InstanceStopResult, PlannedInstance, PluginSource, ProviderAmbiguity, ProviderCandidate,
    ProviderChoice, ResolvedBinding, StopReport,
};
pub use limits::{LimitAllowance, LimitOverrides, Limits};
pub use manifest::{
    BindingTarget, CapabilityDecl, CommandDecl, Dependency, InstanceSpec, Manifest,
    ProvidedCapability,
};
pub use operation::{CancelResult, Operation};
pub use ostler_contract::{
    CapabilityId, ContractError, ContractLimits, ExportDecl, Import, ImportDecl, MatchError,
    MethodSet, PluginContract, PluginDescriptor, PluginMetadata, Requirement,
};
pub use package::{
    CollectionError, CollectionLimits, PackageId, PackageInfo, PackageLoadFailure,
    PackageLoadReport, PackageRef, PluginCollection, build_collection_index, read_package_manifest,
};
#[cfg(feature = "packaging")]
pub use package::{PackagedPlugin, PackagingError, PluginPackager};
pub use policy::BehaviorPolicy;
pub use profiler::{
    ProfileBinding, ProfileOptions, ProfileOutcome, ProfilePhase, ProfileProvider, ProfileRecord,
    ProfileSnapshot, Profiler,
};

#[cfg(feature = "compiled-policy")]
#[doc(hidden)]
pub use kernel_policy_macros::__behavior_policy;

/// Read and validate a host policy TOML file during compilation.
///
/// Available with the default `compiled-policy` feature.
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
#[cfg(feature = "compiled-policy")]
#[macro_export]
macro_rules! behavior_policy {
    ($source:literal $(,)?) => {
        $crate::__behavior_policy!($crate::BehaviorPolicy, $source)
    };
}

#[cfg(test)]
#[path = "../tests/astra_sdk/build.rs"]
pub(crate) mod astra_sdk_build;
