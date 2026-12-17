mod builder;
mod environment;
mod error;
mod metadata;
mod requirements;

#[cfg(test)]
mod tests;

pub use builder::ProjectPackBuilder;
pub use environment::ProjectPackEnvironmentBuilder;
pub use error::ProjectPackError;
pub use metadata::ProjectPackMetadata;
pub use requirements::{ExternalFontRequirement, ExternalPackageRequirement};

use crate::{
    FontSet, PackageBundle, PackageBundleSet, PackageSpec, Project, RenderEnvironment,
    RenderEnvironmentError,
};
use requirements::verify_external_package_requirements;
use std::sync::Arc;
use typst_pack::{Pack, ProjectSnapshot, archive};

/// The conventional file extension for Project Pack archives.
pub const PROJECT_PACK_EXTENSION: &str = typst_pack::FILE_EXTENSION;

/// A portable single-file archive (`.typk`) of a Typst Project.
///
/// A Project Pack carries everything needed to render offline: the Typst
/// Project itself, vendored Package Bundles, exact external package-tree
/// requirements that must still be fulfilled, and the font containers of its
/// Font Set, each either embedded or required externally by digest. The
/// archive format is defined by the independent
/// [`typst-pack`](https://github.com/sagikazarmark/typst-pack) crate; this
/// type converts packs to and from this crate's domain types.
#[derive(Clone, Debug)]
pub struct ProjectPack {
    // Keep the validated pack for encoding. The render-facing views alone lack
    // e.g. the full face descriptors of an unresolved external font.
    pack: Pack,
    project: Project,
    package_bundles: PackageBundleSet,
    external_packages: Vec<PackageSpec>,
    external_package_requirements: Vec<ExternalPackageRequirement>,
    external_font_requirements: Vec<ExternalFontRequirement>,
    font_files: Arc<[Vec<u8>]>,
    metadata: Option<ProjectPackMetadata>,
    source_bytes: Option<Arc<[u8]>>,
}

impl PartialEq for ProjectPack {
    fn eq(&self, other: &Self) -> bool {
        // Pack identity excludes descriptive metadata and font face listings.
        self.pack.identity() == other.pack.identity()
            && self.external_font_requirements == other.external_font_requirements
            && self.metadata == other.metadata
    }
}

impl Eq for ProjectPack {}

impl TryFrom<Pack> for ProjectPack {
    type Error = ProjectPackError;

    /// Adapt an already validated pack without serializing it.
    fn try_from(pack: Pack) -> Result<Self, Self::Error> {
        let mut project = Project::builder(pack.entrypoint());
        for (path, data) in pack.files() {
            project = project.file(path, data);
        }
        let project = project.build().map_err(ProjectPackError::Project)?;

        let mut package_bundles = PackageBundleSet::new();
        for (spec, tree) in pack.packages() {
            let mut bundle = PackageBundle::builder(spec.clone());
            for (path, data) in tree.files() {
                bundle = bundle.file(path, data);
            }
            let bundle = bundle.build().map_err(|error| ProjectPackError::Package {
                spec: spec.to_string(),
                error,
            })?;
            package_bundles.try_insert(bundle).map_err(|duplicate| {
                ProjectPackError::DuplicatePackage {
                    spec: duplicate.spec,
                }
            })?;
        }

        let external_package_requirements = pack
            .package_requirements()
            .iter()
            .filter(|requirement| !requirement.embedded)
            .map(|requirement| {
                ExternalPackageRequirement::new(
                    requirement.spec.clone(),
                    *requirement.digest.as_bytes(),
                )
            })
            .collect::<Vec<_>>();
        let external_packages = external_package_requirements
            .iter()
            .map(|requirement| requirement.spec().clone())
            .collect();

        let mut font_files = Vec::new();
        let mut external_font_requirements = Vec::new();
        for requirement in pack.font_requirements() {
            if requirement.embedded {
                let data = pack.font_data(&requirement.digest).ok_or_else(|| {
                    ProjectPackError::Archive {
                        message: format!(
                            "embedded font container {} is missing from the pack",
                            requirement.digest
                        ),
                    }
                })?;
                font_files.push(data.to_vec());
            } else {
                external_font_requirements.push(ExternalFontRequirement::from_pack(requirement));
            }
        }

        Ok(Self {
            metadata: pack.metadata().cloned().map(ProjectPackMetadata),
            pack,
            project,
            package_bundles,
            external_packages,
            external_package_requirements,
            external_font_requirements,
            font_files: font_files.into(),
            source_bytes: None,
        })
    }
}

impl ProjectPack {
    /// Start building a Project Pack from an already-validated Typst Project.
    pub fn builder(project: Project) -> ProjectPackBuilder {
        ProjectPackBuilder::new(project)
    }

    /// Parse a `.typk` archive into a Project Pack.
    ///
    /// Reading is bounded by typst-pack's default decode limits: at most
    /// 512 MiB of archive, 100,000 members, 256 MiB per expanded member, and
    /// 2 GiB of total expanded content. A pack that exceeds any of them is
    /// rejected as [`ProjectPackError::Archive`] rather than expanded. Every
    /// member is verified against the SHA-256 digest its manifest declares.
    ///
    /// Those ceilings are generous for an untrusted upload, and expanded
    /// content is what a decompression bomb inflates. Callers accepting packs
    /// from elsewhere should bound the input themselves; a byte-length check on
    /// the archive alone does not bound expansion.
    pub fn from_bytes(bytes: impl AsRef<[u8]>) -> Result<Self, ProjectPackError> {
        let bytes = bytes.as_ref();
        let pack = archive::decode(bytes, archive::DecodeLimits::default())
            .map_err(|error| archive_error(&error))?;
        let mut imported = Self::try_from(pack)?;
        imported.source_bytes = Some(bytes.into());
        Ok(imported)
    }

    /// Serialize this Project Pack into `.typk` archive bytes.
    ///
    /// A pack read with [`ProjectPack::from_bytes`] serializes to exactly the
    /// bytes it was read from until its project, metadata or dependencies change.
    pub fn to_bytes(&self) -> Result<Vec<u8>, ProjectPackError> {
        if let Some(bytes) = &self.source_bytes {
            return Ok(bytes.to_vec());
        }
        Ok(archive::encode(&self.pack))
    }

    /// Borrow the validated pack, including its semantic identity and full requirements.
    pub fn as_pack(&self) -> &Pack {
        &self.pack
    }

    /// Replace all project files and the entrypoint, preserving metadata,
    /// embedded resources and exact external requirements, even if unresolved.
    ///
    /// This does not discover dependencies. Retained requirements can be stale
    /// or incomplete after an edit.
    pub fn with_project(mut self, project: Project) -> Result<Self, ProjectPackError> {
        let snapshot = ProjectSnapshot::new(
            project.root_path().get_without_slash(),
            project
                .files()
                .iter()
                .map(|file| (file.path().get_without_slash(), file.bytes())),
        )
        .map_err(|error| archive_error(&error))?;
        if self.pack.project() != &snapshot {
            self.pack = self.pack.with_project(snapshot);
            self.project = project;
            self.source_bytes = None;
        }
        Ok(self)
    }

    /// Replace the metadata, or clear it with `None`. This can change the
    /// serialized bytes even though metadata is excluded from pack identity.
    #[must_use]
    pub fn with_metadata(mut self, metadata: Option<ProjectPackMetadata>) -> Self {
        if self.metadata != metadata {
            self.pack = self
                .pack
                .with_metadata(metadata.as_ref().map(|m| m.0.clone()));
            self.metadata = metadata;
            self.source_bytes = None;
        }
        self
    }

    /// Start a fresh dependency list for this project and metadata. Supply
    /// complete resources for every dependency to keep, including external
    /// ones. Omitted dependencies are removed; building immediately removes all.
    /// For discovery by compilation, use [`typst_pack::create()`] separately.
    pub fn replace_dependencies(&self) -> ProjectPackBuilder {
        let mut builder = Self::builder(self.project.clone());
        if let Some(metadata) = &self.metadata {
            builder = builder.metadata(metadata.clone());
        }
        builder
    }

    /// Return the packed Typst Project.
    pub fn project(&self) -> &Project {
        &self.project
    }

    /// Return the vendored Package Bundles.
    pub fn package_bundles(&self) -> &[PackageBundle] {
        self.package_bundles.bundles()
    }

    /// Return the declared package dependencies that are not vendored and
    /// must still be resolved through a Package Source.
    pub fn external_packages(&self) -> &[PackageSpec] {
        &self.external_packages
    }

    /// Return the exact external package-tree requirements carried by the pack.
    pub fn external_package_requirements(&self) -> &[ExternalPackageRequirement] {
        &self.external_package_requirements
    }

    /// Verify that an environment fulfills every exact external package-tree
    /// requirement carried by this pack.
    pub fn verify_external_packages(
        &self,
        environment: &RenderEnvironment,
    ) -> Result<(), ProjectPackError> {
        verify_external_package_requirements(&self.external_package_requirements, |spec| {
            environment.package_bundle(spec)
        })
    }

    /// Return the embedded font containers, in the pack's font order.
    pub fn font_files(&self) -> &[Vec<u8>] {
        &self.font_files
    }

    /// Return the exact external font-container requirements carried by the pack.
    pub fn external_font_requirements(&self) -> &[ExternalFontRequirement] {
        &self.external_font_requirements
    }

    /// Return the optional descriptive metadata.
    pub fn metadata(&self) -> Option<&ProjectPackMetadata> {
        self.metadata.as_ref()
    }

    /// Return the embedded portion of this pack's exact Font Set.
    pub fn font_set(&self) -> FontSet {
        FontSet::from_font_files(self.font_files.iter().cloned())
    }

    /// Start building a render environment from this pack.
    pub fn environment_builder(&self) -> ProjectPackEnvironmentBuilder<'_> {
        ProjectPackEnvironmentBuilder::new(self)
    }

    /// Build a render-ready Render Environment from this pack.
    ///
    /// This succeeds directly for a self-contained pack and reports any exact
    /// external package or font requirement that still needs fulfillment.
    pub fn render_environment(&self) -> Result<RenderEnvironment, ProjectPackError> {
        self.environment_builder().build()
    }

    /// Build a render environment using a base environment as the source for
    /// Render Context and exact external resource fulfillments.
    pub fn render_environment_from(
        &self,
        base: &RenderEnvironment,
    ) -> Result<RenderEnvironment, ProjectPackError> {
        self.environment_builder()
            .render_context_from(base)
            .fulfill_from(base)
            .build()
    }

    /// Build the base Render Environment used while resolving this pack's
    /// external package requirements.
    pub fn preparation_environment(&self) -> Result<RenderEnvironment, RenderEnvironmentError> {
        RenderEnvironment::builder()
            .package_bundles(self.package_bundles.bundles().iter().cloned())
            .font_set(self.font_set())
            .build()
    }

    /// Build a render-ready environment after verifying exact external package trees.
    pub fn render_environment_with_external_packages(
        &self,
        bundles: impl IntoIterator<Item = PackageBundle>,
    ) -> Result<RenderEnvironment, ProjectPackError> {
        self.environment_builder().package_bundles(bundles).build()
    }
}

/// Report a typst-pack error with its whole `source()` chain, since typst-pack
/// errors do not repeat their causes in their own messages.
fn archive_error(error: &dyn std::error::Error) -> ProjectPackError {
    let mut message = error.to_string();
    let mut source = error.source();
    while let Some(cause) = source {
        message.push_str(": ");
        message.push_str(&cause.to_string());
        source = cause.source();
    }
    ProjectPackError::Archive { message }
}
