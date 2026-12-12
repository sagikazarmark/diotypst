use super::{PackageArchive, PackageArchiveError as Error, check};
use crate::{PackageBundle, PackageSpec, parse_file_path};
use typst_syntax::package::PackageManifest;

/// A checked manifest and its files, still independent of any namespace.
#[derive(Debug)]
pub struct InspectedPackage {
    manifest: PackageManifest,
    archive: PackageArchive,
}

impl PackageArchive {
    /// Inspect `typst.toml` at the root or inside one shared enclosing folder.
    /// Check the package name and entrypoint. The host chooses the namespace
    /// before Typst's spec and compiler checks in [`InspectedPackage::into_bundle`].
    pub fn inspect(mut self) -> Result<InspectedPackage, Error> {
        if !self.files().any(|(path, _)| path == "typst.toml")
            && let Some((first, _)) = self.files.first()
            && let Some(end) = first.find('/')
            && self
                .files()
                .all(|(path, _)| path.starts_with(&first[..=end]))
        {
            for (path, _) in &mut self.files {
                path.drain(..=end);
            }
        }
        let (_, data) = self
            .files()
            .find(|(path, _)| *path == "typst.toml")
            .ok_or(Error::MissingManifest)?;
        // Bound the TOML parser separately from large binary assets.
        check(data.len() as u64, 1 << 20, "manifest bytes")?;
        let text = std::str::from_utf8(data).map_err(|_| Error::InvalidManifest {
            message: "expected UTF-8 text".into(),
        })?;
        let manifest: PackageManifest =
            toml::from_str(text).map_err(|error| Error::InvalidManifest {
                message: error.to_string(),
            })?;
        let info = &manifest.package;
        if !typst_syntax::is_ident(&info.name) {
            return Err(Error::InvalidManifest {
                message: "invalid package name".into(),
            });
        }
        let entrypoint = parse_file_path(&info.entrypoint);
        if !entrypoint.is_some_and(|entry| {
            self.files()
                .any(|(path, _)| path == entry.get_without_slash())
        }) {
            return Err(Error::MissingEntrypoint {
                path: info.entrypoint.to_string(),
            });
        }
        Ok(InspectedPackage {
            manifest,
            archive: self,
        })
    }
}

impl InspectedPackage {
    /// The parsed manifest, including the package name, version and entrypoint.
    pub fn manifest(&self) -> &PackageManifest {
        &self.manifest
    }

    /// Complete the exact spec with the host's namespace (without `@`),
    /// validate it with Typst, and consume the files into a bundle.
    pub fn into_bundle(self, namespace: &str) -> Result<PackageBundle, Error> {
        let info = &self.manifest.package;
        let spec: PackageSpec = format!("@{namespace}/{}:{}", info.name, info.version)
            .parse()
            .map_err(|_| Error::InvalidNamespace {
                namespace: namespace.to_owned(),
            })?;
        self.manifest
            .validate(&spec)
            .map_err(|error| Error::InvalidManifest {
                message: error.to_string(),
            })?;
        self.archive.into_bundle(spec)
    }
}
