use super::{
    AssemblyError, AssemblyRequest, BindingDirective, BindingTarget, ComponentInfo, RuntimeId,
    UNIT, count,
};
use crate::runtime::{InstanceSource, InstanceStatus, descriptor_weight};
use ostler_contract::{ContractError, ContractLimits, PluginDescriptor, is_identifier};
use std::collections::{BTreeMap, BTreeSet};

/// Per invocation, including candidates outside the selected graph.
#[derive(Clone, Debug)]
pub struct PlanningLimits {
    pub contract: ContractLimits,
    pub max_candidates: usize,
    pub max_roots: usize,
    pub max_members: usize,
    /// Cumulative imports in the input, including unused candidates.
    pub max_imports: usize,
    /// Logical structure and field weight, independent of allocator overhead.
    pub max_bytes: usize,
    /// Includes ordered lookups, method checks, graph edges and output work.
    pub max_work: usize,
    pub max_diagnostics: usize,
    pub max_diagnostic_bytes: usize,
}

impl Default for PlanningLimits {
    fn default() -> Self {
        Self {
            contract: ContractLimits::default(),
            max_candidates: 256,
            max_roots: 64,
            max_members: 64,
            max_imports: 16_384,
            max_bytes: 16 * 1024 * 1024,
            max_work: 1_000_000,
            max_diagnostics: 64,
            max_diagnostic_bytes: 256 * 1024,
        }
    }
}

fn invalid(reason: &'static str) -> AssemblyError {
    AssemblyError::InvalidInput { reason }
}

fn charge(
    used: &mut usize, amount: usize, limit: usize, resource: &'static str,
) -> Result<(), AssemblyError> {
    *used = used
        .checked_add(amount)
        .filter(|&total| total <= limit)
        .ok_or(AssemblyError::LimitExceeded { resource, limit })?;
    Ok(())
}

type Contents<'a> = BTreeMap<&'a [u8; 32], &'a ComponentInfo>;

pub(super) struct Budget<'a> {
    limits: &'a PlanningLimits,
    work: usize,
    bytes: usize,
    imports: usize,
}

impl<'a> Budget<'a> {
    pub(super) fn new(limits: &'a PlanningLimits) -> Self {
        Self {
            limits,
            work: 0,
            bytes: 0,
            imports: 0,
        }
    }

    pub(super) fn work(&mut self, n: usize) -> Result<(), AssemblyError> {
        charge(&mut self.work, n, self.limits.max_work, "work")
    }

    pub(super) fn bytes(&mut self, n: usize) -> Result<(), AssemblyError> {
        charge(&mut self.bytes, n, self.limits.max_bytes, "bytes")
    }

    pub(super) fn diagnostic(&mut self, size: usize) -> Result<usize, AssemblyError> {
        self.work(1)?;
        count(1, self.limits.max_diagnostics, "diagnostics")?;
        count(size, self.limits.max_diagnostic_bytes, "diagnostic bytes")?;
        Ok(self.limits.max_diagnostic_bytes - size)
    }

    // Precharge an ordered lookup/insertion, including comparisons at each tree level.
    pub(super) fn lookup(&mut self, len: usize) -> Result<(), AssemblyError> {
        self.work(1 + 5 * (usize::BITS - len.leading_zeros()) as usize)
    }

    pub(super) fn descriptor(&mut self, d: &PluginDescriptor) -> Result<(), AssemblyError> {
        charge(
            &mut self.imports,
            d.contract().imports().len(),
            self.limits.max_imports,
            "imports",
        )?;
        self.output_descriptor(d).map(|_| ())
    }

    // The input import limit is distinct from the cost of projecting each
    // selected member. Reusing a descriptor still incurs output work and bytes.
    pub(super) fn output_descriptor(
        &mut self, d: &PluginDescriptor,
    ) -> Result<usize, AssemblyError> {
        let before = self.work;
        let limits = &self.limits.contract;
        d.validate(limits).map_err(|err| {
            let ContractError::Limit(resource) = err else {
                return invalid("invalid contract limits or descriptor");
            };
            let limit = match resource {
                "max_imports" => limits.max_imports,
                "max_exports" => limits.max_exports,
                "max_methods_per_interface" => limits.max_methods_per_interface,
                "max_total_methods" => limits.max_total_methods,
                "max_identifier_bytes" => limits.max_identifier_bytes,
                "max_metadata_bytes" => limits.max_metadata_bytes,
                "max_contract_value_bytes" => limits.max_contract_value_bytes,
                _ => return invalid("invalid descriptor"),
            };
            AssemblyError::LimitExceeded { resource, limit }
        })?;
        let contract = d.contract();
        self.work(1 + usize::from(d.metadata().is_some()))?;
        self.work(contract.imports().len())?;
        self.work(contract.exports().len())?;
        for methods in contract
            .exports()
            .map(|(_, m)| m)
            .chain(contract.imports().map(|(_, i)| i.methods()))
        {
            self.work(methods.len())?;
        }
        self.bytes(
            descriptor_weight(d).map_err(|_| AssemblyError::LimitExceeded {
                resource: "bytes",
                limit: self.limits.max_bytes,
            })?,
        )?;
        Ok(self.work - before)
    }

    fn component<'b>(
        &mut self, contents: &mut Contents<'b>, info: &'b ComponentInfo,
    ) -> Result<(), AssemblyError> {
        let before = self.work;
        self.descriptor(info.descriptor())?;
        let comparison = self.work - before;
        self.lookup(contents.len())?;
        if let Some(previous) = contents.insert(info.digest(), info) {
            // Equality may visit every interface and method, even for shared content.
            self.work(comparison)?;
            if previous != info {
                return Err(invalid("conflicting information for one content digest"));
            }
        }
        Ok(())
    }

    fn alias<'b>(
        &mut self, aliases: &mut BTreeSet<&'b str>, alias: &'b str,
    ) -> Result<(), AssemblyError> {
        self.bytes(UNIT)?;
        self.bytes(alias.len())?;
        self.lookup(aliases.len())?;
        let limit = self.limits.contract.max_identifier_bytes;
        count(alias.len(), limit, "max_identifier_bytes")?;
        if !is_identifier(alias) || !aliases.insert(alias) {
            return Err(invalid("invalid or duplicate binding alias"));
        }
        Ok(())
    }

    pub(super) fn validate(
        &mut self, r: &AssemblyRequest,
    ) -> Result<Option<RuntimeId>, AssemblyError> {
        let mut candidates = r.candidates.len();
        charge(
            &mut candidates,
            r.existing.len(),
            self.limits.max_candidates,
            "candidates",
        )?;
        if r.roots.is_empty() {
            return Err(invalid("no assembly roots"));
        }
        count(r.roots.len(), self.limits.max_roots, "roots")?;
        self.work(candidates)?;
        self.work(r.roots.len())?;
        let mut contents = Contents::default();
        let mut keys = BTreeSet::new();
        for candidate in &r.candidates {
            self.bytes(UNIT)?;
            self.bytes(candidate.key.as_str().len())?;
            if let Some(label) = &candidate.label {
                self.bytes(label.as_str().len())?;
            }
            self.lookup(keys.len())?;
            if !keys.insert(&candidate.key) {
                return Err(invalid("duplicate candidate key"));
            }
            self.component(&mut contents, &candidate.info)?;
            // Whether a directive is applicable is checked only on reachable nodes.
            let mut aliases = BTreeSet::new();
            for (alias, directive) in &candidate.directives {
                self.alias(&mut aliases, alias)?;
                if let BindingDirective::Bind(target) = directive {
                    self.bytes(match target {
                        BindingTarget::New(key) => key.as_str().len(),
                        BindingTarget::Existing(_) => UNIT,
                    })?;
                }
            }
        }

        let mut roots = BTreeSet::new();
        for root in &r.roots {
            self.bytes(UNIT)?;
            self.bytes(root.as_str().len())?;
            self.lookup(keys.len())?;
            self.lookup(roots.len())?;
            if !keys.contains(root) || !roots.insert(root) {
                return Err(invalid("unknown or duplicate root"));
            }
        }

        let mut ids = BTreeSet::new();
        let runtime = r.existing.first().map(|s| s.info.id().runtime_id());
        for snapshot in &r.existing {
            let id = snapshot.info.id();
            self.bytes(2 * UNIT)?;
            self.lookup(ids.len())?;
            if snapshot.status != InstanceStatus::Running {
                return Err(invalid("existing instance is not running"));
            }
            if Some(id.runtime_id()) != runtime || !ids.insert(id) {
                return Err(invalid("duplicate or foreign existing instance"));
            }
            if let Some(label) = snapshot.info.label() {
                self.bytes(label.as_str().len())?;
            }
            match snapshot.info.source() {
                InstanceSource::Wasm(info) => self.component(&mut contents, info)?,
                InstanceSource::Native(d) => self.descriptor(d)?,
            }
            // A snapshot may refer to providers outside this request, including stale IDs.
            let contract = snapshot.info.contract();
            let mut aliases = BTreeSet::new();
            for (alias, target) in &snapshot.bindings {
                self.alias(&mut aliases, alias)?;
                self.bytes(UNIT)?;
                self.lookup(contract.imports().len())?;
                if target.runtime_id() != id.runtime_id()
                    || *target == id
                    || contract.import(alias).is_none()
                {
                    return Err(invalid("invalid existing binding"));
                }
            }
        }
        Ok(runtime)
    }
}
