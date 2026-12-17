use crate::observe::{file_id_package, file_id_path};
use std::ops::Range;
use typst::diag::{Severity, SourceDiagnostic};
use typst::syntax::{DiagSpanKind, VirtualPath};
use typst::{World, WorldExt};

/// Typst's original severity, before any application policy is applied.
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DiagnosticSeverity {
    /// A fatal error.
    Error,
    /// A non-fatal warning.
    Warning,
}

/// A Typst diagnostic surfaced through the render interface.
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RenderDiagnostic {
    severity: DiagnosticSeverity,
    message: String,
    hints: Vec<String>,
    #[cfg_attr(feature = "serde", serde(serialize_with = "serialize_project_path"))]
    project_path: Option<VirtualPath>,
    source_identity: Option<RenderSourceIdentity>,
    byte_range: Option<Range<usize>>,
    source_range: Option<RenderSourceRange>,
}

/// Serialize a project path as its root-relative text.
#[cfg(feature = "serde")]
fn serialize_project_path<S>(path: &Option<VirtualPath>, serializer: S) -> Result<S::Ok, S::Error>
where
    S: serde::Serializer,
{
    match path {
        Some(path) => serializer.serialize_some(path.get_without_slash()),
        None => serializer.serialize_none(),
    }
}

impl RenderDiagnostic {
    /// Return the original severity, even for warnings that one-shot rendering rejects.
    pub fn severity(&self) -> DiagnosticSeverity {
        self.severity
    }

    /// Return the diagnostic message.
    pub fn message(&self) -> &str {
        &self.message
    }

    /// Return Typst's hints in the order they were reported.
    pub fn hints(&self) -> &[String] {
        &self.hints
    }

    /// Return the family reported by an unknown-font warning, if any.
    pub fn missing_font(&self) -> Option<&str> {
        if self.severity != DiagnosticSeverity::Warning {
            return None;
        }
        self.message
            .strip_prefix("unknown font family:")
            .map(str::trim_start)
    }

    /// Return the Project Path this diagnostic points to, when available.
    pub fn project_path(&self) -> Option<&VirtualPath> {
        self.project_path.as_ref()
    }

    /// Return the Typst source identity this diagnostic points to, when available.
    pub fn source_identity(&self) -> Option<&RenderSourceIdentity> {
        self.source_identity.as_ref()
    }

    /// Zero-based, half-open UTF-8 byte offsets within the identified file,
    /// including any leading byte order mark.
    /// A byte range can be known even when source lines are unavailable.
    pub fn byte_range(&self) -> Option<Range<usize>> {
        self.byte_range.clone()
    }

    /// Return the line and column range when the source is available.
    pub fn source_range(&self) -> Option<RenderSourceRange> {
        self.source_range
    }
}

/// A Typst source identity for a render diagnostic.
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RenderSourceIdentity {
    package: Option<String>,
    path: String,
}

impl RenderSourceIdentity {
    /// Return the package spec this source belongs to, when it is a package source.
    pub fn package(&self) -> Option<&str> {
        self.package.as_deref()
    }

    /// Return the source path within its project or package.
    pub fn path(&self) -> &str {
        &self.path
    }
}

/// A zero-based, end-exclusive source range. Columns count Unicode scalar
/// values (Rust `char`s), not bytes, UTF-16 code units, or display cells.
/// In `é🙂 #oops`, `oops` occupies columns `4..8` and bytes `8..12`.
/// Add one to each line and column only when formatting for display.
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RenderSourceRange {
    start_line: usize,
    start_column: usize,
    end_line: usize,
    end_column: usize,
}

impl RenderSourceRange {
    /// Return the zero-based line where the diagnostic range starts.
    pub fn start_line(&self) -> usize {
        self.start_line
    }

    /// Return the zero-based column where the diagnostic range starts.
    pub fn start_column(&self) -> usize {
        self.start_column
    }

    /// Return the zero-based line where the diagnostic range ends.
    pub fn end_line(&self) -> usize {
        self.end_line
    }

    /// Return the zero-based column where the diagnostic range ends.
    pub fn end_column(&self) -> usize {
        self.end_column
    }
}

/// Locate compiler or exporter messages against the exact world that produced
/// the document. Resolve spans before editing it: a fresh parse of the same
/// text need not have the same span identities.
pub fn to_render_diagnostics(
    world: &dyn World,
    diagnostics: impl IntoIterator<Item = SourceDiagnostic>,
) -> Vec<RenderDiagnostic> {
    diagnostics
        .into_iter()
        .map(|diagnostic| {
            let mut byte_range = world.range(diagnostic.span);
            let source_range = byte_range
                .as_mut()
                .and_then(|range| locate_source(world, &diagnostic, range));
            RenderDiagnostic {
                severity: match diagnostic.severity {
                    Severity::Error => DiagnosticSeverity::Error,
                    Severity::Warning => DiagnosticSeverity::Warning,
                },
                message: diagnostic.message.to_string(),
                hints: diagnostic
                    .hints
                    .iter()
                    .map(|hint| hint.v.to_string())
                    .collect(),
                project_path: diagnostic_project_path(&diagnostic),
                source_identity: diagnostic_source_identity(&diagnostic),
                byte_range,
                source_range,
            }
        })
        .collect()
}

fn locate_source(
    world: &dyn World,
    diagnostic: &SourceDiagnostic,
    file_range: &mut Range<usize>,
) -> Option<RenderSourceRange> {
    let id = diagnostic.span.id()?;
    let source = world.source(id).ok()?;
    let mut range = file_range.clone();
    // typst-kit strips the BOM from Source, but not from World::file. Numbered
    // spans index Source, whereas external diagnostics already index the file.
    const BOM: &[u8] = b"\xef\xbb\xbf";
    if let Ok(file) = world.file(id)
        && file.len() == source.text().len() + BOM.len()
        && file.starts_with(BOM)
    {
        if matches!(diagnostic.span.get(), DiagSpanKind::Number { .. }) {
            *file_range = range.start + BOM.len()..range.end + BOM.len();
        } else {
            range = range.start.saturating_sub(BOM.len())..range.end.saturating_sub(BOM.len());
        }
    }
    let (start_line, start_column) = source.lines().byte_to_line_column(range.start)?;
    let (end_line, end_column) = source.lines().byte_to_line_column(range.end)?;
    Some(RenderSourceRange {
        start_line,
        start_column,
        end_line,
        end_column,
    })
}

fn diagnostic_project_path(diagnostic: &SourceDiagnostic) -> Option<VirtualPath> {
    let id = diagnostic.span.id()?;
    if file_id_package(id).is_some() {
        return None;
    }

    Some(id.vpath().clone())
}

fn diagnostic_source_identity(diagnostic: &SourceDiagnostic) -> Option<RenderSourceIdentity> {
    let id = diagnostic.span.id()?;

    Some(RenderSourceIdentity {
        package: file_id_package(id).map(|package| package.to_string()),
        path: file_id_path(id),
    })
}
