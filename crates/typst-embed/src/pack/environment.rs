use super::error::ProjectPackError;
use super::requirements::{font_container_digest, verify_external_package_requirements};
use super::{ExternalFontRequirement, ProjectPack};
use crate::{FontSet, PackageBundle, PackageBundleSet, RenderDate, RenderEnvironment};
use std::collections::{HashMap, HashSet};
use typst::foundations::{Dict, IntoValue};

/// Builds a render environment whose document resources are exactly those
/// declared by a [`ProjectPack`].
#[derive(Clone, Debug)]
pub struct ProjectPackEnvironmentBuilder<'a> {
    pack: &'a ProjectPack,
    package_bundles: Vec<PackageBundle>,
    font_files: Vec<Vec<u8>>,
    render_date: RenderDate,
    inputs: Dict,
}

impl<'a> ProjectPackEnvironmentBuilder<'a> {
    pub(super) fn new(pack: &'a ProjectPack) -> Self {
        Self {
            pack,
            package_bundles: Vec::new(),
            font_files: Vec::new(),
            render_date: RenderDate::default(),
            inputs: Dict::new(),
        }
    }

    /// Copy only Render Context from an existing environment.
    pub fn render_context_from(mut self, environment: &RenderEnvironment) -> Self {
        self.render_date = environment.render_date();
        self.inputs = environment.inputs().clone();
        self
    }

    /// Use an explicit Render Date.
    pub fn render_date(mut self, render_date: RenderDate) -> Self {
        self.render_date = render_date;
        self
    }

    /// Replace the Typst values visible through `sys.inputs`.
    pub fn inputs(mut self, inputs: Dict) -> Self {
        self.inputs = inputs;
        self
    }

    /// Add or replace one Typst value visible through `sys.inputs`.
    pub fn input(mut self, key: impl Into<String>, value: impl IntoValue) -> Self {
        self.inputs.insert(key.into().into(), value.into_value());
        self
    }

    /// Use an existing environment to fulfill declared external resources.
    /// Undeclared packages and fonts are ignored.
    pub fn fulfill_from(mut self, environment: &RenderEnvironment) -> Self {
        for requirement in &self.pack.external_package_requirements {
            if let Some(bundle) = environment.package_bundle(requirement.spec()) {
                self = self.package_bundle(bundle.clone());
            }
        }
        let required_fonts = self
            .pack
            .external_font_requirements
            .iter()
            .map(|requirement| requirement.container_digest())
            .collect::<HashSet<_>>();
        self.font_files.extend(
            environment.font_set().container_files_where(|data| {
                required_fonts.contains(&font_container_digest(data))
            }),
        );
        self
    }

    /// Supply an exact external Package Bundle.
    pub fn package_bundle(mut self, bundle: PackageBundle) -> Self {
        if let Some(existing) = self
            .package_bundles
            .iter_mut()
            .find(|existing| existing.spec() == bundle.spec())
        {
            *existing = bundle;
        } else {
            self.package_bundles.push(bundle);
        }
        self
    }

    /// Supply exact external Package Bundles.
    pub fn package_bundles(mut self, bundles: impl IntoIterator<Item = PackageBundle>) -> Self {
        for bundle in bundles {
            self = self.package_bundle(bundle);
        }
        self
    }

    /// Supply an exact external font container.
    pub fn font_file(mut self, bytes: impl Into<Vec<u8>>) -> Self {
        self.font_files.push(bytes.into());
        self
    }

    /// Supply exact external font containers.
    pub fn font_files(mut self, files: impl IntoIterator<Item = impl Into<Vec<u8>>>) -> Self {
        self.font_files.extend(files.into_iter().map(Into::into));
        self
    }

    /// Build the exact render environment.
    pub fn build(self) -> Result<RenderEnvironment, ProjectPackError> {
        if let Some(bundle) = self.package_bundles.iter().find(|bundle| {
            !self
                .pack
                .external_package_requirements
                .iter()
                .any(|requirement| requirement.spec() == bundle.spec())
        }) {
            return Err(ProjectPackError::UnexpectedExternalPackage {
                spec: bundle.spec().clone(),
            });
        }

        let supplied_packages =
            PackageBundleSet::from_bundles(self.package_bundles).map_err(|duplicate| {
                ProjectPackError::DuplicatePackage {
                    spec: duplicate.spec,
                }
            })?;
        verify_external_package_requirements(&self.pack.external_package_requirements, |spec| {
            supplied_packages.get(spec)
        })?;

        let mut supplied_fonts = self
            .font_files
            .into_iter()
            .map(|data| (font_container_digest(&data), data))
            .collect::<HashMap<_, _>>();
        // The validated pack defines the order, including interleaved external
        // and embedded containers. Embedded bytes were verified at import.
        let pack = self.pack.as_pack();
        let mut font_files = Vec::new();
        for font in pack.font_requirements() {
            let data = pack
                .font_data(&font.digest)
                .map(<[u8]>::to_vec)
                .or_else(|| supplied_fonts.remove(font.digest.as_bytes()))
                .ok_or_else(|| ProjectPackError::MissingExternalFont {
                    container_digest: *font.digest.as_bytes(),
                    families: ExternalFontRequirement::from_pack(font).families().to_vec(),
                })?;
            font_files.push(data);
        }

        RenderEnvironment::builder()
            .package_bundles(
                self.pack
                    .package_bundles
                    .bundles()
                    .iter()
                    .cloned()
                    .chain(supplied_packages.bundles().iter().cloned()),
            )
            .font_set(FontSet::from_font_files(font_files))
            .render_date(self.render_date)
            .inputs(self.inputs)
            .build()
            .map_err(ProjectPackError::Environment)
    }
}
