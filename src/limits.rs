//! Runtime resource limits and source-neutral parameter overrides.

use std::time::Duration;

use crate::{Error, Result};

mod overrides;

pub use overrides::{LimitAllowance, LimitOverrides};

/// Per-kernel limits. Store resource handles are bounded independently per instance.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Limits {
    pub max_artifacts: usize,
    pub max_instances: usize,
    /// Ended diagnostics retained in addition to active instances.
    pub max_history: usize,
    pub max_component_bytes: usize,
    pub max_payload_bytes: usize,
    pub max_method_bytes: usize,
    pub max_resource_handles: usize,
    /// Bytes per linear memory, not total Store memory. The adapter allows up to 16 memories.
    pub memory_bytes: usize,
    pub fuel: u64,
    pub fuel_yield_interval: u64,
    pub max_nesting: usize,
    /// Total delegated attempts per root or lifecycle scope, including Busy retries.
    pub max_nested_calls: usize,
    /// Waiting roots per instance; the currently executing root is not counted.
    pub queue_capacity: usize,
    /// Soft boundary deadline from submission, not a wall-clock preemption guarantee.
    pub call_timeout: Duration,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            max_artifacts: 64,
            max_instances: 64,
            max_history: 128,
            max_component_bytes: 4 * 1024 * 1024,
            max_payload_bytes: 64 * 1024,
            max_method_bytes: 128,
            max_resource_handles: 64,
            memory_bytes: 8 * 1024 * 1024,
            fuel: 1_000_000,
            fuel_yield_interval: 1_000,
            max_nesting: 32,
            max_nested_calls: 128,
            queue_capacity: 32,
            call_timeout: Duration::from_secs(5),
        }
    }
}

impl Limits {
    pub(crate) fn validate(&self) -> Result<()> {
        for (field, value) in [
            ("max_artifacts", self.max_artifacts),
            ("max_instances", self.max_instances),
            ("queue_capacity", self.queue_capacity),
            ("max_resource_handles", self.max_resource_handles),
            ("memory_bytes", self.memory_bytes),
            ("max_component_bytes", self.max_component_bytes),
            ("max_payload_bytes", self.max_payload_bytes),
            ("max_method_bytes", self.max_method_bytes),
            ("max_nesting", self.max_nesting),
        ] {
            if value == 0 {
                return Err(Error::InvalidLimits(format!("{field} must be positive")));
            }
        }
        if self.fuel == 0 {
            return Err(Error::InvalidLimits("fuel must be positive".into()));
        }
        if self.fuel_yield_interval == 0 || self.fuel_yield_interval > self.fuel {
            return Err(Error::InvalidLimits(
                "fuel_yield_interval must be within 1..=fuel".into(),
            ));
        }
        Ok(())
    }
}
