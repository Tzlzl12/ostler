use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// The Runtime's monotonic time source. A sleep must wake at its deadline
/// without requiring other Runtime traffic.
pub trait Clock: Send + Sync + 'static {
    fn now(&self) -> Instant;
    fn sleep_until(&self, at: Instant) -> Pin<Box<dyn Future<Output = ()> + Send + 'static>>;
}

pub struct RuntimeConfig {
    pub observation: Option<super::ObservationProducer>,
    pub limits: Limits,
    pub clock: Arc<dyn Clock>,
}

impl RuntimeConfig {
    pub fn new(clock: Arc<dyn Clock>) -> Self {
        Self {
            observation: None,
            limits: Limits::default(),
            clock,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
pub enum RuntimeCreateError {
    #[error("invalid runtime limit {field}: {requirement}")]
    Invalid {
        field: &'static str,
        requirement: &'static str,
    },
    #[error("cannot reserve the external command queue")]
    QueueCapacityUnavailable,
    #[error("runtime identifier space exhausted")]
    IdExhausted,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Limits {
    pub instances: InstanceLimits,
    pub admission: AdmissionLimits,
    pub calls: CallLimits,
    pub wasm: WasmLimits,
    pub lifecycle: LifecycleLimits,
    pub driver_turn_events: usize,
    pub max_diagnostic_message_bytes: usize,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct InstanceLimits {
    pub max_instances: usize,
    pub max_label_bytes: usize,
    pub max_batch_key_bytes: usize,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AdmissionLimits {
    pub max_external_requests: usize,
    pub max_external_calls: usize,
    pub max_external_request_bytes: usize,
    pub max_external_call_bytes: usize,
    pub max_command_bytes: usize,
    pub max_admission_waiters: usize,
    pub max_shutdown_observers: usize,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CallLimits {
    pub max_pending_roots_per_instance: usize,
    pub max_payload_bytes: usize,
    pub max_depth: usize,
    pub max_host_requests: usize,
    pub default_call_timeout: Duration,
    pub max_call_timeout: Duration,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct WasmLimits {
    pub fuel_per_execution: u64,
    pub fuel_yield_interval: u64,
    pub max_memory_bytes_per_memory: usize,
    pub max_memories_per_store: usize,
    pub max_table_elements_per_table: usize,
    pub max_tables_per_store: usize,
    pub max_core_instances_per_store: usize,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct LifecycleLimits {
    pub default_activation_timeout: Duration,
    pub max_activation_timeout: Duration,
    pub default_management_wait: Duration,
    pub max_management_wait: Duration,
    pub stop_timeout: Duration,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            instances: InstanceLimits::default(),
            admission: AdmissionLimits::default(),
            calls: CallLimits::default(),
            wasm: WasmLimits::default(),
            lifecycle: LifecycleLimits::default(),
            driver_turn_events: 32,
            max_diagnostic_message_bytes: 1024,
        }
    }
}

impl Default for InstanceLimits {
    fn default() -> Self {
        Self {
            max_instances: 64,
            max_label_bytes: 128,
            max_batch_key_bytes: 128,
        }
    }
}

impl Default for AdmissionLimits {
    fn default() -> Self {
        Self {
            max_external_requests: 128,
            max_external_calls: 96,
            max_external_request_bytes: 8 * 1024 * 1024,
            max_external_call_bytes: 7 * 1024 * 1024,
            max_command_bytes: 1024 * 1024,
            max_admission_waiters: 128,
            max_shutdown_observers: 16,
        }
    }
}

impl Default for CallLimits {
    fn default() -> Self {
        Self {
            max_pending_roots_per_instance: 32,
            max_payload_bytes: 64 * 1024,
            max_depth: 32,
            max_host_requests: 128,
            default_call_timeout: Duration::from_secs(5),
            max_call_timeout: Duration::from_secs(60),
        }
    }
}

impl Default for WasmLimits {
    fn default() -> Self {
        Self {
            fuel_per_execution: 1_000_000,
            fuel_yield_interval: 1_000,
            max_memory_bytes_per_memory: 8 * 1024 * 1024,
            max_memories_per_store: 16,
            max_table_elements_per_table: 10_000,
            max_tables_per_store: 16,
            max_core_instances_per_store: 64,
        }
    }
}

impl Default for LifecycleLimits {
    fn default() -> Self {
        Self {
            default_activation_timeout: Duration::from_secs(30),
            max_activation_timeout: Duration::from_secs(300),
            default_management_wait: Duration::from_secs(5),
            max_management_wait: Duration::from_secs(60),
            stop_timeout: Duration::from_secs(5),
        }
    }
}

impl Limits {
    pub fn validate(&self) -> Result<(), RuntimeCreateError> {
        use RuntimeCreateError::Invalid;

        let admission = &self.admission;
        for (field, value) in [
            ("max_label_bytes", self.instances.max_label_bytes),
            ("max_batch_key_bytes", self.instances.max_batch_key_bytes),
            ("max_external_requests", admission.max_external_requests),
            (
                "max_external_request_bytes",
                admission.max_external_request_bytes,
            ),
            ("max_command_bytes", admission.max_command_bytes),
            ("max_shutdown_observers", admission.max_shutdown_observers),
            ("driver_turn_events", self.driver_turn_events),
            (
                "max_diagnostic_message_bytes",
                self.max_diagnostic_message_bytes,
            ),
        ] {
            if value == 0 || value > isize::MAX as usize {
                return Err(Invalid {
                    field,
                    requirement: "must be positive and fit isize",
                });
            }
        }

        for (field, value) in [
            ("max_instances", self.instances.max_instances),
            ("max_admission_waiters", admission.max_admission_waiters),
            (
                "max_pending_roots_per_instance",
                self.calls.max_pending_roots_per_instance,
            ),
            ("max_payload_bytes", self.calls.max_payload_bytes),
        ] {
            if value > isize::MAX as usize {
                return Err(Invalid {
                    field,
                    requirement: "must fit isize",
                });
            }
        }

        if admission.max_external_calls >= admission.max_external_requests {
            return Err(Invalid {
                field: "max_external_calls",
                requirement: "must be less than max_external_requests",
            });
        }
        if admission.max_external_call_bytes >= admission.max_external_request_bytes {
            return Err(Invalid {
                field: "max_external_call_bytes",
                requirement: "must be less than max_external_request_bytes",
            });
        }
        if admission.max_command_bytes > admission.max_external_request_bytes {
            return Err(Invalid {
                field: "max_command_bytes",
                requirement: "must not exceed max_external_request_bytes",
            });
        }
        if self.wasm.fuel_per_execution == 0 {
            return Err(Invalid {
                field: "fuel_per_execution",
                requirement: "must be positive",
            });
        }
        if self.wasm.fuel_yield_interval == 0
            || self.wasm.fuel_yield_interval > self.wasm.fuel_per_execution
        {
            return Err(Invalid {
                field: "fuel_yield_interval",
                requirement: "must be positive and not exceed fuel_per_execution",
            });
        }

        let lifecycle = &self.lifecycle;
        for (field, default, max) in [
            (
                "call timeout",
                self.calls.default_call_timeout,
                self.calls.max_call_timeout,
            ),
            (
                "activation timeout",
                lifecycle.default_activation_timeout,
                lifecycle.max_activation_timeout,
            ),
            (
                "management wait",
                lifecycle.default_management_wait,
                lifecycle.max_management_wait,
            ),
            (
                "stop timeout",
                lifecycle.stop_timeout,
                lifecycle.stop_timeout,
            ),
        ] {
            if default.is_zero() || default > max {
                return Err(Invalid {
                    field,
                    requirement: "default must be positive and not exceed the maximum",
                });
            }
        }
        Ok(())
    }
}
