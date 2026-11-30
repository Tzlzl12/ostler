//! Host grants for configuration-driven work, independent of parameter values.

use std::{
    collections::BTreeSet,
    path::{Path, PathBuf},
};

use crate::{Error, InstanceId, Result};

#[derive(Clone, Debug)]
enum Scope<T> {
    All,
    Only(BTreeSet<T>),
}

impl<T: Ord> Scope<T> {
    fn contains(&self, value: &T) -> bool {
        match self {
            Self::All => true,
            Self::Only(values) => values.contains(value),
        }
    }

    fn grant(&mut self, value: T) {
        if let Self::Only(values) = self {
            values.insert(value);
        }
    }
}

/// Program-side grants, built with Rust calls or the `behavior_policy!` macro.
/// Runtime configuration documents cannot supply or change this authority.
///
/// Default denies configuration-file reads, directory loading, automatic new
/// dependencies, and reuse. A Kernel captures its own initial snapshot; only
/// an explicit host `Kernel::grant_existing` can subsequently add incarnation IDs.
/// Grants accumulate and do not narrow an already broader grant.
/// Directory grants match absolute paths, not filesystem capabilities: ordinary
/// OS symlinks are followed and this is not a filesystem security sandbox.
#[derive(Clone, Debug)]
pub struct BehaviorPolicy {
    config_read: bool,
    package_directories: Scope<PathBuf>,
    dependency_start: bool,
    existing_instances: Scope<InstanceId>,
}

impl Default for BehaviorPolicy {
    fn default() -> Self {
        Self {
            config_read: false,
            package_directories: Scope::Only(BTreeSet::new()),
            dependency_start: false,
            existing_instances: Scope::Only(BTreeSet::new()),
        }
    }
}

impl BehaviorPolicy {
    /// Preserve the authority of an explicitly controlled, low-level host.
    pub fn unrestricted() -> Self {
        Self {
            config_read: true,
            package_directories: Scope::All,
            dependency_start: true,
            existing_instances: Scope::All,
        }
    }

    pub fn allow_config_read(mut self) -> Self {
        self.config_read = true;
        self
    }

    /// Grant loading of explicitly requested directories; this never scans them.
    pub fn allow_package_loading(mut self) -> Self {
        self.package_directories = Scope::All;
        self
    }

    /// Grant one exact directory. Relative grants are fixed when Kernel is built.
    pub fn allow_package_directory(mut self, directory: impl Into<PathBuf>) -> Self {
        self.package_directories.grant(directory.into());
        self
    }

    /// Permit assembly to add non-root new instances required by a root.
    pub fn allow_dependency_start(mut self) -> Self {
        self.dependency_start = true;
        self
    }

    /// Grant reuse of current or future instances explicitly requested by the host.
    /// This does not automatically add any running instance to an assembly request.
    pub fn allow_existing_instances(mut self) -> Self {
        self.existing_instances = Scope::All;
        self
    }

    pub(crate) fn grant_existing(
        &mut self, instance: InstanceId, is_running: impl FnMut(&InstanceId) -> bool,
    ) {
        if let Scope::Only(instances) = &mut self.existing_instances {
            // Bound retained grants by live instances, not lifetime activations.
            instances.retain(is_running);
            instances.insert(instance);
        }
    }

    pub(crate) fn freeze(mut self) -> Result<Self> {
        if let Scope::Only(directories) = self.package_directories {
            let mut absolute = BTreeSet::new();
            for directory in directories {
                if directory.as_os_str().is_empty() {
                    return Err(Error::InvalidPolicy("empty package directory".into()));
                }
                let directory = std::path::absolute(directory)
                    .map_err(|error| Error::InvalidPolicy(error.to_string()))?;
                absolute.insert(directory);
            }
            self.package_directories = Scope::Only(absolute);
        }
        Ok(self)
    }

    pub(crate) fn check_config_read(&self) -> Result<()> {
        if self.config_read {
            Ok(())
        } else {
            Err(denied("configuration file reading", None))
        }
    }

    pub(crate) fn check_package(&self, directory: &Path) -> Result<()> {
        let allowed = match &self.package_directories {
            Scope::All => true,
            Scope::Only(directories) => directories.contains(directory),
        };
        if allowed {
            Ok(())
        } else {
            Err(denied(
                "package directory loading",
                Some(directory.display().to_string()),
            ))
        }
    }

    pub(crate) fn permits_dependency_start(&self) -> bool {
        self.dependency_start
    }

    pub(crate) fn check_dependency_start(&self, name: &str) -> Result<()> {
        if self.permits_dependency_start() {
            Ok(())
        } else {
            Err(denied("automatic dependency startup", Some(name.into())))
        }
    }

    pub(crate) fn check_existing(&self, instance: InstanceId) -> Result<()> {
        if self.existing_instances.contains(&instance) {
            Ok(())
        } else {
            Err(denied(
                "existing instance reuse",
                Some(format!("{instance:?}")),
            ))
        }
    }
}

fn denied(behavior: &'static str, target: Option<String>) -> Error {
    Error::BehaviorDenied { behavior, target }
}
