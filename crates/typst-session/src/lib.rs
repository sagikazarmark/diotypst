#![doc = include_str!("../README.md")]

#[cfg(feature = "driver")]
mod driver;
mod navigation;
mod pages;

use std::ops::Range;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use typst_embed::{
    DiagnosticSeverity, PackageBundleSet, PackageSpec, PagedDocument, Project,
    ProjectValidationError, ProjectWorld, RenderDiagnostic, RenderEnvironment, compile_paged,
};
use web_time::Instant;

#[cfg(feature = "driver")]
pub use driver::{Closed, Driver, DriverState, Updates};
pub use navigation::{Jump, PagePoint};
pub use pages::RenderedPage;
pub use typst_embed::{self, SvgOptions};

/// A compilation attempt, unique even across sessions rendering the same project.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub struct Generation {
    session: u64,
    number: u64,
}

impl Generation {
    /// One-based attempt number within the owning session, including failures.
    pub fn number(self) -> u64 {
        self.number
    }
}

/// Outcome of one synchronous attempt. Timings are in milliseconds.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CompileReport {
    pub generation: Generation,
    /// The input revision compiled by this attempt.
    pub revision: u64,
    pub compile_ms: f64,
    pub render_ms: f64,
    pub evict_ms: f64,
    pub total_ms: f64,
    /// Visible occurrences, including retained pages on failure.
    pub pages: usize,
    /// Actual SVG exports, excluding moved and duplicate images.
    pub pages_rendered: usize,
    pub errors: usize,
    pub warnings: usize,
}

/// Cheap to clone for independent views. Messages and requests belong to
/// `report`; images always belong to `layout_generation`.
#[derive(Clone, Debug, PartialEq)]
pub struct Snapshot {
    /// Requested revision, including changes not compiled yet.
    pub revision: u64,
    /// Last completed attempt, if any.
    pub report: Option<CompileReport>,
    /// Last successful attempt, if any. Pass this token to [`Session::layout`].
    pub layout_generation: Option<Generation>,
    pub pages: Arc<[RenderedPage]>,
    pub diagnostics: Arc<[RenderDiagnostic]>,
    /// Characters for the trailing missing-glyph warnings, in diagnostic order.
    pub missing_glyphs: Arc<[char]>,
    /// Unresolved imports, once per exact spec.
    pub missing_packages: Arc<[PackageSpec]>,
}

impl Snapshot {
    /// Whether the requested revision still needs compilation.
    pub fn is_dirty(&self) -> bool {
        self.report.is_none_or(|r| r.revision != self.revision)
    }

    /// Whether visible pages are from an earlier successful compilation.
    pub fn is_stale(&self) -> bool {
        self.layout_generation.is_some()
            && (self.is_dirty() || self.report.map(|r| r.generation) != self.layout_generation)
    }
}

/// Rejected edits leave the requested revision and last result intact.
#[derive(Debug, thiserror::Error)]
pub enum EditError {
    #[error("no such project file `{0}`")]
    NoSuchFile(String),
    #[error("`{0}` is not UTF-8 text")]
    NotText(String),
    #[error("invalid UTF-8 byte range {range:?} in `{path}`")]
    BadRange { path: String, range: Range<usize> },
    #[error(transparent)]
    Project(#[from] ProjectValidationError),
}

/// Single owner of the incremental world, last successful layout and preview.
pub struct Session {
    world: ProjectWorld,
    options: SvgOptions,
    generation: Generation,
    document: Option<PagedDocument>,
    state: Snapshot,
}

impl Session {
    /// Take ownership of a prepared world. The first compilation is explicit.
    pub fn new(world: ProjectWorld) -> Self {
        static NEXT_SESSION: AtomicU64 = AtomicU64::new(1);
        Self {
            world,
            options: SvgOptions::default(),
            generation: Generation {
                session: NEXT_SESSION.fetch_add(1, Ordering::Relaxed),
                number: 0,
            },
            document: None,
            state: Snapshot {
                revision: 1,
                report: None,
                layout_generation: None,
                pages: Arc::default(),
                diagnostics: Arc::default(),
                missing_glyphs: Arc::default(),
                missing_packages: Arc::default(),
            },
        }
    }

    /// Current inputs, which can be newer than the visible preview.
    pub fn world(&self) -> &ProjectWorld {
        &self.world
    }

    /// Current UTF-8 file contents, without reparsing or copying.
    pub fn text(&self, path: &str) -> Option<&str> {
        std::str::from_utf8(self.world.project().file_bytes(path)?).ok()
    }

    /// Replace a half-open range of UTF-8 bytes in the current project.
    pub fn edit(
        &mut self,
        path: &str,
        range: Range<usize>,
        replacement: &str,
    ) -> Result<(), EditError> {
        let bytes = self
            .world
            .project()
            .file_bytes(path)
            .ok_or_else(|| EditError::NoSuchFile(path.into()))?;
        let text = std::str::from_utf8(bytes).map_err(|_| EditError::NotText(path.into()))?;
        if text.get(range.clone()).is_none() {
            return Err(EditError::BadRange {
                path: path.into(),
                range,
            });
        }
        let mut updated = text.to_owned();
        updated.replace_range(range, replacement);
        self.set_file(path, updated)?;
        Ok(())
    }

    /// Create or replace a file (text or binary).
    pub fn set_file(
        &mut self,
        path: &str,
        bytes: impl Into<Vec<u8>>,
    ) -> Result<(), ProjectValidationError> {
        self.world.set_file(path, bytes)?;
        self.state.revision += 1;
        Ok(())
    }

    /// Remove a non-root file. Returns false if already absent.
    pub fn remove_file(&mut self, path: &str) -> Result<bool, ProjectValidationError> {
        let removed = self.world.remove_file(path)?;
        if removed {
            self.state.revision += 1;
        }
        Ok(removed)
    }

    /// Select an existing file as the root entrypoint.
    pub fn set_main(&mut self, path: &str) -> Result<(), ProjectValidationError> {
        self.world.set_main(path)?;
        self.state.revision += 1;
        Ok(())
    }

    /// Apply a batch of file and root changes in one revision.
    pub fn replace_project(&mut self, project: Project) -> Result<(), ProjectValidationError> {
        self.world.replace_project(project)?;
        self.state.revision += 1;
        Ok(())
    }

    /// Replace the base inputs, packages, fonts and date together.
    pub fn replace_environment(&mut self, environment: RenderEnvironment) {
        self.world.replace_environment(environment);
        self.state.revision += 1;
    }

    /// Replace the entire layer of packages that shadow the base environment.
    pub fn replace_package_overrides(&mut self, bundles: PackageBundleSet) {
        self.world.replace_package_overrides(bundles);
        self.state.revision += 1;
    }

    /// Change the SVG settings for the next preview.
    pub fn set_svg_options(&mut self, options: SvgOptions) {
        if self.options != options {
            self.options = options;
            self.state.revision += 1;
        }
    }

    /// Share the latest preview, diagnostics and revision information.
    pub fn snapshot(&self) -> Snapshot {
        self.state.clone()
    }

    /// Borrow the exact compiling world and document only while the displayed
    /// generation is current. Edits invalidate access immediately, even before
    /// the next compile. Failure retains images but never enables stale export.
    pub fn layout(&self, generation: Generation) -> Option<Layout<'_>> {
        if self.state.is_dirty()
            || generation != self.generation
            || self.state.layout_generation != Some(generation)
        {
            return None;
        }
        Some(Layout {
            world: &self.world,
            document: self.document.as_ref()?,
            pages: &self.state.pages,
        })
    }

    /// Compile the requested revision and publish its result synchronously.
    pub fn compile(&mut self) -> CompileReport {
        let start = Instant::now();
        self.generation.number += 1;
        // Exclude requests made by the host (e.g. completion queries).
        self.world.take_missing_packages();
        let result = compile_paged(&self.world);
        let compile_ms = ms(start);
        self.state.missing_packages = self.world.take_missing_packages().into();
        let render = Instant::now();
        let mut pages_rendered = 0;
        let mut missing = Vec::new();
        let diagnostics = match result {
            Ok(mut compiled) => {
                let (pages, rendered) =
                    pages::render(&compiled.document, &self.options, &self.state.pages);
                pages_rendered = rendered;
                missing = pages::glyph_warnings(&self.world, &pages, &mut compiled.warnings);
                self.document = Some(compiled.document);
                self.state.layout_generation = Some(self.generation);
                self.state.pages = pages;
                compiled.warnings
            }
            Err(messages) => messages,
        };
        let render_ms = ms(render);
        let errors = diagnostics
            .iter()
            .filter(|d| d.severity() == DiagnosticSeverity::Error)
            .count();
        self.state.diagnostics = diagnostics.into();
        self.state.missing_glyphs = missing.into();

        // Bound Typst's process-wide memoization as in the editor: age out
        // entries unused for ten compilations, including failed attempts.
        let evict = Instant::now();
        comemo::evict(10);
        let report = CompileReport {
            generation: self.generation,
            revision: self.state.revision,
            compile_ms,
            render_ms,
            evict_ms: ms(evict),
            total_ms: ms(start),
            pages: self.state.pages.len(),
            pages_rendered,
            errors,
            warnings: self.state.diagnostics.len() - errors,
        };
        self.state.report = Some(report);
        report
    }
}

fn ms(start: Instant) -> f64 {
    start.elapsed().as_secs_f64() * 1000.0
}

/// A generation-checked borrow for navigation, geometry and paged exports.
#[derive(Clone, Copy)]
pub struct Layout<'a> {
    world: &'a ProjectWorld,
    document: &'a PagedDocument,
    pages: &'a [RenderedPage],
}

impl<'a> Layout<'a> {
    /// The world whose incremental sources supplied the document's spans.
    pub fn world(&self) -> &'a ProjectWorld {
        self.world
    }

    /// The full layout, including frames for an application-owned glyph index.
    pub fn document(&self) -> &'a PagedDocument {
        self.document
    }

    /// Images in the same order as the document's pages.
    pub fn pages(&self) -> &'a [RenderedPage] {
        self.pages
    }
}
