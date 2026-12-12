#![cfg_attr(docsrs, feature(doc_cfg))]
#![doc = include_str!("../README.md")]

mod artifact;
mod compile;
mod diagnostics;
mod environment;
mod fonts;
mod observe;
#[cfg(feature = "pack")]
mod pack;
mod prepare;
mod project;
mod render;
mod world;

#[cfg(feature = "svg")]
pub use artifact::SvgPage;
pub use artifact::{
    HtmlArtifact, PageImage, PageImageOptions, PageImagesArtifact, PdfArtifact, RenderArtifact,
    RenderFormat,
};
#[cfg(feature = "html")]
pub use compile::compile_html;
pub use compile::{Compilation, compile_paged};
pub use diagnostics::{
    DiagnosticSeverity, RenderDiagnostic, RenderSourceIdentity, RenderSourceRange,
    to_render_diagnostics,
};
pub use environment::{
    RenderDate, RenderEnvironment, RenderEnvironmentBuilder, RenderEnvironmentError,
};
pub use fonts::FontSet;
#[cfg(feature = "pack")]
pub use pack::{
    ExternalFontRequirement, ExternalPackageRequirement, PROJECT_PACK_EXTENSION, ProjectPack,
    ProjectPackBuilder, ProjectPackEnvironmentBuilder, ProjectPackError, ProjectPackMetadata,
};
pub use prepare::{
    PackagePreparation, PrepareEvent, PreparePackagesOptions, prepare_packages,
    prepare_packages_with_progress,
};
pub use project::{Project, ProjectBuilder, ProjectFile, ProjectValidationError};
pub use render::{
    PackageDependencyObservation, PackageDependencyTarget, RenderError,
    observe_package_dependencies, observe_package_dependencies_world, render_artifact,
    render_artifact_world,
};
#[cfg(feature = "html")]
pub use render::{export_html, render_html, render_html_world};
#[cfg(feature = "page-images")]
pub use render::{export_page_images, render_page_images, render_page_images_world};
#[cfg(feature = "pdf")]
pub use render::{export_pdf, render_pdf, render_pdf_world};
#[cfg(feature = "svg")]
pub use render::{export_svg, export_svg_page, export_svg_page_with_options};
#[cfg(feature = "html")]
pub use typst_html::HtmlDocument;
#[cfg(feature = "ide")]
pub use typst_ide::IdeWorld;
pub use typst_layout::PagedDocument;
#[cfg(feature = "pdf")]
pub use typst_pdf::PdfOptions;
#[cfg(feature = "svg")]
pub use typst_svg::SvgOptions;
pub use world::{ProjectWorld, ProjectWorldBuilder, WorldOverlay};

// Package acquisition lives in typst-package-source (a typst-syntax-tier crate, so
// package tooling compiles without this crate's compiler and render backends); the
// whole crate and common types are re-exported for one-import ergonomics.
pub use typst_package_source;
#[cfg(feature = "system-downloader")]
pub use typst_package_source::SystemDownloader;
#[cfg(feature = "download")]
pub use typst_package_source::{
    Downloader, Progress, ProgressDownloader, ProgressReporter, RegistryPackages,
    UNIVERSE_NAMESPACE, download_package_archive,
};
pub use typst_package_source::{
    DuplicatePackageSpec, GatedPackages, MaybeSendSync, MemoryPackages, MemoryPackagesError,
    PackageBundle, PackageBundleBuilder, PackageBundleError, PackageBundleSet, PackagePattern,
    PackagePatternError, PackagePolicy, PackageResolveError, PackageResolveFuture, PackageSource,
    PackageSourceChain, SyncAdapter, SyncPackageSource, SyncPackageSourceChain,
    UNIVERSE_REGISTRY_URL, package_archive_url,
};
#[cfg(feature = "fs-packages")]
pub use typst_package_source::{FsPackages, SystemPackages};
#[cfg(feature = "archive")]
pub use typst_package_source::{PackageArchive, PackageArchiveError, PackageArchiveLimits};
#[cfg(feature = "rustls-downloader")]
pub use typst_package_source::{RustlsCertError, RustlsDownloader};
#[cfg(feature = "vendor")]
pub use typst_package_source::{VendorError, vendor_package_archives};

/// The exact Typst package spec type, re-exported from typst.
pub use typst::syntax::package::PackageSpec;

/// The normalized Typst path type, re-exported from typst.
pub use typst::syntax::VirtualPath;
