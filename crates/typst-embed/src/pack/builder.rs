use super::{ProjectPack, ProjectPackError, ProjectPackMetadata, archive_error};
use crate::{PackageBundle, Project};
use std::collections::HashSet;
use typst_pack::{Pack, PackIssue};

/// Builder for a [`ProjectPack`].
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ProjectPackBuilder {
    project: Project,
    package_bundles: Vec<PackageBundle>,
    external_package_bundles: Vec<PackageBundle>,
    fonts: Vec<BuilderFont>,
    metadata: Option<ProjectPackMetadata>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
struct BuilderFont {
    data: Vec<u8>,
    embedded: bool,
}

impl ProjectPackBuilder {
    pub(super) fn new(project: Project) -> Self {
        Self {
            project,
            package_bundles: Vec::new(),
            external_package_bundles: Vec::new(),
            fonts: Vec::new(),
            metadata: None,
        }
    }

    /// Vendor a Package Bundle inside the pack.
    pub fn package_bundle(mut self, bundle: PackageBundle) -> Self {
        self.package_bundles.push(bundle);
        self
    }

    /// Vendor Package Bundles inside the pack.
    pub fn package_bundles(mut self, bundles: impl IntoIterator<Item = PackageBundle>) -> Self {
        self.package_bundles.extend(bundles);
        self
    }

    /// Record a complete Package Bundle as an external package tree without
    /// vendoring its files.
    ///
    /// The files provide the exact tree identity required by the pack format.
    /// They are inspected while building but are not stored in the archive.
    pub fn external_package_bundle(mut self, bundle: PackageBundle) -> Self {
        self.external_package_bundles.push(bundle);
        self
    }

    /// Embed a font container (a font file or collection) at this position in
    /// the pack's font order; every face it holds becomes available.
    ///
    /// A container already added to the builder keeps its first position and
    /// disposition.
    pub fn font_file(self, bytes: impl Into<Vec<u8>>) -> Self {
        self.font_container(bytes.into(), true)
    }

    /// Record a complete font container as external, at this position in the
    /// pack's font order, without embedding its bytes.
    ///
    /// The bytes provide the exact container identity required by the pack
    /// format. A container already added to the builder keeps its first
    /// position and disposition.
    pub fn external_font_file(self, bytes: impl Into<Vec<u8>>) -> Self {
        self.font_container(bytes.into(), false)
    }

    /// Attach descriptive metadata to the pack.
    pub fn metadata(mut self, metadata: ProjectPackMetadata) -> Self {
        self.metadata = Some(metadata);
        self
    }

    /// Build and validate the Project Pack.
    pub fn build(self) -> Result<ProjectPack, ProjectPackError> {
        self.project.validate().map_err(ProjectPackError::Project)?;

        // PackBuilder groups individual files by spec. Reject duplicate
        // bundles before their files could be silently combined.
        let mut specs = HashSet::new();
        for bundle in self
            .package_bundles
            .iter()
            .chain(&self.external_package_bundles)
        {
            if !specs.insert(bundle.spec()) {
                return Err(ProjectPackError::DuplicatePackage {
                    spec: bundle.spec().clone(),
                });
            }
        }

        let mut pack = Pack::builder(self.project.root_path().get_without_slash());
        for file in self.project.files() {
            pack = pack.file(file.path().get_without_slash(), file.bytes());
        }
        for bundle in self.package_bundles {
            for (path, data) in bundle.files() {
                pack = pack.package_file(bundle.spec().clone(), path, data);
            }
        }
        for bundle in self.external_package_bundles {
            if bundle.files().next().is_none() {
                return Err(ProjectPackError::EmptyExternalPackage {
                    spec: bundle.spec().clone(),
                });
            }
            for (path, data) in bundle.files() {
                pack = pack.external_package_file(bundle.spec().clone(), path, data);
            }
        }
        for font in self.fonts {
            pack = if font.embedded {
                pack.font(font.data)
            } else {
                pack.external_font(font.data)
            };
        }
        if let Some(metadata) = self.metadata {
            pack = pack.metadata(metadata.0);
        }
        let pack = pack.build().map_err(|error| {
            if error
                .issues
                .iter()
                .any(|issue| matches!(issue, PackIssue::InvalidFontData { .. }))
            {
                ProjectPackError::UnrecognizedFont
            } else {
                archive_error(&error)
            }
        })?;
        ProjectPack::try_from(pack)
    }

    fn font_container(mut self, data: Vec<u8>, embedded: bool) -> Self {
        if !self.fonts.iter().any(|font| font.data == data) {
            self.fonts.push(BuilderFont { data, embedded });
        }
        self
    }
}
