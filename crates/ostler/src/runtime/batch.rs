use super::*;
use admission::UNIT;
use std::collections::BTreeMap;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Label(Box<str>);
impl Label {
    pub fn new(value: &str) -> Result<Self, Rejection> {
        if value.is_empty() || value.chars().any(char::is_control) {
            return Err(Rejection::InvalidLabel);
        }
        Ok(Self(value.into()))
    }
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct BatchKey(Box<str>);
impl BatchKey {
    pub fn new(value: &str) -> Result<Self, Rejection> {
        if !ostler_contract::is_identifier(value) {
            return Err(Rejection::InvalidBatch);
        }
        Ok(Self(value.into()))
    }
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub enum BindingTarget {
    Existing(InstanceId),
    New(BatchKey),
}
#[derive(Debug)]
pub struct InstanceSpec {
    pub(super) component: Component,
    pub(super) label: Option<Label>,
    pub(super) bindings: BTreeMap<Box<str>, BindingTarget>,
}

impl InstanceSpec {
    pub fn component(&self) -> &Component {
        &self.component
    }
    pub fn label(&self) -> Option<&Label> {
        self.label.as_ref()
    }
    pub fn bindings(&self) -> impl ExactSizeIterator<Item = (&str, &BindingTarget)> {
        self.bindings
            .iter()
            .map(|(alias, target)| (alias.as_ref(), target))
    }

    pub fn new(component: &Component) -> Self {
        Self {
            component: component.clone(),
            label: None,
            bindings: BTreeMap::new(),
        }
    }
    pub fn with_label(mut self, label: Label) -> Self {
        self.label = Some(label);
        self
    }
    pub fn bind(mut self, alias: &str, target: BindingTarget) -> Result<Self, Rejection> {
        if self
            .component
            .info()
            .descriptor()
            .contract()
            .import(alias)
            .is_none()
            || self.bindings.contains_key(alias)
        {
            return Err(Rejection::InvalidBinding);
        }
        self.bindings.insert(alias.into(), target);
        Ok(self)
    }
}

#[derive(Debug, Default)]
pub struct ActivationBatch(pub(super) Vec<(BatchKey, InstanceSpec)>);
impl ActivationBatch {
    pub fn members(&self) -> impl ExactSizeIterator<Item = (&BatchKey, &InstanceSpec)> {
        self.0.iter().map(|(key, spec)| (key, spec))
    }

    pub fn new() -> Self {
        Self::default()
    }
    pub fn add(mut self, key: BatchKey, spec: InstanceSpec) -> Result<Self, Rejection> {
        if self.0.iter().any(|(k, _)| k == &key) {
            return Err(Rejection::InvalidBatch);
        }
        self.0.push((key, spec));
        Ok(self)
    }
    pub fn len(&self) -> usize {
        self.0.len()
    }
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    // Logical request weight. A shared descriptor still counts once per member.
    fn weight(&self, limits: &InstanceLimits) -> Result<usize, Rejection> {
        LimitResource::BatchMembers.check_spec(limits.max_instances, self.len())?;
        if self.is_empty() {
            return Err(Rejection::InvalidBatch);
        }
        let mut n = command_weight(0, &[])?;
        let mut charge = |bytes| {
            n = n
                .checked_add(bytes)
                .ok_or(Rejection::CommandWeightOverflow)?;
            Ok::<_, Rejection>(())
        };
        for (key, spec) in &self.0 {
            LimitResource::BatchKeyBytes.check_spec(limits.max_batch_key_bytes, key.0.len())?;
            charge(2 * UNIT)?;
            charge(key.0.len())?;
            if let Some(label) = &spec.label {
                LimitResource::LabelBytes.check_spec(limits.max_label_bytes, label.0.len())?;
                charge(label.0.len())?;
            }
            for (alias, target) in &spec.bindings {
                charge(UNIT)?;
                charge(alias.len())?;
                charge(match target {
                    BindingTarget::Existing(_) => UNIT,
                    BindingTarget::New(k) => {
                        LimitResource::BatchKeyBytes
                            .check_spec(limits.max_batch_key_bytes, k.0.len())?;
                        k.0.len()
                    }
                })?;
            }
            charge(descriptor_weight(spec.component.info().descriptor())?)?;
        }
        Ok(n)
    }
}

pub(crate) fn descriptor_weight(desc: &PluginDescriptor) -> Result<usize, Rejection> {
    let mut n = 0usize;
    let mut charge = |bytes| {
        n = n
            .checked_add(bytes)
            .ok_or(Rejection::CommandWeightOverflow)?;
        Ok::<_, Rejection>(())
    };
    if let Some(m) = desc.metadata() {
        charge(UNIT)?;
        charge(m.name().len())?;
        charge(m.version().to_string().len())?;
    }
    let contract = desc.contract();
    for (alias, import) in contract.imports() {
        charge(alias.len())?;
        charge(match import.requirement() {
            crate::Requirement::Required => "required".len(),
            crate::Requirement::Optional => "optional".len(),
        })?;
    }
    for (cap, methods) in contract.exports().chain(
        contract
            .imports()
            .map(|(_, i)| (i.capability(), i.methods())),
    ) {
        charge(UNIT)?;
        charge(cap.name().len())?;
        charge(cap.version().to_string().len())?;
        for method in methods.iter() {
            charge(UNIT)?;
            charge(method.len())?;
        }
    }
    Ok(n)
}

pub struct InstanceBuilder {
    port: Arc<Port>,
    spec: InstanceSpec,
    timeout: Duration,
}
impl InstanceBuilder {
    pub fn label(mut self, label: Label) -> Self {
        self.spec = self.spec.with_label(label);
        self
    }
    pub fn timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }
    pub fn bind(mut self, alias: &str, target: &Instance) -> Result<Self, Rejection> {
        if self.port.id != target.id().runtime_id() {
            return Err(Rejection::WrongRuntime);
        }
        self.spec = self
            .spec
            .bind(alias, BindingTarget::Existing(target.id()))?;
        Ok(self)
    }
    pub async fn start(self) -> Result<Instance, StartError> {
        let batch = ActivationBatch::new().add(BatchKey::new("i")?, self.spec)?;
        let mut group = self.port.start(batch, self.timeout).await?;
        Ok(group.0.pop().expect("single-member batch").1)
    }
}

#[derive(Clone, Debug)]
pub struct InstanceGroup(Vec<(BatchKey, Instance)>);
impl InstanceGroup {
    pub fn instance(&self, key: &BatchKey) -> Option<Instance> {
        self.0
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, i)| i.clone())
    }
    pub fn members(&self) -> impl Iterator<Item = (&BatchKey, InstanceId)> + '_ {
        self.0.iter().map(|(k, i)| (k, i.id()))
    }
    pub fn len(&self) -> usize {
        self.0.len()
    }
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
    pub async fn stop(&self) -> Result<StopReport, StopError> {
        let ids: Vec<_> = self.members().map(|(_, id)| id).collect();
        self.0[0].1.port.stop_many(&ids).await
    }
}

impl Runtime {
    pub fn instantiate(&self, component: &Component) -> InstanceBuilder {
        InstanceBuilder {
            port: self.port.clone(),
            spec: InstanceSpec::new(component),
            timeout: self.port.config.limits.lifecycle.default_activation_timeout,
        }
    }
    pub async fn start(&self, component: &Component) -> Result<Instance, StartError> {
        self.instantiate(component).start().await
    }
    pub async fn start_batch(&self, batch: ActivationBatch) -> Result<InstanceGroup, StartError> {
        self.port
            .start(
                batch,
                self.port.config.limits.lifecycle.default_activation_timeout,
            )
            .await
    }
    pub async fn start_batch_with(
        &self, batch: ActivationBatch, timeout: Duration,
    ) -> Result<InstanceGroup, StartError> {
        self.port.start(batch, timeout).await
    }
}
impl Port {
    async fn start(
        self: &Arc<Self>, mut batch: ActivationBatch, timeout: Duration,
    ) -> Result<InstanceGroup, StartError> {
        self.check_access()?;
        if timeout > self.config.limits.lifecycle.max_activation_timeout {
            return Err(Rejection::InvalidTimeout.into());
        }
        let weight = batch.weight(&self.config.limits.instances)?;
        batch.0.shrink_to_fit();
        let infos = self
            .request(weight, false, timeout, |ticket| {
                Command::Start(batch, ticket)
            })
            .await?;
        Ok(InstanceGroup(
            infos
                .into_iter()
                .map(|(key, info)| {
                    (
                        key,
                        Instance {
                            port: self.clone(),
                            info,
                        },
                    )
                })
                .collect(),
        ))
    }
}
