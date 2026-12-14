//! Synchronous admission and preparation, independent of execution domains.
mod abi;
pub(crate) mod backend;
mod budget;
#[cfg(test)]
mod tests;

use std::sync::{Arc, Mutex};

use ostler_contract::{binary, decode};
use sha2::{Digest, Sha256};
use wasmtime::component::{Component as WasmComponent, HasSelf, Linker};

use crate::{ContractError, ContractLimits, PluginDescriptor};
use abi::{HostState, Plugin, PluginPre};
use budget::{Budget, Permit};

#[derive(Clone, Debug)]
pub struct CompilationLimits {
    pub max_component_bytes: usize,
    pub max_compiled_components: usize,
    pub max_compiled_source_bytes: usize,
    pub max_concurrent_compilations: usize,
}

impl Default for CompilationLimits {
    fn default() -> Self {
        Self {
            max_component_bytes: 4 << 20,
            max_compiled_components: 64,
            max_compiled_source_bytes: 64 << 20,
            max_concurrent_compilations: 2,
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct EngineConfig {
    pub contract: ContractLimits,
    pub compilation: CompilationLimits,
}

#[derive(Debug, thiserror::Error)]
pub enum EngineError {
    #[error("max_component_bytes must be positive")]
    InvalidSize,
    #[error(transparent)]
    Contract(#[from] ContractError),
    #[error("engine initialization failed: {0}")]
    Initialization(String),
    #[error("host registration failed: {0}")]
    Registration(String),
}

#[derive(Debug, thiserror::Error)]
pub enum InspectError {
    #[error("component exceeds input limit")]
    InputLimit,
    #[error(transparent)]
    Container(#[from] binary::SectionError),
    #[error(transparent)]
    Contract(#[from] ContractError),
}

#[derive(Debug, thiserror::Error)]
pub enum CompileError {
    #[error(transparent)]
    Inspect(#[from] InspectError),
    #[error("concurrent compilation limit reached")]
    ConcurrentLimit,
    #[error("compiled component limit reached")]
    ObjectLimit,
    #[error("compiled source byte limit reached")]
    SourceLimit,
    #[error("component compilation failed: {0}")]
    Compilation(String),
    #[error("wrong plugin ABI: {0}")]
    Abi(&'static str),
    #[error("component prelink failed: {0}")]
    Prelink(String),
    #[error("guest binding validation failed: {0}")]
    Bindings(String),
}

/// Static information only. Keeping it cannot keep executable code resident.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ComponentInfo {
    descriptor: Arc<PluginDescriptor>,
    digest: [u8; 32],
    source_size: usize,
}

impl ComponentInfo {
    pub fn descriptor(&self) -> &PluginDescriptor {
        &self.descriptor
    }
    pub fn digest(&self) -> &[u8; 32] {
        &self.digest
    }
    pub fn source_size(&self) -> usize {
        self.source_size
    }
}

/// Clones share a single prelinked object, including its admission charge.
#[derive(Clone)]
pub struct Component(Arc<Prepared>);

struct Prepared {
    info: ComponentInfo,
    // Drop executable references before returning the source weight.
    bindings: PluginPre<HostState>,
    _permit: Permit,
}

impl Component {
    #[cfg(feature = "assembly")]
    pub(crate) fn same_engine(&self, other: &Self) -> bool {
        wasmtime::Engine::same(self.0.bindings.engine(), other.0.bindings.engine())
    }

    pub fn info(&self) -> &ComponentInfo {
        &self.0.info
    }
}

impl std::fmt::Debug for Component {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("Component").field(self.info()).finish()
    }
}

#[derive(Clone)]
pub struct Engine(Arc<Environment>);

struct Environment {
    config: EngineConfig,
    linker: Linker<HostState>,
    budget: Arc<Mutex<Budget>>,
}

fn diagnostic(error: wasmtime::Error) -> String {
    format!("{error:#}").chars().take(512).collect()
}

impl Engine {
    pub fn new() -> Result<Self, EngineError> {
        Self::with_config(EngineConfig::default())
    }

    pub fn with_config(config: EngineConfig) -> Result<Self, EngineError> {
        config.contract.validate()?;
        if config.compilation.max_component_bytes == 0 {
            return Err(EngineError::InvalidSize);
        }
        // An embedding host can enable more Wasmtime features through Cargo
        // feature unification. Guest concurrency must stay off even then.
        use wasmtime::WasmFeatures as F;
        let mut options = wasmtime::Config::new();
        options
            .wasm_component_model(true)
            .consume_fuel(true)
            .wasm_features(
                F::THREADS
                    | F::SHARED_EVERYTHING_THREADS
                    | F::CM_ASYNC
                    | F::CM_ASYNC_STACKFUL
                    | F::CM_MORE_ASYNC_BUILTINS
                    | F::CM_THREADING,
                false,
            );
        let wasm = wasmtime::Engine::new(&options)
            .map_err(|e| EngineError::Initialization(diagnostic(e)))?;
        let mut linker = Linker::new(&wasm);
        Plugin::add_to_linker::<_, HasSelf<_>>(&mut linker, |state| state)
            .map_err(|e| EngineError::Registration(diagnostic(e)))?;
        Ok(Self(Arc::new(Environment {
            config,
            linker,
            budget: Arc::default(),
        })))
    }

    pub fn config(&self) -> &EngineConfig {
        &self.0.config
    }

    /// Compare actual environments, never configuration values or content hashes.
    pub fn owns(&self, component: &Component) -> bool {
        wasmtime::Engine::same(self.0.linker.engine(), component.0.bindings.engine())
    }

    fn check_size(&self, bytes: &[u8]) -> Result<(), InspectError> {
        if bytes.len() > self.config().compilation.max_component_bytes {
            return Err(InspectError::InputLimit);
        }
        Ok(())
    }

    /// Inspect the outer declaration and hash the entire input without running or compiling it.
    pub fn inspect(&self, bytes: &[u8]) -> Result<ComponentInfo, InspectError> {
        self.check_size(bytes)?;
        let section = binary::section(bytes, wasmparser::Encoding::Component)?;
        let descriptor = decode(section, &self.config().contract)?;
        Ok(ComponentInfo {
            descriptor: Arc::new(descriptor),
            digest: Sha256::digest(bytes).into(),
            source_size: bytes.len(),
        })
    }

    /// Prepare synchronously. Neither compilation nor prelinking instantiates a Guest.
    pub fn compile(&self, bytes: &[u8]) -> Result<Component, CompileError> {
        self.check_size(bytes)?;
        let (_job, permit) =
            Budget::reserve(&self.0.budget, &self.config().compilation, bytes.len())?;
        let info = self.inspect(bytes)?;
        let linker = &self.0.linker;
        let wasm = WasmComponent::from_binary(linker.engine(), bytes)
            .map_err(|e| CompileError::Compilation(diagnostic(e)))?;
        abi::check(&wasm)?;
        let pre = linker
            .instantiate_pre(&wasm)
            .map_err(|e| CompileError::Prelink(diagnostic(e)))?;
        let bindings = PluginPre::new(pre).map_err(|e| CompileError::Bindings(diagnostic(e)))?;
        Ok(Component(Arc::new(Prepared {
            info,
            bindings,
            _permit: permit,
        })))
    }
}

#[cfg(all(test, feature = "assembly"))]
#[path = "../../tests/astra_assembly/contradiction.rs"]
mod contradiction;
