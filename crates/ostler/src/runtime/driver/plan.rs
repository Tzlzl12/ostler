//! Synchronous admission checks. No instance is installed while planning.
use super::*;
use std::collections::{BTreeMap, BTreeSet};

pub(super) struct Plan {
    pub(super) members: Vec<(BatchKey, InstanceId)>,
    pub(super) entries: Vec<(InstanceId, Entry)>,
}

impl Core {
    fn running_entry(&self, id: InstanceId) -> Result<&Entry, Rejection> {
        let entry = self.entry(id)?;
        if entry.phase != InstanceStatus::Running {
            return Err(Rejection::NotRunning);
        }
        Ok(entry)
    }

    pub(super) fn plan(&mut self, batch: ActivationBatch) -> Result<Plan, Rejection> {
        let limits = &self.port.config.limits.instances;
        if batch.is_empty() || batch.len() > limits.max_instances {
            return Err(Rejection::InvalidBatch);
        }
        if batch.len() > limits.max_instances.saturating_sub(self.entries.len()) {
            return Err(Rejection::InstanceLimit(
                LimitResource::Instances
                    .violation(limits.max_instances, self.entries.len() + batch.len()),
            ));
        }
        let mut positions = BTreeMap::new();
        for (index, (key, spec)) in batch.0.iter().enumerate() {
            if !self.engine.owns(&spec.component) {
                return Err(Rejection::WrongEngine);
            }
            if key.as_str().len() > limits.max_batch_key_bytes
                || positions.insert(key, index).is_some()
            {
                return Err(Rejection::InvalidBatch);
            }
            if spec
                .label
                .as_ref()
                .is_some_and(|label| label.as_str().len() > limits.max_label_bytes)
            {
                return Err(Rejection::InvalidLabel);
            }
        }

        // Existing immutable edges cannot point into this batch. Only New
        // contributes to the graph. Count and discharge one edge per alias.
        let mut consumers = vec![Vec::new(); batch.len()];
        let mut needed = vec![0usize; batch.len()];
        for (index, (_, spec)) in batch.0.iter().enumerate() {
            let contract = spec.component.info().descriptor().contract();
            for (alias, import) in contract.imports() {
                if import.requirement() == crate::Requirement::Required
                    && !spec.bindings.contains_key(alias)
                {
                    return Err(Rejection::MissingBinding);
                }
            }
            for (alias, target) in &spec.bindings {
                let import = contract.import(alias).ok_or(Rejection::InvalidBinding)?;
                let provider = match target {
                    BindingTarget::Existing(id) => self.running_entry(*id)?.info.contract(),
                    BindingTarget::New(key) => {
                        let &position = positions.get(key).ok_or(Rejection::InvalidBinding)?;
                        consumers[position].push(index);
                        needed[index] += 1;
                        batch.0[position].1.component.info().descriptor().contract()
                    }
                };
                ostler_contract::matches(import, provider)
                    .map_err(|_| Rejection::InvalidBinding)?;
            }
        }

        let count = u64::try_from(batch.len()).map_err(|_| Rejection::IdExhausted)?;
        let last = self
            .last_id
            .checked_add(count)
            .ok_or(Rejection::IdExhausted)?;
        let order = provider_order(needed, consumers, &batch, &positions)?;
        // Every provider has a smaller ID than each consumer. Descending ID
        // therefore also gives a valid teardown order across old and new edges.
        let ids: BTreeMap<_, _> = order
            .into_iter()
            .zip(self.last_id + 1..=last)
            .map(|(index, serial)| (batch.0[index].0.clone(), InstanceId(self.port.id, serial)))
            .collect();
        let mut members = Vec::with_capacity(batch.len());
        let mut entries = Vec::with_capacity(batch.len());
        for (key, spec) in batch.0 {
            let id = ids[&key];
            let bindings = spec
                .bindings
                .into_iter()
                .map(|(alias, target)| {
                    let provider = match target {
                        BindingTarget::Existing(id) => id,
                        BindingTarget::New(key) => ids[&key],
                    };
                    (alias, provider)
                })
                .collect();
            let info = Arc::new(InstanceInfo {
                id,
                label: spec.label,
                source: InstanceSource::Wasm(spec.component.info().clone()),
            });
            members.push((key, id));
            entries.push((id, Entry::pending(info, spec.component, bindings)));
        }
        entries.sort_unstable_by_key(|(id, _)| *id);
        self.last_id = last;
        Ok(Plan { members, entries })
    }

    pub(super) fn stop_order(&self, ids: &[InstanceId]) -> Result<Vec<InstanceId>, Rejection> {
        if ids.is_empty() || ids.len() > self.port.config.limits.instances.max_instances {
            return Err(Rejection::InvalidBatch);
        }
        let targets: BTreeSet<_> = ids.iter().copied().collect();
        for &id in &targets {
            self.running_entry(id)?;
        }
        for (id, entry) in &self.entries {
            if !entry.residual()
                && !targets.contains(id)
                && entry
                    .bindings
                    .values()
                    .any(|target| targets.contains(target))
            {
                return Err(Rejection::HasConsumers);
            }
        }
        Ok(targets.into_iter().collect())
    }
}

fn provider_order(
    mut needed: Vec<usize>, consumers: Vec<Vec<usize>>, batch: &ActivationBatch,
    positions: &BTreeMap<&BatchKey, usize>,
) -> Result<Vec<usize>, Rejection> {
    let mut ready: BTreeSet<_> = (0..needed.len()).filter(|&i| needed[i] == 0).collect();
    let mut order = Vec::with_capacity(needed.len());
    while let Some(provider) = ready.pop_first() {
        order.push(provider);
        for &consumer in &consumers[provider] {
            needed[consumer] -= 1;
            if needed[consumer] == 0 {
                ready.insert(consumer);
            }
        }
    }
    if let Some(mut current) = needed.iter().position(|&n| n > 0) {
        // Every residual consumer has a residual provider. Follow one edge
        // per vertex and discard the acyclic prefix at the first repetition.
        let mut seen = vec![None; needed.len()];
        let mut path = Vec::new();
        loop {
            if let Some(start) = seen[current] {
                return Err(Rejection::Cycle(path.split_off(start).into_boxed_slice()));
            }
            seen[current] = Some(path.len());
            let (consumer, spec) = &batch.0[current];
            let (alias, provider) = spec
                .bindings
                .iter()
                .find_map(|(alias, target)| {
                    let BindingTarget::New(key) = target else {
                        return None;
                    };
                    (needed[positions[key]] > 0).then_some((alias, key))
                })
                .expect("residual in-degree requires a residual binding");
            path.push(CycleEdge {
                consumer: consumer.clone(),
                alias: alias.clone(),
                provider: provider.clone(),
            });
            current = positions[provider];
        }
    }
    Ok(order)
}
