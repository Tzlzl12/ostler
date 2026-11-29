//! Structured ambiguities and host-owned answers, bound to the exact choice set.

use std::fmt;

use sha2::{Digest, Sha256};

use super::{AvailableProvider, InstanceCandidate, PluginSource, ProviderCandidate};
use crate::{ArtifactId, BindingTarget, CapabilityDecl, Dependency, InstanceId};

/// One unresolved required dependency in an assembly request.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ProviderAmbiguity {
    pub instance: String,
    pub alias: String,
    pub capability: CapabilityDecl,
    pub(super) candidates: Vec<ProviderCandidate>,
    pub(super) key: ChoiceKey,
}

impl ProviderAmbiguity {
    /// Eligible targets in instance name order. No component has been loaded.
    pub fn candidates(&self) -> &[ProviderCandidate] {
        &self.candidates
    }

    /// Record an answer by one of the listed instance names.
    pub fn choose(&self, name: &str) -> Option<ProviderChoice> {
        let index = self
            .candidates
            .binary_search_by(|candidate| candidate.name.as_str().cmp(name))
            .ok()?;
        Some(ProviderChoice {
            key: self.key.clone(),
            provider: self.candidates[index].name.clone(),
        })
    }
}

/// A host-supplied preference for one exact ambiguity, not a binding or grant.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ProviderChoice {
    pub(super) key: ChoiceKey,
    pub(super) provider: String,
}

impl ProviderChoice {
    /// Opaque conflict key and selected name, if all sources have persistent
    /// identities. Store within the same user and configuration scope.
    pub fn persistent_parts(&self) -> Option<([u8; 32], &str)> {
        self.key
            .local
            .is_empty()
            .then_some((self.key.fingerprint, self.provider.as_str()))
    }

    /// Restore a saved answer. Planning ignores it unless both the conflict
    /// key and the selected name match a current choice.
    pub fn from_persistent(key: [u8; 32], provider: impl Into<String>) -> Self {
        Self {
            key: ChoiceKey {
                fingerprint: key,
                local: Vec::new(),
            },
            provider: provider.into(),
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub(super) struct ChoiceKey {
    fingerprint: [u8; 32],
    local: Vec<LocalIdentity>,
}

#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd)]
enum LocalIdentity {
    Artifact(ArtifactId),
    Running(InstanceId),
    Package(u64),
}

impl ChoiceKey {
    pub(super) fn new(
        consumer: &InstanceCandidate, alias: &str, dependency: &Dependency,
        candidates: &[InstanceCandidate], eligible: &[&AvailableProvider],
    ) -> Self {
        let mut hash = Sha256::new();
        let mut local = Vec::new();
        // Version the persistent encoding; source-kind tags and length framing
        // separate package identities from kernel-local IDs and adjacent fields.
        hash.update(b"ostler-provider-choice-v1");
        text(&mut hash, &consumer.name);
        source(&mut hash, &mut local, &consumer.source);
        text(&mut hash, alias);
        text(&mut hash, &dependency.id);
        version(&mut hash, &dependency.version);
        hash.update((eligible.len() as u64).to_le_bytes());
        for provider in eligible {
            text(&mut hash, &provider.identity.name);
            match &provider.identity.target {
                BindingTarget::Batch(_) => {
                    let index = provider
                        .start
                        .expect("batch provider has a candidate index");
                    source(&mut hash, &mut local, &candidates[index].source);
                }
                BindingTarget::Existing(id) => {
                    hash.update([2]);
                    local.push(LocalIdentity::Running(*id));
                }
            }
        }
        Self {
            fingerprint: hash.finalize().into(),
            local,
        }
    }
}

fn source(hash: &mut Sha256, local: &mut Vec<LocalIdentity>, source: &PluginSource) {
    match source {
        PluginSource::Package(package) => {
            if let Some(id) = package.local_identity() {
                hash.update([3]);
                local.push(LocalIdentity::Package(id));
                return;
            }
            hash.update([0]);
            let manifest = package.manifest();
            text(hash, &manifest.id);
            version(hash, &manifest.version);
            hash.update(package.digest().expect("declared package digest"));
        }
        PluginSource::Artifact(id) => {
            hash.update([1]);
            local.push(LocalIdentity::Artifact(*id));
        }
    }
}

fn version(hash: &mut Sha256, version: &semver::Version) {
    hash.update(version.major.to_le_bytes());
    hash.update(version.minor.to_le_bytes());
    hash.update(version.patch.to_le_bytes());
    text(hash, version.pre.as_str());
    text(hash, version.build.as_str());
}

fn text(hash: &mut Sha256, value: &str) {
    hash.update((value.len() as u64).to_le_bytes());
    hash.update(value.as_bytes());
}

pub(super) fn display_ambiguities(ambiguities: &[ProviderAmbiguity]) -> impl fmt::Display + '_ {
    fmt::from_fn(move |f| {
        for (index, ambiguity) in ambiguities.iter().enumerate() {
            if index != 0 {
                f.write_str("; ")?;
            }
            write!(
                f,
                "{}.{} needs {}@{} (choices:",
                ambiguity.instance,
                ambiguity.alias,
                ambiguity.capability.name,
                ambiguity.capability.version,
            )?;
            for candidate in ambiguity.candidates() {
                write!(f, " {:?}", candidate.name)?;
            }
            f.write_str(")")?;
        }
        Ok(())
    })
}
