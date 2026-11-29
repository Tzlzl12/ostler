//! Portable collection declarations and immutable, uncompiled package references.

use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Component, Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::{COMPONENT_FILE, MANIFEST_FILE, MAX_TEXT_BYTES, PackageId};
use crate::{Error, Limits, ManagementError, Manifest, observation::StageGuard};

/// Bounds applied independently to an index and to each package it declares.
#[derive(Clone, Copy, Debug)]
pub struct CollectionLimits {
    pub max_index_bytes: usize,
    pub max_packages: usize,
    pub max_component_bytes: usize,
}

impl Default for CollectionLimits {
    fn default() -> Self {
        Self {
            max_index_bytes: 8 * 1024 * 1024,
            max_packages: 1024,
            max_component_bytes: Limits::default().max_component_bytes,
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum CollectionError {
    #[error("collection IO failed at {path}: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("not a regular file: {0}")]
    NotRegularFile(PathBuf),
    /// `actual` is the observed limit+1 prefix, not the complete file size.
    #[error("{path} exceeds {limit} bytes (observed at least {actual})")]
    TooLarge {
        path: PathBuf,
        limit: usize,
        actual: usize,
    },
    #[error("not UTF-8: {path}")]
    Utf8 {
        path: PathBuf,
        #[source]
        source: std::string::FromUtf8Error,
    },
    #[error("invalid collection index: {0}")]
    Syntax(#[source] Box<toml::de::Error>),
    #[error("cannot serialize collection index: {0}")]
    Serialization(#[from] toml::ser::Error),
    #[error("unsupported collection format version: {0}")]
    UnsupportedVersion(u32),
    #[error("collection contains {actual} packages, maximum is {limit}")]
    TooManyPackages { limit: usize, actual: usize },
    #[error("invalid relative package directory: {0}")]
    InvalidPath(PathBuf),
    #[error("duplicate package directory: {0}")]
    DuplicatePath(PathBuf),
    #[error("duplicate package identity: {0:?}")]
    DuplicatePackage(PackageId),
    #[error("package not declared in collection: {0:?}")]
    UnknownPackage(PackageId),
    #[error("invalid SHA-256 digest for package directory: {0}")]
    InvalidDigest(PathBuf),
    #[error("component SHA-256 digest differs from package declaration: {0}")]
    DigestMismatch(PathBuf),
    #[error("package manifests disagree at {0}")]
    ManifestMismatch(PathBuf),
    #[error("invalid package metadata at {path}: {source}")]
    Metadata {
        path: PathBuf,
        #[source]
        source: Error,
    },
    #[error("package reading failed: {0}")]
    Reading(#[source] Box<ManagementError>),
}

impl From<ManagementError> for CollectionError {
    fn from(error: ManagementError) -> Self {
        match error {
            ManagementError::Io { path, source } => Self::Io { path, source },
            ManagementError::NotRegularFile(path) => Self::NotRegularFile(path),
            ManagementError::TooLarge {
                path,
                limit,
                actual,
            } => Self::TooLarge {
                path,
                limit,
                actual,
            },
            ManagementError::Utf8 { path, source } => Self::Utf8 { path, source },
            other => Self::Reading(Box::new(other)),
        }
    }
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Index {
    format_version: u32,
    packages: Vec<Entry>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Entry {
    path: PathBuf,
    sha256: String,
    manifest: Manifest,
}

#[derive(Debug)]
struct PackageSnapshot {
    directory: PathBuf,
    manifest: Manifest,
    origin: SnapshotOrigin,
}

#[derive(Debug)]
enum SnapshotOrigin {
    ExpectedDigest([u8; 32]),
    Directory(u64),
}

/// An immutable declaration snapshot, not a compiled artifact or a live file binding.
#[derive(Clone, Debug)]
pub struct PackageRef(Arc<PackageSnapshot>);

impl PackageRef {
    /// Read the package declaration without accessing its component.
    /// The component is read and verified when a Kernel prepares this source.
    pub fn read(directory: impl AsRef<Path>) -> Result<Self, ManagementError> {
        static NEXT_SNAPSHOT: AtomicU64 = AtomicU64::new(0);

        let requested = directory.as_ref();
        let directory = std::path::absolute(requested).map_err(|source| ManagementError::Io {
            path: requested.to_owned(),
            source,
        })?;
        let manifest = super::read_package_manifest(&directory)?;
        Ok(Self(Arc::new(PackageSnapshot {
            directory,
            manifest,
            origin: SnapshotOrigin::Directory(NEXT_SNAPSHOT.fetch_add(1, Ordering::Relaxed)),
        })))
    }

    /// Declare a package from host metadata without reading its files.
    ///
    /// Relative directories are anchored to the current working directory now.
    /// The manifest is validated here. The digest is an expected SHA-256 of
    /// `plugin.wasm`; preparing this source requires the same authorization and
    /// content verification as a package declared by a collection index.
    pub fn from_declaration(
        directory: impl AsRef<Path>, manifest: Manifest, expected_sha256: [u8; 32],
    ) -> Result<Self, CollectionError> {
        let directory = directory.as_ref();
        let directory = std::path::absolute(directory).map_err(|source| CollectionError::Io {
            path: directory.to_owned(),
            source,
        })?;
        manifest
            .validate()
            .map_err(|source| CollectionError::Metadata {
                path: directory.clone(),
                source,
            })?;
        Ok(Self(Arc::new(PackageSnapshot {
            directory,
            manifest,
            origin: SnapshotOrigin::ExpectedDigest(expected_sha256),
        })))
    }

    pub fn identity(&self) -> PackageId {
        identity(&self.0.manifest)
    }

    pub fn manifest(&self) -> &Manifest {
        &self.0.manifest
    }

    pub fn directory(&self) -> &Path {
        &self.0.directory
    }

    pub(crate) fn digest(&self) -> Option<&[u8; 32]> {
        match &self.0.origin {
            SnapshotOrigin::ExpectedDigest(digest) => Some(digest),
            SnapshotOrigin::Directory(_) => None,
        }
    }

    pub(crate) fn local_identity(&self) -> Option<u64> {
        match self.0.origin {
            SnapshotOrigin::ExpectedDigest(_) => None,
            SnapshotOrigin::Directory(id) => Some(id),
        }
    }
}

/// An index read without opening any of its declared package files.
///
/// Paths must be trusted and stable. Symlinks follow operating-system rules;
/// this is not a sandbox against concurrent filesystem changes.
#[derive(Clone, Debug)]
pub struct PluginCollection {
    directory: PathBuf,
    packages: BTreeMap<PackageId, PackageRef>,
}

impl PluginCollection {
    /// Resolve and read only the named, bounded index. No directory scan occurs.
    pub fn read(
        index_path: impl AsRef<Path>, limits: &CollectionLimits,
    ) -> Result<Self, CollectionError> {
        let guard = StageGuard::trace("collection_read");
        let result = guard.scope(|| {
            let index_path = index_path.as_ref();
            let absolute = fs::canonicalize(index_path).map_err(|source| CollectionError::Io {
                path: index_path.to_owned(),
                source,
            })?;
            let text = read_text(&absolute, limits.max_index_bytes)?;
            let index: Index =
                toml::from_str(&text).map_err(|error| CollectionError::Syntax(Box::new(error)))?;
            let directory = absolute
                .parent()
                .expect("absolute file has a parent")
                .to_owned();
            Self::from_index(directory, index, limits)
        });
        guard.finish_result(&result);
        result
    }

    fn from_index(
        directory: PathBuf, index: Index, limits: &CollectionLimits,
    ) -> Result<Self, CollectionError> {
        if index.format_version != 1 {
            return Err(CollectionError::UnsupportedVersion(index.format_version));
        }
        check_count(index.packages.len(), limits)?;
        let mut paths = BTreeSet::new();
        let mut packages = BTreeMap::new();
        for entry in index.packages {
            let path = relative_path(&entry.path)?;
            if !paths.insert(path.clone()) {
                return Err(CollectionError::DuplicatePath(path));
            }
            let digest = parse_digest(&entry.sha256, &path)?;
            let package =
                PackageRef::from_declaration(directory.join(path), entry.manifest, digest)?;
            let identity = package.identity();
            if packages.insert(identity.clone(), package).is_some() {
                return Err(CollectionError::DuplicatePackage(identity));
            }
        }
        Ok(Self {
            directory,
            packages,
        })
    }

    /// The fixed absolute directory containing the index, used for host authorization.
    pub fn directory(&self) -> &Path {
        &self.directory
    }

    pub fn packages(&self) -> impl ExactSizeIterator<Item = &PackageRef> {
        self.packages.values()
    }

    pub fn package(&self, identity: &PackageId) -> Result<PackageRef, CollectionError> {
        self.packages
            .get(identity)
            .cloned()
            .ok_or_else(|| CollectionError::UnknownPackage(identity.clone()))
    }
}

/// Generate deterministic TOML from an explicit package list; never write files.
///
/// Both manifests are checked against the very same bounded component bytes that
/// are hashed. The resulting index does not replace runtime ABI validation.
pub fn build_collection_index(
    root: impl AsRef<Path>, relative_package_dirs: impl IntoIterator<Item = impl AsRef<Path>>,
    limits: &CollectionLimits,
) -> Result<String, CollectionError> {
    let guard = StageGuard::trace("collection_index_build");
    let result =
        guard.scope(|| {
            let root = root.as_ref();
            let mut entries = BTreeMap::new();
            let mut identities = BTreeSet::new();
            for directory in relative_package_dirs {
                check_count(entries.len().saturating_add(1), limits)?;
                let path = relative_path(directory.as_ref())?;
                if entries.contains_key(&path) {
                    return Err(CollectionError::DuplicatePath(path));
                }
                let directory = root.join(&path);
                let manifest_path = directory.join(MANIFEST_FILE);
                let manifest = Manifest::parse(&read_text(&manifest_path, MAX_TEXT_BYTES)?)
                    .map_err(|source| CollectionError::Metadata {
                        path: manifest_path,
                        source,
                    })?;
                let identity = identity(&manifest);
                if !identities.insert(identity.clone()) {
                    return Err(CollectionError::DuplicatePackage(identity));
                }
                let component_path = directory.join(COMPONENT_FILE);
                let bytes = read_bytes(&component_path, limits.max_component_bytes)?;
                validate_embedded(&manifest, &bytes, &component_path)?;
                entries.insert(
                    path.clone(),
                    Entry {
                        path,
                        sha256: encode_digest(&digest(&bytes)),
                        manifest,
                    },
                );
            }
            let text = toml::to_string(&Index {
                format_version: 1,
                packages: entries.into_values().collect(),
            })?;
            if text.len() > limits.max_index_bytes {
                return Err(CollectionError::TooLarge {
                    path: root.to_owned(),
                    limit: limits.max_index_bytes,
                    actual: text.len(),
                });
            }
            Ok(text)
        });
    guard.finish_result(&result);
    result
}

pub(super) fn digest(bytes: &[u8]) -> [u8; 32] {
    Sha256::digest(bytes).into()
}

pub(super) fn validate_embedded(
    manifest: &Manifest, bytes: &[u8], path: &Path,
) -> Result<(), CollectionError> {
    let embedded = Manifest::from_wasm(bytes).map_err(|source| CollectionError::Metadata {
        path: path.to_owned(),
        source,
    })?;
    if embedded != *manifest {
        return Err(CollectionError::ManifestMismatch(path.to_owned()));
    }
    Ok(())
}

fn identity(manifest: &Manifest) -> PackageId {
    PackageId {
        id: manifest.id.clone(),
        version: manifest.version.clone(),
    }
}

fn check_count(actual: usize, limits: &CollectionLimits) -> Result<(), CollectionError> {
    if actual > limits.max_packages {
        return Err(CollectionError::TooManyPackages {
            limit: limits.max_packages,
            actual,
        });
    }
    Ok(())
}

fn relative_path(path: &Path) -> Result<PathBuf, CollectionError> {
    if path.as_os_str().is_empty() {
        return Err(CollectionError::InvalidPath(path.to_owned()));
    }
    let mut normalized = PathBuf::new();
    for part in path.components() {
        match part {
            Component::Normal(name) => normalized.push(name),
            Component::CurDir => {}
            _ => return Err(CollectionError::InvalidPath(path.to_owned())),
        }
    }
    if normalized.as_os_str().is_empty() {
        normalized.push(".");
    }
    Ok(normalized)
}

fn parse_digest(text: &str, path: &Path) -> Result<[u8; 32], CollectionError> {
    if text.len() != 64 {
        return Err(CollectionError::InvalidDigest(path.to_owned()));
    }
    let mut result = [0; 32];
    let (pairs, _) = text.as_bytes().as_chunks::<2>();
    for (output, &[high, low]) in result.iter_mut().zip(pairs) {
        let nibble = |byte: u8| match byte {
            b'0'..=b'9' => Some(byte - b'0'),
            b'a'..=b'f' => Some(byte - b'a' + 10),
            b'A'..=b'F' => Some(byte - b'A' + 10),
            _ => None,
        };
        let high = nibble(high).ok_or_else(|| CollectionError::InvalidDigest(path.to_owned()))?;
        let low = nibble(low).ok_or_else(|| CollectionError::InvalidDigest(path.to_owned()))?;
        *output = (high << 4) | low;
    }
    Ok(result)
}

fn encode_digest(digest: &[u8; 32]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut output = String::with_capacity(64);
    for byte in digest {
        output.push(HEX[(byte >> 4) as usize] as char);
        output.push(HEX[(byte & 15) as usize] as char);
    }
    output
}

fn read_text(path: &Path, limit: usize) -> Result<String, CollectionError> {
    String::from_utf8(read_bytes(path, limit)?).map_err(|source| CollectionError::Utf8 {
        path: path.to_owned(),
        source,
    })
}

fn read_bytes(path: &Path, limit: usize) -> Result<Vec<u8>, CollectionError> {
    super::read_bytes(path, limit).map_err(CollectionError::from)
}

#[cfg(test)]
mod tests {
    use std::{
        borrow::Cow,
        sync::atomic::{AtomicU64, Ordering},
    };

    use super::*;

    static NEXT_DIRECTORY: AtomicU64 = AtomicU64::new(0);

    struct Directory(PathBuf);

    impl Directory {
        fn new() -> Self {
            let path = std::env::temp_dir().join(format!(
                "ostler-collection-{}-{}",
                std::process::id(),
                NEXT_DIRECTORY.fetch_add(1, Ordering::Relaxed),
            ));
            fs::create_dir_all(&path).unwrap();
            Self(path)
        }

        fn package(&self, path: &str, id: &str) -> Vec<u8> {
            let directory = self.0.join(path);
            fs::create_dir_all(&directory).unwrap();
            let text = format!("id = {id:?}\nversion = \"1.0.0\"\n");
            fs::write(directory.join(MANIFEST_FILE), &text).unwrap();
            let bytes = component_with_manifest(&text);
            fs::write(directory.join(COMPONENT_FILE), &bytes).unwrap();
            bytes
        }

        fn read(
            &self, index: &str, limits: &CollectionLimits,
        ) -> Result<PluginCollection, CollectionError> {
            let path = self.0.join("collection.toml");
            fs::write(&path, index).unwrap();
            PluginCollection::read(path, limits)
        }
    }

    impl Drop for Directory {
        fn drop(&mut self) {
            fs::remove_dir_all(&self.0).unwrap();
        }
    }

    fn component_with_manifest(text: &str) -> Vec<u8> {
        let mut component = wasm_encoder::Component::new();
        component.section(&wasm_encoder::CustomSection {
            name: Cow::Borrowed("kernel.plugin.manifest.v1"),
            data: Cow::Borrowed(text.as_bytes()),
        });
        component.finish()
    }

    fn entry(path: &str, id: &str) -> String {
        format!(
            "[[packages]]\npath = {path:?}\nsha256 = {:?}\n[packages.manifest]\nid = {id:?}\nversion = \"1.0.0\"\n",
            "00".repeat(32),
        )
    }

    #[test]
    fn generated_index_is_deterministic_and_read_is_declaration_only() {
        let directory = Directory::new();
        let bytes = directory.package("a", "pkg.a");
        directory.package("b", "pkg.b");
        let limits = CollectionLimits::default();
        let first = build_collection_index(&directory.0, ["b", "a"], &limits).unwrap();
        let second = build_collection_index(&directory.0, ["a", "b"], &limits).unwrap();
        assert_eq!(first, second);
        fs::remove_dir_all(directory.0.join("a")).unwrap();
        fs::remove_dir_all(directory.0.join("b")).unwrap();
        let collection = directory.read(&first, &limits).unwrap();
        assert_eq!(collection.packages().len(), 2);
        assert_eq!(collection.directory(), directory.0);
        let identity = PackageId {
            id: "pkg.a".into(),
            version: semver::Version::new(1, 0, 0),
        };
        let package = collection.package(&identity).unwrap();
        assert_eq!(package.directory(), directory.0.join("a"));
        assert_eq!(package.digest(), Some(&digest(&bytes)));
        let cloned = package.clone();
        drop(collection);
        assert_eq!(cloned.identity(), identity);
    }

    #[test]
    fn sha256_uses_standard_digest_and_accepts_hex_case() {
        let expected = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
        assert_eq!(encode_digest(&digest(b"abc")), expected);
        assert_eq!(
            parse_digest(expected, Path::new(".")).unwrap(),
            digest(b"abc")
        );
        assert_eq!(
            parse_digest(&expected.to_uppercase(), Path::new(".")).unwrap(),
            digest(b"abc")
        );
        for text in ["a".repeat(63), "g".repeat(64), "é".repeat(32)] {
            assert!(matches!(
                parse_digest(&text, Path::new(".")),
                Err(CollectionError::InvalidDigest(_))
            ));
        }
    }

    #[test]
    fn rejects_unknown_fields_versions_and_invalid_nested_manifests() {
        let directory = Directory::new();
        let limits = CollectionLimits::default();
        for text in [
            "format_version = 1\npackages = []\nunknown = 1\n".to_owned(),
            format!(
                "format_version = 1\n{}",
                entry(".", "pkg").replace("sha256 =", "unknown = 1\nsha256 =")
            ),
            format!("format_version = 1\n{}unknown = 1\n", entry(".", "pkg")),
        ] {
            assert!(matches!(
                directory.read(&text, &limits),
                Err(CollectionError::Syntax(_))
            ));
        }
        assert!(matches!(
            directory.read("format_version = 2\npackages = []", &limits),
            Err(CollectionError::UnsupportedVersion(2)),
        ));
        let invalid = format!("format_version = 1\n{}", entry(".", ""));
        assert!(matches!(
            directory.read(&invalid, &limits),
            Err(CollectionError::Metadata { .. })
        ));
    }

    #[test]
    fn rejects_duplicate_identities_and_normalized_paths() {
        let directory = Directory::new();
        let limits = CollectionLimits::default();
        let duplicate_identity = format!(
            "format_version = 1\n{}{}",
            entry("a", "pkg"),
            entry("b", "pkg")
        );
        assert!(matches!(
            directory.read(&duplicate_identity, &limits),
            Err(CollectionError::DuplicatePackage(_))
        ));
        let duplicate_path = format!(
            "format_version = 1\n{}{}",
            entry("a", "pkg.a"),
            entry("./a", "pkg.b")
        );
        assert!(matches!(
            directory.read(&duplicate_path, &limits),
            Err(CollectionError::DuplicatePath(_))
        ));
        for path in ["", "/absolute", "../outside", "a/../outside"] {
            let text = format!("format_version = 1\n{}", entry(path, "pkg"));
            assert!(matches!(
                directory.read(&text, &limits),
                Err(CollectionError::InvalidPath(_))
            ));
            assert!(matches!(
                build_collection_index(&directory.0, [path], &limits),
                Err(CollectionError::InvalidPath(_))
            ));
        }
        let root = format!("format_version = 1\n{}", entry(".", "pkg"));
        assert!(directory.read(&root, &limits).is_ok());
    }

    #[test]
    fn enforces_index_package_count_and_component_bounds() {
        let directory = Directory::new();
        let bytes = directory.package(".", "pkg");
        let defaults = CollectionLimits::default();
        let index = build_collection_index(&directory.0, ["."], &defaults).unwrap();
        let exact = CollectionLimits {
            max_index_bytes: index.len(),
            max_packages: 1,
            max_component_bytes: bytes.len(),
        };
        assert!(directory.read(&index, &exact).is_ok());
        assert_eq!(
            build_collection_index(&directory.0, ["."], &exact).unwrap(),
            index
        );
        let small_index = CollectionLimits {
            max_index_bytes: index.len() - 1,
            ..exact
        };
        assert!(
            matches!(directory.read(&index, &small_index), Err(CollectionError::TooLarge { actual, .. }) if actual == index.len())
        );
        assert!(matches!(
            build_collection_index(&directory.0, ["."], &small_index),
            Err(CollectionError::TooLarge { .. })
        ));
        let no_packages = CollectionLimits {
            max_packages: 0,
            ..exact
        };
        assert!(matches!(
            directory.read(&index, &no_packages),
            Err(CollectionError::TooManyPackages { .. })
        ));
        assert!(matches!(
            build_collection_index(&directory.0, ["missing"], &no_packages),
            Err(CollectionError::TooManyPackages { .. })
        ));
        let small_component = CollectionLimits {
            max_component_bytes: bytes.len() - 1,
            ..exact
        };
        assert!(matches!(
            build_collection_index(&directory.0, ["."], &small_component),
            Err(CollectionError::TooLarge { .. })
        ));
    }

    #[test]
    fn generator_requires_matching_final_embedded_metadata() {
        let directory = Directory::new();
        directory.package(".", "external");
        let limits = CollectionLimits::default();
        let component = directory.0.join(COMPONENT_FILE);
        fs::write(
            &component,
            component_with_manifest("id = \"other\"\nversion = \"1.0.0\"\n"),
        )
        .unwrap();
        assert!(matches!(
            build_collection_index(&directory.0, ["."], &limits),
            Err(CollectionError::ManifestMismatch(_))
        ));
        fs::write(&component, wasm_encoder::Component::new().finish()).unwrap();
        assert!(matches!(
            build_collection_index(&directory.0, ["."], &limits),
            Err(CollectionError::Metadata { .. })
        ));
        fs::write(&component, b"not wasm").unwrap();
        assert!(matches!(
            build_collection_index(&directory.0, ["."], &limits),
            Err(CollectionError::Metadata { .. })
        ));
    }

    #[cfg(unix)]
    #[test]
    fn read_pins_the_actual_collection_root_across_symlink_switches() {
        use std::os::unix::fs::symlink;

        let directory = Directory::new();
        let bytes_a = directory.package("release-a/plugin", "pkg.a");
        directory.package("release-b/plugin", "pkg.b");
        let limits = CollectionLimits::default();
        for release in ["release-a", "release-b"] {
            let root = directory.0.join(release);
            let index = build_collection_index(&root, ["plugin"], &limits).unwrap();
            fs::write(root.join("collection.toml"), index).unwrap();
        }
        let current = directory.0.join("current");
        symlink("release-a", &current).unwrap();
        let collection_a =
            PluginCollection::read(current.join("collection.toml"), &limits).unwrap();
        let package_a = collection_a.packages().next().unwrap().clone();
        let release_a = fs::canonicalize(directory.0.join("release-a")).unwrap();
        assert_eq!(collection_a.directory(), release_a);
        assert_eq!(package_a.directory(), release_a.join("plugin"));

        fs::remove_file(&current).unwrap();
        symlink("release-b", &current).unwrap();
        let collection_b =
            PluginCollection::read(current.join("collection.toml"), &limits).unwrap();
        assert_eq!(
            collection_b.directory(),
            fs::canonicalize(directory.0.join("release-b")).unwrap()
        );
        assert_eq!(package_a.directory(), release_a.join("plugin"));
        assert_eq!(
            fs::read(package_a.directory().join(COMPONENT_FILE)).unwrap(),
            bytes_a
        );
    }

    #[test]
    fn rejects_missing_special_and_non_utf8_indexes() {
        let directory = Directory::new();
        let limits = CollectionLimits::default();
        assert!(matches!(
            PluginCollection::read(directory.0.join("missing"), &limits),
            Err(CollectionError::Io { .. })
        ));
        assert!(matches!(
            PluginCollection::read(&directory.0, &limits),
            Err(CollectionError::NotRegularFile(_))
        ));
        fs::write(directory.0.join("collection.toml"), [0xff]).unwrap();
        assert!(matches!(
            PluginCollection::read(directory.0.join("collection.toml"), &limits),
            Err(CollectionError::Utf8 { .. })
        ));
    }
}
