#[cfg(any(feature = "pdf", feature = "page-images", feature = "html"))]
use crate::Compilation;
#[cfg(feature = "svg")]
use crate::SvgPage;
use crate::observe::RecordingWorld;
#[cfg(any(feature = "pdf", feature = "html"))]
use crate::to_render_diagnostics;
#[cfg(feature = "html")]
use crate::{HtmlArtifact, HtmlDocument, compile_html};
use crate::{
    PackageSpec, Project, ProjectValidationError, ProjectWorld, RenderArtifact, RenderDiagnostic,
    RenderEnvironment, RenderFormat,
};
#[cfg(feature = "page-images")]
use crate::{PageImage, PageImageOptions, PageImagesArtifact};
#[cfg(any(feature = "pdf", feature = "page-images", feature = "svg"))]
use crate::{PagedDocument, compile_paged};
#[cfg(feature = "pdf")]
use crate::{PdfArtifact, PdfOptions};
use typst::World;
#[cfg(feature = "page-images")]
use typst::utils::Scalar;
#[cfg(feature = "html")]
use typst_html::HtmlOptions;

/// Render a Typst Project to a PDF artifact.
#[cfg(feature = "pdf")]
pub fn render_pdf(
    project: &Project,
    environment: &RenderEnvironment,
) -> Result<PdfArtifact, RenderError> {
    let world =
        ProjectWorld::new(project.clone(), environment.clone()).map_err(RenderError::Project)?;
    render_pdf_world(&world)
}

/// Render a Complete Typst World to a PDF artifact.
#[cfg(feature = "pdf")]
pub fn render_pdf_world(world: &dyn World) -> Result<PdfArtifact, RenderError> {
    render_compiled(compile_paged(world), |document| {
        export_pdf(world, document, &PdfOptions::default())
    })
}

/// Export an existing paged document. Supply the original, unmodified world
/// to locate PDF export errors. [`PdfOptions::default`] uses automatic identification.
#[cfg(feature = "pdf")]
pub fn export_pdf(
    world: &dyn World,
    document: &PagedDocument,
    options: &PdfOptions,
) -> Result<PdfArtifact, RenderError> {
    let bytes = typst_pdf::pdf(document, options)
        .map_err(|errors| RenderError::Diagnostics(to_render_diagnostics(world, errors)))?;

    Ok(PdfArtifact { bytes })
}

/// Render a Typst Project to one PNG Page Image per rendered Typst page.
#[cfg(feature = "page-images")]
pub fn render_page_images(
    project: &Project,
    environment: &RenderEnvironment,
    options: PageImageOptions,
) -> Result<PageImagesArtifact, RenderError> {
    let world =
        ProjectWorld::new(project.clone(), environment.clone()).map_err(RenderError::Project)?;
    render_page_images_world(&world, options)
}

/// Render a Complete Typst World to one PNG Page Image per rendered Typst page.
#[cfg(feature = "page-images")]
pub fn render_page_images_world(
    world: &dyn World,
    options: PageImageOptions,
) -> Result<PageImagesArtifact, RenderError> {
    render_compiled(compile_paged(world), |document| {
        export_page_images(document, options)
    })
}

/// Export one PNG per page without recompiling. For a resolution in pixels
/// per inch, use `PageImageOptions::new(ppi / 72.0)`.
#[cfg(feature = "page-images")]
pub fn export_page_images(
    document: &PagedDocument,
    options: PageImageOptions,
) -> Result<PageImagesArtifact, RenderError> {
    let render_options = typst_render::RenderOptions {
        pixel_per_pt: Scalar::new(options.pixel_per_pt() as f64),
        ..typst_render::RenderOptions::default()
    };
    let pages = document
        .pages()
        .iter()
        .map(|page| {
            let pixmap = typst_render::render(page, &render_options);
            let width = pixmap.width();
            let height = pixmap.height();
            let bytes = pixmap
                .encode_png()
                .map_err(|error| RenderError::ImageEncoding(error.to_string()))?;

            Ok(PageImage {
                bytes,
                width,
                height,
            })
        })
        .collect::<Result<Vec<_>, RenderError>>()?;

    Ok(PageImagesArtifact { pages })
}

/// Export one SVG per page in document order without recompiling.
#[cfg(feature = "svg")]
pub fn export_svg(document: &PagedDocument) -> Vec<SvgPage> {
    document.pages().iter().map(export_svg_page).collect()
}

/// Export just one page, for callers that reuse unchanged page images.
#[cfg(feature = "svg")]
pub fn export_svg_page(page: &typst_layout::Page) -> SvgPage {
    export_svg_page_with_options(page, &crate::SvgOptions::default())
}

/// Export one page with explicit SVG settings. Dimensions include any rendered bleed.
#[cfg(feature = "svg")]
pub fn export_svg_page_with_options(
    page: &typst_layout::Page,
    options: &crate::SvgOptions,
) -> SvgPage {
    let mut size = page.frame.size();
    if options.render_bleed {
        size += page.bleed.sum_by_axis();
    }
    SvgPage {
        svg: typst_svg::svg(page, options),
        width_pt: size.x.to_pt(),
        height_pt: size.y.to_pt(),
    }
}

/// Render a Typst Project to a self-contained semantic HTML artifact.
#[cfg(feature = "html")]
pub fn render_html(
    project: &Project,
    environment: &RenderEnvironment,
) -> Result<HtmlArtifact, RenderError> {
    let world = ProjectWorld::for_html(project.clone(), environment.clone())
        .map_err(RenderError::Project)?;
    render_html_world(&world)
}

/// Render a Complete Typst World to a self-contained semantic HTML artifact.
#[cfg(feature = "html")]
pub fn render_html_world(world: &dyn World) -> Result<HtmlArtifact, RenderError> {
    render_compiled(compile_html(world), |document| export_html(world, document))
}

/// Export semantic HTML from an HTML compilation. Supply the original,
/// unmodified world to locate HTML export errors.
#[cfg(feature = "html")]
pub fn export_html(
    world: &dyn World,
    document: &HtmlDocument,
) -> Result<HtmlArtifact, RenderError> {
    let html = typst_html::html(document, &HtmlOptions { pretty: true })
        .map_err(|errors| RenderError::Diagnostics(to_render_diagnostics(world, errors)))?;

    Ok(HtmlArtifact { html })
}

/// Render a Typst Project to the selected Render Artifact format.
///
/// Formats whose backend is not part of this build (see the `pdf`, `page-images`, and
/// `html` features) report [`RenderError::UnsupportedFormat`]; a Render Capability is
/// never silently substituted.
#[cfg_attr(
    not(any(feature = "pdf", feature = "page-images", feature = "html")),
    allow(unused_variables)
)]
pub fn render_artifact(
    project: &Project,
    environment: &RenderEnvironment,
    format: RenderFormat,
) -> Result<RenderArtifact, RenderError> {
    match format {
        #[cfg(feature = "pdf")]
        RenderFormat::Pdf => render_pdf(project, environment).map(RenderArtifact::Pdf),
        #[cfg(feature = "page-images")]
        RenderFormat::PageImages(options) => {
            render_page_images(project, environment, options).map(RenderArtifact::PageImages)
        }
        #[cfg(feature = "html")]
        RenderFormat::Html => render_html(project, environment).map(RenderArtifact::Html),
        #[allow(unreachable_patterns)]
        format => Err(RenderError::UnsupportedFormat { format }),
    }
}

/// Render a Complete Typst World to the selected Render Artifact format.
///
/// Formats whose backend is not part of this build (see the `pdf`, `page-images`, and
/// `html` features) report [`RenderError::UnsupportedFormat`].
#[cfg_attr(
    not(any(feature = "pdf", feature = "page-images", feature = "html")),
    allow(unused_variables)
)]
pub fn render_artifact_world(
    world: &dyn World,
    format: RenderFormat,
) -> Result<RenderArtifact, RenderError> {
    match format {
        #[cfg(feature = "pdf")]
        RenderFormat::Pdf => render_pdf_world(world).map(RenderArtifact::Pdf),
        #[cfg(feature = "page-images")]
        RenderFormat::PageImages(options) => {
            render_page_images_world(world, options).map(RenderArtifact::PageImages)
        }
        #[cfg(feature = "html")]
        RenderFormat::Html => render_html_world(world).map(RenderArtifact::Html),
        #[allow(unreachable_patterns)]
        format => Err(RenderError::UnsupportedFormat { format }),
    }
}

/// Compile target used while observing package dependencies.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PackageDependencyTarget {
    /// Compile as a paged document, matching PDF and Page Image rendering.
    Paged,

    /// Compile as an HTML document, matching semantic HTML rendering.
    Html,
}

impl std::fmt::Display for PackageDependencyTarget {
    /// Write the target's name: `paged` or `html`.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let name = match self {
            Self::Paged => "paged",
            Self::Html => "html",
        };

        f.write_str(name)
    }
}

/// Package dependencies observed during a preflight compile.
///
/// These packages are evidence from one compile pass. They are not a canonical template contract:
/// dynamic Typst code, target-specific branches, inputs, missing resources, and diagnostics can all affect
/// what is observed.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PackageDependencyObservation {
    packages: Vec<PackageSpec>,
    diagnostics: Vec<RenderDiagnostic>,
    compile_succeeded: bool,
}

impl PackageDependencyObservation {
    /// Return exact Package Specs requested by Typst during the preflight compile.
    pub fn packages(&self) -> &[PackageSpec] {
        &self.packages
    }

    /// Return diagnostics produced by the preflight compile.
    pub fn diagnostics(&self) -> &[RenderDiagnostic] {
        &self.diagnostics
    }

    /// Return whether the preflight compile completed successfully.
    pub fn compile_succeeded(&self) -> bool {
        self.compile_succeeded
    }
}

/// Run a preflight compile and return Package Specs observed during that compile.
///
/// Observed packages are useful for warming package caches and validating template metadata. They should not
/// replace an explicit package list on a template because Typst imports can be dynamic or target-specific.
///
/// The preflight compiles for the given target, so its backend must be part of this
/// build: the Paged target needs `pdf`, `page-images`, or `svg`, the Html target
/// needs `html`. Absent backends report [`RenderError::UnsupportedTarget`].
pub fn observe_package_dependencies(
    project: &Project,
    environment: &RenderEnvironment,
    target: PackageDependencyTarget,
) -> Result<PackageDependencyObservation, RenderError> {
    let world = match target {
        PackageDependencyTarget::Paged => {
            ProjectWorld::new(project.clone(), environment.clone()).map_err(RenderError::Project)?
        }
        PackageDependencyTarget::Html => {
            ProjectWorld::for_html(project.clone(), environment.clone())
                .map_err(RenderError::Project)?
        }
    };

    observe_package_dependencies_world(&world, target)
}

/// Run a preflight compile against a Complete Typst World and return observed Package Specs.
///
/// For HTML preflight, the supplied world must enable Typst's HTML feature, just like raw HTML rendering.
/// The target's backend must be part of this build; see [`observe_package_dependencies`].
#[cfg_attr(
    not(any(
        feature = "pdf",
        feature = "page-images",
        feature = "svg",
        feature = "html"
    )),
    allow(unused_variables, unreachable_code)
)]
pub fn observe_package_dependencies_world(
    world: &dyn World,
    target: PackageDependencyTarget,
) -> Result<PackageDependencyObservation, RenderError> {
    let world = RecordingWorld::new(world);
    let result = match target {
        #[cfg(any(feature = "pdf", feature = "page-images", feature = "svg"))]
        PackageDependencyTarget::Paged => compile_paged(&world).map(|c| c.warnings),
        #[cfg(feature = "html")]
        PackageDependencyTarget::Html => compile_html(&world).map(|c| c.warnings),
        #[allow(unreachable_patterns)]
        target => return Err(RenderError::UnsupportedTarget { target }),
    };

    let (compile_succeeded, diagnostics) = match result {
        Ok(warnings) => (true, warnings),
        Err(diagnostics) => (false, diagnostics),
    };
    Ok(PackageDependencyObservation {
        packages: world.observed_packages(),
        diagnostics,
        compile_succeeded,
    })
}

/// A render failure.
#[derive(Clone, Debug, PartialEq, thiserror::Error)]
#[non_exhaustive]
pub enum RenderError {
    /// The Typst Project was not valid enough to render.
    #[error("the typst project is not valid enough to render")]
    Project(#[source] ProjectValidationError),

    /// Typst reported diagnostics while compiling or exporting.
    #[error("typst reported {} diagnostic(s) while rendering", .0.len())]
    Diagnostics(Vec<RenderDiagnostic>),

    /// A rendered Page Image could not be encoded.
    #[error("a rendered page image could not be encoded: {0}")]
    ImageEncoding(String),

    /// The requested Render Format's backend is not part of this build.
    ///
    /// Render Capabilities are features: `pdf`, `page-images`, and `html`.
    #[error("this build has no `{format}` render backend; enable the `{format}` feature")]
    UnsupportedFormat {
        /// The requested format.
        format: RenderFormat,
    },

    /// The preflight target's backend is not part of this build.
    ///
    /// The Paged target needs `pdf`, `page-images`, or `svg`; the Html target needs `html`.
    #[error(
        "this build has no render backend for the `{target}` preflight target; the paged target \
         needs `pdf`, `page-images`, or `svg`, and the html target needs `html`"
    )]
    UnsupportedTarget {
        /// The requested preflight target.
        target: PackageDependencyTarget,
    },
}

// Only one-shot rendering treats font fallback as fatal. Keep every diagnostic
// on failure, including warnings that preceded an exporter error.
#[cfg(any(feature = "pdf", feature = "page-images", feature = "html"))]
fn render_compiled<D, A>(
    compilation: Result<Compilation<D>, Vec<RenderDiagnostic>>,
    export: impl FnOnce(&D) -> Result<A, RenderError>,
) -> Result<A, RenderError> {
    let Compilation { document, warnings } = compilation.map_err(RenderError::Diagnostics)?;
    if warnings.iter().any(|d| d.missing_font().is_some()) {
        return Err(RenderError::Diagnostics(warnings));
    }
    match export(&document) {
        Err(RenderError::Diagnostics(mut errors)) => {
            errors.extend(warnings);
            Err(RenderError::Diagnostics(errors))
        }
        result => result,
    }
}

#[cfg(test)]
mod tests {
    #[allow(unused_imports)]
    use super::*;
    #[allow(unused_imports)]
    use crate::FontSet;

    // Guards the string coupling in missing_font: Typst reports missing fonts
    // as a warning whose message this crate matches by prefix. If a Typst upgrade changes
    // the message, this test fails instead of missing fonts silently rendering as tofu.
    #[cfg(feature = "pdf")]
    #[test]
    fn missing_fonts_fail_rendering_via_typsts_warning_message() {
        let project = Project::from_source("#set text(font: \"no-such-font-family\")\nHello");
        let environment = RenderEnvironment::builder()
            .font_set(FontSet::empty())
            .build()
            .expect("environment should build");

        let error = render_pdf(&project, &environment)
            .expect_err("rendering without the requested font should fail");

        let RenderError::Diagnostics(diagnostics) = error else {
            panic!("missing fonts should surface as diagnostics, got {error:?}");
        };
        assert!(
            diagnostics
                .iter()
                .any(|diagnostic| diagnostic.message().starts_with("unknown font family:")),
            "Typst's missing-font message changed; update missing_font: {diagnostics:?}"
        );
    }

    // The Render Capability contract: an absent backend is an explicit error, never a
    // silent fallback.
    #[cfg(not(feature = "pdf"))]
    #[test]
    fn absent_pdf_backend_reports_an_unsupported_format() {
        let project = Project::from_source("Hello");
        let environment = RenderEnvironment::default();

        let error = render_artifact(&project, &environment, RenderFormat::Pdf)
            .expect_err("the pdf feature is off, so PDF rendering must be unavailable");

        assert!(matches!(
            error,
            RenderError::UnsupportedFormat {
                format: RenderFormat::Pdf
            }
        ));
    }
}
