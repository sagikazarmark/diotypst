#![cfg_attr(docsrs, feature(doc_cfg))]
#![doc = include_str!("../README.md")]

mod component;
mod download;
mod fonts;
#[cfg(feature = "dioxus")]
mod import;
#[cfg(feature = "live")]
mod live;
mod package_proxy;
mod preparation;
mod provider;
mod render_state;
mod server;
mod session;

#[cfg(feature = "dioxus")]
pub use component::{Typst, TypstWorld};
#[cfg(target_arch = "wasm32")]
pub use download::{BrowserDownloadError, trigger_browser_download};
pub use download::{
    DownloadError, DownloadFile, DownloadFormat, RenderDownloadError, render_download,
};
#[cfg(target_arch = "wasm32")]
pub use fonts::load_browser_fonts;
pub use fonts::standard_font_names;
#[cfg(feature = "dioxus")]
pub use import::{
    FileImportError, FileImportOptions, ImportedFileKind, ImportedProjectFile,
    import_project_files, is_font_file, partition_imported_fonts, project_path_from_import,
};
#[cfg(feature = "live")]
pub use live::{
    LivePage, LivePreview, PageClick, PageZoom, PreviewPage, use_live_preview, use_live_session,
};
#[cfg(all(feature = "server", feature = "download"))]
pub use package_proxy::DownloaderArchiveFetcher;
pub use package_proxy::{
    PACKAGE_ARCHIVE_CACHE_CONTROL, PACKAGE_ARCHIVE_CONTENT_TYPE, PackageProxyError,
    ProxyArchiveRequest, SERVER_PACKAGE_PROXY_PATH,
};
#[cfg(feature = "server")]
pub use package_proxy::{
    PackageArchiveFetchError, PackageArchiveFetcher, PackageProxyConfig,
    server_package_proxy_router,
};
pub use preparation::{
    PackagePreparationEntry, PackagePreparationStatus, WorldPreparationPhase, WorldPreparationState,
};
pub use provider::{SharedPackageSource, TypstProviderDefaults};
#[cfg(feature = "dioxus")]
pub use provider::{TypstProvider, use_typst_defaults};
pub use render_state::{HeadlessRender, RenderState, RenderStatus, SharedWorld};
#[cfg(feature = "dioxus")]
pub use render_state::{use_typst_render, use_world_render};
pub use server::ServerRenderRequest;
#[cfg(feature = "server")]
pub use server::{
    SERVER_RENDER_DOWNLOAD_PATH, server_render_download_handler, server_render_download_response,
    server_render_download_router,
};
#[cfg(feature = "dioxus")]
pub use session::{RenderSession, use_render_session};
pub use session::{RenderSessionOptions, TypstInput, TypstView};
#[cfg(feature = "live")]
pub use typst_session;

// The stack below this crate is re-exported item by item so the common path needs one
// import. These two also expose the crates themselves, so anything not re-exported at
// the root stays reachable as `diotypst::typst_embed::…` without a direct dependency
// and without waiting for a release that adds the missing re-export.
pub use typst_embed;
pub use typst_package_source;
#[cfg(all(target_arch = "wasm32", feature = "archive"))]
pub use typst_package_source::FetchPackageSource;
pub use typst_package_source::SERVER_PACKAGE_PROXY_BASE;

#[cfg(feature = "system-downloader")]
pub use typst_embed::SystemDownloader;
#[cfg(feature = "download")]
pub use typst_embed::{
    Downloader, Progress, ProgressDownloader, ProgressReporter, RegistryPackages,
    UNIVERSE_NAMESPACE, download_package_archive,
};
#[cfg(feature = "pack")]
pub use typst_embed::{
    ExternalFontRequirement, ExternalPackageRequirement, PROJECT_PACK_EXTENSION, ProjectPack,
    ProjectPackBuilder, ProjectPackEnvironmentBuilder, ProjectPackError, ProjectPackMetadata,
};
pub use typst_embed::{
    FontSet, RenderDate, RenderEnvironment, RenderEnvironmentBuilder, RenderEnvironmentError,
};
#[cfg(feature = "fs-packages")]
pub use typst_embed::{FsPackages, SystemPackages};
pub use typst_embed::{
    GatedPackages, MaybeSendSync, MemoryPackages, MemoryPackagesError, PackageResolveError,
    PackageResolveFuture, PackageSource, PackageSourceChain, SyncAdapter, SyncPackageSource,
    SyncPackageSourceChain, UNIVERSE_REGISTRY_URL, package_archive_url,
};
pub use typst_embed::{
    HtmlArtifact, PageImage, PageImageOptions, PageImagesArtifact, PdfArtifact, RenderArtifact,
    RenderFormat,
};
#[cfg(feature = "archive")]
pub use typst_embed::{PackageArchive, PackageArchiveError, PackageArchiveLimits};
pub use typst_embed::{PackageBundle, PackageBundleBuilder, PackageBundleError, PackageSpec};
pub use typst_embed::{
    PackageDependencyObservation, PackageDependencyTarget, RenderError,
    observe_package_dependencies, observe_package_dependencies_world, render_artifact,
    render_artifact_world,
};
pub use typst_embed::{PackagePattern, PackagePatternError, PackagePolicy};
pub use typst_embed::{
    PackagePreparation, PrepareEvent, PreparePackagesOptions, prepare_packages,
    prepare_packages_with_progress,
};
pub use typst_embed::{Project, ProjectBuilder, ProjectFile, ProjectValidationError, VirtualPath};
pub use typst_embed::{ProjectWorld, ProjectWorldBuilder, WorldOverlay};
pub use typst_embed::{RenderDiagnostic, RenderSourceIdentity, RenderSourceRange};
#[cfg(feature = "rustls-downloader")]
pub use typst_embed::{RustlsCertError, RustlsDownloader};
#[cfg(feature = "vendor")]
pub use typst_embed::{VendorError, vendor_package_archives};
#[cfg(feature = "html")]
pub use typst_embed::{render_html, render_html_world};
#[cfg(feature = "page-images")]
pub use typst_embed::{render_page_images, render_page_images_world};
#[cfg(feature = "pdf")]
pub use typst_embed::{render_pdf, render_pdf_world};

// This integration-style suite assumes every render backend and bundled fonts.
#[cfg(all(
    test,
    feature = "bundled-fonts",
    feature = "html",
    feature = "page-images",
    feature = "pdf"
))]
mod tests;
