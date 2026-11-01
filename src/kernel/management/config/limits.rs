//! File requests and host permission are values, not additional runtime owners.

use std::time::Duration;

use serde::{Deserialize, Serialize};

use super::super::ManagementError;
use crate::Limits;

/// Optional file requests. Absence preserves the host's default, including its precision.
///
/// Only these six settings are supported in the document's `[limits]` table.
/// This type does not authorize its own values or update a running Kernel.
#[derive(Clone, Debug, Default, Eq, PartialEq, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct LimitOverrides {
    pub max_instances: Option<usize>,
    /// Waiting roots per instance, excluding the executing root.
    pub queue_capacity: Option<usize>,
    /// Soft deadline from root submission; zero means immediately expired, not unlimited.
    pub call_timeout_ms: Option<u64>,
    /// Request and response bytes, subject to the adapter's existing post-lift limitations.
    pub max_payload_bytes: Option<usize>,
    /// Bytes per linear memory, not total Store or process memory.
    pub memory_bytes: Option<usize>,
    /// Ended diagnostics retained; zero disables retention.
    pub max_history: Option<usize>,
}

/// Host permission to override each setting, with an inclusive maximum request value.
///
/// `None` denies even a request equal to the default. These maxima apply only to
/// file requests, not to trusted defaults supplied by the application. They are
/// not global process resource ceilings. This type intentionally has no Deserialize.
/// Default denies all file overrides; configure permission explicitly in host code.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct LimitAllowance {
    pub max_instances: Option<usize>,
    pub queue_capacity: Option<usize>,
    /// The host uses Duration, independently of the file's millisecond representation.
    pub call_timeout: Option<Duration>,
    pub max_payload_bytes: Option<usize>,
    pub memory_bytes: Option<usize>,
    pub max_history: Option<usize>,
}

impl LimitOverrides {
    pub(super) fn validate(&self) -> Result<(), ManagementError> {
        for (field, value) in [
            ("max_instances", self.max_instances),
            ("queue_capacity", self.queue_capacity),
            ("max_payload_bytes", self.max_payload_bytes),
            ("memory_bytes", self.memory_bytes),
        ] {
            if value == Some(0) {
                return Err(ManagementError::InvalidLimit { field });
            }
        }
        Ok(())
    }

    pub(super) fn resolve(
        &self, defaults: &Limits, allowed: &LimitAllowance,
    ) -> Result<Limits, ManagementError> {
        defaults.validate()?;
        self.validate()?;
        let mut effective = defaults.clone();
        effective.max_instances = resolve_size(
            "max_instances",
            self.max_instances,
            allowed.max_instances,
            defaults.max_instances,
            "items",
        )?;
        effective.queue_capacity = resolve_size(
            "queue_capacity",
            self.queue_capacity,
            allowed.queue_capacity,
            defaults.queue_capacity,
            "items",
        )?;
        effective.max_payload_bytes = resolve_size(
            "max_payload_bytes",
            self.max_payload_bytes,
            allowed.max_payload_bytes,
            defaults.max_payload_bytes,
            "bytes",
        )?;
        effective.memory_bytes = resolve_size(
            "memory_bytes",
            self.memory_bytes,
            allowed.memory_bytes,
            defaults.memory_bytes,
            "bytes",
        )?;
        effective.max_history = resolve_size(
            "max_history",
            self.max_history,
            allowed.max_history,
            defaults.max_history,
            "items",
        )?;
        if let Some(ms) = self.call_timeout_ms {
            // Every u64 millisecond value fits Duration. Actual Instant range is
            // still checked by submit when it constructs the absolute deadline.
            let requested = Duration::from_millis(ms);
            authorize(
                "call_timeout_ms",
                requested.as_nanos(),
                allowed.call_timeout.map(|maximum| maximum.as_nanos()),
                "ns",
            )?;
            effective.call_timeout = requested;
        }
        effective.validate()?;
        Ok(effective)
    }
}

fn resolve_size(
    field: &'static str, requested: Option<usize>, maximum: Option<usize>, default: usize,
    unit: &'static str,
) -> Result<usize, ManagementError> {
    let Some(value) = requested else {
        return Ok(default);
    };
    authorize(
        field,
        value as u128,
        maximum.map(|value| value as u128),
        unit,
    )?;
    Ok(value)
}

fn authorize(
    field: &'static str, requested: u128, maximum: Option<u128>, unit: &'static str,
) -> Result<(), ManagementError> {
    let maximum = maximum.ok_or(ManagementError::LimitNotAllowed { field })?;
    if requested > maximum {
        return Err(ManagementError::LimitExceeded {
            field,
            requested,
            maximum,
            unit,
        });
    }
    Ok(())
}
