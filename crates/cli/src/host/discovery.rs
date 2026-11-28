use std::{
    collections::{BTreeMap, BTreeSet, btree_map::Entry},
    fmt, fs,
    io::ErrorKind,
    path::{Path, PathBuf},
};

use ostler::{
    CollectionLimits, Manifest, PackageId, PackageRef, PluginCollection, ProvidedCapability,
};
use serde::Deserialize;

use super::{
    HostResult, check_format_version,
    description::{CommandDescription, Descriptions},
    read_toml,
};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ToolConfig {
    format_version: i64,
    #[serde(default)]
    plugin_dirs: Vec<PathBuf>,
    #[serde(default)]
    packages: Vec<PathBuf>,
    #[serde(default)]
    collections: Vec<PathBuf>,
}

pub(crate) struct DiscoveredPackage {
    pub(super) package: PackageRef,
    descriptions: Descriptions,
}

pub(crate) struct Tool<'a> {
    pub(super) package_index: usize,
    pub manifest: &'a Manifest,
    pub capability: &'a str,
    pub provided: &'a ProvidedCapability,
    pub method: &'a str,
    pub description: Option<&'a CommandDescription>,
}

impl DiscoveredPackage {
    fn tools(&self, package_index: usize) -> impl Iterator<Item = Tool<'_>> {
        let manifest = self.package.manifest();
        manifest
            .provides
            .iter()
            .flat_map(move |(capability, provided)| {
                provided.commands.keys().map(move |method| Tool {
                    package_index,
                    manifest,
                    capability,
                    provided,
                    method,
                    description: self.descriptions.command(capability, method),
                })
            })
    }
}

impl fmt::Display for Tool<'_> {
    fn fmt(&self, output: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            output,
            "{} {}  {} {}  {}",
            self.manifest.id,
            self.manifest.version,
            self.capability,
            self.provided.version,
            self.method
        )
    }
}

pub(crate) fn tools(packages: &[DiscoveredPackage]) -> impl Iterator<Item = Tool<'_>> {
    packages
        .iter()
        .enumerate()
        .flat_map(|(index, package)| package.tools(index))
}

pub(crate) fn discover(config_path: &Path) -> HostResult<Vec<DiscoveredPackage>> {
    let config_path = std::path::absolute(config_path)?;
    let config: ToolConfig = read_toml(&config_path)?;
    check_format_version(&config_path, config.format_version)?;
    let base = config_path.parent().expect("configuration is a file");
    let resolve = |path| std::path::absolute(base.join(path));
    let mut directories = config
        .packages
        .into_iter()
        .map(resolve)
        .collect::<Result<BTreeSet<_>, _>>()?;
    let scan_roots = config
        .plugin_dirs
        .into_iter()
        .map(resolve)
        .collect::<Result<BTreeSet<_>, _>>()?;
    let indexes = config
        .collections
        .into_iter()
        .map(resolve)
        .collect::<Result<BTreeSet<_>, _>>()?;

    for root in scan_roots {
        scan_directory(&root, &mut directories)
            .map_err(|error| format!("cannot scan {}: {error}", root.display()))?;
    }

    let mut packages = BTreeMap::new();
    for directory in directories {
        let package = PackageRef::read(&directory)?;
        insert_package(&mut packages, package, directory)?;
    }
    let limits = CollectionLimits::default();
    for index in indexes {
        for package in PluginCollection::read(&index, &limits)?.packages() {
            insert_package(&mut packages, package.clone(), index.clone())?;
        }
    }

    packages
        .into_values()
        .map(|(package, _)| {
            let descriptions = Descriptions::read(&package)?;
            Ok(DiscoveredPackage {
                package,
                descriptions,
            })
        })
        .collect()
}

fn scan_directory(root: &Path, directories: &mut BTreeSet<PathBuf>) -> std::io::Result<()> {
    for entry in fs::read_dir(root)? {
        let entry = entry?;
        if !entry.file_type()?.is_dir() {
            continue;
        }
        let directory = entry.path();
        match fs::symlink_metadata(directory.join("plugin.toml")) {
            Ok(_) => {
                directories.insert(directory);
            }
            Err(error) if error.kind() == ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
    }
    Ok(())
}

fn insert_package(
    packages: &mut BTreeMap<PackageId, (PackageRef, PathBuf)>, package: PackageRef, source: PathBuf,
) -> HostResult<()> {
    match packages.entry(package.identity()) {
        Entry::Vacant(entry) => {
            entry.insert((package, source));
            Ok(())
        }
        Entry::Occupied(entry) => {
            let identity = entry.key();
            Err(format!(
                "duplicate package {} {} from {} and {}",
                identity.id,
                identity.version,
                entry.get().1.display(),
                source.display()
            )
            .into())
        }
    }
}
