//! Optional static assembly for Astra. No discovery, compilation or Runtime access.
//! Inspect the fixed edges before submission. The Driver independently checks
//! the actual environment, live identities, contracts and available capacity.
//!
//! Enable the `assembly` feature. Use [resolve] on inspected components to
//! choose what to compile. Re-read selected sources, compare their full
//! [ComponentInfo], then call [AssemblyPlan::materialize] with the compiled
//! objects. Use [resolve_compiled] if the host already owns every component.
//! Both return paths lead to [ActivationBatch::members] for review before
//! [Runtime::start_batch](crate::runtime::Runtime::start_batch).
//!
//! Only the host chooses which snapshots may participate. Any Existing input
//! fixes the expected domain even if no edge selects it. A stale provider
//! causes activation to fail without retrying the search.
mod budget;
mod materialize;
mod resolve;

use crate::runtime::{
    ActivationBatch, BatchKey, BindingTarget, CycleEdge, InstanceSnapshot, Label, RuntimeId, UNIT,
};
use crate::{CapabilityId, Component, ComponentInfo, MatchError};
use budget::Budget;
pub use budget::PlanningLimits;
pub use materialize::resolve_compiled;
pub use resolve::resolve;

pub type ContentDigest = [u8; 32];
pub type MaterializeError = AssemblyError;
pub type ImportAlias = Box<str>;

/// Directives are per import alias. Required imports default to Auto and
/// optional imports to Unbound. Explicit targets are never substituted.
#[derive(Clone, Debug)]
pub enum BindingDirective {
    Bind(BindingTarget),
    /// Require uniqueness across all compatible new and existing instances.
    Auto,
    /// Valid only for optional imports.
    Unbound,
}

#[derive(Clone, Debug)]
pub struct Candidate {
    pub key: BatchKey,
    pub label: Option<Label>,
    pub info: ComponentInfo,
    pub directives: Vec<(ImportAlias, BindingDirective)>,
}

#[derive(Clone, Debug)]
pub struct CompiledCandidate<'a> {
    pub key: BatchKey,
    pub label: Option<Label>,
    pub component: &'a Component,
    pub directives: Vec<(ImportAlias, BindingDirective)>,
}

#[derive(Clone, Debug)]
pub struct AssemblyRequest {
    pub candidates: Vec<Candidate>,
    pub existing: Vec<InstanceSnapshot>,
    pub roots: Vec<BatchKey>,
}

#[derive(Clone, Debug)]
pub struct CompiledAssemblyRequest<'a> {
    pub candidates: Vec<CompiledCandidate<'a>>,
    pub existing: Vec<InstanceSnapshot>,
    pub roots: Vec<BatchKey>,
}

/// Immutable static projection. No code, permits or control handles are retained.
#[derive(Clone, Debug)]
pub struct AssemblyPlan {
    runtime: Option<RuntimeId>,
    members: Box<[PlannedMember]>,
}

impl AssemblyPlan {
    pub fn runtime(&self) -> Option<RuntimeId> {
        self.runtime
    }
    /// Ordered by batch key, independently of the Driver's activation order.
    pub fn members(&self) -> &[PlannedMember] {
        &self.members
    }
}

#[derive(Clone, Debug)]
pub struct PlannedMember {
    key: BatchKey,
    label: Option<Label>,
    expected: ComponentInfo,
    bindings: Box<[(ImportAlias, BindingTarget)]>,
}

impl PlannedMember {
    pub fn key(&self) -> &BatchKey {
        &self.key
    }
    pub fn label(&self) -> Option<&Label> {
        self.label.as_ref()
    }
    pub fn expected(&self) -> &ComponentInfo {
        &self.expected
    }
    pub fn bindings(&self) -> &[(ImportAlias, BindingTarget)] {
        &self.bindings
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum BindingFailure {
    UnknownAlias,
    RequiredUnbound,
    SelfBinding,
    UnknownTarget,
    Incompatible(MatchError),
}

#[derive(Clone, Debug, thiserror::Error)]
pub enum AssemblyError {
    #[error("invalid assembly input: {reason}")]
    InvalidInput { reason: &'static str },
    #[error("assembly {resource} limit exceeded ({limit})")]
    LimitExceeded {
        resource: &'static str,
        limit: usize,
    },
    #[error("no provider for {consumer:?}.{alias}")]
    MissingProvider {
        consumer: BatchKey,
        alias: ImportAlias,
        capability: Option<CapabilityId>,
    },
    #[error("{count} matching providers for {consumer:?}.{alias}")]
    AmbiguousProviders {
        consumer: BatchKey,
        alias: ImportAlias,
        capability: Option<CapabilityId>,
        count: usize,
        targets: Box<[BindingTarget]>,
        truncated: bool,
    },
    #[error("invalid binding for {consumer:?}.{alias}: {reason:?}")]
    InvalidBinding {
        consumer: BatchKey,
        alias: ImportAlias,
        capability: Option<CapabilityId>,
        reason: BindingFailure,
    },
    #[error("assembly dependency cycle")]
    Cycle {
        path: Box<[CycleEdge]>,
        truncated: bool,
    },
    #[error("components belong to different engines")]
    WrongEngine,
    #[error("target does not match the existing instance domain")]
    WrongRuntime,
    #[error("missing component for {key:?}")]
    MissingComponent { key: BatchKey },
    #[error("component does not match the planned content for {key:?}")]
    ContentMismatch { key: BatchKey },
}

fn count(value: usize, limit: usize, resource: &'static str) -> Result<(), AssemblyError> {
    if value > limit {
        return Err(AssemblyError::LimitExceeded { resource, limit });
    }
    Ok(())
}

fn target_bytes(target: &BindingTarget) -> usize {
    match target {
        BindingTarget::New(key) => key.as_str().len(),
        BindingTarget::Existing(_) => UNIT,
    }
}
