use crate::{PackageBundle, PackageBundleError, PackageSpec, VirtualPath};
use std::collections::BTreeSet;
use std::io::Read;

#[cfg(feature = "inspect")]
mod inspect;
mod tar_gz;
#[cfg(feature = "zip")]
mod zip;

#[cfg(feature = "inspect")]
pub use inspect::InspectedPackage;

/// Inclusive bounds for in-memory package expansion. Also limit the incoming
/// archive at the transport, before collecting it into a byte slice.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PackageArchiveLimits {
    /// Compressed input size (default 512 MiB).
    pub max_archive_bytes: u64,
    /// Members including directories and tar extension records (default 100,000).
    pub max_entries: u64,
    /// Expanded bytes per regular file (default 256 MiB).
    pub max_file_bytes: u64,
    /// Expanded data across all members (default 256 MiB).
    pub max_total_bytes: u64,
}

impl Default for PackageArchiveLimits {
    fn default() -> Self {
        Self {
            max_archive_bytes: 512 << 20,
            max_entries: 100_000,
            max_file_bytes: 256 << 20,
            max_total_bytes: 256 << 20,
        }
    }
}

impl PackageArchiveLimits {
    fn charge(&self, total: &mut u64, size: u64) -> Result<(), PackageArchiveError> {
        check(
            size,
            self.max_total_bytes - *total,
            "remaining expanded bytes",
        )?;
        *total += size;
        Ok(())
    }
}

fn check(value: u64, max: u64, resource: &'static str) -> Result<(), PackageArchiveError> {
    if value > max {
        return Err(PackageArchiveError::Limit { resource, max });
    }
    Ok(())
}

/// Expanded regular files, without an assumed package identity or manifest.
#[derive(Debug)]
pub struct PackageArchive {
    files: Vec<(String, Vec<u8>)>,
}

impl PackageArchive {
    /// Visit normalized relative names and their contents in archive order.
    pub fn files(&self) -> impl Iterator<Item = (&str, &[u8])> {
        self.files
            .iter()
            .map(|(name, data)| (name.as_str(), data.as_slice()))
    }

    /// Apply a host's file selection policy before inspecting the package.
    /// All original records have already been validated and charged.
    pub fn retain_files(&mut self, mut keep: impl FnMut(&str) -> bool) {
        self.files.retain(|(path, _)| keep(path));
    }

    fn new(files: Vec<(String, Vec<u8>)>) -> Result<Self, PackageArchiveError> {
        let mut paths = BTreeSet::new();
        for (path, _) in &files {
            if !paths.insert(path.as_str()) {
                return Err(PackageArchiveError::DuplicatePath { path: path.clone() });
            }
        }
        // A file cannot also contain another file. Look up the first possible
        // descendant; the next path after `a` might be `a.txt`, not `a/b`.
        for path in &paths {
            let prefix = format!("{path}/");
            if let Some(descendant) = paths
                .range(prefix.as_str()..)
                .next()
                .filter(|p| p.starts_with(&prefix))
            {
                return Err(PackageArchiveError::PathConflict {
                    ancestor: (*path).to_owned(),
                    descendant: (*descendant).to_owned(),
                });
            }
        }
        Ok(Self { files })
    }

    /// Assign a known registry spec as-is, without inspecting `typst.toml`
    /// or removing an enclosing directory.
    pub fn into_bundle(self, spec: PackageSpec) -> Result<PackageBundle, PackageArchiveError> {
        let mut builder = PackageBundle::builder(spec);
        for (path, data) in self.files {
            builder = builder.file(path, data);
        }
        builder.build().map_err(|error| match error {
            PackageBundleError::InvalidPath { path } => PackageArchiveError::InvalidPath { path },
            PackageBundleError::DuplicatePath { path } => {
                PackageArchiveError::DuplicatePath { path }
            }
        })
    }
}

// Inspect bytes before OS-specific path handling or Typst normalization:
// even an interior `..` can cause different unpackers to see different trees.
fn member_path(bytes: &[u8], directory: bool) -> Result<String, PackageArchiveError> {
    check(bytes.len() as u64, 4096, "path bytes")?;
    let path = std::str::from_utf8(bytes)
        .map_err(|_| PackageArchiveError::malformed("member name is not UTF-8"))?;
    let invalid = || PackageArchiveError::InvalidPath {
        path: path.to_owned(),
    };
    if path.is_empty()
        || path.starts_with('/')
        || path.contains(['\\', '\0'])
        || path.split('/').any(|part| {
            part == ".." || matches!(part.as_bytes(), [b'a'..=b'z' | b'A'..=b'Z', b':', ..])
        })
    {
        return Err(invalid());
    }
    let normalized = VirtualPath::new(path).map_err(|_| invalid())?;
    if normalized.is_root() && !directory {
        return Err(invalid());
    }
    Ok(normalized.get_without_slash().to_owned())
}

// Never trust the declared length for allocation or let a misreported ZIP
// size bypass the budget. Probe one byte past the declared end.
fn read_record(reader: impl Read, size: u64) -> Result<Vec<u8>, std::io::Error> {
    let mut data = Vec::new();
    reader.take(size.saturating_add(1)).read_to_end(&mut data)?;
    if data.len() as u64 != size {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "incorrect member length",
        ));
    }
    Ok(data)
}

impl PackageBundle {
    /// Parse a verbatim Typst Universe `.tar.gz` package archive into a Package Bundle.
    ///
    /// This accepts the archives served by the Typst Universe registry unchanged, so
    /// pre-downloaded archives can be embedded into a binary with `include_bytes!` and turned
    /// into Package Bundles at startup. Uses default [`PackageArchiveLimits`].
    /// Directories are ignored; links and other special files are rejected.
    pub fn from_tar_gz(
        spec: PackageSpec,
        bytes: impl AsRef<[u8]>,
    ) -> Result<PackageBundle, PackageArchiveError> {
        PackageArchive::from_tar_gz(bytes.as_ref(), PackageArchiveLimits::default())?
            .into_bundle(spec)
    }
}

/// A package archive parsing failure.
#[derive(Clone, Debug, Eq, PartialEq, thiserror::Error)]
#[non_exhaustive]
pub enum PackageArchiveError {
    /// A size or record count exceeded an inclusive limit.
    #[error("package archive exceeds the {resource} limit ({max})")]
    Limit { resource: &'static str, max: u64 },

    /// Two file entries would require one file to be a directory.
    #[error("archive file `{ancestor}` conflicts with descendant `{descendant}`")]
    PathConflict {
        ancestor: String,
        descendant: String,
    },

    /// The ZIP container could not be decoded.
    #[cfg(feature = "zip")]
    #[error("the bytes could not be read as a ZIP archive: {message}")]
    Zip { message: String },

    /// No root manifest after removing at most one common directory.
    #[cfg(feature = "inspect")]
    #[error("missing typst.toml at the package root")]
    MissingManifest,

    /// The package manifest could not be parsed or validated.
    #[cfg(feature = "inspect")]
    #[error("invalid typst.toml: {message}")]
    InvalidManifest { message: String },

    /// The entrypoint does not resolve to a file in this package.
    #[cfg(feature = "inspect")]
    #[error("missing package entrypoint `{path}`")]
    MissingEntrypoint { path: String },

    /// The host did not supply a valid Typst namespace.
    #[cfg(feature = "inspect")]
    #[error("invalid package namespace `{namespace}`")]
    InvalidNamespace { namespace: String },

    /// The bytes could not be read as a gzip-compressed tar archive.
    #[error("the bytes could not be read as a gzip-compressed tar archive: {message}")]
    Archive {
        /// What went wrong while reading the archive.
        message: String,
    },

    /// An archive entry path is not root-relative inside the package.
    #[error("archive entry path `{path}` is not root-relative inside the package")]
    InvalidPath {
        /// The rejected archive entry path.
        path: String,
    },

    /// More than one archive entry has the same package-internal path.
    #[error("more than one archive entry has the path `{path}`")]
    DuplicatePath {
        /// The path that appeared more than once.
        path: String,
    },
}

impl PackageArchiveError {
    fn malformed(error: impl ToString) -> Self {
        Self::Archive {
            message: error.to_string(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spec(spec: &str) -> PackageSpec {
        spec.parse().expect("test spec should parse")
    }

    fn tar_gz(entries: &[(&str, &[u8])]) -> Vec<u8> {
        let encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
        let mut builder = tar::Builder::new(encoder);

        for (path, bytes) in entries {
            let mut header = tar::Header::new_ustar();
            header.set_size(bytes.len() as u64);
            header.set_mode(0o644);
            header.set_cksum();
            builder
                .append_data(&mut header, path, *bytes)
                .expect("test archive entry should append");
        }

        builder
            .into_inner()
            .expect("test archive should finish")
            .finish()
            .expect("test archive should compress")
    }

    #[test]
    fn from_tar_gz_round_trips_package_files() {
        let archive = tar_gz(&[
            ("typst.toml", b"[package]".as_slice()),
            ("src/lib.typ", b"#let answer = 42".as_slice()),
        ]);

        let bundle = PackageBundle::from_tar_gz(spec("@preview/example:0.1.0"), &archive)
            .expect("archive should parse");

        assert_eq!(bundle.spec(), &spec("@preview/example:0.1.0"));
        assert_eq!(
            bundle.file_bytes("typst.toml"),
            Some(b"[package]".as_slice())
        );
        assert_eq!(
            bundle.file_bytes("src/lib.typ"),
            Some(b"#let answer = 42".as_slice())
        );
    }

    #[test]
    fn from_tar_gz_rejects_escaping_paths() {
        // `tar::Builder` refuses to create `..` paths, so write the header name directly to
        // simulate a hostile archive.
        let name = "../evil.typ";
        let data = b"evil";
        let mut header = tar::Header::new_ustar();
        header.set_size(data.len() as u64);
        header.set_mode(0o644);
        header.as_old_mut().name[..name.len()].copy_from_slice(name.as_bytes());
        header.set_cksum();

        let mut tar_bytes = Vec::new();
        tar_bytes.extend_from_slice(header.as_bytes());
        tar_bytes.extend_from_slice(data);
        tar_bytes.resize(tar_bytes.len().div_ceil(512) * 512, 0);
        tar_bytes.extend_from_slice(&[0u8; 1024]);

        let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
        std::io::Write::write_all(&mut encoder, &tar_bytes).unwrap();
        let archive = encoder.finish().unwrap();

        let result = PackageBundle::from_tar_gz(spec("@preview/example:0.1.0"), &archive);

        assert_eq!(
            result,
            Err(PackageArchiveError::InvalidPath {
                path: "../evil.typ".to_owned()
            })
        );
    }

    #[test]
    fn from_tar_gz_rejects_duplicate_paths() {
        let archive = tar_gz(&[
            ("lib.typ", b"one".as_slice()),
            ("lib.typ", b"two".as_slice()),
        ]);

        let result = PackageBundle::from_tar_gz(spec("@preview/example:0.1.0"), &archive);

        assert_eq!(
            result,
            Err(PackageArchiveError::DuplicatePath {
                path: "lib.typ".to_owned()
            })
        );
    }

    #[test]
    fn from_tar_gz_rejects_garbage_bytes() {
        let result = PackageBundle::from_tar_gz(spec("@preview/example:0.1.0"), b"not an archive");

        assert!(matches!(result, Err(PackageArchiveError::Archive { .. })));
    }
}
